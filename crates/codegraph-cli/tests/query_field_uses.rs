//! `query` for a field shows where it is read or set, with the line (real-usage report 0.0.14,
//! finding 3: `query fail_fast` found only a test named after it, not the line that implements
//! the behaviour, `if batch.fail_fast && failed`).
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
fn a_field_result_lists_the_lines_that_read_or_set_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("mcp.rs"),
        "pub struct Batch {\n    pub fail_fast: bool,\n}\n\nfn parse(stop: bool) -> Batch {\n    Batch { fail_fast: stop }\n}\n\nfn run(batch: &Batch, failed: bool) -> usize {\n    if batch.fail_fast && failed {\n        return 1;\n    }\n    0\n}\n",
    )
    .unwrap();
    cli(dir.path(), &["init", "."]);
    let out = cli(dir.path(), &["query", "fail_fast"]);
    assert!(out.contains("field") && out.contains("mcp.rs:2"), "{out}");
    assert!(out.contains("mcp.rs:10  run  if batch.fail_fast && failed {"), "{out}");
    assert!(out.contains("mcp.rs:6  parse  Batch { fail_fast: stop }"), "{out}");
}
