"""Report: the MCP server's resident memory across watcher syncs, on two builds.

    python3 scripts/bench/server_memory.py BASE_BIN HEAD_BIN [--repos codegraph] [--edits 3]
        [--settle 5] [--work DIR] [--summary FILE]

For each build it indexes a fresh copy of each repo, then starts `serve --mcp --path` in direct
mode (CODEGRAPHV_DAEMON=0), so the measured process runs the watcher, as a long-lived server does.
Once the server answers a tool call, it appends a comment to the repo's synthesis-rerunning file
(sync_equivalence.EDIT_FILES) `--edits` times. A sync is done when the file's row holds a new
content hash and `synthesis_pending` reads 0. `--settle` seconds later, /proc/<pid>/status gives
RssAnon, RssFile and VmHWM.

Linux only. A report, not a gate: it exits 0 unless a run fails outright. The server's stderr,
in timing mode, is searched for the head's `release after sync` lines and the thread they ran on.
"""
import argparse
import json
import queue
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bench  # noqa: E402
from sync_equivalence import EDIT_FILES, proc_status_mb  # noqa: E402

FIELDS = ('RssAnon', 'RssFile', 'VmHWM')


class Server:
    """`serve --mcp` in direct mode, talking JSON-RPC over stdio (as autosync_e2e.py does)."""

    def __init__(self, exe: str, project: Path, stderr_path: Path):
        env = {**bench.ENV, 'CODEGRAPHV_DAEMON': '0', 'CODEGRAPHV_SYNTH_TIMINGS': '1'}
        self.stderr = open(stderr_path, 'wb')
        self.proc = subprocess.Popen([exe, 'serve', '--mcp', '--path', str(project)], cwd=project, env=env,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr)
        self.lines: queue.Queue = queue.Queue()
        threading.Thread(target=self._pump, daemon=True).start()
        self.next_id = 0
        self.request('initialize', {'protocolVersion': '2025-06-18', 'capabilities': {},
                                    'clientInfo': {'name': 'server-memory', 'version': '0'}})
        self._send({'jsonrpc': '2.0', 'method': 'notifications/initialized'})

    def _pump(self):
        for raw in self.proc.stdout:
            self.lines.put(raw)

    def _send(self, msg: dict):
        self.proc.stdin.write((json.dumps(msg) + '\n').encode())
        self.proc.stdin.flush()

    def request(self, method: str, params: dict, timeout: float = 600):
        self.next_id += 1
        rid = self.next_id
        self._send({'jsonrpc': '2.0', 'id': rid, 'method': method, 'params': params})
        end = time.time() + timeout
        while time.time() < end:
            try:
                msg = json.loads(self.lines.get(timeout=max(0.1, end - time.time())))
            except queue.Empty:
                break
            if msg.get('id') == rid:
                return msg
            if 'id' in msg and 'method' in msg:  # a server request (roots/list): answer empty
                self._send({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'roots': []}})
        raise TimeoutError(f'no response to {method}')

    def status(self) -> dict[str, float]:
        return proc_status_mb(Path(f'/proc/{self.proc.pid}/status').read_text())

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=30)
        except Exception:
            self.proc.kill()
        self.stderr.close()


def file_state(db: Path, rel: str) -> tuple[str | None, str | None]:
    """The file's content hash and `synthesis_pending`, read without blocking the writer."""
    con = None
    try:
        con = sqlite3.connect(f'file:{db}?mode=ro', uri=True, timeout=5)
        row = con.execute('SELECT content_hash FROM files WHERE path = ?', (rel,)).fetchone()
        pending = con.execute("SELECT value FROM project_metadata WHERE key = 'synthesis_pending'").fetchone()
        return (row[0] if row else None), (pending[0] if pending else None)
    except sqlite3.Error:
        return None, None
    finally:
        if con is not None:
            con.close()


def run_arm(binary: str, spec: dict, dest: Path, edit: str, edits: int, settle: float, timeout: float) -> dict:
    bench.prepare_copy(spec, dest)
    init = bench.measure([binary, 'init', '.'], dest)
    if init.code != 0:
        return {'error': f'init exited {init.code}'}
    db = dest / bench.INDEX_DIRS['rust'] / 'codegraph.db'
    stderr_path = dest.parent / f'{dest.name}.stderr'
    server = Server(binary, dest, stderr_path)
    out = {'syncs': []}
    try:
        server.request('tools/call', {'name': 'codegraphV_search', 'arguments': {'query': 'main'}})
        time.sleep(settle)
        out['idle'] = server.status()
        for n in range(edits):
            before, _ = file_state(db, edit)
            with open(dest / edit, 'ab') as f:
                f.write(f'\n// server-memory edit {n}\n'.encode())
            t0 = time.perf_counter()
            done = None
            while time.perf_counter() - t0 < timeout:
                digest, pending = file_state(db, edit)
                if digest is not None and digest != before and pending == '0':
                    done = time.perf_counter() - t0
                    break
                time.sleep(0.1)
            time.sleep(settle)
            out['syncs'].append({'seconds': done, **server.status()})
    finally:
        server.close()
    text = stderr_path.read_text(encoding='utf-8', errors='replace')
    out['releases'] = text.count('release after sync: ran')
    out['spawned'] = text.count('spawned thread')
    out['release_lines'] = [line.strip() for line in text.splitlines() if 'release after' in line]
    return out


def mb(d: dict, key: str) -> str:
    return f'{d[key]:.0f}' if key in d else 'n/a'


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('base_bin')
    ap.add_argument('head_bin')
    ap.add_argument('--repos', default='codegraph', help='comma-separated name[@rev] from queries.json')
    ap.add_argument('--edits', type=int, default=3)
    ap.add_argument('--settle', type=float, default=5.0, help='seconds to wait before each reading')
    ap.add_argument('--timeout', type=float, default=300.0, help='seconds to wait for each sync')
    ap.add_argument('--work', default=str(HERE / '.server-memory'))
    ap.add_argument('--summary', help='append a Markdown report to this file')
    a = ap.parse_args(argv)
    if not Path('/proc/self/status').is_file():
        print('server_memory.py reads /proc: Linux only')
        return 0
    specs = {r['name']: r for r in json.load(open(HERE / 'queries.json', encoding='utf-8'))['repos']}
    work = Path(a.work)
    work.mkdir(parents=True, exist_ok=True)
    header = ' | '.join(f'edit {n + 1}: s, RssAnon' for n in range(a.edits))
    report = ['## Server memory across watcher syncs', '',
              f'| repo | build | idle RssAnon MB | {header} | last RssFile MB | VmHWM MB | releases (spawned thread) |',
              '|---|---|---|' + '---|' * a.edits + '---|---|---|']
    failed = 0
    for target in [t for t in a.repos.split(',') if t]:
        name, _, rev = target.partition('@')
        spec = dict(specs[name])
        if rev:
            spec['rev'] = rev
        for arm, binary in (('base', a.base_bin), ('head', a.head_bin)):
            try:
                result = run_arm(binary, spec, work / f'{name}-{arm}', EDIT_FILES[name], a.edits, a.settle, a.timeout)
            except Exception as error:  # a report: one arm's failure is its row, not the job's end
                result = {'error': f'{type(error).__name__}: {error}'}
            if 'error' in result:
                failed += 1
                row = f'| {name} | {arm} | {result["error"]} |'
            else:
                syncs = result['syncs']
                cells = ' | '.join(f'{s["seconds"]:.1f}, {mb(s, "RssAnon")}' if s['seconds'] is not None
                                   else f'no sync seen, {mb(s, "RssAnon")}' for s in syncs)
                last = syncs[-1] if syncs else {}
                row = (f'| {name} | {arm} | {mb(result["idle"], "RssAnon")} | {cells} | {mb(last, "RssFile")} '
                       f'| {mb(last, "VmHWM")} | {result["releases"]} ({result["spawned"]}) |')
            report.append(row)
            print(row)
            for line in result.get('release_lines', []):
                print(f'  {name} {arm}: {line}')
                report.append(f'- {name} {arm}: `{line}`')
            shutil.rmtree(work / f'{name}-{arm}', ignore_errors=True)
    report += ['', 'Each reading is taken `--settle` seconds after the sync finished, from a shared CI runner: '
               'information, not a gate.', '']
    if a.summary:
        with open(a.summary, 'a', encoding='utf-8') as f:
            f.write('\n'.join(report) + '\n')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
