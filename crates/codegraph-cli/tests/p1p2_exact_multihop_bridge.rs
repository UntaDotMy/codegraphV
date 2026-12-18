//! Exact explore bridge: no directed path, one bridge over one unnamed
//! intermediate or two same-file shared-dependency intermediates.
use std::path::Path;
use std::process::{Command, Output};

/// @param root: project directory; @param home: isolated home directory.
fn binary(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .current_dir(root)
        .env_remove("CODEGRAPHV_MCP_TOOLS")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("DO_NOT_TRACK", "1");
    for var in [
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "XDG_CONFIG_HOME",
    ] {
        command.env(var, home);
    }
    command
}
/// @param output: finished command output.
fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
/// @param output: finished command output.
fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
/// @param files: name and body pairs to write.
fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    for (name, body) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let init = binary(dir.path(), home.path())
        .args(["init", "--yes", "."])
        .output()
        .unwrap();
    assert!(init.status.success(), "{} {}", out(&init), err(&init));
    (dir, home)
}
/// @param dir: project directory; @param home: isolated home directory; @param query: explore question.
fn explore(dir: &Path, home: &Path, query: &str) -> String {
    let result = binary(dir, home)
        .args(["explore", query, "--exact"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{} {}", out(&result), err(&result));
    out(&result)
}

const COMMON_CALLEE: &str = "def shared_mid():\n    return 1\n\ndef alpha_src():\n    return shared_mid() + shared_mid()\n\ndef beta_dst():\n    return shared_mid()\n";

#[test]
fn common_callee_bridge_asserts_edges_without_a_false_path() {
    let (dir, home) = project(&[("bridge.py", COMMON_CALLEE)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(text.contains("S alpha_src function bridge.py:4"), "{text}");
    assert!(text.contains("S shared_mid function bridge.py:1"), "{text}");
    assert!(text.contains("S beta_dst function bridge.py:7"), "{text}");
    assert_eq!(
        text.matches("E alpha_src -calls-> shared_mid").count(),
        1,
        "duplicate call sites asserted twice: {text}"
    );
    assert!(text.contains("E beta_dst -calls-> shared_mid"), "{text}");
    assert!(!text.contains("E alpha_src -calls-> beta_dst"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("P[")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

const COMMON_CALLER: &str = "def alpha_src():\n    return 1\n\ndef beta_dst():\n    return 2\n\ndef shared_top():\n    return alpha_src() + beta_dst()\n";

#[test]
fn common_caller_bridge_asserts_edges_without_a_false_path() {
    let (dir, home) = project(&[("bridge.py", COMMON_CALLER)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(text.contains("S shared_top function bridge.py:7"), "{text}");
    assert!(text.contains("E shared_top -calls-> alpha_src"), "{text}");
    assert!(text.contains("E shared_top -calls-> beta_dst"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("P[")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

const TWO_MIDS: &str = "def shared_mid():\n    return 1\n\ndef bridge_one():\n    return shared_mid()\n\ndef alpha_src():\n    return bridge_one()\n\ndef beta_dst():\n    return shared_mid()\n";

#[test]
fn two_same_file_shared_dependency_intermediates_bridge_the_pair() {
    let (dir, home) = project(&[("bridge.py", TWO_MIDS)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(text.contains("S bridge_one function bridge.py:4"), "{text}");
    assert!(text.contains("S shared_mid function bridge.py:1"), "{text}");
    assert!(text.contains("E alpha_src -calls-> bridge_one"), "{text}");
    assert!(text.contains("E bridge_one -calls-> shared_mid"), "{text}");
    assert!(text.contains("E beta_dst -calls-> shared_mid"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("P[")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

const TWO_BRIDGES: &str = "def shared_one():\n    return 1\n\ndef shared_two():\n    return 2\n\ndef alpha_src():\n    return shared_one() + shared_two()\n\ndef beta_dst():\n    return shared_one() + shared_two()\n";

#[test]
fn bridge_cap_asserts_one_intermediate_deterministically() {
    let (dir, home) = project(&[("bridge.py", TWO_BRIDGES)]);
    let query = "how does alpha_src reach beta_dst";
    let text = explore(dir.path(), home.path(), query);
    let again = explore(dir.path(), home.path(), query);
    assert_eq!(text, again, "bridge choice must be deterministic");
    assert!(text.contains("S shared_one "), "{text}");
    assert!(!text.contains("shared_two"), "cap exceeded: {text}");
    assert_eq!(text.lines().filter(|l| l.starts_with("E ")).count(), 2, "{text}");
}

#[test]
fn hub_intermediate_does_not_bridge_the_pair() {
    let mut body = String::from(
        "def shared_mid():\n    return 1\n\ndef alpha_src():\n    return shared_mid()\n\ndef beta_dst():\n    return shared_mid()\n",
    );
    for i in 0..40 {
        body.push_str(&format!("\ndef caller_{i}():\n    return shared_mid()\n"));
    }
    let (dir, home) = project(&[("bridge.py", &body)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(!text.contains("shared_mid"), "hub asserted: {text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

const REFERENCE_ONLY: &str = "export function shared_mid() { return 1; }\nexport function alpha_src() { return shared_mid; }\nexport function beta_dst() { return shared_mid; }\n";

#[test]
fn reference_only_bridge_is_not_asserted() {
    let (dir, home) = project(&[("bridge.ts", REFERENCE_ONLY)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(!text.contains("shared_mid"), "reference asserted: {text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("P[")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

const UNPROVEN_FNREF: &str = "declare function dec(target: any): any;\nexport function apply_fn(cb: () => number) { return cb(); }\nexport class Service { @dec shared_mid() { return 1; } alpha_src() { return apply_fn(this.shared_mid); } beta_dst() { return this.shared_mid(); } }\n";

#[test]
fn unproven_fnref_bridge_is_not_asserted() {
    let (dir, home) = project(&[("bridge.ts", UNPROVEN_FNREF)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(
        !text.contains("E alpha_src -calls-> shared_mid"),
        "unproven fnRef asserted: {text}"
    );
    assert!(!text.contains("S shared_mid "), "bridge asserted: {text}");
    assert!(!text.lines().any(|l| l.starts_with("P[")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

#[test]
fn remote_common_callee_does_not_bridge_the_pair() {
    let (dir, home) = project(&[
        ("pkg/shared.py", "def shared_mid():\n    return 1\n"),
        (
            "pkg/alpha.py",
            "from pkg.shared import shared_mid\n\ndef alpha_src():\n    return shared_mid()\n",
        ),
        (
            "other/beta.py",
            "from pkg.shared import shared_mid\n\ndef beta_dst():\n    return shared_mid()\n",
        ),
    ]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(!text.contains("shared_mid"), "remote bridge asserted: {text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

#[test]
fn two_cross_file_intermediates_do_not_bridge_the_pair() {
    let (dir, home) = project(&[
        (
            "alpha.py",
            "from shared import shared_mid\n\ndef bridge_one():\n    return shared_mid()\n\ndef alpha_src():\n    return bridge_one()\n",
        ),
        (
            "beta.py",
            "from shared import shared_mid\n\ndef beta_dst():\n    return shared_mid()\n",
        ),
        ("shared.py", "def shared_mid():\n    return 1\n"),
    ]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(!text.contains("bridge_one"), "cross-file bridge asserted: {text}");
    assert!(!text.contains("shared_mid"), "cross-file bridge asserted: {text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}

const WRONG_DIRECTION: &str = "def alpha_src():\n    return 1\n\ndef shared_mid():\n    return 2\n\ndef bridge_one():\n    return alpha_src() + shared_mid()\n\ndef beta_dst():\n    return shared_mid()\n";

#[test]
fn two_intermediates_without_shared_dependency_do_not_bridge() {
    let (dir, home) = project(&[("bridge.py", WRONG_DIRECTION)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst",
    );
    assert!(!text.contains("bridge_one"), "undirected bridge asserted: {text}");
    assert!(!text.contains("shared_mid"), "undirected bridge asserted: {text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "{text}");
    assert!(text.contains("~no-path"), "{text}");
}
