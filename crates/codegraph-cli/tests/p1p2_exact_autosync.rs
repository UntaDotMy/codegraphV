//! P1/P2 (0.0.17): a one-shot CLI read must not silently answer from a stale
//! index, and `--exact` prints candidate-filtered, labelled S/E/P facts
//! (context lines start with `~` and are not assertions).
use std::path::Path;
use std::process::{Command, Output};

fn binary(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .current_dir(root)
        .env_remove("CODEGRAPHV_MCP_TOOLS")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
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
const ALPHA: &str = "def beta_compute():\n    return 1\n\ndef alpha_resolve():\n    return beta_compute()\n\ndef alpha_compute():\n    return alpha_resolve()\n\ndef alpha_async():\n    return alpha_compute()\n";

fn project() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("alpha.py"), ALPHA).unwrap();
    let init = binary(dir.path(), home.path()).args(["init", "--yes", "."]).output().unwrap();
    assert!(init.status.success(), "{} {}", out(&init), err(&init));
    (dir, home)
}
fn run(dir: &Path, home: &Path, args: &[&str]) -> Output {
    binary(dir, home).args(args).output().unwrap()
}

#[test]
fn cli_read_auto_syncs_before_answering() {
    let (dir, home) = project();
    // External rename, no sync, no daemon: the very first read must recover.
    std::fs::write(dir.path().join("alpha.py"), ALPHA.replace("alpha_compute", "alpha_compute_r2stale")).unwrap();
    let found = run(dir.path(), home.path(), &["query", "alpha_compute_r2stale", "--exact"]);
    assert!(found.status.success(), "{} {}", out(&found), err(&found));
    assert!(out(&found).contains("S alpha_compute_r2stale function alpha.py:7"), "{}", out(&found));
    // Sync output must not leak into the answer (token accounting).
    assert!(!out(&found).contains("filesModified"), "{}", out(&found));
    let gone = run(dir.path(), home.path(), &["query", "alpha_compute", "--exact"]);
    assert!(!out(&gone).contains("S alpha_compute "), "old name still asserted: {}", out(&gone));

    // Each read surface recovers on its own first call after a fresh edit.
    std::fs::write(dir.path().join("alpha.py"), ALPHA).unwrap();
    let callers = run(dir.path(), home.path(), &["callers", "alpha_compute", "--exact"]);
    assert!(out(&callers).contains("E alpha_async -calls-> alpha_compute"), "{}", out(&callers));
    std::fs::write(dir.path().join("alpha.py"), ALPHA.replace("beta_compute", "beta_compute_v2")).unwrap();
    let impact = run(dir.path(), home.path(), &["impact", "beta_compute_v2", "--exact"]);
    assert!(out(&impact).contains("S alpha_resolve function alpha.py:4"), "{}", out(&impact));
    std::fs::write(dir.path().join("alpha.py"), ALPHA).unwrap();
    let node = run(dir.path(), home.path(), &["node", "alpha_compute"]);
    assert!(node.status.success() && out(&node).contains("alpha_compute"), "{} {}", out(&node), err(&node));
    std::fs::write(dir.path().join("alpha.py"), ALPHA.replace("alpha_resolve", "alpha_resolve_v2")).unwrap();
    let explore = run(dir.path(), home.path(), &["explore", "how does alpha_compute reach beta_compute", "--exact"]);
    assert!(out(&explore).contains("alpha_resolve_v2"), "{}", out(&explore));
    // Added file, then deleted file: first read recovers both ways.
    std::fs::write(dir.path().join("alpha.py"), ALPHA).unwrap();
    std::fs::write(dir.path().join("extra.py"), "def extra_added():\n    return 9\n").unwrap();
    let added = run(dir.path(), home.path(), &["query", "extra_added", "--exact"]);
    assert!(out(&added).contains("S extra_added function extra.py:1"), "{}", out(&added));
    std::fs::remove_file(dir.path().join("extra.py")).unwrap();
    let removed = run(dir.path(), home.path(), &["query", "extra_added", "--exact"]);
    assert!(!out(&removed).contains("S extra_added"), "{}", out(&removed));
}

#[test]
fn cli_no_auto_sync_opt_out_warns_instead_of_silent_stale() {
    let (dir, home) = project();
    std::fs::write(dir.path().join("alpha.py"), ALPHA.replace("alpha_compute", "alpha_compute_r2stale")).unwrap();
    let result = binary(dir.path(), home.path())
        .env("CODEGRAPHV_NO_AUTO_SYNC", "1")
        .args(["query", "alpha_compute_r2stale", "--exact"])
        .output()
        .unwrap();
    assert!(err(&result).contains("stale"), "stderr must warn: {}", err(&result));
}

#[test]
fn exact_surface_is_labelled_candidate_filtered() {
    let (dir, home) = project();
    let query = run(dir.path(), home.path(), &["query", "alpha_compute", "--exact"]);
    let text = out(&query);
    assert!(text.starts_with("!exact query alpha_compute n="), "{text}");
    assert!(text.contains("S alpha_compute function alpha.py:7"), "{text}");
    assert!(!text.contains("S alpha_async"), "fuzzy hit asserted: {text}");

    let callers = run(dir.path(), home.path(), &["callers", "alpha_compute", "--exact"]);
    let text = out(&callers);
    assert!(text.starts_with("!exact callers alpha_compute n="), "{text}");
    assert!(text.contains("~target S alpha_compute function alpha.py:7"), "{text}");
    assert!(text.contains("S alpha_async function alpha.py:10"), "{text}");
    assert!(text.contains("E alpha_async -calls-> alpha_compute"), "{text}");
    assert!(text.contains("~at alpha.py:11"), "{text}");

    let callees = run(dir.path(), home.path(), &["callees", "alpha_compute", "--exact"]);
    let text = out(&callees);
    assert!(text.contains("S alpha_resolve function alpha.py:4"), "{text}");
    assert!(text.contains("E alpha_compute -calls-> alpha_resolve"), "{text}");

    let impact = run(dir.path(), home.path(), &["impact", "beta_compute", "--exact", "-d", "2"]);
    let text = out(&impact);
    assert!(text.starts_with("!exact impact beta_compute n="), "{text}");
    assert!(text.contains("~target S beta_compute function alpha.py:1"), "{text}");
    assert!(text.contains("S alpha_resolve function alpha.py:4"), "{text}");
    assert!(text.contains("S alpha_compute function alpha.py:7"), "{text}");
    assert!(text.contains("E alpha_resolve -calls-> beta_compute"), "{text}");
    assert!(text.contains("E alpha_compute -calls-> alpha_resolve"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("S beta_compute")), "target asserted: {text}");

    let explore = run(dir.path(), home.path(), &["explore", "how does alpha_compute reach beta_compute", "--exact"]);
    let text = out(&explore);
    assert!(text.starts_with("!exact explore"), "{text}");
    assert!(text.contains("P[calls] alpha_compute -> alpha_resolve -> beta_compute"), "{text}");
    assert!(text.contains("S beta_compute function alpha.py:1"), "{text}");
    assert!(text.contains("~src alpha.py:"), "{text}");
    assert!(!text.contains("return beta_compute()"), "source body leaked: {text}");

    // Default surface is unchanged.
    let plain = run(dir.path(), home.path(), &["callers", "alpha_compute"]);
    assert!(out(&plain).contains("Callers of alpha_compute"), "{}", out(&plain));

    // A missing symbol in exact mode: n=0 header, exit 1.
    let missing = run(dir.path(), home.path(), &["callers", "zzzxqqq_missing", "--exact"]);
    assert_eq!(missing.status.code(), Some(1), "{}", out(&missing));
    assert!(out(&missing).contains("n=0"), "{}", out(&missing));
}

#[test]
fn files_stays_read_only_and_does_not_auto_sync() {
    let (dir, home) = project();
    std::fs::write(dir.path().join("alpha.py"), ALPHA.replace("alpha_compute", "alpha_compute_r2stale")).unwrap();
    let db = dir.path().join(".codegraphV/codegraph.db");
    let before = std::fs::read(&db).unwrap();
    let files = run(dir.path(), home.path(), &["files", "--json"]);
    assert!(files.status.success(), "{}", err(&files));
    assert_eq!(std::fs::read(&db).unwrap(), before, "files must not write the index");
}

#[test]
fn a_touched_directory_does_not_resync_forever() {
    let (dir, home) = project();
    // Touch the directory without changing any indexed file.
    std::fs::write(dir.path().join("scratch.txt"), "x").unwrap();
    std::fs::remove_file(dir.path().join("scratch.txt")).unwrap();
    let first = run(dir.path(), home.path(), &["query", "alpha_compute", "--exact"]);
    assert!(out(&first).contains("S alpha_compute"), "{}", out(&first));
    let db = dir.path().join(".codegraphV/codegraph.db");
    let before = std::fs::read(&db).unwrap();
    let second = run(dir.path(), home.path(), &["query", "alpha_compute", "--exact"]);
    assert!(out(&second).contains("S alpha_compute"), "{}", out(&second));
    assert_eq!(std::fs::read(&db).unwrap(), before, "second read must not re-sync");
}
