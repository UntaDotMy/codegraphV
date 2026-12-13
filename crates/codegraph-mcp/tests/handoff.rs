use codegraph_mcp::handoff::{daemon_accepts_client, daemon_accepts_client_in_install, file_sha256, proxy_uses_daemon, proxy_uses_daemon_in_install, rollback_install_state, ExeWatch, Relay, PREV_SHA256, PREV_VERSION, TOOLS_CHANGED, VERIFIED_MARKER};
use serde_json::{json, Value};
use std::{path::Path, time::{Duration, SystemTime}};

fn line(v: Value) -> String {
    format!("{v}\n")
}

fn initialized_relay() -> Relay {
    let mut relay = Relay::new();
    relay.from_client(&line(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"capabilities":{"roots":{}},"rootUri":"file:///p"}})));
    assert!(relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":0,"result":{}}))));
    relay.from_client(&line(json!({"jsonrpc":"2.0","method":"notifications/initialized"})));
    relay
}

#[test]
fn relay_replays_the_session_then_unanswered_requests_in_order() {
    let mut relay = initialized_relay();
    relay.from_client(&line(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"a"}})));
    relay.from_client(&line(json!({"jsonrpc":"2.0","id":"two","method":"tools/call","params":{"name":"b"}})));
    relay.from_client(&line(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"c"}})));
    assert!(relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":1,"result":{}}))));

    let replay: Vec<Value> = relay.replay().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(replay.len(), 4, "{replay:?}");
    assert_eq!(replay[0]["method"], "initialize");
    assert_eq!(replay[0]["params"]["rootUri"], "file:///p");
    assert_ne!(replay[0]["id"], json!(0), "the replayed initialize carries its own id");
    assert_eq!(replay[1]["method"], "notifications/initialized");
    assert_eq!(replay[2]["id"], "two");
    assert_eq!(replay[3]["id"], 3);

    // The successor's answer to the replayed initialize is the proxy's, not the client's;
    // what the successor asks the client (roots) still goes through.
    assert!(!relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":replay[0]["id"],"result":{}}))));
    assert!(relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":"codegraph-roots","method":"roots/list","params":{}}))));
    assert!(relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":"two","result":{}}))));
    assert!(relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":3,"result":{}}))));

    // Only the client's own requests count as answered; the proxy's initialize does not.
    assert_eq!(relay.answered(), 4);

    // Answered requests are not sent a second time on the next hand-off.
    let again: Vec<Value> = relay.replay().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(again.len(), 2, "{again:?}");
    assert_ne!(again[0]["id"], replay[0]["id"], "each hand-off gets a fresh initialize id");
}

#[test]
fn relay_resends_an_unanswered_initialize_as_is() {
    let mut relay = Relay::new();
    let init = json!({"jsonrpc":"2.0","id":7,"method":"initialize","params":{}});
    relay.from_client(&line(init.clone()));
    let replay: Vec<Value> = relay.replay().iter().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(replay, vec![init.clone()]);
    assert!(relay.from_daemon(&line(json!({"jsonrpc":"2.0","id":7,"result":{}}))), "the client's own initialize answer reaches it");
}

#[test]
fn relay_passes_client_responses_and_unparsable_lines_through_without_tracking() {
    let mut relay = initialized_relay();
    relay.from_client(&line(json!({"jsonrpc":"2.0","id":"codegraph-roots","result":{"roots":[]}})));
    relay.from_client("not json\n");
    assert!(relay.from_daemon("not json either\n"));
    assert_eq!(relay.replay().len(), 2, "only initialize + initialized");
}

#[test]
fn tools_changed_is_the_mcp_notification() {
    let v: Value = serde_json::from_str(TOOLS_CHANGED).unwrap();
    assert_eq!(v, json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
}

#[test]
fn version_rules_let_older_proxies_ride_a_newer_daemon_only() {
    assert!(daemon_accepts_client("0.0.5", "0.0.5"));
    assert!(daemon_accepts_client("0.0.5", "0.0.4"));
    assert!(!daemon_accepts_client("0.0.5", "0.0.6"));
    assert!(proxy_uses_daemon("0.0.5", "0.0.5"));
    assert!(proxy_uses_daemon("0.0.5", "0.0.6"));
    assert!(!proxy_uses_daemon("0.0.5", "0.0.4"));
    // Not a version: only an exact match is trusted.
    assert!(daemon_accepts_client("dev", "dev"));
    assert!(!daemon_accepts_client("0.0.5", "dev"));
    assert!(!proxy_uses_daemon("0.0.5", ""));
}

fn bump_mtime(path: &Path, secs: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() + Duration::from_secs(secs)).unwrap();
}

#[test]
fn exe_watch_never_fires_for_an_unchanged_binary() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe);
    for _ in 0..5 {
        assert!(!watch.poll(|_| panic!("no probe for an unchanged binary")));
    }
}

#[test]
fn exe_watch_fires_once_a_replacement_is_stable_and_runs() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2-longer").unwrap();
    bump_mtime(&exe, 60);
    assert!(!watch.poll(|_| panic!("a file seen changed once may still be mid-copy")));
    assert!(watch.poll(|_| true), "stable and runnable");
}

fn write_marker(exe: &Path, sha: &str) {
    std::fs::write(exe.with_file_name(VERIFIED_MARKER), format!("{sha}\n")).unwrap();
}

#[test]
fn exe_watch_moves_to_the_binary_a_new_verified_marker_names() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2-release").unwrap();
    bump_mtime(&exe, 60);
    write_marker(&exe, &file_sha256(&exe).unwrap());
    assert!(!watch.poll(|_| panic!("not stable yet")));
    assert!(watch.poll(|_| true), "the binary the installer checked");
}

#[test]
fn exe_watch_turns_down_a_binary_a_new_marker_does_not_name_until_it_does() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2-torn").unwrap();
    bump_mtime(&exe, 60);
    write_marker(&exe, &"ab".repeat(32));
    assert!(!watch.poll(|_| panic!("not stable yet")));
    assert!(!watch.poll(|_| panic!("a checksum mismatch never reaches the --version probe")));
    assert!(!watch.poll(|_| panic!("a turned-down binary is not checked again unchanged")));
    write_marker(&exe, &file_sha256(&exe).unwrap());
    assert!(!watch.poll(|_| panic!("the marker changed: a fresh look, stable first")));
    assert!(watch.poll(|_| true), "now the marker names it");
}

#[test]
fn exe_watch_keeps_todays_rule_when_the_marker_did_not_change() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    // A marker left by an earlier install: a dev build copied over it is still taken.
    write_marker(&exe, &file_sha256(&exe).unwrap());
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2-dev-build").unwrap();
    bump_mtime(&exe, 60);
    assert!(!watch.poll(|_| true));
    assert!(watch.poll(|_| true));
}

#[test]
fn file_sha256_is_lowercase_hex() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f");
    std::fs::write(&file, b"abc").unwrap();
    assert_eq!(file_sha256(&file).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn exe_watch_ignores_a_replacement_that_does_not_run_or_is_still_changing() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2").unwrap();
    bump_mtime(&exe, 60);
    assert!(!watch.poll(|_| true));
    std::fs::write(&exe, b"v2-still-copying").unwrap();
    bump_mtime(&exe, 120);
    assert!(!watch.poll(|_| panic!("changed again since the last poll: not stable yet")));
    assert!(!watch.poll(|_| false), "a replacement that fails --version is not a hand-off");
    assert!(!watch.poll(|_| panic!("a rejected binary is not probed again")));
    std::fs::remove_file(&exe).unwrap();
    assert!(!watch.poll(|_| panic!("a missing binary is mid-rename, not an upgrade")));
}

#[test]
fn exe_watch_rejects_an_accepted_binary_until_the_binary_changes() {
    // A caller that accepted the replacement and then found it cannot take
    // over (a failing --resume-check, a failed exec) latches it: without
    // the latch poll keeps returning true for the same stamp and the
    // failure is retried every poll for the rest of the session.
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2-longer").unwrap();
    bump_mtime(&exe, 60);
    assert!(!watch.poll(|_| true), "not stable yet");
    assert!(watch.poll(|_| true), "stable and runnable");
    watch.reject_accepted();
    assert!(!watch.poll(|_| panic!("a rejected binary is not probed again")));
    assert!(!watch.poll(|_| panic!("still rejected while unchanged")));
    std::fs::write(&exe, b"v3-longer-still").unwrap();
    bump_mtime(&exe, 120);
    assert!(!watch.poll(|_| panic!("changed again: stable first")));
    assert!(watch.poll(|_| true), "a changed binary is tried again");
}

#[test]
fn exe_watch_rejects_an_accepted_binary_until_the_marker_changes() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("codegraphV");
    std::fs::write(&exe, b"v1").unwrap();
    let mut watch = ExeWatch::new(exe.clone());
    std::fs::write(&exe, b"v2-longer").unwrap();
    bump_mtime(&exe, 60);
    assert!(!watch.poll(|_| true), "not stable yet");
    assert!(watch.poll(|_| true), "stable and runnable");
    watch.reject_accepted();
    assert!(!watch.poll(|_| panic!("a rejected binary is not probed again")));
    // The marker now names this binary: judged against a new marker, the
    // same binary gets a fresh look.
    write_marker(&exe, &file_sha256(&exe).unwrap());
    assert!(!watch.poll(|_| panic!("the marker changed: a fresh look, stable first")));
    assert!(watch.poll(|_| true), "now the marker names it");
}

fn write_install_state(
    dir: &Path,
    marker: Option<&str>,
    prev_sha: Option<&str>,
    prev_version: Option<&str>,
) {
    if let Some(marker) = marker {
        std::fs::write(dir.join(VERIFIED_MARKER), format!("{marker}\n")).unwrap();
    }
    if let Some(prev_sha) = prev_sha {
        std::fs::write(dir.join(PREV_SHA256), format!("{prev_sha}\n")).unwrap();
    }
    if let Some(prev_version) = prev_version {
        std::fs::write(dir.join(PREV_VERSION), prev_version).unwrap();
    }
}

#[test]
fn rollback_state_lets_a_newer_proxy_hand_back_to_the_older_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let prev_sha = "ab".repeat(32);
    // Rolled back from v0.0.15 to v0.0.14: the marker names the previous binary
    // again, and the previous-version record names the daemon that takes over.
    write_install_state(d, Some(&prev_sha), Some(&prev_sha), Some("codegraphV 0.0.14\n"));
    assert!(rollback_install_state(d, "0.0.14"));
    assert!(proxy_uses_daemon_in_install("0.0.15", "0.0.14", Some(d)));
    assert!(daemon_accepts_client_in_install("0.0.14", "0.0.15", Some(d)));
    // The ordinary rules still hold around the exception.
    assert!(proxy_uses_daemon_in_install("0.0.15", "0.0.15", Some(d)));
    assert!(daemon_accepts_client_in_install("0.0.14", "0.0.14", Some(d)));
    assert!(!proxy_uses_daemon_in_install("0.0.15", "0.0.13", Some(d)));
    assert!(!daemon_accepts_client_in_install("0.0.14", "0.0.15", None));
    assert!(!proxy_uses_daemon_in_install("0.0.15", "0.0.14", None));
}

#[test]
fn rollback_exception_ends_after_a_successful_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let prev_sha = "ab".repeat(32);
    let new_sha = "cd".repeat(32);
    // After a successful upgrade the marker names the new binary while the
    // previous-binary records describe the one it replaced: no exception, and an
    // older daemon is refused again in the ordinary way.
    write_install_state(d, Some(&new_sha), Some(&prev_sha), Some("0.0.14\n"));
    assert!(!rollback_install_state(d, "0.0.14"));
    assert!(!proxy_uses_daemon_in_install("0.0.16", "0.0.14", Some(d)));
    assert!(!daemon_accepts_client_in_install("0.0.14", "0.0.16", Some(d)));
}

#[test]
fn rollback_exception_needs_a_consistent_marker_and_version_record() {
    let prev_sha = "ab".repeat(32);
    // Missing or corrupt marker / previous-sha records never activate it.
    for (marker, prev) in [
        (None, Some(prev_sha.as_str())),
        (Some(prev_sha.as_str()), None),
        (Some("not-a-sha"), Some("not-a-sha")),
        (Some(prev_sha.as_str()), Some("not-a-sha")),
        (None, None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write_install_state(dir.path(), marker, prev, Some("0.0.14\n"));
        assert!(
            !proxy_uses_daemon_in_install("0.0.15", "0.0.14", Some(dir.path())),
            "marker {marker:?} prev {prev:?} must not activate the exception"
        );
        assert!(!daemon_accepts_client_in_install(
            "0.0.14",
            "0.0.15",
            Some(dir.path())
        ));
    }
    // A previous-version record that names another version, or is present but
    // unreadable as a version, does not prove the daemon is the rolled-back one.
    for recorded in ["0.0.13\n", "garbage\n", "\n"] {
        let dir = tempfile::tempdir().unwrap();
        write_install_state(dir.path(), Some(&prev_sha), Some(&prev_sha), Some(recorded));
        assert!(
            !proxy_uses_daemon_in_install("0.0.15", "0.0.14", Some(dir.path())),
            "recorded {recorded:?} must not activate the exception"
        );
    }
    // No previous-version record at all: the matching markers alone prove it.
    let dir = tempfile::tempdir().unwrap();
    write_install_state(dir.path(), Some(&prev_sha), Some(&prev_sha), None);
    assert!(proxy_uses_daemon_in_install("0.0.15", "0.0.14", Some(dir.path())));
    assert!(daemon_accepts_client_in_install("0.0.14", "0.0.15", Some(dir.path())));
    // A daemon version that is not a version never rides the exception.
    assert!(!proxy_uses_daemon_in_install("0.0.15", "dev", Some(dir.path())));
}
