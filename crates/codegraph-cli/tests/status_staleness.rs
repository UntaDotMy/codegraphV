//! A CLI command answers from the index as it is (no sync before each query, BUG-99), so it must
//! say when files changed since the last sync (real-usage report 0.0.14, finding 21: after an
//! edit, `explore multiply` found nothing and `status` said "Index state: complete").
use serde_json::Value;
use std::{path::Path, process::Command};

fn cli_output(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(args)
        .current_dir(dir)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .output()
        .unwrap()
}

fn cli(dir: &Path, args: &[&str]) -> String {
    String::from_utf8(cli_output(dir, args).stdout).unwrap()
}

#[test]
fn status_and_a_missed_explore_say_what_changed_since_the_last_sync() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.ts");
    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\n").unwrap();
    cli(dir.path(), &["init", "."]);
    let fresh = cli(dir.path(), &["status"]);
    assert!(!fresh.contains("Changed since the last sync"), "{fresh}");

    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\nexport function multiply(a: number, b: number) { return a * b; }\n").unwrap();
    let text = cli(dir.path(), &["status"]);
    assert!(text.contains("Changed since the last sync: 1 file (main.ts)"), "{text}");
    assert!(text.contains("codegraphV sync"), "{text}");
    let json: Value = serde_json::from_str(&cli(dir.path(), &["status", "--json"])).unwrap();
    assert_eq!(json["index"]["changedSinceSync"]["files"], serde_json::json!(["main.ts"]), "{json}");

    let missed = cli(dir.path(), &["explore", "multiply"]);
    assert!(missed.contains("changed since the last sync") && missed.contains("codegraphV sync"), "{missed}");

    cli(dir.path(), &["sync"]);
    let synced = cli(dir.path(), &["status"]);
    assert!(!synced.contains("Changed since the last sync"), "{synced}");
    assert!(cli(dir.path(), &["explore", "multiply"]).contains("a * b"));
}

/// B-01 Pilihan A (Brian, 13 Dis 2026): a stale index makes a missing posting
/// inconclusive, so the staleness hint takes precedence over the B-01 veto
/// diagnostic — but the veto's safety property stands: exit 1, no retrieval
/// answer. `multiply` is new in the working tree, so the stale index has no
/// posting for it and the gate would veto; the user must instead be told to
/// sync first. After a sync the same query retrieves normally.
#[test]
fn stale_explore_of_a_new_symbol_hints_sync_and_exits_1_without_an_answer() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.ts");
    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\n").unwrap();
    cli(dir.path(), &["init", "."]);
    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\nexport function multiply(a: number, b: number) { return a * b; }\n").unwrap();

    let missed = cli_output(dir.path(), &["explore", "multiply"]);
    assert_eq!(missed.status.code(), Some(1), "a stale explore must still exit 1");
    let stdout = String::from_utf8(missed.stdout).unwrap();
    assert!(
        stdout.contains("changed since the last sync") && stdout.contains("codegraphV sync"),
        "{stdout}"
    );
    // The staleness hint comes first; the B-01 diagnostic is secondary information.
    assert!(
        stdout.find("changed since the last sync").unwrap()
            < stdout.find("No indexed definition uses").unwrap(),
        "{stdout}"
    );
    assert!(stdout.contains("No indexed definition uses the word(s): `multiply`"), "{stdout}");
    assert!(!stdout.contains("a * b"), "a stale explore must not answer from the index: {stdout}");

    cli(dir.path(), &["sync"]);
    let synced = cli_output(dir.path(), &["explore", "multiply"]);
    assert_eq!(synced.status.code(), Some(0), "after sync the query must succeed");
    assert!(String::from_utf8(synced.stdout).unwrap().contains("a * b"));
}

/// B-01 Pilihan A locks in A rather than C: staleness takes precedence even
/// for a word that is genuinely absent from the edited file too. `zzzxqqq`
/// names nothing anywhere, yet the stale index — not the query — is what the
/// user must be told about first.
#[test]
fn stale_explore_of_a_genuinely_nonexistent_word_hints_sync_too() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.ts");
    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\n").unwrap();
    cli(dir.path(), &["init", "."]);
    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\nexport function multiply(a: number, b: number) { return a * b; }\n").unwrap();

    let missed = cli_output(dir.path(), &["explore", "zzzxqqq"]);
    assert_eq!(missed.status.code(), Some(1), "a stale explore must still exit 1");
    let stdout = String::from_utf8(missed.stdout).unwrap();
    assert!(
        stdout.contains("changed since the last sync") && stdout.contains("codegraphV sync"),
        "{stdout}"
    );
    assert!(
        stdout.find("changed since the last sync").unwrap()
            < stdout.find("No indexed definition uses").unwrap(),
        "{stdout}"
    );
    assert!(stdout.contains("No indexed definition uses the word(s): `zzzxqqq`"), "{stdout}");
    assert!(!stdout.contains("a * b"), "a stale explore must not answer from the index: {stdout}");
}

/// B-01 Pilihan A, fresh index: the B-01 diagnostic and exit path are
/// unchanged, byte for byte. A fresh index has no staleness to report, so
/// the veto diagnostic is the whole answer.
#[test]
fn fresh_explore_of_a_nonexistent_word_keeps_the_b01_diagnostic_byte_identical() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.ts");
    std::fs::write(&main, "export function add(a: number, b: number) { return a + b; }\n").unwrap();
    cli(dir.path(), &["init", "."]);

    let missed = cli_output(dir.path(), &["explore", "zzzxqqq"]);
    assert_eq!(missed.status.code(), Some(1), "a fresh veto must exit 1");
    let stdout = String::from_utf8(missed.stdout).unwrap();
    assert_eq!(
        stdout.trim(),
        "No indexed definition uses the word(s): `zzzxqqq`. Every word in an explore query must name something in the index; check the spelling, or use an exact symbol name or an indexed path.",
        "fresh B-01 diagnostic must be byte-identical: {stdout}"
    );
    assert!(
        !stdout.contains("changed since the last sync"),
        "a fresh index must not claim staleness: {stdout}"
    );
}
