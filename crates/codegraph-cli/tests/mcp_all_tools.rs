//! Every MCP tool is listed by default, `codegraphV_context` among them, and
//! `CODEGRAPHV_MCP_TOOLS` narrows the list (real-usage report 0.0.14, findings 10, 11 and 16:
//! only explore was listed, the variable was undocumented, and context was CLI-only).
//! Owner decision 2026-12-11.
use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command.env_remove("CODEGRAPHV_MCP_TOOLS").env("CODEGRAPHV_NO_UPDATE_CHECK", "1").env("CODEGRAPHV_DAEMON", "0");
    command
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("math.ts"), "export function multiply(a: number, b: number) { return a * b; }\nexport function square(a: number) { return multiply(a, a); }\n").unwrap();
    let init = binary().args(["init", "."]).current_dir(dir.path()).output().unwrap();
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    dir
}

/// One MCP session: `initialize`, then `requests` (ids from 2); the replies by id.
fn session(dir: &Path, tools: Option<&str>, requests: &[Value]) -> Vec<Value> {
    let mut command = binary();
    if let Some(tools) = tools {
        command.env("CODEGRAPHV_MCP_TOOLS", tools);
    }
    let mut child = command
        .args(["serve", "--mcp", "--no-watch"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).unwrap();
        for (i, (method, params)) in requests.iter().map(|r| (r["method"].clone(), r["params"].clone())).enumerate() {
            writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":i + 2,"method":method,"params":params})).unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    (2..requests.len() + 2).map(|id| replies.iter().find(|r| r["id"] == id).cloned().unwrap_or(Value::Null)).collect()
}

fn names(list: &Value) -> Vec<String> {
    let mut names: Vec<String> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect();
    names.sort();
    names
}

#[test]
fn every_tool_is_listed_by_default_and_context_answers() {
    let dir = project();
    let replies = session(
        dir.path(),
        None,
        &[
            json!({"method":"tools/list","params":{}}),
            json!({"method":"tools/call","params":{"name":"codegraphV_context","arguments":{"task":"change how multiply works"}}}),
        ],
    );
    let expected: Vec<String> = ["callees", "callers", "context", "explore", "files", "impact", "node", "search", "status"].iter().map(|t| format!("codegraphV_{t}")).collect();
    assert_eq!(names(&replies[0]), expected);
    let context = &replies[1]["result"];
    assert_ne!(context["isError"], true, "{context}");
    let text = context["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("multiply") && text.contains("math.ts"), "{text}");
}

#[test]
fn the_variable_narrows_the_list() {
    let dir = project();
    let replies = session(dir.path(), Some("explore"), &[json!({"method":"tools/list","params":{}})]);
    assert_eq!(names(&replies[0]), ["codegraphV_explore"]);
    let replies = session(dir.path(), Some("explore,codegraphV_context"), &[json!({"method":"tools/list","params":{}})]);
    assert_eq!(names(&replies[0]), ["codegraphV_context", "codegraphV_explore"]);
}

#[test]
fn serve_help_documents_the_variable() {
    let out = binary().args(["serve", "--help"]).output().unwrap();
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("CODEGRAPHV_MCP_TOOLS"), "{help}");
}
