//! An in-process MCP session execs into a replacement binary and resumes without re-initializing.
//! Linux only: the exec is observed through `/proc/<pid>/exe`, which macOS does not provide.
#![cfg(target_os = "linux")]

#[path = "common/mcp.rs"]
mod common;

use common::McpSession;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

impl McpSession {
    /// Writes text to the server's stdin with no newline added, for tests that send a burst in one
    /// write or a partial line. @param text: what to write.
    pub fn send_raw(&mut self, text: &str) {
        use std::io::Write;
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// Receives the next line of stdout that is JSON, or None once the time is up.
    /// @param timeout: how long to wait for each line.
    pub fn recv_value(&mut self, timeout: Duration) -> Option<serde_json::Value> {
        loop {
            let line = self.lines.recv_timeout(timeout).ok()?;
            if let Ok(value) = serde_json::from_str(&line) {
                return Some(value);
            }
        }
    }

    /// The server process id (for /proc inspection in tests).
    pub fn pid(&self) -> u32 {
        self.child.id()
    }
}

/// Replace `path` with a copy of `source` via temp file + rename, so a watcher
/// sees a stable replacement, not a file mid-copy.
fn replace_binary(path: &Path, source: &Path) {
    let tmp = path.with_extension("new");
    std::fs::copy(source, &tmp).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

/// Whether /proc/<pid>/exe still points at a deleted inode (the process has not
/// execed into the replacement yet).
fn exe_is_deleted(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .map(|p| p.to_string_lossy().contains(" (deleted)"))
        .unwrap_or(false)
}

/// Wait until the process at `pid` has execed into its replacement: its
/// /proc exe stops pointing at a deleted inode. Panics on timeout.
fn wait_for_exec(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if !exe_is_deleted(pid) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the server did not exec into the replacement within 30s"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Rewrite every occurrence of the built version string in a copy of the
/// binary with `new_version` (same length, so no offset shifts). The copy
/// then reports a different version: a genuine upgrade, not an identical
/// binary.
fn patch_version(path: &Path, old: &str, new: &str) -> String {
    assert_eq!(old.len(), new.len(), "a version patch must not shift offsets");
    let mut bytes = std::fs::read(path).unwrap();
    let mut count = 0;
    let mut i = 0;
    while i + old.len() <= bytes.len() {
        if &bytes[i..i + old.len()] == old.as_bytes() {
            bytes[i..i + old.len()].copy_from_slice(new.as_bytes());
            count += 1;
            i += old.len();
        } else {
            i += 1;
        }
    }
    assert!(count > 0, "version {old} not found in the binary copy");
    std::fs::write(path, bytes).unwrap();
    new.to_string()
}

/// A tiny indexed project: one TypeScript file, init + index with the built binary, so status can report its projectPath.
/// @param built: the program under test.
fn indexed_project(built: &Path) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function fromStr(s: string): string {\n  return s.trim();\n}\n",
    )
    .unwrap();
    // @param args: the arguments of the program.
    let run = |args: &[&str]| {
        let out = Command::new(built)
            .current_dir(dir.path())
            .args(args)
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .env("DO_NOT_TRACK", "1")
            .env("CODEGRAPHV_DAEMON", "0")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "codegraphV {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "."]);
    run(&["index"]);
    dir
}

#[test]
fn in_process_session_execs_into_a_replacement_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let built = PathBuf::from(env!("CARGO_BIN_EXE_codegraphV"));
    let exe = dir.path().join("codegraphV");
    std::fs::copy(&built, &exe).unwrap();

    // The replacement, staged separately: a genuine version upgrade, not
    // an identical copy. It reports a different version, so the resumed
    // session provably runs the new binary.
    let replacement = dir.path().join("replacement");
    std::fs::copy(&built, &replacement).unwrap();
    let new_version = patch_version(&replacement, env!("CARGO_PKG_VERSION"), "0.0.99");

    // An indexed project, reached only through the client's rootUri (no
    // --path): the resumed session must keep it as its default project.
    let proj = indexed_project(&built);
    let root_uri = format!("file://{}", proj.path().display());

    let mut command = Command::new(&exe);
    command
        .args(["serve", "--mcp"])
        .env("CODEGRAPHV_DAEMON", "0")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1");
    let mut session = McpSession::start_with(
        &mut command,
        json!({
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "cli-tests", "version": "0"},
            "rootUri": root_uri,
        }),
    );
    let pid = session.pid();

    // Baseline: the fresh session answers tool calls (it is initialized),
    // as the old version, with this project as its default.
    let (text, is_error) = session.call("codegraphV_status", json!({}));
    assert!(!is_error, "baseline call failed: {text}");
    assert!(
        !text.contains("Server not initialized"),
        "baseline call was refused as uninitialized: {text}"
    );
    let status: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(status["version"].as_str(), Some(env!("CARGO_PKG_VERSION")));
    assert_eq!(
        status["projectPath"].as_str(),
        proj.path().to_str(),
        "baseline status must report the rootUri project"
    );

    // Replace the binary on disk with the patched upgrade. The running server now points at a deleted inode.
    replace_binary(&exe, &replacement);
    assert!(
        exe_is_deleted(pid),
        "expected the running server to point at the deleted old binary"
    );

    // Wait for the exec: the process keeps its PID, but its exe stops pointing
    // at the deleted inode once the new binary has taken over. The genuine
    // proof the resumed process IS the replacement is that /proc/<pid>/exe
    // now points at the replacement file itself: session.pid() alone cannot
    // prove it (Child::id() is fixed at spawn, so comparing it to itself
    // is vacuous).
    wait_for_exec(pid);
    let exe_link = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap();
    assert_eq!(
        exe_link, exe,
        "exec must run the replacement binary at {exe:?}, not the deleted old one: {exe_link:?}"
    );

    // No re-initialize: the resumed session must answer tool calls as the same
    // initialized session, not refuse them as uninitialized, and it must be
    // the NEW binary (its version) serving the SAME default project.
    let (text, is_error) = session.call("codegraphV_status", json!({}));
    assert!(!is_error, "resumed call failed: {text}");
    assert!(
        !text.contains("Server not initialized"),
        "resumed session lost its initialized state: {text}"
    );
    let status: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        status["version"].as_str(),
        Some(new_version.as_str()),
        "resumed status must report the replacement version"
    );
    assert_eq!(
        status["projectPath"].as_str(),
        proj.path().to_str(),
        "resumed session must keep its rootUri default project"
    );
    let ping = session.request("ping", json!({}));
    assert!(ping.get("result").is_some(), "ping after resume: {ping}");
}

/// A pipelined burst survives the exec with every request answered exactly
/// once: whole lines sent back-to-back in one write, plus a final line split
/// across the exec (its first half sent before the replace, its closing
/// brace only after the exec is observed). The split line is the sharp edge:
/// the old reader thread's BufReader pulls the first half into its userspace
/// buffer, where no exec abort check can see it, so on the old code it dies
/// with the old process image and the successor answers the rest with a
/// parse error instead of answering id 99.
#[test]
fn pipelined_burst_with_split_line_survives_exec_exactly_once() {
    let dir = tempfile::tempdir().unwrap();
    let built = PathBuf::from(env!("CARGO_BIN_EXE_codegraphV"));
    let exe = dir.path().join("codegraphV");
    std::fs::copy(&built, &exe).unwrap();

    let mut command = Command::new(&exe);
    command
        .args(["serve", "--mcp"])
        .env("CODEGRAPHV_DAEMON", "0")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1");
    let mut session = McpSession::start(&mut command);
    let pid = session.pid();

    // One write: five pings plus a tools/call, back-to-back.
    let mut burst = String::new();
    for id in 10..15 {
        burst.push_str(&json!({"jsonrpc": "2.0", "id": id, "method": "ping", "params": {}}).to_string());
        burst.push('\n');
    }
    burst.push_str(&json!({"jsonrpc": "2.0", "id": 15, "method": "tools/call", "params": {"name": "codegraphV_status", "arguments": {}}}).to_string());
    burst.push('\n');
    session.send_raw(&burst);
    // The first half of id 99, with no newline: the reader has consumed it
    // but cannot frame it yet.
    session.send_raw(r#"{"jsonrpc": "2.0", "id": 99, "method": "ping", "params": {}"#);
    std::thread::sleep(Duration::from_millis(500));

    replace_binary(&exe, &built);
    assert!(exe_is_deleted(pid), "expected the running server to point at the deleted old binary");
    wait_for_exec(pid);

    // Only now the rest of id 99 arrives: the successor must complete the
    // line from the bytes the old reader had buffered.
    session.send_raw("}\n");

    // Collect every response until all seven ids are seen, or time out.
    let mut seen: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    let mut parse_errors = 0;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline && seen.len() < 7 {
        let Some(value) = session.recv_value(Duration::from_secs(5)) else {
            break;
        };
        if value["error"]["code"] == -32700 {
            parse_errors += 1;
        }
        if let Some(id) = value["id"].as_u64() {
            *seen.entry(id).or_insert(0) += 1;
        }
    }
    for id in [10, 11, 12, 13, 14, 15, 99] {
        assert_eq!(
            seen.get(&id).copied().unwrap_or(0),
            1,
            "id {id} must be answered exactly once, seen: {seen:?}"
        );
    }
    assert_eq!(parse_errors, 0, "no request may die as a parse error across the exec");
}

/// A request that arrives while the upgrade is prepared aborts the exec
/// and is answered by the old process; the upgrade is retried at the next
/// idle moment and still completes. The replacement is a wrapper script
/// that sleeps 5 s on --resume-check, so the test can land a request
/// inside the pre-check window deterministically: the exec fires 2-4 s
/// after the replace (two 2 s polls), and the ping is sent 4.5 s after
/// it, after the attempt started but before the pre-check finishes.
#[test]
fn arriving_request_aborts_the_exec_and_it_is_retried() {
    let dir = tempfile::tempdir().unwrap();
    let built = PathBuf::from(env!("CARGO_BIN_EXE_codegraphV"));
    let exe = dir.path().join("codegraphV");
    std::fs::copy(&built, &exe).unwrap();

    // Wrapper: a slow pre-check, everything else straight through to the
    // built binary.
    let script = dir.path().join("wrapper.sh");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$*\" in\n  *--resume-check*) sleep 5;;\nesac\nexec {} \"$@\"\n",
            built.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let mut command = Command::new(&exe);
    command
        .args(["serve", "--mcp"])
        .env("CODEGRAPHV_DAEMON", "0")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1");
    let mut session = McpSession::start(&mut command);
    let pid = session.pid();

    replace_binary(&exe, &script);
    assert!(
        exe_is_deleted(pid),
        "expected the running server to point at the deleted old binary"
    );
    // Inside the first pre-check's sleep: this ping must abort the attempt.
    std::thread::sleep(Duration::from_millis(4500));
    let ping = session.request("ping", json!({}));
    assert!(ping.get("result").is_some(), "ping during the pre-check: {ping}");
    // Answered by the old process, before any exec: the retry is still at
    // least one poll away.
    assert!(
        exe_is_deleted(pid),
        "the ping must have been answered by the old process (abort), not after an exec"
    );
    // The retry still completes: the process execs into the replacement.
    wait_for_exec(pid);
    let ping = session.request("ping", json!({}));
    assert!(ping.get("result").is_some(), "ping after the retried exec: {ping}");
}
