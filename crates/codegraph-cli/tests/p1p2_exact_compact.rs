//! Exact surface v2 (0.0.17): status-minimum query, compact headers and
//! context, references fallback paths in explore, proximate definition
//! choice on no-path, exact relations beyond the default limit, and a
//! compact MCP schema + instructions session cost.
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn binary(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .current_dir(root)
        .env_remove("CODEGRAPHV_MCP_TOOLS")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .env("DO_NOT_TRACK", "1");
    for var in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(var, home);
    }
    command
}
fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

// alpha.py lines: 1 cache_value, 3 beta_compute, 6 alpha_resolve,
// 9 alpha_compute, 12 read_cache (references cache_value).
const ALPHA: &str = "cache_value = 1\n\ndef beta_compute():\n    return 1\n\ndef alpha_resolve():\n    return beta_compute()\n\ndef alpha_compute():\n    return alpha_resolve()\n\ndef read_cache():\n    return cache_value\n";
const NEAR: &str = "def dup_helper():\n    return 1\n\ndef solo_one():\n    return 2\n";

fn project() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("alpha.py"), ALPHA).unwrap();
    std::fs::write(dir.path().join("near.py"), NEAR).unwrap();
    for name in ["a_far.py", "b_far.py", "c_far.py"] {
        std::fs::write(dir.path().join(name), "def dup_helper():\n    return 0\n").unwrap();
    }
    let mut hub = String::from("def target_hub():\n    return 1\n");
    for i in 0..25 {
        hub.push_str(&format!("\ndef caller_{i:02}():\n    return target_hub()\n"));
    }
    std::fs::write(dir.path().join("hub.py"), hub).unwrap();
    let init = binary(dir.path(), home.path()).args(["init", "--yes", "."]).output().unwrap();
    assert!(init.status.success(), "{} {}", out(&init), err(&init));
    (dir, home)
}
fn run(dir: &Path, home: &Path, args: &[&str]) -> String {
    let result = binary(dir, home).args(args).output().unwrap();
    assert!(result.status.success(), "{} {}", out(&result), err(&result));
    out(&result)
}

#[test]
fn query_exact_absent_is_status_minimum() {
    let (dir, home) = project();
    let text = run(dir.path(), home.path(), &["query", "zz_absent_qx", "--exact"]);
    assert_eq!(text, "n=0\n", "absent status must be the minimum surface");
}

#[test]
fn query_exact_present_is_kind_and_path_only() {
    let (dir, home) = project();
    let text = run(dir.path(), home.path(), &["query", "alpha_compute", "--exact"]);
    assert_eq!(text, "function alpha.py:9\n", "name is the queried exact name");
}

#[test]
fn callers_and_impact_exact_headers_and_targets_are_compact() {
    let (dir, home) = project();
    let text = run(dir.path(), home.path(), &["callers", "alpha_resolve", "--exact"]);
    assert!(text.starts_with("!exact callers n="), "{text}");
    assert!(!text.contains("!exact callers alpha_resolve"), "symbol repeated: {text}");
    assert!(text.contains("~target function alpha.py:6"), "{text}");
    assert!(!text.contains("~target S"), "{text}");
    assert!(text.contains("S alpha_compute function alpha.py:9"), "{text}");
    assert!(text.contains("E alpha_compute -calls-> alpha_resolve"), "{text}");
    assert!(!text.ends_with("\n\n"), "trailing blank line: {text:?}");

    let text = run(dir.path(), home.path(), &["impact", "beta_compute", "-d", "2", "--exact"]);
    assert!(text.starts_with("!exact impact n="), "{text}");
    assert!(text.contains("~target function alpha.py:3"), "{text}");
    assert!(text.contains("S alpha_compute function alpha.py:9"), "{text}");
    assert!(!text.ends_with("\n\n"), "trailing blank line: {text:?}");
}

#[test]
fn explore_exact_has_no_src_lines_and_short_no_path() {
    let (dir, home) = project();
    let text = run(
        dir.path(),
        home.path(),
        &["explore", "how does alpha_compute reach beta_compute", "--exact"],
    );
    assert!(
        text.contains("P[calls] alpha_compute -> alpha_resolve -> beta_compute"),
        "{text}"
    );
    assert!(!text.contains("~src"), "source pointers are not facts: {text}");

    let text = run(
        dir.path(),
        home.path(),
        &["explore", "how does solo_one reach beta_compute", "--exact"],
    );
    assert!(text.lines().any(|l| l == "~no-path"), "{text}");
}

#[test]
fn explore_exact_reaches_a_variable_through_a_reference() {
    let (dir, home) = project();
    let text = run(
        dir.path(),
        home.path(),
        &["explore", "how does read_cache reach cache_value", "--exact"],
    );
    assert!(text.contains("S cache_value variable alpha.py:1"), "{text}");
    assert!(text.contains("E read_cache -references-> cache_value"), "{text}");
    assert!(!text.contains("~no-path"), "{text}");
}

#[test]
fn explore_exact_no_path_picks_the_proximate_definition() {
    let (dir, home) = project();
    let text = run(
        dir.path(),
        home.path(),
        &["explore", "how does dup_helper reach solo_one", "--exact"],
    );
    assert!(text.contains("~no-path"), "{text}");
    assert!(text.contains("S dup_helper function near.py:1"), "same file as solo_one: {text}");
    assert_eq!(
        text.lines().filter(|l| l.starts_with("S dup_helper ")).count(),
        1,
        "one definition per named symbol on no-path: {text}"
    );
    assert!(text.contains("truncated="), "omitted overloads counted: {text}");
    assert!(text.contains("S solo_one function near.py:4"), "{text}");
}

#[test]
fn callers_exact_lists_beyond_the_default_limit() {
    let (dir, home) = project();
    let text = run(dir.path(), home.path(), &["callers", "target_hub", "--exact"]);
    for i in 0..25 {
        assert!(text.contains(&format!("S caller_{i:02} function hub.py:")), "caller_{i:02}: {text}");
    }
}

#[test]
fn mcp_schema_and_instructions_are_compact() {
    let (dir, home) = project();
    // -p names the default project, so the session carries the indexed
    // instructions and the schema without repeated projectPath.
    let mut child = binary(dir.path(), home.path())
        .args(["serve", "--mcp", "--no-watch", "-p", dir.path().to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}})).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let replies: Vec<Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let init = replies.iter().find(|r| r["id"] == 1).expect("initialize reply");
    let instructions = init["result"]["instructions"].as_str().unwrap_or_default();
    assert!(instructions.chars().count() <= 300, "instructions {} chars: {instructions}", instructions.chars().count());
    for phrase in ["codegraphV_explore", "already Read", "projectPath", "codegraphV init"] {
        assert!(instructions.contains(phrase), "instructions lost {phrase}: {instructions}");
    }
    let list = replies.iter().find(|r| r["id"] == 2).expect("tools/list reply");
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 9, "every tool still listed by default");
    let serialized = serde_json::to_string(tools).unwrap();
    assert!(
        serialized.chars().count() <= 1850,
        "tools schema {} chars",
        serialized.chars().count()
    );
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(
            tool["inputSchema"]["properties"].get("projectPath").is_none(),
            "projectPath repeated in schema with a default project: {tool}"
        );
    }
    let explore = tools.iter().find(|t| t["name"] == "codegraphV_explore").unwrap();
    assert_eq!(explore["_meta"]["anthropic/alwaysLoad"], true, "{explore}");
    assert_eq!(explore["inputSchema"]["required"], json!(["query"]));
}

fn mcp_session(dir: &Path, home: &Path, exact: bool, calls: &[Value]) -> Vec<Value> {
    let mut command = binary(dir, home);
    command
        .args(["serve", "--mcp", "--no-watch", "-p", dir.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if exact {
        command.env("CODEGRAPHV_MCP_EXACT", "1");
    } else {
        command.env_remove("CODEGRAPHV_MCP_EXACT");
    }
    let mut child = command.spawn().unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","method":"notifications/initialized"})).unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}})).unwrap();
        for (i, call) in calls.iter().enumerate() {
            writeln!(
                stdin,
                "{}",
                json!({"jsonrpc":"2.0","id":10 + i,"method":"tools/call","params":call})
            )
            .unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}
fn mcp_text(replies: &[Value], id: u64) -> String {
    let reply = replies.iter().find(|r| r["id"] == id).expect("tools/call reply");
    reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

#[test]
fn mcp_exact_env_surface_matches_cli_exact_without_schema_change() {
    let (dir, home) = project();
    let calls = [
        json!({"name":"codegraphV_search","arguments":{"query":"zz_absent_qx"}}),
        json!({"name":"codegraphV_search","arguments":{"query":"alpha_compute"}}),
        json!({"name":"codegraphV_callers","arguments":{"symbol":"target_hub"}}),
        json!({"name":"codegraphV_callees","arguments":{"symbol":"alpha_compute"}}),
        json!({"name":"codegraphV_impact","arguments":{"symbol":"beta_compute","depth":2}}),
        json!({"name":"codegraphV_explore","arguments":{"query":"how does alpha_compute reach beta_compute"}}),
    ];
    let exact = mcp_session(dir.path(), home.path(), true, &calls);
    assert_eq!(mcp_text(&exact, 10), "n=0\n", "MCP exact absent is status-minimum");
    assert_eq!(mcp_text(&exact, 11), "function alpha.py:9\n");
    let callers = mcp_text(&exact, 12);
    assert!(callers.starts_with("!exact callers n="), "{callers}");
    assert!(callers.contains("S caller_24 function hub.py:"), "exact limit 100: {callers}");
    assert!(mcp_text(&exact, 13).starts_with("!exact callees n="));
    assert!(mcp_text(&exact, 14).starts_with("!exact impact n="));
    assert!(
        mcp_text(&exact, 15).contains("P[calls] alpha_compute -> alpha_resolve -> beta_compute"),
        "{}",
        mcp_text(&exact, 15)
    );
    // Exact is a session profile, not a schema change: tools/list and the
    // initialize instructions are byte-identical to the human surface, so
    // the <=500-token schema+instructions budget cannot move.
    let human = mcp_session(dir.path(), home.path(), false, &calls[..1]);
    let tools = |replies: &[Value]| {
        serde_json::to_string(
            &replies.iter().find(|r| r["id"] == 2).unwrap()["result"]["tools"],
        )
        .unwrap()
    };
    assert_eq!(tools(&exact), tools(&human), "exact mode changed the schema");
    let instructions = |replies: &[Value]| {
        replies.iter().find(|r| r["id"] == 1).unwrap()["result"]["instructions"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    assert_eq!(instructions(&exact), instructions(&human));
    assert!(
        mcp_text(&human, 10).contains("No results found"),
        "default MCP surface stays human: {}",
        mcp_text(&human, 10)
    );
}
