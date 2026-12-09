#!/usr/bin/env python3
"""A one-file sync must leave the same graph on two builds.

    python scripts/bench/sync_equivalence.py BASE_BIN HEAD_BIN [--repos a,b@rev] [--rounds N]
                                             [--work DIR] [--summary FILE]

For every repo in queries.json (or --repos, `name[@rev]`), each build indexes a fresh copy,
then appends a comment to one file and syncs, --rounds times. Every sync must rerun synthesis
(with CODEGRAPHV_SYNTH_TIMINGS set it prints the line `synthesis passes on N threads`), and the
two final databases must hold the same nodes, edges, unresolved refs and synthesis inputs.
The syncs' wall time and sampled peak RSS are reported, not judged. Exits 0 when every repo is IDENTICAL.
"""
from __future__ import annotations

import argparse
import json
import re
import shutil
import sqlite3
import statistics
import subprocess
import sys
import time
from collections import Counter
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench  # noqa: E402
import compare_index  # noqa: E402

HERE = Path(__file__).resolve().parent
# The file each repo's sync edits: one whose edit reruns synthesis.
EDIT_FILES = {
    'serde_json': 'src/de.rs',
    'tokio': 'src/sync/mutex.rs',
    'codegraph': 'crates/codegraph-types/src/kinds.rs',
}
PASS_LINE = re.compile(r'synthesis passes on (\d+) threads')
SYNTHESIZED_BY = ("SELECT CASE WHEN json_valid(metadata) THEN json_extract(metadata, '$.synthesizedBy') END AS by, "
                  'count(*) FROM edges WHERE by IS NOT NULL GROUP BY by')


@dataclass
class Sync:
    code: int
    wall_ms: float
    peak_rss_mb: float
    threads: list[int]


def pass_threads(stderr: str) -> list[int]:
    """The thread count of every synthesis pass run a sync's stderr reports."""
    return [int(m.group(1)) for m in PASS_LINE.finditer(stderr)]


def sync(binary: str, repo: Path) -> Sync:
    env = {**bench.ENV, 'CODEGRAPHV_SYNTH_TIMINGS': '1'}
    t0 = time.perf_counter()
    proc = subprocess.Popen([binary, 'sync', '.'], cwd=repo, env=env, stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, stdin=subprocess.DEVNULL)
    sampler = bench._Sampler(proc.pid)
    sampler.start()
    _, err = proc.communicate(timeout=1800)
    wall = (time.perf_counter() - t0) * 1000
    sampler.stop.set()
    sampler.join()
    return Sync(proc.returncode, wall, sampler.peak / 2**20, pass_threads(err.decode('utf-8', 'replace')))


def inputs(db: str) -> Counter:
    con = sqlite3.connect(f'file:{db}?mode=ro', uri=True)
    try:
        return Counter(r[0] for r in con.execute('SELECT file_path FROM synthesis_inputs'))
    finally:
        con.close()


def synthesized_by(db: str) -> dict[str, int]:
    con = sqlite3.connect(f'file:{db}?mode=ro', uri=True)
    try:
        return dict(con.execute(SYNTHESIZED_BY))
    finally:
        con.close()


def compare(base_db: str, head_db: str, show: int = 5) -> tuple[bool, list[str]]:
    """Same nodes, edges, unresolved refs and synthesis inputs? With a report line per table."""
    tables = compare_index.diff(base_db, head_db)
    a, b = inputs(base_db), inputs(head_db)
    tables['synthesis_inputs'] = (a - b, b - a, sum(a.values()), sum(b.values()))
    same, lines = True, []
    for table, (missing, extra, na, nb) in tables.items():
        n_miss, n_extra = sum(missing.values()), sum(extra.values())
        lines.append(f'{table}: base {na}, head {nb}, missing {n_miss}, extra {n_extra}')
        for label, rows in (('-', missing), ('+', extra)):
            lines += [f'  {label} {row}' for row in list(rows)[:show]]
        same &= n_miss == 0 and n_extra == 0
    return same, lines


def run_arm(binary: str, spec: dict, dest: Path, edit: str, rounds: int) -> tuple[Path, list[Sync], list[str]]:
    """Index a fresh copy, then edit and sync `rounds` times. The database and the syncs, plus errors."""
    bench.prepare_copy(spec, dest)
    errors = []
    init = bench.measure([binary, 'init', '.'], dest)
    if init.code != 0:
        return dest, [], [f'init exited {init.code}']
    target = dest / edit
    if not target.is_file():
        return dest, [], [f'missing edit file {edit}']
    syncs = []
    for n in range(rounds):
        with open(target, 'ab') as f:
            f.write(f'\n// sync-equivalence round {n}\n'.encode())
        s = sync(binary, dest)
        syncs.append(s)
        if s.code != 0:
            errors.append(f'sync {n} exited {s.code}')
        if not s.threads:
            errors.append(f'sync {n} did not rerun synthesis')
    return dest / bench.INDEX_DIRS['rust'] / 'codegraph.db', syncs, errors


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('base_bin')
    ap.add_argument('head_bin')
    ap.add_argument('--repos', default='', help='comma-separated name[@rev] (default: every repo in queries.json)')
    ap.add_argument('--rounds', type=int, default=3)
    ap.add_argument('--work', default=str(HERE / '.sync-equivalence'))
    ap.add_argument('--summary', help='append a Markdown report to this file')
    a = ap.parse_args(argv)
    specs = {r['name']: r for r in json.load(open(HERE / 'queries.json', encoding='utf-8'))['repos']}
    targets = [t for t in a.repos.split(',') if t] or list(specs)
    work = Path(a.work)
    report = ['## Sync equivalence', '',
              '| repo | build | sync wall ms (median) | sampled peak RSS MB (max) | pass threads | synthesized edges (go-*) |',
              '|---|---|---|---|---|---|']
    verdicts, failed = [], 0
    for target in targets:
        name, _, rev = target.partition('@')
        spec = dict(specs[name])
        if rev:
            spec['rev'] = rev
        arms = {}
        for arm, binary in (('base', a.base_bin), ('head', a.head_bin)):
            db, syncs, errors = run_arm(binary, spec, work / f'{name}-{arm}', EDIT_FILES[name], a.rounds)
            arms[arm] = (db, syncs, errors)
            for e in errors:
                print(f'{name} {arm}: {e}')
            if syncs:
                by = synthesized_by(str(db)) if db.is_file() else {}
                go = sum(n for k, n in by.items() if k.startswith('go-'))
                threads = sorted({t for s in syncs for t in s.threads})
                row = (f'| {name} | {arm} | {statistics.median(s.wall_ms for s in syncs):.0f} '
                       f'| {max(s.peak_rss_mb for s in syncs):.0f} | {threads} | {sum(by.values())} ({go}) |')
                report.append(row)
                print(row)
        if any(arms[arm][2] for arm in arms):
            failed += 1
            verdicts += [f'### {name}: FAILED', '', *[f'- {arm}: {e}' for arm in arms for e in arms[arm][2]], '']
        else:
            same, lines = compare(str(arms['base'][0]), str(arms['head'][0]))
            print(f'{name}: ' + ('IDENTICAL' if same else 'DIFFERENT'))
            print('\n'.join(lines))
            failed += not same
            verdicts += [f'### {name}: ' + ('IDENTICAL' if same else 'DIFFERENT'), '', '```', *lines, '```', '']
        for arm in arms:
            shutil.rmtree(work / f'{name}-{arm}', ignore_errors=True)
    report += ['', 'Wall time and RSS come from a shared CI runner: information, not a gate.', '', *verdicts]
    if a.summary:
        with open(a.summary, 'a', encoding='utf-8') as f:
            f.write('\n'.join(report) + '\n')
    return 1 if failed else 0


if __name__ == '__main__':
    sys.exit(main())
