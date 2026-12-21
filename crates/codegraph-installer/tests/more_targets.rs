//! Devin, Zed, Cline, Kilo Code, Amp, goose and Crush: each writes where that agent reads.
use codegraph_installer::{original::ORIGINAL, Environment, InstallOptions, Location, WriteResult, TARGETS};
use serde_json::{json, Value};
use std::{collections::HashMap, fs, path::PathBuf};

const PROGRAM: &str = "/opt/cg/codegraphV";

/// An empty home and project. @param dir: where to make them.
fn env(dir: &tempfile::TempDir) -> Environment {
    let home = dir.path().join("home");
    let project = dir.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    Environment { home, project, executable: PROGRAM.into(), vars: HashMap::new() }
}

/// @param env: the home and project. @param id: the agent. @param loc: where. @param remove: uninstall.
fn apply(env: &Environment, id: &str, loc: Location, remove: bool) -> WriteResult {
    env.apply(id, loc, InstallOptions::default(), remove).unwrap()
}

/// The user's settings folder of this system. @param env: the home.
fn roaming(env: &Environment) -> PathBuf {
    env.home.join(if cfg!(windows) { "AppData/Roaming" } else { ".config" })
}

/// Writes `text`, making its folder. @param path: the file. @param text: what to write.
fn write(path: &PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// What the agent reads first of the user's own rules and the block. @param e: the home and project. @param id: the agent. @param loc: where.
fn rules(e: &Environment, id: &str, loc: Location) -> String {
    fs::read_to_string(e.instructions_path(id, loc).unwrap()).unwrap()
}

#[test]
fn json_agents_get_their_own_path_key_and_entry_and_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let (home, project, roaming) = (&e.home, &e.project, roaming(&e));
    let agents = project.join("AGENTS.md");
    let plain = json!({"command": PROGRAM, "args": ["serve", "--mcp"]});
    let kilo = json!({"type": "local", "command": [PROGRAM, "serve", "--mcp"], "enabled": true});
    let zed = roaming.join(if cfg!(windows) { "Zed" } else { "zed" });
    let cases = [
        ("devin", Location::Global, roaming.join("devin/mcp_config.json"), "mcpServers", &plain, roaming.join("devin/AGENTS.md")),
        ("devin", Location::Local, project.join(".devin/mcp_config.json"), "mcpServers", &plain, agents.clone()),
        ("zed", Location::Global, zed.join("settings.json"), "context_servers", &plain, zed.join("AGENTS.md")),
        ("cline", Location::Global, home.join(".cline/data/settings/cline_mcp_settings.json"), "mcpServers", &plain, home.join(".cline/rules/codegraphV.md")),
        ("kilo", Location::Global, home.join(".config/kilo/kilo.jsonc"), "mcp", &kilo, home.join(".config/kilo/AGENTS.md")),
        ("kilo", Location::Local, project.join(".kilo/kilo.jsonc"), "mcp", &kilo, agents.clone()),
        ("amp", Location::Global, home.join(".config/amp/settings.json"), "amp.mcpServers", &plain, home.join(".config/amp/AGENTS.md")),
        ("amp", Location::Local, project.join(".amp/settings.json"), "amp.mcpServers", &plain, agents.clone()),
    ];
    for (id, loc, config, key, entry, rules) in cases {
        assert_eq!(e.config_path(id, loc).unwrap(), config, "{id} {loc:?}");
        assert_eq!(e.instructions_path(id, loc), Some(rules.clone()), "{id} {loc:?}");
        apply(&e, id, loc, false);
        let written: Value = serde_json::from_str(&fs::read_to_string(&config).unwrap()).unwrap();
        assert_eq!(written, json!({key: {"codegraphV": entry}}), "{id} {loc:?}");
        assert!(fs::read_to_string(&rules).unwrap().contains("<!-- CODEGRAPHV_START -->"), "{id} {loc:?}");
        assert!(e.configured(id, loc), "{id} {loc:?}");
        apply(&e, id, loc, true);
        assert!(!e.configured(id, loc), "{id} {loc:?}");
        assert!(!config.exists() && !rules.exists(), "{id} {loc:?}");
    }
}

#[test]
fn agents_without_a_documented_project_file_are_global_only() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    for id in ["zed", "cline", "goose"] {
        assert!(!e.supports(id, Location::Local), "{id}");
        assert!(apply(&e, id, Location::Local, false).files.is_empty(), "{id}");
    }
    assert_eq!(fs::read_dir(&e.project).unwrap().count(), 0);
}

#[test]
fn the_file_an_agent_already_uses_is_the_one_written() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let kilo = e.home.join(".config/kilo/kilo.json");
    write(&kilo, "{}");
    assert_eq!(e.config_path("kilo", Location::Global).unwrap(), kilo);
    let root = e.project.join("kilo.json");
    write(&root, "{}");
    assert_eq!(e.config_path("kilo", Location::Local).unwrap(), root);
    let amp = e.home.join(".config/amp/settings.jsonc");
    write(&amp, "{}");
    assert_eq!(e.config_path("amp", Location::Global).unwrap(), amp);
    write(&e.home.join(".config/amp/settings.json"), "{}");
    assert_eq!(e.config_path("amp", Location::Global).unwrap(), e.home.join(".config/amp/settings.json"));
    let crushrc = e.project.join("crushrc");
    write(&crushrc, "");
    assert_eq!(e.config_path("crush", Location::Local).unwrap(), crushrc);
    let cline = dir.path().join("cline");
    e.vars.insert("CLINE_DIR".into(), cline.to_string_lossy().into_owned());
    assert_eq!(e.config_path("cline", Location::Global).unwrap(), cline.join("data/settings/cline_mcp_settings.json"));
    assert_eq!(e.instructions_path("cline", Location::Global).unwrap(), cline.join("rules/codegraphV.md"));
    let data = dir.path().join("data");
    e.vars.insert("CLINE_DATA_DIR".into(), data.to_string_lossy().into_owned());
    assert_eq!(e.config_path("cline", Location::Global).unwrap(), data.join("settings/cline_mcp_settings.json"));
    let moved = dir.path().join("cline.json");
    e.vars.insert("CLINE_MCP_SETTINGS_PATH".into(), moved.to_string_lossy().into_owned());
    assert_eq!(e.config_path("cline", Location::Global).unwrap(), moved);
}

#[test]
fn auto_finds_each_agent_by_its_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let new = ["devin", "zed", "cline", "kilo", "amp", "goose", "crush"];
    assert!(new.iter().all(|id| TARGETS.contains(id)));
    assert_eq!(e.resolve_targets("auto", Location::Global).unwrap(), Vec::<String>::new());
    for id in new {
        let config = e.config_path(id, Location::Global).unwrap();
        let folder = if id == "cline" { e.home.join(".cline") } else { config.parent().unwrap().to_path_buf() };
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(e.resolve_targets("auto", Location::Global).unwrap(), [id], "{id}");
        fs::remove_dir_all(&folder).unwrap();
    }
}

#[test]
fn goose_gets_an_extension_beside_the_users_own() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let config = e.config_path("goose", Location::Global).unwrap();
    let before = "GOOSE_MODEL: x\nextensions:\n    developer:\n        type: builtin\n        enabled: true\nGOOSE_MODE: auto\n";
    write(&config, before);
    apply(&e, "goose", Location::Global, false);
    let entry = "    codegraphv:\n      name: codegraphV\n      type: stdio\n      enabled: true\n      timeout: 300\n      cmd: \"/opt/cg/codegraphV\"\n      args: [serve, --mcp]\n";
    assert_eq!(fs::read_to_string(&config).unwrap(), before.replace("GOOSE_MODE:", &format!("{entry}GOOSE_MODE:")));
    assert!(e.instructions_path("goose", Location::Global).unwrap().ends_with(".goosehints"));

    let theirs = fs::read_to_string(&config).unwrap().replace("codegraphV\n      type: stdio\n      enabled: true", "codegraphV\n      type: stdio\n      enabled: false");
    fs::write(&config, &theirs).unwrap();
    e.executable = "/new/codegraphV".into();
    apply(&e, "goose", Location::Global, false);
    assert_eq!(fs::read_to_string(&config).unwrap(), theirs.replace(PROGRAM, "/new/codegraphV"));
    apply(&e, "goose", Location::Global, true);
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
}

#[test]
fn a_yaml_file_the_installer_made_goes_when_its_entry_does() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    for id in ["goose", "hermes"] {
        let config = e.config_path(id, Location::Global).unwrap();
        apply(&e, id, Location::Global, false);
        assert!(config.is_file(), "{id}");
        apply(&e, id, Location::Global, true);
        assert!(!config.exists(), "{id}");
        write(&config, "model: x\n");
        apply(&e, id, Location::Global, false);
        apply(&e, id, Location::Global, true);
        assert_eq!(fs::read_to_string(&config).unwrap(), "model: x\n", "{id}");
    }
    write(&e.config_path("goose", Location::Global).unwrap(), "extensions: {}\n");
    apply(&e, "goose", Location::Global, false);
    assert!(e.configured("goose", Location::Global));
}

#[test]
fn hermes_starts_the_program_that_was_installed_last() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    let config = e.config_path("hermes", Location::Global).unwrap();
    apply(&e, "hermes", Location::Global, false);
    let first = fs::read_to_string(&config).unwrap();
    e.executable = "/new/codegraphV".into();
    apply(&e, "hermes", Location::Global, false);
    assert_eq!(fs::read_to_string(&config).unwrap(), first.replace(PROGRAM, "/new/codegraphV"));
}

#[test]
fn crush_gets_a_fenced_line_that_keeps_the_users_options() {
    let dir = tempfile::tempdir().unwrap();
    let mut e = env(&dir);
    e.executable = "/it's here/codegraphV".into();
    let config = e.home.join(".config/crush/crushrc");
    let before = "permissions allow view\nmcp add other --command other";
    write(&config, before);
    apply(&e, "crush", Location::Global, false);
    let fenced = "# CODEGRAPHV_START\nmcp add codegraphV --command '/it'\\''s here/codegraphV' --args serve --args --mcp\n# CODEGRAPHV_END\n";
    assert_eq!(fs::read_to_string(&config).unwrap(), format!("{before}\n{fenced}"));
    assert!(e.configured("crush", Location::Global));

    let theirs = fs::read_to_string(&config).unwrap().replace("--mcp\n", "--mcp --disabled-tools codegraphV_status\n") + "option debug true\n";
    fs::write(&config, &theirs).unwrap();
    e.executable = PROGRAM.into();
    apply(&e, "crush", Location::Global, false);
    assert_eq!(fs::read_to_string(&config).unwrap(), theirs.replace("'/it'\\''s here/codegraphV'", "'/opt/cg/codegraphV'"));
    apply(&e, "crush", Location::Global, true);
    assert_eq!(fs::read_to_string(&config).unwrap(), format!("{before}\noption debug true\n"));
}

#[test]
fn crush_leaves_a_line_the_user_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let config = e.home.join(".config/crush/crushrc");
    let own = "mcp add codegraphV --command /mine/codegraphV --args serve --args --mcp\r\n";
    write(&config, own);
    let result = apply(&e, "crush", Location::Global, false);
    assert!(result.notes[0].starts_with("Left your own"), "{:?}", result.notes);
    apply(&e, "crush", Location::Global, true);
    assert_eq!(fs::read_to_string(&config).unwrap(), own);
}

#[test]
fn crush_keeps_windows_line_ends_and_deletes_a_script_it_made() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let config = e.home.join(".config/crush/crushrc");
    write(&config, "option debug true\r\n");
    apply(&e, "crush", Location::Global, false);
    let text = fs::read_to_string(&config).unwrap();
    assert_eq!(text.matches('\n').count(), text.matches("\r\n").count());
    apply(&e, "crush", Location::Global, false);
    assert_eq!(fs::read_to_string(&config).unwrap(), text);
    apply(&e, "crush", Location::Global, true);
    assert_eq!(fs::read_to_string(&config).unwrap(), "option debug true\r\n");
    fs::remove_file(&config).unwrap();
    apply(&e, "crush", Location::Global, false);
    assert!(e.remove_as(&ORIGINAL, "crush", Location::Global, false).unwrap().files.iter().all(|file| file.action == "unchanged"));
    apply(&e, "crush", Location::Global, true);
    assert!(!config.exists());
}

#[test]
fn the_integrations_page_names_every_target() {
    let page = include_str!("../../../site/src/content/docs/reference/integrations.md");
    for id in TARGETS {
        assert!(page.contains(&format!("| `{id}` |")), "{id}");
    }
}

#[test]
fn a_new_rules_file_never_hides_the_users_claude_md() {
    let own = "# My rules\n";
    for id in ["opencode", "kilo", "pi", "amp"] {
        let dir = tempfile::tempdir().unwrap();
        let e = env(&dir);
        let claude = e.project.join("CLAUDE.md");
        write(&claude, own);
        apply(&e, id, Location::Local, false);
        assert!(!e.project.join("AGENTS.md").exists(), "{id}");
        assert!(fs::read_to_string(&claude).unwrap().starts_with(own), "{id}");
        assert!(rules(&e, id, Location::Local).contains("CODEGRAPHV_START"), "{id}");
        apply(&e, id, Location::Local, true);
        assert_eq!(fs::read_to_string(&claude).unwrap(), own, "{id}");
    }
    for id in ["opencode", "kilo"] {
        let dir = tempfile::tempdir().unwrap();
        let e = env(&dir);
        let claude = e.home.join(".claude/CLAUDE.md");
        let agents = e.home.join(format!(".config/{id}/AGENTS.md"));
        write(&claude, own);
        assert!(!e.detected(id, Location::Global), "{id}: another agent's file is no sign of it");
        apply(&e, id, Location::Global, false);
        assert!(!agents.exists(), "{id}");
        assert_eq!(e.instructions_path(id, Location::Global).unwrap(), claude, "{id}");
        apply(&e, id, Location::Global, true);
        assert_eq!(fs::read_to_string(&claude).unwrap(), own, "{id}");
    }
}

#[test]
fn a_rules_file_an_earlier_install_made_stops_hiding_claude_md() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let agents = e.home.join(".config/opencode/AGENTS.md");
    let claude = e.home.join(".claude/CLAUDE.md");
    apply(&e, "opencode", Location::Global, false);
    assert!(agents.is_file());
    write(&claude, "# My rules\n");
    let result = apply(&e, "opencode", Location::Global, false);
    assert!(result.files.iter().any(|file| file.path == agents && file.action == "removed"), "{result:?}");
    assert!(!agents.exists());
    assert!(rules(&e, "opencode", Location::Global).starts_with("# My rules\n"));

    write(&agents, "# opencode only\n");
    apply(&e, "opencode", Location::Global, false);
    assert!(rules(&e, "opencode", Location::Global).starts_with("# opencode only\n"));
    apply(&e, "opencode", Location::Global, true);
    assert_eq!(fs::read_to_string(&agents).unwrap(), "# opencode only\n");
    assert_eq!(fs::read_to_string(&claude).unwrap(), "# My rules\n");
}

#[test]
fn a_shared_claude_md_keeps_the_block_while_another_agent_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let e = env(&dir);
    let claude = e.home.join(".claude/CLAUDE.md");
    write(&claude, "# My rules\n");
    apply(&e, "claude", Location::Global, false);
    apply(&e, "opencode", Location::Global, false);
    apply(&e, "claude", Location::Global, true);
    assert!(rules(&e, "opencode", Location::Global).contains("CODEGRAPHV_START"));
    apply(&e, "opencode", Location::Global, true);
    assert_eq!(fs::read_to_string(&claude).unwrap(), "# My rules\n");
}
