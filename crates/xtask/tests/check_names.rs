//! `cargo xtask check-names` end to end: a temp tree laid out like this repository, checked and
//! fixed through the built binary. These literals hold the original's names on purpose, which is
//! why they live here: the check scans `crates/*/src`, not `crates/*/tests`.

use std::path::Path;
use std::process::Command;

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Runs the check (or the fix) on `root`: stdout and exit code.
fn check(root: &Path, fix: bool) -> (String, i32) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
    command.args(["check-names", "--root"]).arg(root);
    if fix {
        command.arg("--fix");
    }
    let out = command.output().unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        out.status.code().unwrap(),
    )
}

/// The `path:line` of every finding, in output order.
fn findings(stdout: &str) -> Vec<String> {
    stdout
        .lines()
        .filter(|l| !l.ends_with("found") && !l.ends_with("renamed"))
        .map(|l| {
            let mut parts = l.splitn(3, ':');
            format!("{}:{}", parts.next().unwrap(), parts.next().unwrap())
        })
        .collect()
}

#[test]
fn a_clean_tree_passes() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "crates/demo/src/lib.rs",
        "pub const NAME: &str = \"codegraphV\";\n",
    );
    let (out, code) = check(dir.path(), false);
    assert_eq!(out, "0 literal(s) with the original's names found\n");
    assert_eq!(code, 0);
}

#[test]
fn every_rule_flags_its_form_of_the_original_name() {
    let flagged = [
        "use mcp__codegraph__explore",
        "call codegraph_explore now",
        "</codegraph_context>",
        "set CODEGRAPH_DIR",
        "CodeGraph lock",
        "Codegraph",
        "[codegraph] ready",
        "run codegraph sync",
        "see .codegraph/x",
        "codegraph.exe",
        "codegraph",
        r"a\ncodegraph",
    ];
    let mut src = String::new();
    for literal in flagged {
        src += &format!("pub const X: &str = \"{literal}\";\n");
    }
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "crates/demo/src/lib.rs", &src);
    let (out, code) = check(dir.path(), false);
    let expected: Vec<String> = (1..=flagged.len())
        .map(|n| format!("crates/demo/src/lib.rs:{n}"))
        .collect();
    assert_eq!(findings(&out), expected, "{out}");
    assert!(out.ends_with(&format!(
        "\n{} literal(s) with the original's names found\n",
        flagged.len()
    )));
    assert_eq!(code, 1);
}

#[test]
fn paths_packages_identifiers_and_our_own_names_pass() {
    let src = [
        "\"codegraph_core codegraph-cli src/codegraph.ts @colbymchenry/codegraph\"",
        "\"my_codegraph_explore x.codegraph codegraph.db\"",
        "\"codegraphV sync CodeGraphV CODEGRAPHV_DIR codegraphV_node\"",
    ]
    .iter()
    .map(|l| format!("pub const X: &str = {l};\n"))
    .collect::<String>()
        + "fn codegraph() {}\n// codegraph sync\n/* outer /* codegraph */ still a comment codegraph */\n";
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "crates/demo/src/lib.rs", &src);
    let (out, code) = check(dir.path(), false);
    assert_eq!(out, "0 literal(s) with the original's names found\n");
    assert_eq!(code, 0);
}

#[test]
fn every_kind_of_literal_is_read_and_a_char_literal_is_not_a_string() {
    let src = concat!(
        "let q = '\"'; let s = \"ok\";\n",
        "let r = r#\"say \"codegraph\" here\"#;\n",
        "let b = b\"codegraph\";\n",
        "let br = br\"codegraph\";\n",
        "let e = \"a \\\" codegraph\";\n",
        "let u = '\\u{22}'; let t = \"codegraph\";\n",
        "let m = \"first line\n",
        "codegraph\";\n",
    );
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "crates/demo/src/lib.rs", src);
    let (out, _) = check(dir.path(), false);
    let at = |n: u32| format!("crates/demo/src/lib.rs:{n}");
    assert_eq!(
        findings(&out),
        [at(2), at(3), at(4), at(5), at(6), at(7)],
        "{out}"
    );
}

#[test]
fn an_embedded_asset_is_checked_whole() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "crates/demo/src/assets/guide.md",
        "Intro.\nRun codegraph sync.\n",
    );
    write(
        dir.path(),
        "crates/demo/src/assets/nested/skip.md",
        "codegraph\n",
    );
    let (out, code) = check(dir.path(), false);
    assert_eq!(
        out,
        "crates/demo/src/assets/guide.md:1: 'Intro.\\nRun codegraph sync.\\n'\n1 literal(s) with the original's names found\n"
    );
    assert_eq!(code, 1);
}

#[test]
fn a_finding_shows_the_first_hundred_characters_as_python_would() {
    let long = format!("codegraph {}", "x".repeat(150));
    let src = format!(
        "pub const A: &str = \"it's codegraph\";\npub const B: &str = \"é codegraph\";\npub const C: &str = \"{long}\";\n"
    );
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "crates/demo/src/lib.rs", &src);
    let (out, _) = check(dir.path(), false);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "crates/demo/src/lib.rs:1: \"it's codegraph\"");
    assert_eq!(lines[1], "crates/demo/src/lib.rs:2: 'é codegraph'");
    assert_eq!(
        lines[2],
        format!("crates/demo/src/lib.rs:3: '{}'", &long[..100])
    );
}

#[test]
fn an_allowance_holds_only_where_it_is_pinned() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "crates/codegraph-sync/src/git_hooks.rs",
        "const LEGACY_BEGIN: &str = \"# >>> codegraph sync hook >>>\";\nconst OTHER: &str = \"# >>> codegraph sync hook >>>\";\n",
    );
    write(
        dir.path(),
        "crates/codegraph-core/src/file_limits.rs",
        "fn key(size: u64) -> String { format!(\"codegraph:oversize:{size}\") }\n",
    );
    write(
        dir.path(),
        "crates/codegraph-cli/src/migrate.rs",
        "const OLD: &str = \".codegraph\";\n",
    );
    write(
        dir.path(),
        "crates/demo/src/lib.rs",
        "const K: &str = \"codegraph:oversize:{size}\";\n",
    );
    let (out, code) = check(dir.path(), false);
    assert_eq!(
        findings(&out),
        [
            "crates/codegraph-sync/src/git_hooks.rs:2",
            "crates/demo/src/lib.rs:1"
        ],
        "{out}"
    );
    assert_eq!(code, 1);
}

#[test]
fn the_xtask_allowances_hold_only_on_their_lines() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "crates/xtask/src/parse_run.rs",
        concat!(
            "const NAME: &str = \"codegraph\";\n",
            "const LABEL: &str = \"codegraph\";\n",
            "fn t() { near(\"codegraph residual\", 1.0); }\n",
            "fn u() { say(\"codegraph residual\"); }\n",
        ),
    );
    write(
        dir.path(),
        "crates/xtask/src/sync_equivalence.rs",
        concat!(
            "const REPOS: &[(&str, &str)] = &[(\"codegraph\", \"crates/codegraph-types/src/kinds.rs\")];\n",
            "const ARM: &str = \"codegraph\";\n",
        ),
    );
    // The same literal in another crate's file is not covered by an xtask allowance.
    write(
        dir.path(),
        "crates/demo/src/parse_run.rs",
        "const NAME: &str = \"codegraph\";\n",
    );
    let (out, code) = check(dir.path(), false);
    assert_eq!(
        findings(&out),
        [
            "crates/demo/src/parse_run.rs:1",
            "crates/xtask/src/parse_run.rs:2",
            "crates/xtask/src/parse_run.rs:4",
            "crates/xtask/src/sync_equivalence.rs:2"
        ],
        "{out}"
    );
    assert_eq!(code, 1);
}

#[test]
fn files_are_listed_in_pythons_path_order() {
    let dir = tempfile::tempdir().unwrap();
    for rel in ["explore.rs", "explore/mod.rs", "B.rs", "a_b.rs"] {
        write(
            dir.path(),
            &format!("crates/demo/src/{rel}"),
            "const X: &str = \"codegraph\";\n",
        );
    }
    let (out, _) = check(dir.path(), false);
    let order = if cfg!(windows) {
        ["a_b.rs", "B.rs", "explore/mod.rs", "explore.rs"]
    } else {
        ["B.rs", "a_b.rs", "explore/mod.rs", "explore.rs"]
    };
    let expected: Vec<String> = order
        .iter()
        .map(|r| format!("crates/demo/src/{r}:1"))
        .collect();
    assert_eq!(findings(&out), expected, "{out}");
}

#[test]
fn fix_renames_in_place_keeps_crlf_and_a_second_fix_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let before = "// codegraph stays\r\nconst A: &str = \"Run codegraph sync in .codegraph/\";\r\nconst B: &str = \"CodeGraph\";\r\n";
    write(dir.path(), "crates/demo/src/lib.rs", before);
    let (out, code) = check(dir.path(), true);
    assert!(
        out.ends_with("2 literal(s) with the original's names renamed\n"),
        "{out}"
    );
    assert_eq!(code, 0);
    let after = std::fs::read_to_string(dir.path().join("crates/demo/src/lib.rs")).unwrap();
    assert_eq!(
        after,
        "// codegraph stays\r\nconst A: &str = \"Run codegraphV sync in .codegraphV/\";\r\nconst B: &str = \"CodeGraphV\";\r\n"
    );
    let (out, code) = check(dir.path(), true);
    assert_eq!(out, "0 literal(s) with the original's names renamed\n");
    assert_eq!(code, 0);
    assert_eq!(
        check(dir.path(), false),
        (
            "0 literal(s) with the original's names found\n".to_string(),
            0
        )
    );
}

#[test]
fn an_unterminated_literal_is_an_error_not_a_hang() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "crates/demo/src/lib.rs",
        "const A: &str = \"codegraph;\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["check-names", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("crates/demo/src/lib.rs"));
}

#[test]
fn a_file_that_is_not_utf8_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("crates/demo/src")).unwrap();
    std::fs::write(
        dir.path().join("crates/demo/src/lib.rs"),
        b"const A: &str = \"\xff\";\n",
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["check-names", "--root"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("crates/demo/src/lib.rs"));
}
