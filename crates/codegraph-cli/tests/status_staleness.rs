//! A CLI command answers from the index as it is (no sync before each query, BUG-99), so it must
//! say when files changed since the last sync (real-usage report 0.0.14, finding 21: after an
//! edit, `explore multiply` found nothing and `status` said "Index state: complete").
use serde_json::Value;
use std::{path::Path, process::Command};

fn cli(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(args)
        .current_dir(dir)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap()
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
