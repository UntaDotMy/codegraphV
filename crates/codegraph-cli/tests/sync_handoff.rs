//! `sync` and `init` hand the work to the daemon that serves the project instead of competing
//! for its lock (owner decision 2026-12-09: one writer, nothing queued, no exit 1). Only the
//! daemon's own success reply counts as done; anything else runs today's local sync, which
//! still fails at once with its lock message when another process holds the lock.
//! `CODEGRAPHV_DAEMON=0` chooses how an agent session is served; it does not turn the hand-off
//! off, since the daemon another session started still writes the index.
//! Red before the change: every test marked "red". Guards (green before): marked "guard".
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Output},
    sync::mpsc::{channel, Receiver},
    time::Duration,
};

/// Each fake daemon has its own token and ignores clients with another, so a CLI from a test
/// running in parallel that reaches a reused port never gets an answer meant for another test.
fn token() -> String {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    format!(
        "test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}
const LOCKED: &str = "locked by another process";

fn run(root: &Path, args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(args)
        .current_dir(root)
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("LOCALAPPDATA", home.path())
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// An indexed project.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("a.ts"),
        "export function a() { return 1; }\n",
    )
    .unwrap();
    let out = run(dir.path(), &["init", "--yes"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    dir
}

/// The lock a live writer holds: this test process's own PID, which is alive.
fn hold_lock(root: &Path) {
    std::fs::write(
        root.join(".codegraphV/codegraph.lock"),
        std::process::id().to_string(),
    )
    .unwrap();
}

/// Publish a fake endpoint record with the private mode a real daemon uses.
/// @param root project root; @param port fake daemon port; @param token fake daemon token.
fn write_endpoint(root: &Path, port: u16, token: &str) {
    let endpoint = json!({
        "pid": std::process::id(),
        "port": port,
        "token": token,
        "projectPath": root.to_string_lossy(),
        "version": env!("CARGO_PKG_VERSION"),
    });
    let path = root.join(".codegraphV/native-daemon.json");
    std::fs::write(&path, endpoint.to_string()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// HMAC-SHA256 proof a peer holds the daemon token, as the daemon computes it.
/// @param token shared secret; @param label direction; @param nonce peer challenge.
fn auth_proof(token: &str, label: &str, nonce: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    block[..token.len()].copy_from_slice(token.as_bytes());
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(format!("{label}:{nonce}").as_bytes());
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A stand-in daemon that proves its token by challenge, then answers one request.
/// @param root project root; @param reply answer builder, or `None` to close silently.
fn fake_daemon(
    root: &Path,
    reply: impl FnOnce(&Value) -> Option<Value> + Send + 'static,
) -> Receiver<Value> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let token = token();
    write_endpoint(root, listener.local_addr().unwrap().port(), &token);
    let (seen, asked) = channel();
    std::thread::spawn(move || {
        let (mut reader, mut writer) = loop {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut auth = String::new();
            if reader.read_line(&mut auth).is_err() {
                continue;
            }
            assert!(!auth.contains(token.as_str()), "the CLI sent the token: {auth}");
            let challenge = serde_json::from_str::<Value>(&auth)
                .ok()
                .and_then(|a| a["challenge"].as_str().map(str::to_owned));
            let Some(challenge) = challenge else { continue };
            let nonce = "ab".repeat(32);
            let proof = auth_proof(&token, "server", &challenge);
            if writeln!(stream, "{}", json!({"nonce": nonce, "proof": proof})).is_err() {
                continue;
            }
            let mut reply = String::new();
            if reader.read_line(&mut reply).is_err() {
                continue;
            }
            let ours = serde_json::from_str::<Value>(&reply)
                .is_ok_and(|r| r["proof"] == auth_proof(&token, "client", &nonce));
            if ours {
                break (reader, stream);
            }
        };
        writeln!(writer, "ok").unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        if let Some(response) = reply(&request["id"]) {
            writeln!(writer, "{response}").unwrap();
        }
        let _ = seen.send(request);
    });
    asked
}

/// The request the CLI sent the daemon; fails when it never asked.
fn asked(daemon: Receiver<Value>) -> Value {
    daemon
        .recv_timeout(Duration::from_secs(30))
        .expect("the CLI never asked the daemon")
}

/// Mark the index as built by an older extraction engine (as in sync_stale_index.rs).
fn stamp_old_engine(root: &Path) {
    let cg = codegraph_core::CodeGraph::open(&root.to_string_lossy(), Default::default()).unwrap();
    cg.store()
        .set_metadata("indexed_with_extraction_version", "1")
        .unwrap();
    cg.close();
}

fn canned() -> Value {
    json!({"filesChecked": 4, "filesAdded": 1, "filesModified": 2, "filesRemoved": 0,
           "nodesUpdated": 7, "durationMs": 12})
}

fn success(id: &Value) -> Option<Value> {
    Some(json!({"jsonrpc":"2.0","id":id,"result":{"sync":canned()}}))
}

/// red: today `sync` exits 1 on the held lock.
#[test]
fn sync_hands_off_to_the_daemon_and_prints_its_result() {
    let dir = project();
    hold_lock(dir.path());
    let daemon = fake_daemon(dir.path(), success);
    let out = run(dir.path(), &["sync"]);
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&out.stdout).unwrap(),
        canned()
    );
    let request = asked(daemon);
    assert_eq!(request["method"], "daemon/sync", "{request}");
    assert_eq!(request["jsonrpc"], "2.0", "{request}");
}

/// red: the hand-off still ignores the session setting.
#[test]
fn the_hand_off_ignores_the_session_daemon_setting() {
    let dir = project();
    hold_lock(dir.path());
    let daemon = fake_daemon(dir.path(), success);
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .arg("sync")
        .current_dir(dir.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("LOCALAPPDATA", home.path())
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(asked(daemon)["method"], "daemon/sync");
}

/// red: an index built by an older engine still warns after a hand-off.
#[test]
fn a_hand_off_on_an_old_engine_index_still_warns() {
    let dir = project();
    stamp_old_engine(dir.path());
    hold_lock(dir.path());
    let daemon = fake_daemon(dir.path(), success);
    let out = run(dir.path(), &["sync"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stderr).contains("codegraphV index"),
        "{}",
        text(&out.stderr)
    );
    asked(daemon);
}

/// red
#[test]
fn quiet_sync_prints_nothing_after_a_hand_off() {
    let dir = project();
    hold_lock(dir.path());
    let daemon = fake_daemon(dir.path(), success);
    let out = run(dir.path(), &["sync", "--quiet"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));
    asked(daemon);
}

/// red
#[test]
fn init_on_an_indexed_project_hands_off_too() {
    let dir = project();
    hold_lock(dir.path());
    let daemon = fake_daemon(dir.path(), success);
    let out = run(dir.path(), &["init", "--yes"]);
    assert!(
        out.status.success(),
        "stdout: {}\nstderr: {}",
        text(&out.stdout),
        text(&out.stderr)
    );
    assert!(
        text(&out.stdout).contains("Already indexed; synced 3 changed file(s)."),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(asked(daemon)["method"], "daemon/sync");
}

/// red (the CLI never asks today). Every reply other than the hand-off's own success shape runs the local sync, which fails at
/// once on the held lock exactly as today.
#[test]
fn any_other_reply_falls_back_to_the_local_sync() {
    type Reply = (&'static str, fn(&Value) -> Option<Value>);
    let replies: Vec<Reply> = vec![
        ("method not found", |id| {
            Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            )
        }),
        ("not initialized", |id| {
            Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32002,"message":"Server not initialized"}}),
            )
        }),
        ("queue full", |id| {
            Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"CodeGraphV request queue full; retry shortly"}}),
            )
        }),
        ("sync failed", |id| {
            Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"boom"}}))
        }),
        ("wrong shape", |id| {
            Some(json!({"jsonrpc":"2.0","id":id,"result":{}}))
        }),
        ("closed", |_| None),
    ];
    for (case, reply) in replies {
        let dir = project();
        hold_lock(dir.path());
        let daemon = fake_daemon(dir.path(), reply);
        let out = run(dir.path(), &["sync"]);
        assert!(!out.status.success(), "{case}: {}", text(&out.stdout));
        assert!(
            text(&out.stderr).contains(LOCKED),
            "{case}: {}",
            text(&out.stderr)
        );
        asked(daemon);
    }
}

/// red (the CLI never asks today)
#[test]
fn a_failed_hand_off_with_a_free_lock_syncs_locally() {
    let dir = project();
    let daemon = fake_daemon(dir.path(), |id| {
        Some(json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}))
    });
    std::fs::write(
        dir.path().join("b.ts"),
        "export function freshlyAdded() { return 2; }\n",
    )
    .unwrap();
    let out = run(dir.path(), &["sync"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["filesAdded"], 1, "{result}");
    asked(daemon);
}

/// guard
#[test]
fn a_stale_endpoint_with_nothing_listening_falls_back() {
    let dir = project();
    let port = {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.local_addr().unwrap().port()
    };
    write_endpoint(dir.path(), port, "no-fake-holds-this-token");
    let out = run(dir.path(), &["sync"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    serde_json::from_slice::<Value>(&out.stdout).expect("a local sync's JSON");
}

/// guard
#[test]
fn sync_never_starts_a_daemon() {
    let dir = project();
    let out = run(dir.path(), &["sync"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(!dir.path().join(".codegraphV/native-daemon.json").exists());
}

/// A loose-mode endpoint record is refused, so the CLI never asks that daemon.
#[cfg(unix)]
#[test]
fn a_loose_mode_endpoint_is_never_asked() {
    use std::os::unix::fs::PermissionsExt;
    let dir = project();
    hold_lock(dir.path());
    let daemon = fake_daemon(dir.path(), success);
    std::fs::set_permissions(
        dir.path().join(".codegraphV/native-daemon.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let out = run(dir.path(), &["sync"]);
    assert!(!out.status.success(), "{}", text(&out.stdout));
    assert!(text(&out.stderr).contains(LOCKED), "{}", text(&out.stderr));
    assert!(daemon.recv_timeout(Duration::from_millis(500)).is_err());
}
