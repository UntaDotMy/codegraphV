// The rename rules and allowances of `cargo xtask check-names`, copied verbatim from
// `scripts/check_names.py`. They live outside `src/`, as the script lived outside the folders it
// scans: these literals name the original on purpose, and the check never reads this file.
// Patterns are PCRE with UTF and Unicode properties, which read Python's lookarounds, `\w` and
// `\b` the same way.

const SUBCOMMANDS: &str = "init|index|sync|uninit|status|query|explore|node|files|callers|callees|impact|affected|context|daemon|unlock|install|uninstall|upgrade|version|serve|prompt-hook|ui|web|migrate";
const TOOLS: &str = "explore|node|search|callers|callees|impact|files|status|context|trace";
// Not inside a longer name or a path. A `\n`, `\r` or `\t` escape in a literal still starts a word.
const BEFORE: &str = r"(?:(?<=\\[nrt])|(?<![\w/@.\-]))";

/// (pattern, replacement), applied in order; `\1` in a replacement is the first group.
pub fn rules() -> Vec<(String, &'static str)> {
    vec![
        (r"mcp__codegraph__".into(), "mcp__codegraphV__"),
        (format!(r"{BEFORE}codegraph_({TOOLS})\b"), r"codegraphV_\1"),
        (format!(r"(?<=</)codegraph_({TOOLS})\b"), r"codegraphV_\1"), // a closing tag
        (r"\bCODEGRAPH_".into(), "CODEGRAPHV_"), // never matches CODEGRAPHV_: there V precedes the _
        (r"CodeGraph(?!V)".into(), "CodeGraphV"),
        (r"\bCodegraph(?!V)\b".into(), "CodeGraphV"),
        (r"\[codegraph\]".into(), "[codegraphV]"),
        (
            format!(r"{BEFORE}codegraph (?=({SUBCOMMANDS})\b)"),
            "codegraphV ",
        ),
        (
            r#"(?<![\w/@-])\.codegraph(?=[/\\"`\' ]|$)"#.into(),
            ".codegraphV",
        ),
        (format!(r"{BEFORE}codegraph(?=\.exe\b)"), "codegraphV"),
        // The bare product / command / server name, last so the rules above see their forms first.
        (format!(r"{BEFORE}codegraph(?![\w.\-])"), "codegraphV"),
    ]
}

/// (path suffix, exact literal or `None` for the whole file, line pattern): the original's names,
/// on purpose. A line pattern narrows an exact literal to the declarations and tests that are
/// MEANT to hold it; see `scripts/check_names.py` for why each entry exists.
pub const ALLOWED: &[(&str, Option<&str>, Option<&str>)] = &[
    (
        "crates/codegraph-types/src/paths.rs",
        Some(".codegraph"),
        Some(r"\bORIGINAL_CODEGRAPH_DIR\b|is_codegraph_data_dir\("),
    ),
    (
        "crates/codegraph-resolve/src/workspace_packages.rs",
        Some(".codegraph"),
        Some(r"\bOHPM_SKIP_DIRS\b"),
    ),
    (
        "crates/codegraph-core/src/file_limits.rs",
        Some("codegraph:oversize:{size}"),
        None,
    ), // hashed into indexes; must equal the original's
    ("crates/codegraph-types/src/branding.rs", None, None), // the name map itself
    ("crates/codegraph-installer/src/original.rs", None, None), // what the original wrote (migrate)
    ("crates/codegraph-cli/src/migrate.rs", None, None),    // migrate from the original
    (
        "crates/codegraph-sync/src/git_hooks.rs",
        Some("# >>> codegraph sync hook >>>"),
        Some(r"\bconst\s+LEGACY_BEGIN\b"),
    ),
    (
        "crates/codegraph-sync/src/git_hooks.rs",
        Some("# <<< codegraph sync hook <<<"),
        Some(r"\bconst\s+LEGACY_END\b"),
    ),
];
