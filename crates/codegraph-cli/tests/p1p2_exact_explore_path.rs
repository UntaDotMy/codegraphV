//! P2 exact explore path (0.0.17 Lane B): `explore --exact` must answer a
//! two-symbol question with the shortest recorded call path between the
//! named symbols, however many unnamed intermediates it has, and must find
//! both symbols in a long natural-language question. A direct edge is
//! asserted as S+E only (no redundant two-node P line); no path still
//! asserts both named definitions plus `~no-path`.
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

// alpha_aggregate -> alpha_dispatch -> alpha_resolve -> beta_compute
// (two unnamed intermediates), plus a direct edge alpha_aggregate ->
// alpha_dispatch, an unrelated pair, and an overloaded `dup_helper`
// where only the beta.py definition reaches beta_compute.
const ALPHA: &str = "def beta_compute():\n    return 1\n\ndef alpha_resolve():\n    return beta_compute()\n\ndef alpha_dispatch():\n    return alpha_resolve()\n\ndef alpha_aggregate():\n    return alpha_dispatch()\n\ndef dup_helper():\n    return 0\n\ndef lonely_one():\n    return 1\n";
const BETA: &str = "from alpha import beta_compute\n\ndef dup_helper():\n    return beta_compute()\n\ndef lonely_two():\n    return 2\n";
// Shortest-path fixture: start_node -> mid_short -> end_node (2 edges)
// and start_node -> detour_one -> detour_two -> end_node (3 edges).
const GAMMA: &str = "def end_node():\n    return 1\n\ndef mid_short():\n    return end_node()\n\ndef detour_two():\n    return end_node()\n\ndef detour_one():\n    return detour_two()\n\ndef start_node():\n    return mid_short() + detour_one()\n";

fn project() -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("alpha.py"), ALPHA).unwrap();
    std::fs::write(dir.path().join("beta.py"), BETA).unwrap();
    std::fs::write(dir.path().join("gamma.py"), GAMMA).unwrap();
    let init = binary(dir.path(), home.path()).args(["init", "--yes", "."]).output().unwrap();
    assert!(init.status.success(), "{} {}", out(&init), err(&init));
    (dir, home)
}
fn explore(dir: &Path, home: &Path, query: &str) -> String {
    let result = binary(dir, home).args(["explore", query, "--exact"]).output().unwrap();
    assert!(result.status.success(), "{} {}", out(&result), err(&result));
    out(&result)
}

#[test]
fn exact_explore_finds_path_across_two_unnamed_intermediates() {
    let (dir, home) = project();
    let text = explore(dir.path(), home.path(), "how does alpha_aggregate reach beta_compute");
    assert!(
        text.contains("P[calls] alpha_aggregate -> alpha_dispatch -> alpha_resolve -> beta_compute"),
        "{text}"
    );
    for line in [
        "S alpha_aggregate function alpha.py:10",
        "S alpha_dispatch function alpha.py:7",
        "S alpha_resolve function alpha.py:4",
        "S beta_compute function alpha.py:1",
        "E alpha_aggregate -calls-> alpha_dispatch",
        "E alpha_dispatch -calls-> alpha_resolve",
        "E alpha_resolve -calls-> beta_compute",
    ] {
        assert!(text.contains(line), "missing {line}: {text}");
    }
    assert!(!text.contains("~no-path"), "{text}");
}

#[test]
fn exact_explore_long_question_finds_both_symbols_and_direct_edge() {
    let (dir, home) = project();
    // Long natural-language question: the second symbol sits far beyond
    // any small token budget, and the relationship is a direct edge.
    let text = explore(
        dir.path(),
        home.path(),
        "Dalam repo ini, terangkan secara terperinci bagaimana simbol alpha_aggregate berfungsi, di mana ia ditakrifkan, dan bagaimana ia memanggil serta bergantung kepada simbol alpha_dispatch termasuk lokasi takrifan kedua-dua simbol tersebut dengan tepat sekali.",
    );
    assert!(text.contains("S alpha_aggregate function alpha.py:10"), "{text}");
    assert!(text.contains("S alpha_dispatch function alpha.py:7"), "{text}");
    assert!(text.contains("E alpha_aggregate -calls-> alpha_dispatch"), "{text}");
    assert!(!text.contains("P[calls]"), "direct edge needs no P line: {text}");
    assert!(!text.contains("~no-path"), "{text}");
}

#[test]
fn exact_explore_prefers_the_shortest_path() {
    let (dir, home) = project();
    let text = explore(dir.path(), home.path(), "how does start_node reach end_node");
    assert!(text.contains("P[calls] start_node -> mid_short -> end_node"), "{text}");
    assert!(!text.contains("detour_one"), "detour asserted: {text}");
    assert!(!text.contains("detour_two"), "detour asserted: {text}");
}

#[test]
fn exact_explore_no_path_still_asserts_both_definitions() {
    let (dir, home) = project();
    let text = explore(dir.path(), home.path(), "how does lonely_one reach lonely_two");
    assert!(text.contains("S lonely_one function alpha.py:16"), "{text}");
    assert!(text.contains("S lonely_two function beta.py:6"), "{text}");
    assert!(text.contains("~no-path"), "{text}");
    assert!(!text.contains("P[calls]"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "edge asserted: {text}");
}

#[test]
fn exact_explore_overloaded_endpoint_picks_the_connecting_definition() {
    let (dir, home) = project();
    let text = explore(dir.path(), home.path(), "how does dup_helper reach beta_compute");
    assert!(text.contains("S dup_helper function beta.py:3"), "{text}");
    assert!(text.contains("E dup_helper -calls-> beta_compute"), "{text}");
    assert!(!text.contains("S dup_helper function alpha.py:13"), "wrong overload: {text}");
}

#[test]
fn exact_explore_no_path_caps_overloaded_definitions() {
    // Six same-name definitions plus an unrelated symbol: the no-path
    // answer asserts at most four definitions of the overloaded name and
    // counts the rest as truncated instead of flooding S lines.
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    for i in 0..6 {
        std::fs::write(
            dir.path().join(format!("over{i}.py")),
            format!("def over_helper():\n    return {i}\n"),
        )
        .unwrap();
    }
    std::fs::write(dir.path().join("solo.py"), "def solo_one():\n    return 1\n").unwrap();
    let init = binary(dir.path(), home.path()).args(["init", "--yes", "."]).output().unwrap();
    assert!(init.status.success(), "{} {}", out(&init), err(&init));
    let text = explore(dir.path(), home.path(), "how does over_helper reach solo_one");
    assert!(text.contains("~no-path"), "{text}");
    assert!(text.contains("truncated="), "overflow not counted: {text}");
    let asserted = text.lines().filter(|l| l.starts_with("S over_helper ")).count();
    assert!(asserted <= 4, "asserted {asserted} overloads: {text}");
    assert!(text.contains("S solo_one function solo.py:1"), "{text}");
}
