//! `callers`/`callees`/`query --offset` through the built binary: text pages
//! name the next offset and JSON carries `offset`/`nextOffset`.
use std::path::Path;
use std::process::{Command, Output};

/// @param root: project directory; @param home: isolated home directory.
fn binary(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command.current_dir(root).env_remove("CODEGRAPHV_MCP_TOOLS");
    for var in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(var, home);
    }
    command
}

/// @param output: finished process output.
fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn offset_pages_callers_and_callees_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let callers: String = (0..25)
        .map(|i| format!("export function caller{i:02}() {{ return helper(); }}\n"))
        .collect();
    std::fs::write(
        dir.path().join("app.ts"),
        format!("export function helper() {{ return 1; }}\n{callers}export function hub() {{ caller00(); caller01(); }}\n"),
    )
    .unwrap();
    let init = binary(dir.path(), home.path()).args(["init", "--yes"]).output().unwrap();
    assert!(init.status.success(), "{}", out(&init));

    let first = out(&binary(dir.path(), home.path())
        .args(["callers", "helper", "--limit", "20"])
        .output()
        .unwrap());
    assert!(first.contains("caller00"), "{first}");
    assert!(!first.contains("caller24"), "{first}");
    assert!(first.contains("Showing 1-20 of 25; pass offset 20 for the next page."), "{first}");

    let second = out(&binary(dir.path(), home.path())
        .args(["callers", "helper", "--limit", "20", "--offset", "20"])
        .output()
        .unwrap());
    assert!(second.contains("caller24"), "{second}");
    assert!(!second.contains("caller00"), "{second}");
    assert!(second.contains("Showing 21-25 of 25."), "{second}");

    let json = out(&binary(dir.path(), home.path())
        .args(["callers", "helper", "--limit", "20", "--offset", "20", "--json"])
        .output()
        .unwrap());
    let data: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(data["total"], 25);
    assert_eq!(data["offset"], 20);
    assert_eq!(data["nextOffset"], serde_json::Value::Null);
    assert_eq!(data["callers"].as_array().unwrap().len(), 5);
    assert_eq!(data["definitions"][0]["offset"], 20);

    let query_first = binary(dir.path(), home.path())
        .args(["query", "caller", "--kind", "function", "--limit", "20"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&query_first.stderr).into_owned();
    assert!(
        stderr.contains("pass --offset 20 for the next page"),
        "{stderr}"
    );
    let query_json = out(&binary(dir.path(), home.path())
        .args(["query", "caller", "--kind", "function", "--limit", "20", "--offset", "20", "--json"])
        .output()
        .unwrap());
    let rows: serde_json::Value = serde_json::from_str(&query_json).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 5, "{query_json}");

    let callees = out(&binary(dir.path(), home.path())
        .args(["callees", "hub", "--limit", "1", "--offset", "1"])
        .output()
        .unwrap());
    assert!(callees.contains("caller01"), "{callees}");
    assert!(!callees.contains("- caller00"), "{callees}");
    assert!(callees.contains("Showing 2-2 of 2."), "{callees}");
}
