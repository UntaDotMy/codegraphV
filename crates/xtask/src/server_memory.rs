//! `cargo xtask server-memory BASE HEAD`: report the MCP server's resident memory across watcher
//! syncs, on two builds. Ported from the former `scripts/bench/server_memory.py`.
//!
//! For each build it indexes a fresh copy of each repository, then starts `serve --mcp --path` in
//! direct mode (`CODEGRAPHV_DAEMON=0`), so the measured process runs the watcher, as a long-lived
//! server does. Once the server answers a tool call, it appends a comment to the repository's
//! synthesis-rerunning file ([`EDIT_FILES`]) `--edits` times. A sync is done when the file's row
//! holds a new content hash and `synthesis_pending` reads 0; `--settle` seconds later,
//! `/proc/<pid>/status` gives RssAnon, RssFile and VmHWM.
//!
//! Linux only. A report, not a gate: exit 0 unless a run fails outright. The server's stderr, in
//! timing mode, is searched for `release after` lines and the thread they ran on.

use crate::corpus::{self, Source};
use crate::measure::{measure, ENV, TIMEOUT};
use crate::sync_equivalence::{proc_status_mb, EDIT_FILES};
use crate::verify_identical::{parse_target, source_for};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct Options {
    pub base: PathBuf,
    pub head: PathBuf,
    pub queries: PathBuf,
    pub repos: Vec<String>,
    pub edits: usize,
    pub settle: Duration,
    pub timeout: Duration,
    pub work: PathBuf,
    pub summary: Option<PathBuf>,
    pub repo_root: PathBuf,
}

/// `serve --mcp` in direct mode, spoken to in JSON-RPC over stdio, as an agent does.
struct Server {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    lines: std::sync::mpsc::Receiver<String>,
    next_id: u64,
}

impl Server {
    fn start(binary: &Path, project: &Path, stderr: std::fs::File) -> Result<Server, String> {
        let mut child = std::process::Command::new(binary)
            .args(["serve", "--mcp", "--path"])
            .arg(project)
            .current_dir(project)
            .envs(ENV)
            .env("CODEGRAPHV_DAEMON", "0")
            .env("CODEGRAPHV_SYNTH_TIMINGS", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(stderr)
            .spawn()
            .map_err(|e| format!("start the server: {e}"))?;
        let stdin = child.stdin.take().ok_or("no server stdin")?;
        let stdout = child.stdout.take().ok_or("no server stdout")?;
        let (sender, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut server = Server { child, stdin, lines, next_id: 0 };
        let ready = server
            .request(
                "initialize",
                json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "server-memory", "version": "0"}}),
                Duration::from_secs(600),
            )
            .and_then(|_| server.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})));
        if let Err(error) = ready {
            let _ = server.child.kill();
            let _ = server.child.wait();
            return Err(error);
        }
        Ok(server)
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        writeln!(self.stdin, "{message}").and_then(|()| self.stdin.flush()).map_err(|e| format!("write to the server: {e}"))
    }

    /// Send a request and wait for its answer, answering the server's own requests (roots/list)
    /// with an empty list meanwhile.
    fn request(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        let end = Instant::now() + timeout;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Ok(line) = self.lines.recv_timeout(left.max(Duration::from_millis(100))) else { break };
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            if message["id"] == json!(id) && message.get("method").is_none() {
                return Ok(message);
            }
            if message.get("id").is_some() && message.get("method").is_some() {
                self.send(&json!({"jsonrpc": "2.0", "id": message["id"], "result": {"roots": []}}))?;
            }
        }
        Err(format!("no response to {method}"))
    }

    fn status(&self) -> BTreeMap<&'static str, f64> {
        std::fs::read_to_string(format!("/proc/{}/status", self.child.id()))
            .map(|text| proc_status_mb(&text))
            .unwrap_or_default()
    }

    fn close(mut self) {
        drop(self.stdin);
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The file's content hash and `synthesis_pending`, read without blocking the writer. `None`s
/// when the database cannot be read yet.
pub fn file_state(db: &Path, rel: &str) -> (Option<String>, Option<String>) {
    let Ok(connection) = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        return (None, None);
    };
    let _ = connection.busy_timeout(Duration::from_secs(5));
    let hash = connection
        .query_row("SELECT content_hash FROM files WHERE path = ?1", [rel], |r| r.get::<_, String>(0))
        .ok();
    let pending = connection
        .query_row("SELECT value FROM project_metadata WHERE key = 'synthesis_pending'", [], |r| r.get::<_, String>(0))
        .ok();
    (hash, pending)
}

/// One build's readings.
#[derive(Default)]
pub struct Arm {
    pub idle: BTreeMap<&'static str, f64>,
    /// Per edit: the seconds its sync took (`None` if none was seen) and the reading after it.
    pub syncs: Vec<(Option<f64>, BTreeMap<&'static str, f64>)>,
    pub release_lines: Vec<String>,
}

impl Arm {
    fn releases(&self) -> usize {
        self.release_lines.iter().filter(|l| l.contains("release after sync: ran")).count()
    }

    fn spawned(&self) -> usize {
        self.release_lines.iter().filter(|l| l.contains("spawned thread")).count()
    }
}

/// The `release after` lines of a server's stderr, trimmed.
pub fn release_lines(stderr: &str) -> Vec<String> {
    stderr.lines().filter(|l| l.contains("release after")).map(|l| l.trim().to_string()).collect()
}

fn mb(reading: &BTreeMap<&'static str, f64>, key: &str) -> String {
    reading.get(key).map_or("n/a".to_string(), |v| format!("{v:.0}"))
}

/// The report row of one build.
pub fn row(name: &str, arm_name: &str, arm: &Arm) -> String {
    let cells: Vec<String> = arm
        .syncs
        .iter()
        .map(|(seconds, reading)| match seconds {
            Some(s) => format!("{s:.1}, {}", mb(reading, "RssAnon")),
            None => format!("no sync seen, {}", mb(reading, "RssAnon")),
        })
        .collect();
    let last = arm.syncs.last().map(|(_, r)| r.clone()).unwrap_or_default();
    format!(
        "| {name} | {arm_name} | {} | {} | {} | {} | {} ({}) |",
        mb(&arm.idle, "RssAnon"),
        cells.join(" | "),
        mb(&last, "RssFile"),
        mb(&last, "VmHWM"),
        arm.releases(),
        arm.spawned(),
    )
}

fn run_arm(binary: &Path, source: &Source, options: &Options, dest: &Path, edit: &str) -> Result<Arm, String> {
    corpus::prepare(source, &options.repo_root, dest).map_err(|e| format!("copy to {}: {e}", dest.display()))?;
    let init = measure(binary, &["init", "."], dest, TIMEOUT).map_err(|e| format!("init: {e}"))?;
    if init.code != 0 {
        return Err(format!("init exited {}", init.code));
    }
    let db = dest.join(".codegraphV").join("codegraph.db");
    let stderr_path = dest.with_extension("stderr");
    let stderr = std::fs::File::create(&stderr_path).map_err(|e| format!("{}: {e}", stderr_path.display()))?;
    let mut server = match Server::start(binary, dest, stderr) {
        Ok(server) => server,
        Err(error) => return Err(with_stderr_tail(error, &read_and_remove(&stderr_path))),
    };
    let mut arm = Arm::default();
    let measured = (|| {
        server.request(
            "tools/call",
            json!({"name": "codegraphV_search", "arguments": {"query": "main"}}),
            Duration::from_secs(600),
        )?;
        std::thread::sleep(options.settle);
        arm.idle = server.status();
        for n in 0..options.edits {
            let (before, _) = file_state(&db, edit);
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(dest.join(edit))
                .map_err(|e| format!("edit {edit}: {e}"))?;
            file.write_all(format!("\n// server-memory edit {n}\n").as_bytes()).map_err(|e| format!("edit {edit}: {e}"))?;
            drop(file);
            let started = Instant::now();
            let mut done = None;
            while started.elapsed() < options.timeout {
                let (hash, pending) = file_state(&db, edit);
                if hash.is_some() && hash != before && pending.as_deref() == Some("0") {
                    done = Some(started.elapsed().as_secs_f64());
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            std::thread::sleep(options.settle);
            arm.syncs.push((done, server.status()));
        }
        Ok::<(), String>(())
    })();
    server.close();
    let text = read_and_remove(&stderr_path);
    measured.map_err(|error| with_stderr_tail(error, &text))?;
    arm.release_lines = release_lines(&text);
    Ok(arm)
}

fn read_and_remove(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let _ = std::fs::remove_file(path);
    text
}

/// `error` with the server's last two non-empty stderr lines: the only clue a CI run leaves.
fn with_stderr_tail(error: String, stderr: &str) -> String {
    let mut tail: Vec<&str> = stderr.lines().map(str::trim).filter(|l| !l.is_empty()).rev().take(2).collect();
    tail.reverse();
    if tail.is_empty() {
        error
    } else {
        format!("{error}; server stderr ends: {}", tail.join(" / "))
    }
}

/// Runs each repository on both builds; the exit code (1 when an arm failed outright).
pub fn run(options: &Options) -> Result<i32, String> {
    if !Path::new("/proc/self/status").is_file() {
        println!("server-memory reads /proc: Linux only");
        return Ok(0);
    }
    for bin in [&options.base, &options.head] {
        if !bin.is_file() {
            return Err(format!("missing binary {}", bin.display()));
        }
    }
    let repos = crate::bench::load(&options.queries)?;
    std::fs::create_dir_all(&options.work).map_err(|e| format!("{}: {e}", options.work.display()))?;
    let header: Vec<String> = (1..=options.edits).map(|n| format!("edit {n}: s, RssAnon")).collect();
    let mut report = vec![
        "## Server memory across watcher syncs".to_string(),
        String::new(),
        format!("| repo | build | idle RssAnon MB | {} | last RssFile MB | VmHWM MB | releases (spawned thread) |", header.join(" | ")),
        format!("|---|---|---|{}---|---|---|", "---|".repeat(options.edits)),
    ];
    let mut failed = 0;
    for target in &options.repos {
        let (name, rev) = parse_target(target);
        let spec = repos
            .iter()
            .find(|r| r.name == name)
            .ok_or_else(|| format!("{name}: not a repository of {}", options.queries.display()))?;
        let edit = EDIT_FILES
            .iter()
            .find(|(repo, _)| *repo == name)
            .map(|(_, file)| *file)
            .ok_or_else(|| format!("{name}: no edit file for this repository"))?;
        let source = source_for(&spec.source, rev);
        for (arm_name, binary) in [("base", &options.base), ("head", &options.head)] {
            let dest = options.work.join(format!("{name}-{arm_name}"));
            match run_arm(binary, &source, options, &dest, edit) {
                Ok(arm) => {
                    let line = row(name, arm_name, &arm);
                    println!("{line}");
                    report.push(line);
                    for release in &arm.release_lines {
                        println!("  {name} {arm_name}: {release}");
                        report.push(format!("- {name} {arm_name}: `{release}`"));
                    }
                }
                Err(error) => {
                    failed += 1;
                    let line = format!("| {name} | {arm_name} | {error} |");
                    println!("{line}");
                    report.push(line);
                }
            }
            let _ = std::fs::remove_dir_all(&dest);
        }
    }
    report.push(String::new());
    report.push(
        "Each reading is taken `--settle` seconds after the sync finished, from a shared CI runner: \
         information, not a gate."
            .to_string(),
    );
    report.push(String::new());
    if let Some(summary) = &options.summary {
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(summary)
            .map_err(|e| format!("{}: {e}", summary.display()))?;
        writeln!(file, "{}", report.join("\n")).map_err(|e| format!("{}: {e}", summary.display()))?;
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = include_str!("../../codegraph-db/src/schema.sql");

    #[test]
    fn a_file_state_reads_the_hash_and_the_pending_flag() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("codegraph.db");
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        connection
            .execute(
                "INSERT INTO files (path, content_hash, language, size, modified_at, indexed_at) VALUES ('src/a.rs', 'h1', 'rust', 1, 0, 0)",
                [],
            )
            .unwrap();
        assert_eq!(file_state(&db, "src/a.rs"), (Some("h1".to_string()), None));
        connection
            .execute("INSERT INTO project_metadata (key, value, updated_at) VALUES ('synthesis_pending', '0', 0)", [])
            .unwrap();
        assert_eq!(file_state(&db, "src/a.rs"), (Some("h1".to_string()), Some("0".to_string())));
        assert_eq!(file_state(&db, "src/b.rs").0, None);
        assert_eq!(file_state(&dir.path().join("missing.db"), "src/a.rs"), (None, None));
    }

    #[test]
    fn an_error_carries_the_end_of_the_server_stderr() {
        assert_eq!(with_stderr_tail("no response".into(), ""), "no response");
        assert_eq!(
            with_stderr_tail("no response".into(), "a\n\nb\r\nc\n\n"),
            "no response; server stderr ends: b / c"
        );
    }

    #[test]
    fn a_row_gives_each_edit_and_the_releases() {
        let reading = |anon: f64| BTreeMap::from([("RssAnon", anon), ("RssFile", 187.0), ("VmHWM", 721.0)]);
        let arm = Arm {
            idle: BTreeMap::from([("RssAnon", 31.0)]),
            syncs: vec![(Some(2.74), reading(64.0)), (None, reading(71.0))],
            release_lines: release_lines(
                "[phase-timing]   release after sync: ran (7ms, spawned thread); RssAnon 101 MB before, 63 MB after\n\
                 noise\n\
                 [phase-timing]   release after sync: ran (9ms, main thread); RssAnon 109 MB before, 71 MB after\n",
            ),
        };
        assert_eq!(arm.release_lines.len(), 2);
        assert_eq!(row("codegraph", "head", &arm), "| codegraph | head | 31 | 2.7, 64 | no sync seen, 71 | 187 | 721 | 2 (1) |");
    }
}
