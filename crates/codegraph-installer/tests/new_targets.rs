//! The nine agents upstream 61e16218 added: Bob, Droid, Windsurf, Qwen Code, DeepSeek Harness
//! (dsh), Grok Build, Kimi Code, Qoder CLI and Pi. Each writes where that agent reads.
use codegraph_installer::{Environment, InstallOptions, Location, TARGETS};
use serde_json::Value;
use std::{collections::HashMap, fs, path::Path};

fn env(dir: &tempfile::TempDir) -> Environment {
    let home = dir.path().join("home");
    let project = dir.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    Environment { home, project, executable: "/opt/cg/codegraphV".into(), vars: HashMap::new() }
}

fn json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn install(env: &Environment, id: &str, loc: Location) -> codegraph_installer::WriteResult {
    env.apply(id, loc, InstallOptions::default(), false).unwrap()
}

fn uninstall(env: &Environment, id: &str, loc: Location) -> codegraph_installer::WriteResult {
    env.apply(id, loc, InstallOptions::default(), true).unwrap()
}

#[test]
fn all_nine_are_targets() {
    for id in ["bob", "droid", "windsurf", "qwen", "dsh", "grok", "kimi", "qoder", "pi"] {
        assert!(TARGETS.contains(&id), "{id}");
    }
}

#[test]
fn json_targets_write_upstreams_paths_and_entry_shapes() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let h = &e.home;
    let p = &e.project;
    // (id, location, config file, entry has "type", instructions file)
    let cases: Vec<(&str, Location, std::path::PathBuf, bool, Option<std::path::PathBuf>)> = vec![
        ("bob", Location::Global, h.join(".bob/settings/mcp.json"), false, None),
        ("bob", Location::Local, p.join(".bob/mcp.json"), false, None),
        ("droid", Location::Global, h.join(".factory/mcp.json"), true, Some(h.join(".factory/AGENTS.md"))),
        ("droid", Location::Local, p.join(".factory/mcp.json"), true, Some(p.join("AGENTS.md"))),
        ("windsurf", Location::Global, h.join(".codeium/windsurf/mcp_config.json"), false, None),
        ("qwen", Location::Global, h.join(".qwen/settings.json"), false, Some(h.join(".qwen/QWEN.md"))),
        ("qwen", Location::Local, p.join(".qwen/settings.json"), false, Some(p.join("QWEN.md"))),
        ("kimi", Location::Global, h.join(".kimi-code/mcp.json"), false, Some(h.join(".kimi-code/AGENTS.md"))),
        ("kimi", Location::Local, p.join(".kimi-code/mcp.json"), false, Some(p.join("AGENTS.md"))),
        ("qoder", Location::Global, h.join(".qoder/settings.json"), false, None),
        ("qoder", Location::Local, p.join(".qoder/settings.local.json"), false, None),
        ("pi", Location::Global, h.join(".pi/agent/mcp.json"), false, Some(h.join(".pi/agent/AGENTS.md"))),
        ("pi", Location::Local, p.join(".pi/mcp.json"), false, Some(p.join("AGENTS.md"))),
    ];
    for (id, loc, file, typed, instructions) in cases {
        assert_eq!(e.config_path(id, loc).unwrap(), file, "{id} {loc:?}");
        install(&e, id, loc);
        let entry = &json(&file)["mcpServers"]["codegraphV"];
        assert_eq!(entry["command"], "/opt/cg/codegraphV", "{id}");
        assert_eq!(entry["args"], serde_json::json!(["serve", "--mcp"]), "{id}");
        assert_eq!(entry.get("type").is_some(), typed, "{id}: {entry}");
        let listed_from_the_start = match id {
            "pi" => entry["exposure"] == "direct",
            "qwen" => entry["alwaysLoadTools"] == true,
            "kimi" => entry["deferred"] == false,
            _ => true,
        };
        assert!(listed_from_the_start, "{id}: {entry}");
        assert_eq!(e.instructions_path(id, loc), instructions, "{id} {loc:?}");
        if let Some(path) = e.instructions_path(id, loc) {
            assert!(fs::read_to_string(path).unwrap().contains("<!-- CODEGRAPHV_START -->"), "{id}");
        }
        assert!(e.configured(id, loc), "{id}");
        uninstall(&e, id, loc);
        assert!(!e.configured(id, loc), "{id}");
    }
}

#[test]
fn bob_keeps_using_an_earlier_mcp_settings_file() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let earlier = e.home.join(".bob/settings/mcp_settings.json");
    fs::create_dir_all(earlier.parent().unwrap()).unwrap();
    fs::write(&earlier, "{}").unwrap();
    assert_eq!(e.config_path("bob", Location::Global).unwrap(), earlier);
}

#[test]
fn home_variables_are_honored_with_a_leading_tilde() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    for (var, value) in [
        ("QWEN_HOME", "~/q"),
        ("GROK_HOME", "~/g"),
        ("KIMI_CODE_HOME", "~/k"),
        ("QODER_CONFIG_DIR", "~/o"),
        ("PI_CODING_AGENT_DIR", "~/pi"),
        ("DSH_HOME", "~/d"),
    ] {
        e.vars.insert(var.into(), value.into());
    }
    let h = e.home.clone();
    assert_eq!(e.config_path("qwen", Location::Global).unwrap(), h.join("q").join("settings.json"));
    assert_eq!(e.config_path("grok", Location::Global).unwrap(), h.join("g").join("config.toml"));
    assert_eq!(e.config_path("kimi", Location::Global).unwrap(), h.join("k").join("mcp.json"));
    assert_eq!(e.config_path("qoder", Location::Global).unwrap(), h.join("o").join("settings.json"));
    assert_eq!(e.config_path("pi", Location::Global).unwrap(), h.join("pi").join("mcp.json"));
    assert_eq!(e.config_path("dsh", Location::Global).unwrap(), h.join("d").join("cordis.patch.yml"));
    // A local install ignores the global override.
    assert_eq!(e.config_path("qwen", Location::Local).unwrap(), e.project.join(".qwen/settings.json"));
}

#[test]
fn windsurf_and_dsh_are_global_only() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    for id in ["windsurf", "dsh"] {
        assert!(!e.supports(id, Location::Local), "{id}");
        let result = install(&e, id, Location::Local);
        assert!(result.files.is_empty(), "{id}");
        assert!(result.notes.iter().any(|n| n.contains("global")), "{id}: {:?}", result.notes);
    }
}

#[test]
fn grok_writes_a_toml_table_and_a_rules_file() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let file = e.home.join(".grok/config.toml");
    assert_eq!(e.config_path("grok", Location::Global).unwrap(), file);
    assert_eq!(e.instructions_path("grok", Location::Local), Some(e.project.join(".grok/rules/codegraphV.md")));
    install(&e, "grok", Location::Global);
    let doc: toml_edit::DocumentMut = fs::read_to_string(&file).unwrap().parse().unwrap();
    assert_eq!(doc["mcp_servers"]["codegraphV"]["command"].as_str(), Some("/opt/cg/codegraphV"));
    assert!(e.home.join(".grok/rules/codegraphV.md").exists());
    let notes = install(&e, "grok", Location::Local).notes;
    assert!(notes.iter().any(|n| n.contains("trusted folder")), "{notes:?}");
}

#[test]
fn qwen_allows_only_explore_and_removes_only_that_grant() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let file = e.home.join(".qwen/settings.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "{\"permissions\": {\"allow\": [\"run_shell_command\", \"mcp__codegraphV\"]}}\n").unwrap();
    install(&e, "qwen", Location::Global);
    assert_eq!(json(&file)["permissions"]["allow"], serde_json::json!(["run_shell_command", "mcp__codegraphV__codegraphV_explore"]));
    install(&e, "qwen", Location::Global);
    assert_eq!(json(&file)["permissions"]["allow"], serde_json::json!(["run_shell_command", "mcp__codegraphV__codegraphV_explore"]));
    uninstall(&e, "qwen", Location::Global);
    assert_eq!(json(&file)["permissions"]["allow"], serde_json::json!(["run_shell_command"]));

    let refresh = InstallOptions { preserve_permissions: true, ..InstallOptions::default() };
    fs::write(&file, "{\"permissions\": {\"allow\": [\"mcp__codegraphV\", \"mcp__codegraphV__codegraphV_explore\"]}}\n").unwrap();
    e.apply("qwen", Location::Global, refresh, false).unwrap();
    assert_eq!(json(&file)["permissions"]["allow"], serde_json::json!(["mcp__codegraphV__codegraphV_explore"]));
    fs::write(&file, "{\"permissions\": {\"allow\": [\"run_shell_command\"]}}\n").unwrap();
    e.apply("qwen", Location::Global, refresh, false).unwrap();
    assert_eq!(json(&file)["permissions"]["allow"], serde_json::json!(["run_shell_command"]));

    fs::write(&file, "{\"permissions\": {\"allow\": [\"run_shell_command\", \"mcp__codegraphV\", \"mcp__codegraphV__codegraphV_explore\"]}}\n").unwrap();
    e.apply("qwen", Location::Global, InstallOptions { auto_allow: false, ..Default::default() }, false).unwrap();
    assert_eq!(json(&file)["permissions"]["allow"], serde_json::json!(["run_shell_command"]));
    fs::write(&file, "{}\n").unwrap();
    e.apply("qwen", Location::Global, InstallOptions { auto_allow: false, ..Default::default() }, false).unwrap();
    assert!(json(&file).get("permissions").is_none());
    install(&e, "qwen", Location::Global);
    uninstall(&e, "qwen", Location::Global);
    assert!(!file.exists() || json(&file).get("permissions").is_none());
}

const DSH_ROW: &str = "serverName: codegraphV";

#[test]
fn dsh_adds_its_own_insert_patch_after_the_users() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let file = e.home.join(".dsh/cordis.patch.yml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let user = "# my patches\n- insert:\n    - id: mine\n      name: something\n";
    fs::write(&file, user).unwrap();
    install(&e, "dsh", Location::Global);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with(user), "{text}");
    assert!(text.contains("\n\n- insert:\n    - id: mcp-codegraphV\n      name: '@deepseek-ai/dsh-mcp-client'\n"), "{text}");
    assert!(text.contains(DSH_ROW) && text.contains("transport: stdio"), "{text}");
    assert!(e.home.join(".dsh/AGENTS.md").exists());
    assert!(e.configured("dsh", Location::Global));
    let again = install(&e, "dsh", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    uninstall(&e, "dsh", Location::Global);
    assert_eq!(fs::read_to_string(&file).unwrap(), user);
}

#[test]
fn dsh_replaces_an_empty_list_and_leaves_one_when_only_comments_remain() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let file = e.home.join(".dsh/cordis.patch.yml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "# comment\n[]\n").unwrap();
    install(&e, "dsh", Location::Global);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("# comment\n- insert:\n"), "{text}");
    uninstall(&e, "dsh", Location::Global);
    assert_eq!(fs::read_to_string(&file).unwrap(), "# comment\n[]\n");
}

#[test]
fn dsh_new_file_is_deleted_on_uninstall() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    fs::create_dir_all(e.home.join(".dsh")).unwrap();
    install(&e, "dsh", Location::Global);
    let file = e.home.join(".dsh/cordis.patch.yml");
    assert!(fs::read_to_string(&file).unwrap().starts_with("- insert:\n"));
    uninstall(&e, "dsh", Location::Global);
    assert!(!file.exists());
}

#[test]
fn dsh_refuses_a_file_that_is_not_a_block_list() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let file = e.home.join(".dsh/cordis.patch.yml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "plugins: {}\n").unwrap();
    let err = e.apply("dsh", Location::Global, InstallOptions::default(), false).unwrap_err();
    assert!(err.to_string().contains("block-style YAML list"), "{err}");
    assert_eq!(fs::read_to_string(&file).unwrap(), "plugins: {}\n");
}

#[test]
fn dsh_leaves_a_profile_entry_alone_on_install_and_removes_it_on_uninstall() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let profile = e.home.join(".dsh/profiles/work/cordis.patch.yml");
    fs::create_dir_all(profile.parent().unwrap()).unwrap();
    let entry = "- insert:\n    - id: cg\n      name: '@deepseek-ai/dsh-mcp-client'\n      config:\n        serverName: codegraphV\n        cwd: /work\n";
    fs::write(&profile, format!("- insert:\n    - id: other\n      name: x\n{}", &entry[10..])).unwrap();
    let result = install(&e, "dsh", Location::Global);
    assert!(result.notes.iter().any(|n| n.contains("Left the CodeGraphV entry")), "{:?}", result.notes);
    assert!(!e.home.join(".dsh/cordis.patch.yml").exists());
    assert!(e.configured("dsh", Location::Global));
    uninstall(&e, "dsh", Location::Global);
    assert_eq!(fs::read_to_string(&profile).unwrap(), "- insert:\n    - id: other\n      name: x\n");
}

fn pi_extension_path(env: &Environment, loc: Location) -> std::path::PathBuf {
    match loc {
        Location::Global => env.home.join(".pi/agent/extensions/codegraphv-hooks.ts"),
        Location::Local => env.project.join(".pi/extensions/codegraphv-hooks.ts"),
    }
}

/// Pi hooks are always installed with the MCP entry (no flag): the bundled extension is
/// advisory-only, so there is no opt-out to test — only that it lands, names this binary,
/// and round-trips.
#[test]
fn pi_install_writes_hooks_extension_with_the_installing_binary() {
    for loc in [Location::Global, Location::Local] {
        let dir = tempfile::tempdir().unwrap();
        let e = env(&dir);
        let ext = pi_extension_path(&e, loc);
        let sibling = ext.with_file_name("other-extension.ts");
        let user = "// the user's own extension\nexport default function (pi) {}\n";
        fs::create_dir_all(sibling.parent().unwrap()).unwrap();
        fs::write(&sibling, user).unwrap();
        install(&e, "pi", loc);
        let text = fs::read_to_string(&ext).unwrap();
        assert!(text.contains(codegraph_installer::PI_HOOKS_MARKER), "{loc:?}");
        assert!(text.contains("\"/opt/cg/codegraphV\""), "{loc:?}: {text}");
        assert!(!text.contains("__CODEGRAPHV_BIN__"), "{loc:?}");
        assert!(!text.contains("/home/hatch"), "{loc:?}");
        // The guard coverage Brian approved: lajush run/run_batch map to Bash too.
        assert!(text.contains("mcp__lajush__run"), "{loc:?}");
        assert!(text.contains("mcp__lajush__run_batch"), "{loc:?}");
        assert!(text.contains("\"prompt-hook\"") && text.contains("\"guard-hook\""), "{loc:?}");
        assert_eq!(fs::read_to_string(&sibling).unwrap(), user);
        let again = install(&e, "pi", loc);
        assert!(again.files.iter().all(|f| f.action == "unchanged"), "{loc:?}: {again:?}");
        assert_eq!(fs::read_to_string(&ext).unwrap(), text);
        uninstall(&e, "pi", loc);
        assert!(!ext.exists(), "{loc:?}");
        assert!(!e.configured("pi", loc), "{loc:?}");
        assert_eq!(fs::read_to_string(&sibling).unwrap(), user);
    }
}

/// An extension the installer did not write is the user's: install keeps it byte for byte,
/// says so plainly, and still installs the MCP entry; uninstall leaves it alone too.
#[test]
fn pi_install_keeps_an_existing_unowned_extension_and_reports_the_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    fs::create_dir_all(ext.parent().unwrap()).unwrap();
    let user = "// my own hooks\nexport default function (pi) {}\n";
    fs::write(&ext, user).unwrap();
    let result = install(&e, "pi", Location::Global);
    assert!(
        result.notes.iter().any(|n| n.contains("left it untouched") && n.contains("codegraphv-hooks.ts")),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(&ext).unwrap(), user);
    assert!(e.configured("pi", Location::Global));
    uninstall(&e, "pi", Location::Global);
    assert_eq!(fs::read_to_string(&ext).unwrap(), user);
    assert!(!e.configured("pi", Location::Global));
}

/// Ownership is the marker on the first line only: a user's file that merely quotes the
/// marker further down is not the installer's — install leaves it alone with a conflict
/// note, and uninstall never removes it.
#[test]
fn pi_marker_not_on_the_first_line_is_not_the_installers_file() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    fs::create_dir_all(ext.parent().unwrap()).unwrap();
    let user = format!(
        "// my own hooks\n{}\nexport default function (pi) {{}}\n",
        codegraph_installer::PI_HOOKS_MARKER
    );
    fs::write(&ext, &user).unwrap();
    let result = install(&e, "pi", Location::Global);
    let conflict = result
        .notes
        .iter()
        .any(|n| n.contains("left it untouched") && n.contains("codegraphv-hooks.ts"));
    assert!(conflict, "{result:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), user);
    assert!(e.configured("pi", Location::Global));
    uninstall(&e, "pi", Location::Global);
    assert_eq!(fs::read_to_string(&ext).unwrap(), user);
    assert!(!e.configured("pi", Location::Global));
}

/// A managed extension is refreshed in place: only its binary line moves to the installing
/// binary, and a user's own tweak elsewhere in the file survives.
#[test]
fn pi_install_refreshes_only_the_binary_line_of_its_own_extension() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let mut text = fs::read_to_string(&ext).unwrap();
    text.push_str("// my tweak\n");
    fs::write(&ext, &text).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    let bin = refreshed.lines().find(|l| l.starts_with("const BIN = ")).unwrap();
    assert_eq!(bin, "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-2\";");
    assert!(refreshed.contains("// my tweak\n"), "{refreshed}");
    assert!(refreshed.contains(codegraph_installer::PI_HOOKS_MARKER));
    let again = install(&e, "pi", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), refreshed);
}

/// A managed CRLF extension is refreshed in place: only its binary line moves, the
/// `\r\n` endings (and a user's tweak) survive, and a second install is a no-op.
#[test]
fn pi_install_refreshes_a_crlf_managed_extension_and_keeps_crlf() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    let old_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV\";";
    let stale_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-old\";";
    // Normalise first: on a CRLF checkout the installed text already ends its
    // lines with `\r\n`, and converting `\n` again would double the `\r`.
    let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n").replace(old_bin, stale_bin);
    let crlf = format!("{crlf}// my tweak\r\n");
    fs::write(&ext, &crlf).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    let bin = refreshed.lines().find(|l| l.starts_with("const BIN = ")).unwrap();
    assert_eq!(bin, "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-2\";");
    assert!(refreshed.contains("// my tweak\r\n"), "{refreshed}");
    assert!(refreshed.contains("\r\n"), "{refreshed}");
    assert!(!refreshed.replace("\r\n", "").contains('\n'), "bare LF in: {refreshed}");
    assert_eq!(refreshed.lines().next(), Some(codegraph_installer::PI_HOOKS_MARKER));
    let again = install(&e, "pi", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), refreshed);
}

/// A managed extension with mixed endings keeps each line's own ending after
/// a refresh: CRLF lines stay CRLF and an LF tweak stays LF — the refresh
/// never normalises the file to one ending.
#[test]
fn pi_install_refresh_keeps_each_lines_own_ending() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    let old_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV\";";
    let stale_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-old\";";
    // Genuine CRLF body on any checkout, then one LF tweak line.
    let mixed = text.replace("\r\n", "\n").replace('\n', "\r\n").replace(old_bin, stale_bin);
    let mixed = format!("{mixed}// my tweak\n");
    fs::write(&ext, &mixed).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    let bin = refreshed.lines().find(|l| l.starts_with("const BIN = ")).unwrap();
    assert_eq!(bin, "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-2\";");
    assert!(refreshed.contains("// my tweak\n"), "{refreshed}");
    assert!(
        refreshed.starts_with(&format!("{}\r\n", codegraph_installer::PI_HOOKS_MARKER)),
        "{refreshed}"
    );
    assert!(refreshed.contains(&format!("{bin}\r\n")), "{refreshed}");
    let again = install(&e, "pi", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), refreshed);
}

/// A managed extension whose lines end `\r\r\n` is refreshed in place with no
/// line normalised to `\n` or to a single `\r\n`, and uninstall still
/// recognises and removes it: the old first-line ownership check saw the
/// marker followed by a stray `\r` and treated the file as the user's.
/// (One nuance is pinned, not hidden: the binary line itself is rewritten, so
/// it is rebuilt from the new line plus its split-off `\r\n` terminator — the
/// stray `\r` that `\r\r\n` carried on that line does not survive. Every
/// other line keeps its `\r\r\n` byte for byte.)
#[test]
fn pi_install_refresh_keeps_double_cr_endings_and_uninstalls() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    let old_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV\";";
    let stale_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-old\";";
    let new_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-2\";";
    // Every line ends `\r\r\n`: normalise first so a CRLF checkout cannot
    // double the `\r`, then turn each `\n` into `\r\r\n`.
    let double_cr = text.replace("\r\n", "\n").replace('\n', "\r\r\n").replace(old_bin, stale_bin);
    let double_cr = format!("{double_cr}// my tweak\r\r\n");
    fs::write(&ext, &double_cr).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    let expected =
        double_cr.replace(&format!("{stale_bin}\r\r\n"), &format!("{new_bin}\r\n"));
    assert_eq!(refreshed, expected, "{refreshed}");
    assert!(refreshed.contains("// my tweak\r\r\n"), "{refreshed}");
    assert!(
        refreshed.starts_with(&format!("{}\r\r\n", codegraph_installer::PI_HOOKS_MARKER)),
        "{refreshed}"
    );
    assert!(!refreshed.replace("\r\n", "").contains('\n'), "bare LF in: {refreshed}");
    let again = install(&e, "pi", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), refreshed);
    // Uninstall recognises the `\r\r\n` file as the installer's own and removes it.
    uninstall(&e, "pi", Location::Global);
    assert!(!ext.exists());
    assert!(!e.configured("pi", Location::Global));
    // And uninstall alone, with no refresh first, removes a fresh `\r\r\n` file too.
    install(&e, "pi", Location::Global);
    fs::write(&ext, &double_cr).unwrap();
    uninstall(&e, "pi", Location::Global);
    assert!(!ext.exists());
    assert!(!e.configured("pi", Location::Global));
}

/// A managed extension with no trailing newline is refreshed in place without
/// gaining one: the final line keeps its empty terminator, the binary line
/// moves, and a second install is a no-op. The same holds with the binary
/// line itself as the final, unterminated line.
#[test]
fn pi_install_refresh_keeps_a_file_without_a_trailing_newline() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    let old_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV\";";
    let stale_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-old\";";
    let new_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-2\";";
    // Strip the installed file's single trailing newline, then add a tweak
    // line with no terminator of its own: it is the final line.
    let flat = text.replace("\r\n", "\n").replace(old_bin, stale_bin);
    let no_trailing = format!("{}\n// my tweak", flat.strip_suffix('\n').unwrap());
    fs::write(&ext, &no_trailing).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    assert_eq!(refreshed, no_trailing.replace(stale_bin, new_bin), "{refreshed}");
    assert!(!refreshed.ends_with('\n'), "{refreshed}");
    assert!(refreshed.ends_with("// my tweak"), "{refreshed}");
    let again = install(&e, "pi", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), refreshed);
    // The binary line itself as the final line, with no trailing newline.
    let mut lines: Vec<&str> =
        flat.lines().filter(|l| !l.starts_with("const BIN = ")).collect();
    lines.push(stale_bin);
    let bin_last = lines.join("\n");
    fs::write(&ext, &bin_last).unwrap();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    assert_eq!(refreshed, bin_last.replace(stale_bin, new_bin), "{refreshed}");
    assert!(!refreshed.ends_with('\n'), "{refreshed}");
    assert!(refreshed.ends_with(new_bin), "{refreshed}");
}

/// A managed extension mixing `\r\r\n`, `\r\n` and `\n` endings in one file
/// keeps each line's own ending after a refresh — the same per-line rule as
/// the CRLF/LF mix, now with a `\r\r\n` line in the mix too.
#[test]
fn pi_install_refresh_keeps_mixed_double_cr_crlf_and_lf_endings() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    let old_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV\";";
    let stale_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-old\";";
    let new_bin = "const BIN = process.env.CODEGRAPHV_BIN ?? \"/opt/cg/codegraphV-2\";";
    let mixed = text.replace("\r\n", "\n").replace('\n', "\r\r\n").replace(old_bin, stale_bin);
    let mixed = format!("{mixed}// tweak crlf\r\n// tweak lf\n");
    fs::write(&ext, &mixed).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    install(&e, "pi", Location::Global);
    let refreshed = fs::read_to_string(&ext).unwrap();
    let expected = mixed.replace(&format!("{stale_bin}\r\r\n"), &format!("{new_bin}\r\n"));
    assert_eq!(refreshed, expected, "{refreshed}");
    assert!(refreshed.contains("// tweak crlf\r\n"), "{refreshed}");
    assert!(refreshed.contains("// tweak lf\n"), "{refreshed}");
    let again = install(&e, "pi", Location::Global);
    assert!(again.files.iter().all(|f| f.action == "unchanged"), "{again:?}");
    assert_eq!(fs::read_to_string(&ext).unwrap(), refreshed);
}

/// A managed extension with no binary line is left exactly as it is (only a note is
/// reported): the installer never invents a `const BIN` line for it.
#[test]
fn pi_install_leaves_a_managed_extension_without_a_binary_line_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    let kept: Vec<_> = text.lines().filter(|l| !l.starts_with("const BIN = ")).collect();
    let without_bin = format!("{}\n", kept.join("\n"));
    fs::write(&ext, &without_bin).unwrap();
    e.executable = "/opt/cg/codegraphV-2".into();
    let result = install(&e, "pi", Location::Global);
    assert!(
        result.notes.iter().any(|n| n.contains("no binary line to refresh")),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(&ext).unwrap(), without_bin);
    assert!(e.configured("pi", Location::Global));
}

/// A managed extension is a managed file: uninstall removes it even with a user's tweak in
/// it (the header says to copy it elsewhere first), while a foreign file is never removed.
#[test]
fn pi_uninstall_removes_a_managed_extension_with_user_tweaks() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    let mut text = fs::read_to_string(&ext).unwrap();
    text.push_str("// my tweak\n");
    fs::write(&ext, &text).unwrap();
    uninstall(&e, "pi", Location::Global);
    assert!(!ext.exists());
}

/// A managed extension the user deleted comes back on the next install (and therefore on
/// a refresh, which replans every configured target): the MCP entry alone is not the
/// whole Pi setup.
#[test]
fn pi_reinstall_restores_a_deleted_managed_extension() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    fs::remove_file(&ext).unwrap();
    install(&e, "pi", Location::Global);
    let text = fs::read_to_string(&ext).unwrap();
    assert!(text.contains(codegraph_installer::PI_HOOKS_MARKER));
    assert!(text.contains("\"/opt/cg/codegraphV\""));
}

/// The extension is codegraphV's file, not the original codegraph's: removing the
/// original's Pi setup leaves it alone.
#[test]
fn pi_extension_is_not_the_original_codegraphs_to_remove() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    install(&e, "pi", Location::Global);
    e.remove_as(&codegraph_installer::original::ORIGINAL, "pi", Location::Global, false).unwrap();
    assert!(ext.exists());
    assert!(fs::read_to_string(&ext).unwrap().contains(codegraph_installer::PI_HOOKS_MARKER));
}

#[test]
fn pi_dry_run_lists_the_extension_without_writing_it() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let ext = pi_extension_path(&e, Location::Global);
    let options = InstallOptions { dry_run: true, ..InstallOptions::default() };
    let result = e.apply("pi", Location::Global, options, false).unwrap();
    let listed: Vec<_> = result.files.iter().filter(|f| f.path == ext).collect();
    assert_eq!(listed.len(), 1, "{result:?}");
    assert_eq!(listed[0].action, "created", "{result:?}");
    assert!(!ext.exists());
    assert!(!e.config_path("pi", Location::Global).unwrap().exists());
}
