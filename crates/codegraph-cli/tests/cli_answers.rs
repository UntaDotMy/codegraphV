//! What the CLI says and how it exits, through the built binary: a symbol or
//! project that is not there exits 1, advice names CLI commands, and install
//! can be previewed and never configures a client that is not there.

use std::path::Path;
use std::process::{Command, Output};

fn binary(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command.current_dir(root).env_remove("CODEGRAPHV_MCP_TOOLS");
    for var in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(var, home);
    }
    command
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// An indexed project with `finish` called by `start`, and an empty home.
fn project() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.ts"), "export function finish(){return 42;}\nexport function start(){return finish();}\n").unwrap();
    let init = binary(dir.path(), home.path()).args(["init", "--yes"]).output().unwrap();
    assert!(init.status.success(), "{}", out(&init));
    (dir, home)
}

#[test]
fn a_symbol_that_is_not_indexed_exits_1_with_its_message() {
    let (dir, home) = project();
    for args in [
        vec!["node", "zzzxqqq_missing"],
        vec!["callers", "zzzxqqq_missing"],
        vec!["callees", "zzzxqqq_missing"],
        vec!["impact", "zzzxqqq_missing"],
        vec!["implementations", "zzzxqqq_missing"],
        vec!["callers", "zzzxqqq_missing", "--json"],
        vec!["impact", "zzzxqqq_missing", "--json"],
    ] {
        let result = binary(dir.path(), home.path()).args(&args).output().unwrap();
        assert_eq!(result.status.code(), Some(1), "{args:?}: {}", out(&result));
        assert!(!out(&result).is_empty(), "{args:?}: the answer is still printed");
    }
    // Found symbols still exit 0.
    for args in [vec!["node", "finish"], vec!["callers", "finish"], vec!["callees", "start"], vec!["impact", "finish"]] {
        let result = binary(dir.path(), home.path()).args(&args).output().unwrap();
        assert!(result.status.success(), "{args:?}: {}", out(&result));
    }
}

#[test]
fn status_outside_an_indexed_project_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let result = binary(dir.path(), home.path()).arg("status").output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(out(&result).contains("Not initialized"), "{}", out(&result));
}

#[test]
fn cli_advice_names_cli_commands_not_mcp_tools() {
    let (dir, home) = project();
    let text = out(&binary(dir.path(), home.path()).args(["node", "zzzxqqq_missing"]).output().unwrap());
    assert!(text.contains("Try `codegraphV explore`"), "{text}");
    assert!(!text.contains("codegraphV_"), "{text}");
}

/// @param answer: what a command printed. @param after: the words before the command it names next. @returns that command's arguments.
fn named_next(answer: &str, after: &str) -> Vec<String> {
    let (_, rest) = answer.split_once(after).unwrap_or_else(|| panic!("no {after:?} in: {answer}"));
    let command = rest.split('`').nth(1).unwrap();
    let words = command.strip_prefix("codegraphV ").unwrap_or_else(|| panic!("not a command: {command}"));
    words.split(' ').map(|word| word.trim_matches('"').to_owned()).collect()
}

/// @param root: the project. @param home: the user's folder. @param args: a command that has to succeed. @returns what it prints.
fn printed(root: &Path, home: &Path, args: &[String]) -> String {
    let result = binary(root, home).args(args).output().unwrap();
    assert!(result.status.success(), "{args:?}: {}{}", out(&result), String::from_utf8_lossy(&result.stderr));
    out(&result)
}

#[test]
fn the_command_an_answer_names_next_runs_and_goes_on_from_there() {
    let (dir, home) = project();
    let long = format!("export const wide = \"{}END\";\n", "x".repeat(60_000));
    let many: String = (1..=3000).map(|n| format!("export const v{n} = {n}; // codegraphV_node\n")).collect();
    std::fs::write(dir.path().join("wide.ts"), long).unwrap();
    std::fs::write(dir.path().join("many.ts"), many).unwrap();
    assert!(binary(dir.path(), home.path()).args(["sync"]).status().unwrap().success());
    let (root, home) = (dir.path(), home.path());

    let page = printed(root, home, &["node", "--file", "many.ts", "--limit", "10"].map(String::from));
    assert!(page.contains("export const v10 = 10; // codegraphV_node\n"), "source is shown as it is: {page}");
    assert!(printed(root, home, &named_next(&page, "Continue with")).contains("    11\texport const v11 = 11;"));

    let whole = printed(root, home, &["explore", "wide.ts"].map(String::from));
    let mut answer = printed(root, home, &named_next(&whole, "fragments with"));
    let mut fragments = 1;
    while !answer.contains("End of source line.") {
        answer = printed(root, home, &named_next(&answer, "Next fragment:"));
        fragments += 1;
        assert!(fragments < 100, "the fragments do not end");
    }
    assert!(answer.contains("xEND\";"), "{answer}");
}

#[test]
fn search_is_the_query_command_and_serve_is_listed() {
    let (dir, home) = project();
    let search = binary(dir.path(), home.path()).args(["search", "finish"]).output().unwrap();
    assert!(search.status.success() && out(&search).contains("finish"), "{}", out(&search));
    let help = out(&binary(dir.path(), home.path()).arg("--help").output().unwrap());
    assert!(help.lines().any(|line| line.trim_start().starts_with("serve")), "{help}");
}

/// Every file under `root`, with its bytes.
fn snapshot(root: &Path) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push((path.clone(), std::fs::read(&path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

#[test]
fn install_with_no_client_on_the_machine_changes_nothing_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let before = snapshot(home.path());
    let result = binary(dir.path(), home.path()).args(["install", "--yes"]).output().unwrap();
    assert!(result.status.success(), "{}", out(&result));
    assert!(out(&result).contains("No supported coding agent was found"), "{}", out(&result));
    assert_eq!(snapshot(home.path()), before);
    let print = out(&binary(dir.path(), home.path()).args(["install", "--print-config", "auto"]).output().unwrap());
    assert!(print.contains("No supported coding agent was found"), "{print}");
}

#[test]
fn install_dry_run_lists_the_changes_and_makes_none() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".claude")).unwrap();
    let before = snapshot(home.path());
    let result = binary(dir.path(), home.path()).args(["install", "--dry-run"]).output().unwrap();
    let text = out(&result);
    assert!(result.status.success(), "{text}");
    assert!(text.contains("Dry run") && text.contains("claude:"), "{text}");
    assert_eq!(snapshot(home.path()), before, "{text}");
    // --print-config auto prints the detected client's configuration.
    let print = out(&binary(dir.path(), home.path()).args(["install", "--print-config", "auto"]).output().unwrap());
    assert!(print.starts_with("# claude: ") && print.contains("codegraphV"), "{print}");
}
