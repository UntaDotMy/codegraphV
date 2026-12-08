//! `cargo xtask compare-index` end to end: its verdict is its exit code.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A database with the compared tables, every column untyped, and one node per id.
fn db(dir: &Path, file: &str, ids: &[&str]) -> PathBuf {
    let path = dir.join(file);
    let c = rusqlite::Connection::open(&path).unwrap();
    c.execute_batch(
        "CREATE TABLE nodes (id, kind, name, qualified_name, file_path, language, start_line, end_line, \
         start_column, end_column, docstring, signature, visibility, is_exported, is_async, is_static, \
         is_abstract, decorators, type_parameters, return_type);
         CREATE TABLE edges (source, target, kind, metadata, line, col, provenance);
         CREATE TABLE unresolved_refs (from_node_id, reference_name, reference_kind, line, col, candidates, \
         file_path, language, status);",
    )
    .unwrap();
    for id in ids {
        c.execute("INSERT INTO nodes (id) VALUES (?1)", [id])
            .unwrap();
    }
    path
}

fn compare(base: &Path, new: &Path) -> (String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("compare-index")
        .args([base, new])
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        out.status.code().unwrap(),
    )
}

#[test]
fn identical_exits_0_different_exits_1_and_unreadable_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let a = db(dir.path(), "a.db", &["x", "y"]);
    let b = db(dir.path(), "b.db", &["y", "x"]);
    let c = db(dir.path(), "c.db", &["x"]);
    let (out, code) = compare(&a, &b);
    assert!(out.ends_with("IDENTICAL\n"), "{out}");
    assert_eq!(code, 0);
    let (out, code) = compare(&a, &c);
    assert!(out.ends_with("DIFFERENT\n"), "{out}");
    assert_eq!(code, 1);
    let (out, code) = compare(&a, &dir.path().join("absent.db"));
    assert_eq!(out, "");
    assert_eq!(code, 2);
}
