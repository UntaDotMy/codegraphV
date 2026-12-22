//! The MCP server keeps the graph in step with edits, through the built binary, in both launch
//! modes: the default (a shared daemon behind the stdio server) and direct (`CODEGRAPHV_DAEMON=0`).
//! An edit made while no server runs is seen by the first query; later edits (a function added,
//! removed, a new file, a renamed file) are seen without a manual sync. Ported from the former
//! `scripts/bench/autosync_e2e.py`.
#[path = "common/mcp.rs"]
mod common;

use common::McpSession;
use serde_json::json;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long one step may take to show up; the watcher's debounce is well under it.
const STEP: Duration = Duration::from_secs(30);

/// The binary in `project`, with a home folder of its own (as `orphan.rs` gives the daemon), so
/// nothing it keeps per user touches the real one.
fn binary(project: &Path, direct: bool) -> Command {
    let home = project.parent().unwrap().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .current_dir(project)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("LOCALAPPDATA", &home)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("DO_NOT_TRACK", "1")
        .env_remove("CODEGRAPHV_MCP_TOOLS");
    if direct {
        command.env("CODEGRAPHV_DAEMON", "0");
    } else {
        command.env_remove("CODEGRAPHV_DAEMON");
    }
    command
}

/// The text `codegraphV_search` answers for `name`.
fn search(session: &mut McpSession, name: &str) -> String {
    session.call("codegraphV_search", json!({"query": name})).0
}

/// A miss echoes the query ("No results found for ..."), so a hit is its result row.
fn found(session: &mut McpSession, name: &str) -> bool {
    search(session, name).contains(&format!("**{name}**"))
}

/// Stops the project's daemon when dropped, so a failed step does not leave one running.
struct StopDaemon<'a>(&'a Path);

impl Drop for StopDaemon<'_> {
    fn drop(&mut self) {
        let _ = binary(self.0, false)
            .args(["daemon", "--stop", "--path"])
            .arg(self.0)
            .stdin(Stdio::null())
            .output();
    }
}

/// Polls `check` until it holds; fails the test with `what` past [`STEP`].
fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let begin = Instant::now();
    while !check() {
        assert!(begin.elapsed() < STEP, "{what}: not within {STEP:?}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn follows_edits(direct: bool) {
    let dir = tempfile::tempdir().unwrap();
    let project = &dir.path().join("project");
    std::fs::create_dir(project).unwrap();
    let main = project.join("main.ts");
    std::fs::write(
        &main,
        "export function mainEntry(): number {\n  return 1;\n}\n",
    )
    .unwrap();
    let init = binary(project, direct)
        .args(["init", "."])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    // Edited while no server runs: the server's start-up catch-up must pick it up.
    std::fs::write(
        &main,
        "export function mainEntry(): number {\n  return 1;\n}\n\nexport function offlineAdded(): void {}\n",
    )
    .unwrap();
    // Declared before the session, so dropped after it.
    let _stop = (!direct).then(|| StopDaemon(project));
    let mut session = McpSession::start(
        binary(project, direct)
            .args(["serve", "--mcp", "--path"])
            .arg(project),
    );
    assert!(
        found(&mut session, "offlineAdded"),
        "the first query missed an edit made before the server started"
    );

    let mut appended = std::fs::OpenOptions::new()
        .append(true)
        .open(&main)
        .unwrap();
    appended
        .write_all(b"\nexport function liveAdded(): string {\n  return \"x\";\n}\n")
        .unwrap();
    drop(appended);
    eventually("add: an appended function is found", || {
        found(&mut session, "liveAdded")
    });

    std::fs::write(
        &main,
        "export function mainEntry(): number {\n  return 1;\n}\n",
    )
    .unwrap();
    eventually("delete: a removed function is gone", || {
        !found(&mut session, "liveAdded")
    });

    std::fs::write(
        project.join("extra.ts"),
        "export class FreshWidget {\n  render(): void {}\n}\n",
    )
    .unwrap();
    eventually("new file: its class is found", || {
        found(&mut session, "FreshWidget")
    });

    std::fs::rename(project.join("extra.ts"), project.join("moved.ts")).unwrap();
    eventually(
        "rename: the class is reported under the new path only",
        || {
            let out = search(&mut session, "FreshWidget");
            out.contains("**FreshWidget**") && out.contains("moved.ts") && !out.contains("extra.ts")
        },
    );
}

#[test]
fn the_mcp_server_follows_edits_through_the_daemon() {
    follows_edits(false);
}

#[test]
fn the_mcp_server_follows_edits_when_run_directly() {
    follows_edits(true);
}
