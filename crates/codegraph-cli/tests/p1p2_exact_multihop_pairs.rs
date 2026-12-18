//! Per-pair exact explore paths: every relevant named pair asserts its
//! own best path under a small deterministic cap.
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
        std::fs::write(dir.path().join(name), body).unwrap();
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

const SHARED: &str = "def beta_dst():\n    return 1\n\ndef delta_dst():\n    return 2\n\ndef shared_mid():\n    return beta_dst() + delta_dst()\n\ndef alpha_src():\n    return shared_mid()\n\ndef gamma_src():\n    return shared_mid()\n";

#[test]
fn two_pairs_sharing_a_middle_node_each_assert_their_path() {
    let (dir, home) = project(&[("shared.py", SHARED)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does alpha_src reach beta_dst and gamma_src reach delta_dst",
    );
    assert!(
        text.contains("P[calls] alpha_src -> shared_mid -> beta_dst"),
        "{text}"
    );
    assert!(
        text.contains("P[calls] gamma_src -> shared_mid -> delta_dst"),
        "{text}"
    );
    assert_eq!(text.matches("S shared_mid ").count(), 1, "{text}");
    assert_eq!(text.lines().filter(|l| l.starts_with("P[")).count(), 2, "{text}");
    assert!(!text.contains("alpha_src -> shared_mid -> delta_dst"), "{text}");
    assert!(!text.contains("gamma_src -> shared_mid -> beta_dst"), "{text}");
    assert!(!text.contains("~no-path"), "{text}");
}

const TIERS: &str = "def precise_dst():\n    return 1\n\ndef precise_mid():\n    return precise_dst()\n\ndef precise_src():\n    return precise_mid()\n\ndef worker():\n    return 2\n\ndef weak_mid():\n    return worker()\n\ndef helper():\n    return weak_mid()\n";

#[test]
fn weaker_tier_pair_does_not_flood_a_precise_pair() {
    let (dir, home) = project(&[("tiers.py", TIERS)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does precise_src reach precise_dst and helper reach worker",
    );
    assert!(
        text.contains("P[calls] precise_src -> precise_mid -> precise_dst"),
        "{text}"
    );
    assert!(!text.contains("helper"), "weak pair flooded: {text}");
    assert!(!text.contains("worker"), "weak pair flooded: {text}");
}

const DETOUR: &str = "def end_node():\n    return 1\n\ndef mid_short():\n    return end_node()\n\ndef detour_two():\n    return end_node()\n\ndef detour_one():\n    return detour_two()\n\ndef start_node():\n    return mid_short() + detour_one()\n";

#[test]
fn longer_alternative_for_the_same_pair_is_not_asserted() {
    let (dir, home) = project(&[("detour.py", DETOUR)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does start_node reach end_node",
    );
    assert!(
        text.contains("P[calls] start_node -> mid_short -> end_node"),
        "{text}"
    );
    assert!(!text.contains("detour_one"), "{text}");
    assert!(!text.contains("detour_two"), "{text}");
}

const CHAIN: &str = "def node_f():\n    return 1\n\ndef node_e():\n    return node_f()\n\ndef node_d():\n    return node_e()\n\ndef node_c():\n    return node_d()\n\ndef node_b():\n    return node_c()\n\ndef node_a():\n    return node_b()\n";

#[test]
fn pair_cap_is_small_deterministic_and_honestly_truncated() {
    let (dir, home) = project(&[("chain.py", CHAIN)]);
    let query = "node_a node_b node_c node_d node_e node_f";
    let text = explore(dir.path(), home.path(), query);
    let again = explore(dir.path(), home.path(), query);
    assert_eq!(text, again, "cap selection must be deterministic");
    let paths = text.lines().filter(|l| l.starts_with("P[")).count();
    assert_eq!(paths, 1, "redundant subpaths asserted: {text}");
    assert!(
        !text.contains("truncated="),
        "redundant subpaths counted as dropped: {text}"
    );
    assert!(
        text.contains("P[calls] node_a -> node_b -> node_c -> node_d -> node_e -> node_f"),
        "endpoint pair must survive the cap: {text}"
    );
}

const WIDE: &str = "class BaseView:\n    def draw_view(self):\n        return 1\n\nclass SubView(BaseView):\n    pass\n\ndef render_page():\n    return SubView()\n";

#[test]
fn wide_context_edge_stays_in_the_asserted_path() {
    let (dir, home) = project(&[("wide.py", WIDE)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does render_page reach BaseView",
    );
    assert!(text.contains("E SubView -extends-> BaseView"), "{text}");
    assert!(text.contains("BaseView"), "{text}");
    assert!(!text.contains("~no-path"), "{text}");
}

const DISCONNECTED: &str = "def lonely_src():\n    return 1\n\ndef lonely_dst():\n    return 2\n";

#[test]
fn no_recorded_edge_means_no_invented_shortcut() {
    let (dir, home) = project(&[("alone.py", DISCONNECTED)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does lonely_src reach lonely_dst",
    );
    assert!(text.contains("~no-path"), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("P[")), "{text}");
    assert!(!text.lines().any(|l| l.starts_with("E ")), "{text}");
}

const DIRECT: &str = "def leaf_one():\n    return 1\ndef leaf_two():\n    return 2\ndef leaf_three():\n    return 3\ndef leaf_four():\n    return 4\ndef mid_node():\n    return leaf_one()\ndef top_node():\n    return mid_node() + leaf_two() + leaf_three() + leaf_four()\n";

#[test]
fn direct_pairs_do_not_starve_the_multihop_path() {
    let (dir, home) = project(&[("direct.py", DIRECT)]);
    let text = explore(
        dir.path(),
        home.path(),
        "top_node leaf_one leaf_two leaf_three leaf_four mid_node",
    );
    assert!(
        text.contains("P[calls] top_node -> mid_node -> leaf_one"),
        "{text}"
    );
    assert!(text.contains("E top_node -calls-> leaf_four"), "{text}");
}

#[test]
fn qualified_name_and_last_segment_are_one_pair() {
    let (dir, home) = project(&[("shared.py", SHARED)]);
    let text = explore(
        dir.path(),
        home.path(),
        "how does shared.alpha_src reach beta_dst and gamma_src reach delta_dst",
    );
    assert_eq!(text.lines().filter(|l| l.starts_with("P[")).count(), 2, "{text}");
    assert!(
        text.contains("P[calls] alpha_src -> shared_mid -> beta_dst"),
        "{text}"
    );
}
