//! The binary's user surface on a fresh project: the index and read commands exit 0, and one MCP
//! session with all eight tools turned on lists them and gets a success-shaped answer from each.
//! Ported from `scripts/smoke/surface.py` (its install round trip is `uninstall_cli.rs` and the
//! installer's contract tests).
#[path = "common/mcp.rs"]
mod common;

use common::McpSession;
use serde_json::json;
use std::path::Path;
use std::process::{Command, Stdio};

const APP: &str = "export function parseWhitespace(s: string): string {\n  return s.trim();\n}\n\n\
export function fromStr(s: string): string {\n  return parseWhitespace(s);\n}\n\n\
export function run(): string {\n  return fromStr(\" x \");\n}\n";

fn binary(project: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .current_dir(project)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("DO_NOT_TRACK", "1")
        // Direct mode, as in `cycles.rs`: nothing is left running. `autosync.rs` covers the daemon.
        .env("CODEGRAPHV_DAEMON", "0")
        .env_remove("CODEGRAPHV_MCP_TOOLS")
        .stdin(Stdio::null());
    command
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.ts"), APP).unwrap();
    dir
}

/// Left out: `cycles` exits 1 by design when it finds any (`cycles.rs`); `daemon`, `unlock`,
/// `install`, `uninstall`, `upgrade` and `migrate` act on processes, locks, the install or agent
/// configuration rather than read the index; the hidden `serve` is driven by the MCP test below
/// and `__daemon` by `autosync.rs`; `prompt-hook` and `guard-hook` have their own tests.
#[test]
fn index_and_read_commands_exit_zero_on_a_fresh_project() {
    let dir = project();
    let commands: &[&[&str]] = &[
        &["init", "."],
        &["status"],
        &["query", "fromStr"],
        &["files", "--format", "flat"],
        &["explore", "fromStr parseWhitespace"],
        &["node", "fromStr"],
        &["node", "--file", "app.ts", "--limit", "20"],
        &["callers", "parseWhitespace"],
        &["callees", "fromStr"],
        &["impact", "parseWhitespace"],
        &["implementations", "fromStr"],
        &["affected", "app.ts"],
        &["context", "how", "is", "a", "string", "parsed"],
        &["sync"],
        &["index"],
        &["version"],
        &["uninit", "--force"],
    ];
    let mut failures = Vec::new();
    for args in commands {
        let out = binary(dir.path()).args(*args).output().unwrap();
        if !out.status.success() {
            let said = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stderr),
                String::from_utf8_lossy(&out.stdout)
            );
            failures.push(format!(
                "codegraphV {}: {:?}\n  {}",
                args.join(" "),
                out.status.code(),
                said.trim()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        !dir.path().join(".codegraphV").exists(),
        "uninit left .codegraphV behind"
    );
}

#[test]
/// In direct mode; through the daemon, `autosync.rs` checks `codegraphV_search` only.
fn one_mcp_session_answers_every_tool() {
    let dir = project();
    let init = binary(dir.path()).args(["init", "."]).output().unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let calls = [
        ("explore", json!({"query": "fromStr parseWhitespace"})),
        ("search", json!({"query": "fromStr"})),
        ("callers", json!({"symbol": "parseWhitespace"})),
        ("callees", json!({"symbol": "fromStr"})),
        ("impact", json!({"symbol": "parseWhitespace"})),
        ("node", json!({"symbol": "fromStr"})),
        ("files", json!({})),
        ("status", json!({})),
    ];
    let mut session = McpSession::start(
        binary(dir.path())
            // Every tool is listed by default; the variable narrows the list to these eight.
            .env(
                "CODEGRAPHV_MCP_TOOLS",
                "explore,search,callers,callees,impact,node,files,status",
            )
            .args(["serve", "--mcp", "--no-watch", "--path"])
            .arg(dir.path()),
    );
    let listed = session.request("tools/list", json!({}));
    let mut names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    names.sort_unstable();
    let mut expected: Vec<String> = calls
        .iter()
        .map(|(tool, _)| format!("codegraphV_{tool}"))
        .collect();
    expected.sort_unstable();
    assert_eq!(names, expected, "tools/list");
    let mut failures = Vec::new();
    for (tool, arguments) in calls {
        let (text, error) = session.call(&format!("codegraphV_{tool}"), arguments);
        if error || text.len() <= 20 {
            let shown: String = text.chars().take(400).collect();
            failures.push(format!("codegraphV_{tool} (error {error}): {shown}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
