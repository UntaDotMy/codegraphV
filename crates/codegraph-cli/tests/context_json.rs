//! `context --format json` is the compact form of the markdown context, not a larger copy of it
//! (real-usage report 0.0.14, finding 15: the JSON was ~4.5x the markdown's size, repeating each
//! entry point inside `nodes` and its source inside `codeBlocks`).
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
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn json_context_says_each_fact_once_and_is_no_larger_than_the_markdown() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("model.ts"),
        "/** Odds over the token's whole life. */\n\
         export function oddsLifetime(rate: number, days: number): number {\n  return 1 - Math.pow(1 - rate, days);\n}\n\n\
         /** Odds over the next twelve months. */\n\
         export function odds12m(rate: number): number {\n  return oddsLifetime(rate, 365);\n}\n\n\
         export function scoreProtocol(rate: number, days: number): number {\n  return odds12m(rate) + oddsLifetime(rate, days);\n}\n",
    )
    .unwrap();
    cli(dir.path(), &["init", "."]);
    let task = "change how oddsLifetime computes lifetime odds";
    let markdown = cli(dir.path(), &["context", task]);
    let json = cli(dir.path(), &["context", task, "--format", "json"]);

    assert_eq!(json.trim_end().lines().count(), 1, "one line: {json}");
    assert!(json.len() <= markdown.len(), "json {} chars > markdown {} chars:\n{json}\n---\n{markdown}", json.len(), markdown.len());
    let v: Value = serde_json::from_str(&json).unwrap();
    let ids: Vec<&str> = v["nodes"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect();
    let entries = v["entryPoints"].as_array().unwrap();
    assert!(!entries.is_empty(), "{json}");
    for entry in entries {
        assert!(entry.as_str().is_some_and(|id| ids.contains(&id)), "an entry point is a node id: {json}");
    }
    assert!(!json.contains("docstring") && !json.contains("\"language\""), "{json}");
    assert!(json.contains("Math.pow"), "the source is still there once: {json}");
    assert_eq!(json.matches("Math.pow").count(), 1, "{json}");
}
