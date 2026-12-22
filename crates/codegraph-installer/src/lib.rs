//! Agent configuration without a JavaScript runtime. All paths and environment
//! overrides are injected so callers and tests never need to mutate a real home.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
mod crushrc;
mod dsh;
mod edit;
pub mod upgrade;
mod markers;
mod transaction;
use transaction::read;
pub mod original;
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const TARGETS: &[&str] = &[
    "claude",
    "cursor",
    "codex",
    "opencode",
    "hermes",
    "gemini",
    "antigravity",
    "kiro",
    "copilot-vscode",
    "copilot-cli",
    "copilot-jetbrains",
    "bob",
    "droid",
    "windsurf",
    "qwen",
    "dsh",
    "grok",
    "kimi",
    "qoder",
    "pi",
    "devin",
    "zed",
    "cline",
    "kilo",
    "amp",
    "goose",
    "crush",
];
pub const INSTRUCTIONS: &str = include_str!("assets/instructions.md");
/// Pi's hooks extension, bundled so `install -t pi` writes it beside the MCP entry. The
/// binary path is a token until install time: the shipped file never carries the path of
/// the machine that built codegraphV.
pub const PI_HOOKS_EXTENSION: &str = include_str!("assets/codegraphv-hooks.ts");
/// First line of a managed extension: the only thing that marks a file as the installer's.
/// A file without it is the user's and is never overwritten or removed.
pub const PI_HOOKS_MARKER: &str = "// Installed by codegraphV install -t pi (managed file).";
/// The install-time token in [`PI_HOOKS_EXTENSION`] replaced with the installing binary.
const PI_HOOKS_BIN_TOKEN: &str = "__CODEGRAPHV_BIN__";
/// The names one product writes into agent configuration, so removing it touches only its own
/// entries: codegraphV's ([`CODEGRAPHV`]) or the original codegraph's ([`original::ORIGINAL`]).
#[derive(Debug, Clone, Copy)]
pub struct Brand {
    /// The MCP server key (`mcpServers.<server>`, `[mcp_servers.<server>]`, ...).
    pub server: &'static str,
    /// Its default tool permission entry; entries starting with `permission_prefix` are this product's.
    pub permission: &'static str,
    pub permission_prefix: &'static str,
    /// Its program name: a prompt hook running `<path>/<binary>[.exe|.cmd] prompt-hook` is its.
    pub binary: &'static str,
    /// Other prompt-hook command spellings this product has written.
    pub hook_forms: &'static [&'static str],
    /// The markers fencing its block in an instructions file.
    pub start: &'static str,
    pub end: &'static str,
}
pub const CODEGRAPHV: Brand = Brand {
    server: "codegraphV",
    permission: "mcp__codegraphV__codegraphV_explore",
    permission_prefix: "mcp__codegraphV__",
    binary: "codegraphV",
    hook_forms: &[PROMPT_HOOK_COMMAND],
    start: "<!-- CODEGRAPHV_START -->",
    end: "<!-- CODEGRAPHV_END -->",
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    Global,
    Local,
}
#[derive(Debug, Clone)]
pub struct Environment {
    pub home: PathBuf,
    pub project: PathBuf,
    pub executable: String,
    pub vars: HashMap<String, String>,
}
impl Environment {
    pub fn current() -> Result<Self> {
        Ok(Self {
            home: codegraph_types::paths::home_dir().ok_or("Cannot find home directory")?,
            project: std::env::current_dir()?,
            executable: std::env::current_exe()?.to_string_lossy().into_owned(),
            vars: std::env::vars().collect(),
        })
    }
    fn env(&self, key: &str, fallback: PathBuf) -> PathBuf {
        self.vars
            .get(key)
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or(fallback)
    }
    fn base(&self, loc: Location, dir: &str) -> PathBuf {
        if loc == Location::Local {
            self.project.join(dir)
        } else {
            self.home.join(dir)
        }
    }
    fn xdg(&self) -> PathBuf {
        self.env("XDG_CONFIG_HOME", self.home.join(".config"))
    }
    /// The folder an agent's `*_HOME`-style variable names, or `fallback` when it is unset or
    /// blank. A leading `~` is the home and a relative path is taken from the project, so the
    /// installer writes where the agent reads (upstream `configDirFromEnv`).
    fn home_var(&self, key: &str, fallback: PathBuf) -> PathBuf {
        let Some(value) = self.vars.get(key).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            return fallback;
        };
        if value == "~" {
            return self.home.clone();
        }
        if let Some(rest) = value.strip_prefix("~/").or_else(|| value.strip_prefix("~\\")) {
            return self.home.join(rest);
        }
        self.project.join(value)
    }
    fn agent_home(&self, loc: Location, key: &str, global: &str, local: &str) -> PathBuf {
        if loc == Location::Local {
            self.project.join(local)
        } else {
            self.home_var(key, self.home.join(global))
        }
    }
    /// The per-user folder for program settings: `%APPDATA%` on Windows, `~/.config` elsewhere, macOS included.
    fn roaming(&self) -> PathBuf {
        if cfg!(windows) { self.env("APPDATA", self.home.join("AppData/Roaming")) } else { self.xdg() }
    }
    /// The first of `names` that is a file in `dir`, or the first name. @param dir: a folder. @param names: file names.
    fn existing_or_first(dir: &Path, names: &[&str]) -> PathBuf {
        let name = names.iter().find(|name| dir.join(name).is_file()).unwrap_or(&names[0]);
        dir.join(name)
    }
    /// An agent's configuration folder: its presence is how `auto` detects the agent, and its files live in it.
    /// @param id: target id. @param loc: install location.
    fn agent_dir(&self, id: &str, loc: Location) -> Option<PathBuf> {
        Some(match id {
            "bob" => self.base(loc, ".bob"),
            "droid" => self.base(loc, ".factory"),
            "windsurf" => self.home.join(".codeium/windsurf"),
            "qwen" => self.agent_home(loc, "QWEN_HOME", ".qwen", ".qwen"),
            "grok" => self.agent_home(loc, "GROK_HOME", ".grok", ".grok"),
            "kimi" => self.agent_home(loc, "KIMI_CODE_HOME", ".kimi-code", ".kimi-code"),
            "qoder" => self.agent_home(loc, "QODER_CONFIG_DIR", ".qoder", ".qoder"),
            "pi" => self.agent_home(loc, "PI_CODING_AGENT_DIR", ".pi/agent", ".pi"),
            "dsh" => self.home_var("DSH_HOME", self.home.join(".dsh")),
            "devin" if loc == Location::Global => self.roaming().join("devin"),
            "devin" => self.project.join(".devin"),
            "zed" => self.roaming().join(if cfg!(windows) { "Zed" } else { "zed" }),
            "cline" => self.env("CLINE_DIR", self.home.join(".cline")),
            "kilo" if loc == Location::Global => self.xdg().join("kilo"),
            "kilo" => self.project.join(".kilo"),
            "amp" if loc == Location::Global => self.xdg().join("amp"),
            "amp" => self.project.join(".amp"),
            "goose" if cfg!(windows) => self.roaming().join("Block/goose/config"),
            "goose" => self.xdg().join("goose"),
            "crush" if loc == Location::Global => self.xdg().join("crush"),
            _ => return None,
        })
    }
    /// The dsh profiles' own patch files that exist.
    fn dsh_profile_patches(&self) -> Vec<PathBuf> {
        let Some(home) = self.agent_dir("dsh", Location::Global) else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(home.join("profiles")) else { return Vec::new() };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path().join(dsh::PATCH_FILE))
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        files
    }
    fn profile(&self, loc: Location, key: &str, dir: &str) -> PathBuf {
        if loc == Location::Local {
            self.project.join(dir)
        } else {
            self.env(key, self.home.join(dir))
        }
    }
    /// Whether the agent has a file of this kind the installer can write. @param id: target id. @param loc: install location.
    pub fn supports(&self, id: &str, loc: Location) -> bool {
        loc == Location::Global
            || !matches!(
                id,
                "hermes" | "antigravity" | "copilot-cli" | "copilot-jetbrains" | "windsurf" | "dsh" | "zed" | "cline" | "goose"
            )
    }
    /// The file the MCP server entry goes in. @param id: target id. @param loc: install location.
    pub fn config_path(&self, id: &str, loc: Location) -> Result<PathBuf> {
        Ok(match id {
            "claude" => {
                if loc == Location::Local {
                    self.project.join(".mcp.json")
                } else if self
                    .vars
                    .get("CLAUDE_CONFIG_DIR")
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    self.profile(loc, "CLAUDE_CONFIG_DIR", ".claude")
                        .join(".claude.json")
                } else {
                    self.home.join(".claude.json")
                }
            }
            "cursor" => self.base(loc, ".cursor").join("mcp.json"),
            "codex" => self
                .profile(loc, "CODEX_HOME", ".codex")
                .join("config.toml"),
            "opencode" => {
                let base = if loc == Location::Local {
                    self.project.clone()
                } else {
                    self.xdg().join("opencode")
                };
                let jsonc = base.join("opencode.jsonc");
                if jsonc.exists() || !base.join("opencode.json").exists() {
                    jsonc
                } else {
                    base.join("opencode.json")
                }
            }
            "hermes" => self
                .env("HERMES_HOME", self.home.join(".hermes"))
                .join("config.yaml"),
            "gemini" => self.base(loc, ".gemini").join("settings.json"),
            "antigravity" => {
                let config = self.home.join(".gemini/config");
                if config.join(".migrated").exists() || config.join("mcp_config.json").exists() {
                    config.join("mcp_config.json")
                } else {
                    self.home.join(".gemini/antigravity/mcp_config.json")
                }
            }
            "kiro" => self.base(loc, ".kiro").join("settings/mcp.json"),
            "copilot-cli" => self
                .env("COPILOT_HOME", self.home.join(".copilot"))
                .join("mcp-config.json"),
            "copilot-vscode" => {
                if loc == Location::Local {
                    self.project.join(".vscode/mcp.json")
                } else {
                    let base = if cfg!(windows) {
                        self.env("APPDATA", self.home.join("AppData/Roaming"))
                            .join("Code/User")
                    } else if cfg!(target_os = "macos") {
                        self.home.join("Library/Application Support/Code/User")
                    } else {
                        self.xdg().join("Code/User")
                    };
                    base.join("mcp.json")
                }
            }
            "copilot-jetbrains" => {
                let base = if self
                    .vars
                    .get("XDG_CONFIG_HOME")
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    self.xdg()
                } else if cfg!(windows) {
                    self.env("LOCALAPPDATA", self.home.join("AppData/Local"))
                } else {
                    self.xdg()
                };
                base.join("github-copilot/intellij/mcp.json")
            }
            "bob" => {
                let dir = self.agent_dir(id, loc).unwrap();
                if loc == Location::Local {
                    dir.join("mcp.json")
                } else {
                    // Bob's earlier settings file stays in use until the current one exists.
                    let current = dir.join("settings/mcp.json");
                    let earlier = dir.join("settings/mcp_settings.json");
                    if !current.exists() && earlier.exists() { earlier } else { current }
                }
            }
            "droid" | "kimi" | "pi" => self.agent_dir(id, loc).unwrap().join("mcp.json"),
            "windsurf" | "devin" => self.agent_dir(id, loc).unwrap().join("mcp_config.json"),
            "zed" => self.agent_dir(id, loc).unwrap().join("settings.json"),
            "cline" => {
                let data = self.env("CLINE_DATA_DIR", self.agent_dir(id, loc).unwrap().join("data"));
                self.env("CLINE_MCP_SETTINGS_PATH", data.join("settings/cline_mcp_settings.json"))
            }
            "kilo" => {
                let names = ["kilo.jsonc", "kilo.json"];
                let root = Self::existing_or_first(&self.project, &names);
                if loc == Location::Local && root.is_file() { root } else { Self::existing_or_first(&self.agent_dir(id, loc).unwrap(), &names) }
            }
            "amp" => Self::existing_or_first(&self.agent_dir(id, loc).unwrap(), &["settings.json", "settings.jsonc"]),
            "goose" => self.agent_dir(id, loc).unwrap().join("config.yaml"),
            "crush" if loc == Location::Global => self.agent_dir(id, loc).unwrap().join("crushrc"),
            "crush" => Self::existing_or_first(&self.project, &[".crushrc", "crushrc"]),
            "qwen" => self.agent_dir(id, loc).unwrap().join("settings.json"),
            "grok" => self.agent_dir(id, loc).unwrap().join("config.toml"),
            "qoder" => self.agent_dir(id, loc).unwrap().join(if loc == Location::Local { "settings.local.json" } else { "settings.json" }),
            "dsh" => self.agent_dir(id, loc).unwrap().join(dsh::PATCH_FILE),
            _ => {
                return Err(
                    format!("Unknown target: {id}. Available: {}", TARGETS.join(", ")).into(),
                )
            }
        })
    }
    /// The file this target's instructions block goes in, which the agent reads.
    /// @param id: target id. @param loc: install location.
    pub fn instructions_path(&self, id: &str, loc: Location) -> Option<PathBuf> {
        match id {
            "opencode" | "kilo" | "amp" | "pi" => {
                let files = self.instruction_files(id, loc);
                let theirs = files.iter().find(|file| file.is_file() && !(loc == Location::Global && is_only_block(file)));
                theirs.or(files.iter().find(|file| file.ends_with("AGENTS.md"))).cloned()
            }
            "claude" if loc == Location::Local
                && !self.project.join("CLAUDE.md").exists()
                && !self.project.join(".claude/CLAUDE.md").exists() => Some(self.project.join("AGENTS.md")),
            "claude" => Some(
                self.profile(loc, "CLAUDE_CONFIG_DIR", ".claude")
                    .join("CLAUDE.md"),
            ),
            "codex" => Some(if loc == Location::Local {
                self.project.join("AGENTS.md")
            } else {
                self.profile(loc, "CODEX_HOME", ".codex").join("AGENTS.md")
            }),
            "gemini" => Some(if loc == Location::Local {
                self.project.join("GEMINI.md")
            } else {
                self.home.join(".gemini/GEMINI.md")
            }),
            "droid" | "kimi" => Some(if loc == Location::Local {
                self.project.join("AGENTS.md")
            } else {
                self.agent_dir(id, loc)?.join("AGENTS.md")
            }),
            "qwen" => Some(if loc == Location::Local {
                self.project.join("QWEN.md")
            } else {
                self.agent_dir(id, loc)?.join("QWEN.md")
            }),
            "grok" => Some(self.agent_dir(id, loc)?.join("rules/codegraphV.md")),
            "cline" => Some(self.agent_dir(id, loc)?.join("rules/codegraphV.md")),
            "goose" => Some(self.agent_dir(id, loc)?.join(".goosehints")),
            "crush" if loc == Location::Global => Some(self.agent_dir(id, loc)?.join("CRUSH.md")),
            "zed" => Some(self.agent_dir(id, loc)?.join("AGENTS.md")),
            "devin" | "crush" => Some(if loc == Location::Local {
                self.project.join("AGENTS.md")
            } else {
                self.agent_dir(id, loc)?.join("AGENTS.md")
            }),
            "dsh" => Some(self.agent_dir(id, loc)?.join("AGENTS.md")),
            _ => None,
        }
    }
    /// The server entry in the shape the agent documents. @param id: target id. @param loc: install location.
    pub fn entry(&self, id: &str, loc: Location) -> Value {
        let mut args = vec!["serve".to_owned(), "--mcp".to_owned()];
        if id == "cursor" || loc == Location::Local && id == "copilot-vscode" {
            args.push("--path".into());
            args.push(if loc == Location::Global {
                "${workspaceFolder}".into()
            } else {
                self.project.to_string_lossy().into_owned()
            });
        }
        if id == "opencode" {
            let mut command = vec![self.executable.clone()];
            command.extend(args);
            return json!({"type":"local","command":command,"disabled":false,"codemode":false});
        }
        if id == "kilo" {
            let command: Vec<String> = std::iter::once(self.executable.clone()).chain(args).collect();
            return json!({"type":"local","command":command,"enabled":true});
        }
        let mut entry = json!({"type":"stdio","command":self.executable,"args":args});
        // Agents whose documented stdio entry is a bare `{ command, args }`.
        if matches!(id, "antigravity" | "bob" | "windsurf" | "qwen" | "kimi" | "qoder" | "pi" | "devin" | "zed" | "cline" | "amp" | "goose" | "crush") {
            entry.as_object_mut().unwrap().remove("type");
        }
        if id == "pi" {
            entry["exposure"] = json!("direct");
        }
        if id == "claude" {
            entry["alwaysLoad"] = json!(true);
        }
        if id == "qwen" {
            entry["alwaysLoadTools"] = json!(true);
        }
        if id == "kimi" {
            entry["deferred"] = json!(false);
        }
        if id == "copilot-cli" {
            entry["tools"] = json!(["*"]);
            entry["deferTools"] = json!("never");
        }
        entry
    }
    /// @param id: target id. @param loc: install location.
    pub fn print_config(&self, id: &str, loc: Location) -> Result<String> {
        let entry = self.entry(id, loc);
        self.config_path(id, loc)?;
        if id == "grok" {
            return edit::toml("", CODEGRAPHV.server, Some(&entry));
        }
        if id == "codex" {
            let toml = edit::toml("", CODEGRAPHV.server, Some(&entry))?;
            let hook = json!({"hooks": {"UserPromptSubmit": [{"hooks": [codex_hook_entry(&self.executable)]}]}});
            let hooks = self.codex_hooks_path(loc);
            return Ok(format!("{toml}\n# Optional prompt hook: add to {}, then review it in Codex with /hooks.\n{}\n", hooks.display(), serde_json::to_string_pretty(&hook)?));
        }
        if id == "dsh" {
            return Ok(dsh::render_entry(CODEGRAPHV.server, &self.executable, &mcp_args(&entry)).join("\n") + "\n");
        }
        if id == "hermes" {
            return edit::yaml("", &edit::HERMES, CODEGRAPHV.server, Some(&entry));
        }
        if id == "goose" {
            return edit::yaml("", &edit::GOOSE, &goose_key(&CODEGRAPHV), Some(&entry));
        }
        if id == "crush" {
            return Ok(crushrc::install("", &self.executable, &mcp_args(&entry)).unwrap_or_default());
        }
        let mut object = json!({});
        let mut node = &mut object;
        for key in config_keys(id, CODEGRAPHV.server) {
            node = &mut node[key];
        }
        *node = entry;
        Ok(serde_json::to_string_pretty(&object)?)
    }
    /// Whether the client looks installed here: its config or instructions file is there, or the folder it keeps one in. The home and project folders are no sign of any client, nor is Claude's CLAUDE.md of opencode, which falls back to it.
    /// @param id: target id. @param loc: install location.
    pub fn detected(&self, id: &str, loc: Location) -> bool {
        if let Some(dir) = self.agent_dir(id, loc) {
            return self.supports(id, loc) && dir.exists();
        }
        let evidence = |p: PathBuf| p.exists() || p.parent().is_some_and(|dir| dir != self.home && dir != self.project && dir.exists());
        let rules = if id == "opencode" { self.instruction_files(id, loc).into_iter().next() } else { self.instructions_path(id, loc) };
        self.config_path(id, loc).is_ok_and(evidence) || rules.is_some_and(evidence)
    }
    /// @param id: target id. @param loc: install location.
    pub fn configured(&self, id: &str, loc: Location) -> bool {
        self.configured_as(&CODEGRAPHV, id, loc) || self.claude_hooks_configured(id, loc) || self.codex_hook_configured(id, loc)
    }
    /// @param loc: install location.
    fn codex_hooks_path(&self, loc: Location) -> PathBuf {
        self.profile(loc, "CODEX_HOME", ".codex").join("hooks.json")
    }
    /// @param id: target id. @param loc: install location.
    fn codex_hook_configured(&self, id: &str, loc: Location) -> bool {
        if id != "codex" || (loc == Location::Local && self.project_is_home()) { return false; }
        let Ok(text) = std::fs::read_to_string(self.codex_hooks_path(loc)) else { return false };
        parse_codex_hooks(&text).is_some_and(|data| codex_hook_present(&CODEGRAPHV, &data))
    }
    /// Claude keeps its two hooks in `settings.json`, not in the MCP file `config_path` names, so a setup that opted out of (or never had) the MCP entry is still configured: without this, `install --refresh` — which `upgrade` runs — skips the target and leaves an older hook entry, its matcher and its spelling in place forever.
    /// @param id: the target's id; @param loc: global or project settings.
    fn claude_hooks_configured(&self, id: &str, loc: Location) -> bool {
        if id != "claude" || (loc == Location::Local && self.project_is_home()) {
            return false;
        }
        let path = self.profile(loc, "CLAUDE_CONFIG_DIR", ".claude").join("settings.json");
        let Ok(Some(data)) = std::fs::read_to_string(path)
            .map(|text| jsonc_parser::parse_to_serde_value(&text, &Default::default()).ok().flatten())
        else {
            return false;
        };
        let hooks = data.get("hooks");
        has_hook(&CODEGRAPHV, hooks, &PROMPT_HOOK) || has_hook(&CODEGRAPHV, hooks, &GUARD_HOOK)
    }
    /// What `brand` has in Claude Code's settings.json at `loc`: (its tool permission, its
    /// prompt hook). An unreadable file has neither.
    pub fn claude_settings_as(&self, brand: &Brand, loc: Location) -> (bool, bool) {
        let path = self.profile(loc, "CLAUDE_CONFIG_DIR", ".claude").join("settings.json");
        let Ok(Some(data)) = std::fs::read_to_string(path)
            .map(|text| jsonc_parser::parse_to_serde_value(&text, &Default::default()).ok().flatten())
        else {
            return (false, false);
        };
        let permission = data["permissions"]["allow"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v.as_str().is_some_and(|s| s.starts_with(brand.permission_prefix))));
        let hook = has_hook(brand, data.get("hooks"), &PROMPT_HOOK);
        (permission, hook)
    }
    /// Whether the project folder is the home folder, where a local setup's files are the global
    /// ones and its instructions file is the user's own `~/AGENTS.md` (upstream #3234).
    pub fn project_is_home(&self) -> bool {
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        canonical(&self.project) == canonical(&self.home)
    }
    /// Whether `brand`'s MCP server entry is in `id`'s config file.
    /// @param brand: the product. @param id: target id. @param loc: install location.
    pub fn configured_as(&self, brand: &Brand, id: &str, loc: Location) -> bool {
        if loc == Location::Local && self.project_is_home() {
            return false;
        }
        let Ok(path) = self.config_path(id, loc) else {
            return false;
        };
        if id == "dsh" {
            return std::iter::once(path)
                .chain(self.dsh_profile_patches())
                .any(|p| std::fs::read_to_string(p).is_ok_and(|t| dsh::has_server(&t, brand.server)));
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            return false;
        };
        if id == "codex" || id == "grok" {
            return text
                .parse::<toml_edit::DocumentMut>()
                .ok()
                .is_some_and(|d| {
                    d.get("mcp_servers")
                        .and_then(|m| m.get(brand.server))
                        .is_some()
                });
        }
        if id == "hermes" {
            return edit::yaml_configured(&text, &edit::HERMES, brand.server);
        }
        if id == "goose" {
            return edit::yaml_configured(&text, &edit::GOOSE, &goose_key(brand));
        }
        if id == "crush" {
            return crushrc::has_server(&text, brand);
        }
        let Ok(Some(mut data)) = jsonc_parser::parse_to_serde_value(&text, &Default::default())
        else {
            return false;
        };
        for key in config_keys(id, brand.server) {
            data = data[key].take();
        }
        !data.is_null()
    }
    pub fn resolve_targets(&self, flag: &str, loc: Location) -> Result<Vec<String>> {
        let targets: Vec<String> = match flag {
            "all" => TARGETS.iter().map(|s| s.to_string()).collect(),
            "none" => vec![],
            // Only the clients that are there: none found configures nothing.
            "auto" => TARGETS
                .iter()
                .filter(|id| self.supports(id, loc) && self.detected(id, loc))
                .map(|id| id.to_string())
                .collect(),
            _ => flag
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        for id in &targets {
            if !TARGETS.contains(&id.as_str()) {
                return Err(
                    format!("Unknown target: {id}. Available: {}", TARGETS.join(", ")).into(),
                );
            }
        }
        Ok(targets)
    }
    pub fn apply(
        &self,
        id: &str,
        loc: Location,
        options: InstallOptions,
        remove: bool,
    ) -> Result<WriteResult> {
        Ok(self.apply_many(&[(id.to_owned(), options)], loc, remove)?.remove(0).1)
    }
    /// Plan and commit every target as one transaction: a write failure restores all of them.
    pub fn apply_many(
        &self,
        requests: &[(String, InstallOptions)],
        loc: Location,
        remove: bool,
    ) -> Result<Vec<(String, WriteResult)>> {
        self.apply_many_as(&CODEGRAPHV, requests, loc, remove)
    }
    /// Remove everything `brand` wrote for `id` (its server entry, permission, prompt hook and
    /// instructions block), leaving every other product's entries alone.
    pub fn remove_as(&self, brand: &Brand, id: &str, loc: Location, dry_run: bool) -> Result<WriteResult> {
        Ok(self.remove_many_as(brand, &[id.to_owned()], loc, dry_run)?.remove(0).1)
    }
    pub fn remove_many_as(&self, brand: &Brand, ids: &[String], loc: Location, dry_run: bool) -> Result<Vec<(String, WriteResult)>> {
        let requests: Vec<_> = ids.iter().map(|id| (id.clone(), InstallOptions { dry_run, ..InstallOptions::default() })).collect();
        self.apply_many_as(brand, &requests, loc, true)
    }
    fn apply_many_as(
        &self,
        brand: &Brand,
        requests: &[(String, InstallOptions)],
        loc: Location,
        remove: bool,
    ) -> Result<Vec<(String, WriteResult)>> {
        // Nothing to write (a refresh with nothing configured) is not refused.
        if loc == Location::Local && !requests.is_empty() && self.project_is_home() {
            return Err(format!(
                "{} is your home folder: a local setup there would write the global agent settings and your own ~/AGENTS.md. Run this from a project folder, or use --location global.",
                self.project.display()
            )
            .into());
        }
        let dry_run = requests.iter().any(|(_, options)| options.dry_run);
        // Recovery writes, so a dry run must not trigger it.
        let recovery = if dry_run { Vec::new() } else { transaction::recover(&self.home)? };
        let mut merged: Vec<transaction::PlannedFile> = Vec::new();
        let mut index: HashMap<PathBuf, usize> = HashMap::new();
        let mut results: Vec<(String, WriteResult)> = Vec::new();
        let batch: Vec<String> = requests.iter().map(|(id, _)| id.clone()).collect();
        for (id, options) in requests {
            let (mut notes, files) = self.plan_as(brand, id, loc, *options, remove, &batch)?;
            if id == "codex" && loc == Location::Local && !remove {
                notes.push("Codex applies project configuration only after the project is trusted.".into());
            }
            let mut result = WriteResult { files: Vec::new(), notes };
            for file in files {
                if let Some(&at) = index.get(&file.path) {
                    if merged[at].after != file.after {
                        return Err(format!(
                            "Two integrations would write different content to {}; nothing was written. Configure them separately.",
                            file.path.display()
                        ).into());
                    }
                    // A later target observes the file as the earlier one leaves it.
                    result.files.push(FileChange { path: file.path, action: "unchanged".into() });
                } else {
                    index.insert(file.path.clone(), merged.len());
                    let action = action_for(&file, remove);
                    result.files.push(FileChange { path: file.path.clone(), action: action.into() });
                    merged.push(file);
                }
            }
            results.push((id.clone(), result));
        }
        let mut notes = transaction::commit(&self.home, &merged, dry_run)?;
        if let Some((_, first)) = results.first_mut() {
            first.notes.extend(recovery);
            first.notes.append(&mut notes);
        }
        Ok(results)
    }
    /// @param brand: product brand. @param id: target id. @param loc: location. @param options: choices. @param remove: removal. @param batch: batch ids.
    /// Codex refresh (prompt_hook None) never adds, removes or rewrites its hook entry.
    fn plan_as(
        &self,
        brand: &Brand,
        id: &str,
        loc: Location,
        options: InstallOptions,
        remove: bool,
        batch: &[String],
    ) -> Result<(Vec<String>, Vec<transaction::PlannedFile>)> {
        // Only codegraphV is ever installed; another brand is only removed.
        let remove = remove || brand.server != CODEGRAPHV.server;
        if !self.supports(id, loc) {
            return Ok((
                vec![format!("{id} supports global configuration only; use --location global.")],
                vec![],
            ));
        }
        let file = self.config_path(id, loc)?;
        let existed = file.exists();
        let before = read(&file)?;
        let entry = self.entry(id, loc);
        let value = (!remove).then_some(&entry);
        let mut notes = if remove { Vec::new() } else { self.install_notes(id, loc, &file) };
        let mut extra = Vec::new();
        let after = match id {
            "codex" | "grok" => without_blank(edit::toml(&before, brand.server, value)?, &before),
            "hermes" => without_blank(edit::yaml(&before, &edit::HERMES, brand.server, value)?, &before),
            "goose" => without_blank(edit::yaml(&before, &edit::GOOSE, &goose_key(brand), value)?, &before),
            "crush" if remove => crushrc::remove(&before, brand),
            "crush" => Some(crushrc::install(&before, &self.executable, &mcp_args(&entry)).unwrap_or_else(|| {
                notes.insert(0, format!("Left your own `mcp add codegraphV` line in {} as it is.", file.display()));
                before.clone()
            })),
            "dsh" if remove => {
                for profile in self.dsh_profile_patches() {
                    let text = read(&profile)?;
                    let (after, note) = dsh::remove(&text, &profile, brand.server, false);
                    notes.extend(note);
                    if after.as_deref() != Some(text.as_str()) {
                        extra.push(planned_file(profile, true, text, after));
                    }
                }
                let (after, note) = dsh::remove(&before, &file, brand.server, true);
                notes.extend(note);
                after
            }
            "dsh" => {
                let elsewhere = if dsh::has_server(&before, brand.server) {
                    None
                } else {
                    self.dsh_profile_patches().into_iter().find(|p| read(p).is_ok_and(|t| dsh::has_server(&t, brand.server)))
                };
                match elsewhere {
                    Some(profile) => {
                        notes.insert(0, format!(
                            "Left the CodeGraphV entry in {} as you wrote it: a second one in {} would fail to load. Move it there to use CodeGraphV in every profile.",
                            profile.display(), file.display()
                        ));
                        Some(before.clone())
                    }
                    None => Some(dsh::install(&before, &file, brand.server, &self.executable, &mcp_args(&entry))?),
                }
            }
            _ => {
                // opencode: drop a pre-#1698 `mcp.<server>` entry either way.
                let legacy = if id == "opencode" {
                    edit::json(&before, &["mcp", brand.server], None)?
                } else if id == "qwen" {
                    qwen_allow_rule(&before, brand, remove, options)?
                } else {
                    before.clone()
                };
                match value {
                    Some(value) => {
                        let keys = config_keys(id, brand.server);
                        let data = jsonc_parser::parse_to_serde_value(if legacy.trim().is_empty() { "{}" } else { &legacy }, &Default::default())?.unwrap_or(json!({}));
                        let mut existing = &data;
                        for key in &keys { existing = &existing[*key]; }
                        if !existing.is_null() && !existing.is_object() {
                            return Err("Managed MCP entry must be an object; nothing was changed.".into());
                        }
                        let mut merged = legacy.clone();
                        for (key, val) in value.as_object().unwrap() {
                            // Refresh launch wiring, retaining per-server user preferences.
                            if matches!(key.as_str(), "command" | "args") || existing.get(key).is_none() {
                                let mut path = keys.clone();
                                path.push(key);
                                merged = edit::json(&merged, &path, Some(val))?;
                            }
                        }
                        Some(merged)
                    },
                    None => remove_json(&before, &legacy, &config_keys(id, brand.server))?,
                }
            }
        };
        let codex_hooks = (id == "codex").then(|| (file.clone(), toml_hooks_state(brand, &before)));
        // `None` deletes the file: uninstall left nothing in it.
        let mut planned = vec![planned_file(file, existed, before, after)];
        planned.append(&mut extra);
        // Installation writes one primary path. Removal also looks where an earlier install
        // wrote before the user created a file that shadows it (A34/A35).
        let instruction_paths: Vec<PathBuf> = if remove {
            self.instruction_files(id, loc)
        } else {
            let primary = self.instructions_path(id, loc);
            for file in self.instruction_files(id, loc).into_iter().take_while(|file| Some(file) != primary.as_ref()) {
                if file.is_file() && is_only_block(&file) {
                    let before = read(&file)?;
                    planned.push(planned_file(file, true, before, None));
                }
            }
            primary.into_iter().collect()
        };
        for file in instruction_paths {
            let existed = file.exists();
            let before = read(&file)?;
            if remove {
                // Only files that name this product's markers can be edited, so an unrelated
                // malformed example elsewhere never blocks an uninstall.
                if !before.contains(brand.start) && !before.contains(brand.end) {
                    continue;
                }
                let shared = TARGETS.iter().any(|other| *other != id
                    && !batch.iter().any(|removed| removed == other)
                    && self.supports(other, loc)
                    && self.instructions_path(other, loc).as_ref() == Some(&file)
                    && self.configured_as(brand, other, loc));
                if shared {
                    continue;
                }
                markers::validate(&before, brand.start, brand.end)?;
                let Some(after) = markers::strip_preserving(&before, brand.start, brand.end) else {
                    continue;
                };
                planned.push(planned_file(file, existed, before, after));
            } else {
                markers::validate(&before, brand.start, brand.end)?;
                let existing = existed.then_some(before.as_str());
                let after = markers::upsert_preserving(existing, INSTRUCTIONS, brand.start, brand.end);
                planned.push(transaction::PlannedFile { path: file, before: existed.then_some(before), after: Some(after) });
            }
        }
        // Pi's hooks are always installed with the MCP entry: the extension is
        // advisory-only (it never blocks a tool), so there is no flag to turn it off.
        // An extension the installer did not write is the user's: it is kept and the
        // conflict is reported, never silently overwritten.
        if id == "pi" && brand.server == CODEGRAPHV.server {
            if let Some(path) = self.pi_hooks_path(loc) {
                let existed = path.exists();
                let before = read(&path)?;
                if remove {
                    // Only a file this installer wrote is removed; a user's own extension
                    // with this name stays exactly as it was.
                    if existed && Self::pi_hooks_owned(&before) {
                        planned.push(planned_file(path, existed, before, None));
                    }
                } else if !existed {
                    let content = self.pi_hooks_content();
                    planned.push(planned_file(path, existed, before, Some(content)));
                } else if Self::pi_hooks_owned(&before) {
                    // Ours: refresh only the binary line, so a user's tweak elsewhere in
                    // the file survives a reinstall or a move of the binary.
                    let line = self.pi_hooks_bin_line();
                    let has_bin = split_lines_keep_ends(&before).iter().any(|(content, _)| {
                        content.trim_end_matches('\r').starts_with("const BIN = ")
                    });
                    let after = if has_bin {
                        // Content and terminator are handled separately: the binary
                        // line is matched on its content ignoring a trailing `\r`,
                        // while every line keeps its own original ending, so a CRLF
                        // file stays CRLF and an LF tweak stays LF. Nothing is
                        // normalised to one ending for the whole file.
                        let mut rebuilt = String::new();
                        for (content, eol) in split_lines_keep_ends(&before) {
                            let stripped = content.trim_end_matches('\r');
                            if stripped.starts_with("const BIN = ") && stripped != line {
                                rebuilt.push_str(&line);
                            } else {
                                rebuilt.push_str(content);
                            }
                            rebuilt.push_str(eol);
                        }
                        Some(rebuilt)
                    } else {
                        notes.push(format!(
                            "Left {} unchanged: it is marked as installed by codegraphV but has no binary line to refresh. Delete it to reinstall Pi hooks.",
                            path.display()
                        ));
                        None
                    };
                    if let Some(after) = after {
                        planned.push(planned_file(path, existed, before, Some(after)));
                    }
                } else {
                    notes.push(format!(
                        "Found an existing {} that codegraphV did not install; left it untouched. Move it aside (or delete it) to let `install -t pi` manage Pi hooks.",
                        path.display()
                    ));
                }
            }
        }
        if id == "claude" {
            let settings = self
                .profile(loc, "CLAUDE_CONFIG_DIR", ".claude")
                .join("settings.json");
            let existed = settings.exists();
            let before = read(&settings)?;
            let parse = |text: &str| -> Result<Value> {
                Ok(jsonc_parser::parse_to_serde_value(if text.trim().is_empty() { "{}" } else { text }, &Default::default())?
                    .unwrap_or(json!({})))
            };
            // Permissions, then the prompt hook, applied in turn to the same file.
            let mut after: Option<String> = Some(before.clone());
            validate_claude_settings(&parse(&before)?)?;
            if !before.is_empty() || (!remove && !options.preserve_permissions && options.auto_allow) {
                let data = parse(&before)?;
                let mut allow = data["permissions"]["allow"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let prior = allow.clone();
                if remove || !options.preserve_permissions {
                    allow.retain(|v| !v.as_str().is_some_and(|s| s.starts_with(brand.permission_prefix)));
                    if !remove && options.auto_allow {
                        allow.push(json!(brand.permission));
                    }
                } else {
                    let legacy = format!("{}*", brand.permission_prefix);
                    if allow.iter().any(|v| v.as_str() == Some(legacy.as_str())) {
                        let mut narrowed: Vec<Value> = Vec::new();
                        for entry in allow {
                            let entry = if entry.as_str() == Some(legacy.as_str()) { json!(brand.permission) } else { entry };
                            if entry.as_str() != Some(brand.permission) || !narrowed.contains(&entry) {
                                narrowed.push(entry);
                            }
                        }
                        allow = narrowed;
                    }
                }
                if allow != prior {
                    after = if allow.is_empty() {
                        remove_json(&before, &before, &["permissions", "allow"])?
                    } else {
                        Some(edit::json(&before, &["permissions", "allow"], Some(&json!(allow)))?)
                    };
                }
            }
            let hook_choice = if remove { Some(false) } else { options.prompt_hook };
            if let Some(text) = after.clone() {
                let data = parse(&text)?;
                let current = data.get("hooks");
                // None (a refresh) keeps whatever is there.
                let command = prompt_hook_command(&self.executable);
                let next = match hook_choice {
                    Some(on) => command_hooks(brand, current, &PROMPT_HOOK, on, &command),
                    // A refresh keeps the choice, but brings an existing hook to today's spelling.
                    None if has_hook(brand, current, &PROMPT_HOOK) => command_hooks(brand, current, &PROMPT_HOOK, true, &command),
                    None => current.cloned(),
                };
                // The search-first guard is on wherever codegraphV is configured globally, a
                // refresh included, so an upgrade brings it; `CODEGRAPHV_GUARD=0` switches it
                // off. A project's settings, often committed, never get its per-machine path.
                let next = if remove || brand.binary == CODEGRAPHV.binary {
                    command_hooks(brand, next.as_ref(), &GUARD_HOOK, !remove && loc == Location::Global, &command)
                } else {
                    next
                };
                if next.as_ref() != current {
                    after = match next {
                        Some(hooks) => Some(edit::json(&text, &["hooks"], Some(&hooks))?),
                        None => remove_json(&before, &text, &["hooks"])?,
                    };
                }
            }
            if after.as_ref() != Some(&before) {
                planned.push(planned_file(settings, existed, before, after));
            }
            if loc == Location::Local {
                let file = self.project.join(".claude.json");
                let existed = file.exists();
                let before = read(&file)?;
                if !before.is_empty() {
                    let after = remove_json(&before, &before, &["mcpServers", brand.server])?;
                    planned.push(planned_file(file, existed, before, after));
                }
            }
        }
        if id == "codex" {
            let choice = if remove { Some(false) } else { options.prompt_hook };
            if let Some(on) = choice {
                let path = self.codex_hooks_path(loc);
                let existed = path.exists();
                let hook_before = read(&path)?;
                if on && !existed {
                    let (config_file, hooks_state) = codex_hooks.expect("codex hooks state");
                    match hooks_state {
                        TomlHooks::Ours => {}
                        TomlHooks::Others => notes.push(format!("The prompt hook was not added: {} declares this layer's hooks, and Codex warns when a hooks.json sits beside them. Add the entry there by hand (see `codegraphV install --print-config codex`), then review it in Codex with /hooks.", config_file.display())),
                        TomlHooks::None => {
                            let data = json!({"hooks": {"UserPromptSubmit": [{"hooks": [codex_hook_entry(&self.executable)]}]}});
                            planned.push(planned_file(path, existed, hook_before, Some(serde_json::to_string_pretty(&data)? + "\n")));
                            notes.push("Codex runs a new hook only once you have reviewed it. Open Codex, type /hooks and trust the CodeGraphV prompt hook; until then Codex skips it.".into());
                        }
                    }
                } else if existed {
                    match parse_codex_hooks(&hook_before) {
                        None => notes.push(format!("The prompt hook was not changed: {} is not a hooks file CodeGraphV can read, so it was left as it is.", path.display())),
                        Some(data) if on && codex_hook_present(brand, &data) => {}
                        Some(mut data) => {
                            if on {
                                let groups = data["hooks"]["UserPromptSubmit"].as_array_mut().map(|g| { g.push(json!({"hooks": [codex_hook_entry(&self.executable)]})); });
                                if groups.is_none() {
                                    if !data["hooks"].is_object() { data["hooks"] = json!({}); }
                                    data["hooks"]["UserPromptSubmit"] = json!([{"hooks": [codex_hook_entry(&self.executable)]}]);
                                }
                                planned.push(planned_file(path, existed, hook_before.clone(), Some(edit::json(&hook_before, &["hooks"], Some(&data["hooks"]))?)));
                                notes.push("Codex runs a new hook only once you have reviewed it. Open Codex, type /hooks and trust the CodeGraphV prompt hook; until then Codex skips it.".into());
                            } else if codex_hook_present(brand, &data) {
                                let next = codex_hooks_without(brand, &data);
                                let after = match next {
                                    Some(hooks) => Some(edit::json(&hook_before, &["hooks"], Some(&hooks))?),
                                    None => remove_json(&hook_before, &hook_before, &["hooks"])?,
                                };
                                planned.push(planned_file(path, existed, hook_before, after));
                            }
                        }
                    }
                }
            }
        }
        if id == "antigravity" && remove {
            for suffix in [
                ".gemini/config/mcp_config.json",
                ".gemini/antigravity/mcp_config.json",
            ] {
                let path = self.home.join(suffix);
                if !planned.iter().any(|p| p.path == path) {
                    let existed = path.exists();
                    let before = read(&path)?;
                    if !before.is_empty() {
                        let after = remove_json(&before, &before, &["mcpServers", brand.server])?;
                        planned.push(planned_file(path, existed, before, after));
                    }
                }
            }
        }
        Ok((notes, planned))
    }
    /// What a person should know after installing. @param id: target id. @param loc: install location. @param file: the config file.
    fn install_notes(&self, id: &str, loc: Location, file: &Path) -> Vec<String> {
        let local = loc == Location::Local;
        let shown = file.display();
        let (always, trusted): (&str, Option<String>) = match id {
            "droid" => ("", local.then(|| format!("Droid shares {shown} with your team: it is meant to be committed."))),
            "windsurf" => ("Restart Windsurf, or refresh its MCP list, to load CodeGraphV.", None),
            "qwen" => ("Restart any running Qwen Code session to pick up the MCP server.", None),
            "dsh" => ("Start a new dsh session to pick up the MCP server, after a restart if dsh-hmr is off.", None),
            "grok" => ("Start a new Grok session, or press r in /mcps, to pick up the MCP server.", local.then(|| format!("Grok applies {shown} only in a trusted folder: run /hooks-trust there, or start grok with --trust."))),
            "kimi" => ("Start a new Kimi Code session: a server added mid-session only joins later ones.", local.then(|| format!("Kimi Code runs {shown} only in a trusted folder: trust this folder when Kimi Code asks."))),
            "qoder" => ("This sets up the Qoder CLI. In the Qoder IDE, add the server under Settings > MCP.", local.then(|| format!("Qoder loads {shown} only in a trusted folder."))),
            "devin" => ("Start a new Devin session to pick up the MCP server.", None),
            "zed" => ("Zed starts the server when it reads its settings: check for a green dot under Settings > AI > MCP Servers.", None),
            "cline" => ("This sets up the Cline CLI. In an editor, add the server under MCP Servers > Configure.", None),
            "kilo" => ("Start a new Kilo session to pick up the MCP server.", None),
            "amp" => ("Start a new Amp session to pick up the MCP server.", local.then(|| "Amp runs a project's server only after `amp mcp approve codegraphV`.".into())),
            "goose" => ("Start a new goose session to pick up the extension.", None),
            "crush" => ("Restart Crush to pick up the MCP server.", None),
            "pi" => ("Run /reload in Pi, or restart it, to pick up the MCP server.", local.then(|| format!("Pi reads {shown} only after you trust this project."))),
            _ => ("", None),
        };
        (!always.is_empty()).then(|| always.to_owned()).into_iter().chain(trusted).collect()
    }
    /// Every path this target may have written its instructions block to: which one it uses depends on the files the user has at the time (A34/A35).
    /// For opencode, Kilo, Amp and Pi, in the order they look: each reads only the first file there is. @param id: target id. @param loc: install location.
    fn instruction_files(&self, id: &str, loc: Location) -> Vec<PathBuf> {
        let claude = || self.home.join(".claude/CLAUDE.md");
        match (id, loc) {
            ("opencode", Location::Global) => vec![self.xdg().join("opencode/AGENTS.md"), claude()],
            ("kilo", Location::Global) => vec![self.xdg().join("kilo/AGENTS.md"), claude()],
            ("opencode" | "kilo", Location::Local) => ["AGENTS.md", "CLAUDE.md"].map(|name| self.project.join(name)).into(),
            ("amp", Location::Local) => ["AGENTS.md", "AGENT.md", "CLAUDE.md"].map(|name| self.project.join(name)).into(),
            ("amp" | "pi", _) => {
                let dir = if loc == Location::Global { self.agent_dir(id, loc).unwrap() } else { self.project.clone() };
                let names: &[&str] = if id == "amp" { &["AGENTS.md"] } else { &["AGENTS.override.md", "AGENTS.md", "CLAUDE.md"] };
                names.iter().map(|name| dir.join(name)).collect()
            }
            ("claude", Location::Local) => {
                let mut files = vec![self.project.join("AGENTS.md")];
                files.extend(self.instructions_path(id, loc));
                files.sort();
                files.dedup();
                files
            }
            _ => self.instructions_path(id, loc).into_iter().collect(),
        }
    }
    /// Ownership is the marker on the first line only: a user's file that merely quotes
    /// the marker further down stays the user's, never refreshed or removed.
    fn pi_hooks_owned(before: &str) -> bool {
        split_lines_keep_ends(before)
            .first()
            .is_some_and(|(content, _)| content.trim_end_matches('\r') == PI_HOOKS_MARKER)
    }
    /// Where Pi auto-discovers extensions (`~/.pi/agent/extensions/` globally,
    /// `.pi/extensions/` in a trusted project): docs.pi.dev/latest/extensions.
    fn pi_hooks_path(&self, loc: Location) -> Option<PathBuf> {
        self.agent_dir("pi", loc).map(|dir| dir.join("extensions/codegraphv-hooks.ts"))
    }
    /// The bundled extension with the installing binary in place of its token, escaped
    /// for the TypeScript string literal that holds it.
    fn pi_hooks_content(&self) -> String {
        PI_HOOKS_EXTENSION.replace(PI_HOOKS_BIN_TOKEN, &ts_string_escape(&self.executable))
    }
    /// The `const BIN = ...` line [`Self::pi_hooks_content`] writes, for refreshing a
    /// managed extension in place without touching anything else in it.
    fn pi_hooks_bin_line(&self) -> String {
        format!(
            "const BIN = process.env.CODEGRAPHV_BIN ?? \"{}\";",
            ts_string_escape(&self.executable)
        )
    }
}
/// Whether `file` holds nothing but the instructions block the installer wrote: such an AGENTS.md hides the CLAUDE.md its user has written since.
/// @param file: a rules file.
fn is_only_block(file: &Path) -> bool {
    read(file).is_ok_and(|text| markers::strip_preserving(&text, CODEGRAPHV.start, CODEGRAPHV.end) == Some(None))
}
/// @param file: a planned change. @param remove: an uninstall.
fn action_for(file: &transaction::PlannedFile, remove: bool) -> &'static str {
    if file.after == file.before {
        if file.before.is_some() { "unchanged" } else { "not-found" }
    } else if remove || file.after.is_none() {
        "removed"
    } else if file.before.is_some() {
        "updated"
    } else {
        "created"
    }
}
/// One line of a text file split into its content and its own terminator
/// (`"\r\n"`, `"\n"`, or `""` for a final line with no newline). Keeping the
/// two apart lets a refresh match a line's content while ignoring a trailing
/// `\r`, yet rebuild the file with every line's original ending intact —
/// never normalised to one ending for the whole file.
fn split_lines_keep_ends(text: &str) -> Vec<(&str, &str)> {
    text.split_inclusive('\n')
        .map(|piece| {
            if let Some(content) = piece.strip_suffix("\r\n") {
                (content, "\r\n")
            } else if let Some(content) = piece.strip_suffix('\n') {
                (content, "\n")
            } else {
                (piece, "")
            }
        })
        .collect()
}
/// A missing file whose planned result is empty stays missing: removal of an entry that was
/// never there must not create an empty config file.
fn planned_file(path: PathBuf, existed: bool, before: String, after: Option<String>) -> transaction::PlannedFile {
    let after = if !existed && after.as_deref().is_some_and(str::is_empty) { None } else { after };
    transaction::PlannedFile { path, before: existed.then_some(before), after }
}
/// A path inside a TypeScript double-quoted string literal: backslashes (Windows paths)
/// and quotes are escaped, so the installed extension round-trips byte-identical.
fn ts_string_escape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out
}
/// The launch arguments of an MCP entry.
/// goose keys an extension by its name in lower case. @param brand: whose extension it is.
fn goose_key(brand: &Brand) -> String {
    brand.server.to_ascii_lowercase()
}
/// `after`, or `None` when an edit left nothing in a file that had something, which deletes it.
/// @param after: the edited text. @param before: the text it was.
fn without_blank(after: String, before: &str) -> Option<String> {
    (!after.trim().is_empty() || before.trim().is_empty()).then_some(after)
}
fn mcp_args(entry: &Value) -> Vec<String> {
    entry["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect()
}
/// @param text — Qwen settings; @param brand — product whose grant is managed; @param remove — uninstall.
/// @param options — auto-allow and refresh-preserve choices; @returns settings with only the explore grant.
fn qwen_allow_rule(text: &str, brand: &Brand, remove: bool, options: InstallOptions) -> Result<String> {
    let data = jsonc_parser::parse_to_serde_value(if text.trim().is_empty() { "{}" } else { text }, &Default::default())?
        .unwrap_or(json!({}));
    let permissions = data.get("permissions");
    if permissions.is_some_and(|p| !p.is_object())
        || permissions.and_then(|p| p.get("allow")).is_some_and(|a| !a.is_array())
    {
        return Ok(text.to_owned());
    }
    let prior: Vec<Value> = permissions
        .and_then(|p| p.get("allow"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let legacy = format!("mcp__{}", brand.server);
    let mut rules: Vec<Value> = Vec::new();
    if remove || (!options.preserve_permissions && !options.auto_allow) {
        rules = prior.iter().filter(|r| r.as_str() != Some(brand.permission) && r.as_str() != Some(legacy.as_str())).cloned().collect();
    } else if options.preserve_permissions {
        if !prior.iter().any(|r| r.as_str() == Some(legacy.as_str())) {
            return Ok(text.to_owned());
        }
        for entry in &prior {
            let entry = if entry.as_str() == Some(legacy.as_str()) { json!(brand.permission) } else { entry.clone() };
            if entry.as_str() != Some(brand.permission) || !rules.contains(&entry) {
                rules.push(entry);
            }
        }
    } else if prior.iter().any(|r| r.as_str() == Some(brand.permission))
        && !prior.iter().any(|r| r.as_str() == Some(legacy.as_str()))
    {
        return Ok(text.to_owned());
    } else {
        rules = prior.iter().filter(|r| r.as_str() != Some(brand.permission) && r.as_str() != Some(legacy.as_str())).cloned().collect();
        rules.push(json!(brand.permission));
    }
    if rules == prior {
        return Ok(text.to_owned());
    }
    if !rules.is_empty() {
        return edit::json(text, &["permissions", "allow"], Some(&Value::Array(rules)));
    }
    let only_allow = permissions.and_then(Value::as_object).is_some_and(|p| p.len() == 1);
    let path: &[&str] = if only_allow { &["permissions"] } else { &["permissions", "allow"] };
    edit::json(text, path, None)
}
/// Where the server entry sits in a JSON config. @param id: target id. @param server: the server's name.
fn config_keys<'a>(id: &str, server: &'a str) -> Vec<&'a str> {
    match id {
        "opencode" => vec!["mcp", "servers", server],
        "kilo" => vec!["mcp", server],
        "zed" => vec!["context_servers", server],
        "amp" => vec!["amp.mcpServers", server],
        "copilot-vscode" | "copilot-jetbrains" => vec!["servers", server],
        _ => vec!["mcpServers", server],
    }
}
#[derive(Debug, Clone, Copy)]
pub struct InstallOptions {
    pub auto_allow: bool,
    /// Refresh preserves the user's allow choices, narrowing only this product's old broad grant.
    pub preserve_permissions: bool,
    /// Front-load `UserPromptSubmit` hook (Claude, Codex): Some(true) writes, Some(false) strips
    /// (an opt-out round-trips), None leaves whatever is there (a refresh).
    pub prompt_hook: Option<bool>,
    /// Report what would change (the same actions) and write nothing.
    pub dry_run: bool,
}
impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            auto_allow: true,
            preserve_permissions: false,
            prompt_hook: None,
            dry_run: false,
        }
    }
}

/// The hook command earlier builds wrote: found through PATH, which the agent may not have
/// (BUG-95). Still recognized, and replaced by [`prompt_hook_command`].
pub const PROMPT_HOOK_COMMAND: &str = "codegraphV prompt-hook";

/// Executable for Claude's direct-exec hook form; paired with an explicit argument vector.
/// Requires a host supporting command hooks with `args` (current Claude hook contract).
pub fn prompt_hook_command(executable: &str) -> String {
    executable.to_owned()
}

/// One of codegraphV's Claude command hooks: the event it runs on, its one argument, and the
/// group fields written with it.
struct HookSpec {
    event: &'static str,
    arg: &'static str,
    matcher: Option<&'static str>,
    timeout: Option<u64>,
}
/// The front-load hook: injects context into structural prompts.
const PROMPT_HOOK: HookSpec = HookSpec { event: "UserPromptSubmit", arg: "prompt-hook", matcher: None, timeout: None };
/// The tools the search-first guard inspects: search, listing, the shells, codegraphV's own
/// tools (which record what the session asked), and the file edits that could remove the guard
/// from Claude's settings. A tool outside this matcher is never seen by the guard.
pub const GUARD_MATCHER: &str = "^(Grep|Glob|Bash|PowerShell|Edit|Write|MultiEdit|NotebookEdit|mcp__codegraphV__.*)$";
/// The search-first guard (`guard-hook`): adds a one-line hint to a search for indexed symbols
/// until codegraphV was asked. It never denies; 10 s bounds a hung run.
const GUARD_HOOK: HookSpec = HookSpec { event: "PreToolUse", arg: "guard-hook", matcher: Some(GUARD_MATCHER), timeout: Some(10) };

fn is_hook(brand: &Brand, hook: &Value, spec: &HookSpec) -> bool {
    if hook["type"] != "command" { return false; }
    if hook.get("args").is_some() {
        if hook["args"] != json!([spec.arg]) { return false; }
        let Some(program) = hook["command"].as_str() else { return false; };
        let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
        return name.eq_ignore_ascii_case(brand.binary)
            || name.eq_ignore_ascii_case(&format!("{}.exe", brand.binary));
    }
    is_hook_command(brand, &hook["command"], spec.arg)
}

fn validate_claude_settings(data: &Value) -> Result<()> {
    if !data.is_object() { return Err("Claude settings must be an object".into()); }
    if let Some(permissions) = data.get("permissions") {
        if !permissions.is_object() || permissions.get("allow").is_some_and(|v| !v.is_array()) {
            return Err("Malformed Claude permissions; nothing was changed".into());
        }
    }
    if let Some(hooks) = data.get("hooks") {
        let events = hooks.as_object().ok_or("Claude hooks must be an object; nothing was changed")?;
        for groups in events.values() {
            let groups = groups.as_array().ok_or("Claude hook event must be an array; nothing was changed")?;
            for group in groups {
                if !group.is_object() || !group.get("hooks").is_some_and(Value::is_array) {
                    return Err("Malformed Claude hook group; nothing was changed".into());
                }
            }
        }
    }
    Ok(())
}

/// @param brand: hook owner. @param command: command value. @param arg: hook argument.
fn is_hook_command(brand: &Brand, command: &Value, arg: &str) -> bool {
    let Some(command) = command.as_str() else { return false };
    if arg == PROMPT_HOOK.arg && brand.hook_forms.iter().any(|f| command.trim() == *f) {
        return true;
    }
    // `"<dir>/<binary>[.exe]" prompt-hook` or `<dir>/<binary> prompt-hook`.
    let command = command.trim();
    let owned;
    let (program, rest) = match command.strip_prefix('\'') {
        Some(_) => {
            let mut program = String::new();
            let mut rest = command;
            while let Some(quoted) = rest.strip_prefix('\'') {
                let Some((segment, tail)) = quoted.split_once('\'') else { return false };
                program.push_str(segment);
                rest = tail;
                if let Some(escaped) = rest.strip_prefix("\\'") { program.push('\''); rest = escaped; }
            }
            owned = program;
            (owned.as_str(), rest)
        }
        None => match command.strip_prefix('"') {
            Some(quoted) => match quoted.split_once('"') {
                Some(split) => split,
                None => return false,
            },
        None => {
            let split = command.split_once(char::is_whitespace).unwrap_or((command, ""));
            if split.0.contains([';', '&', '|', '<', '>', '$', '`', '(', ')']) { return false; }
                split
            },
        },
    };
    if rest.trim() != arg {
        return false;
    }
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let lower = name.to_ascii_lowercase();
    let stem = if lower.ends_with(".exe") || lower.ends_with(".cmd") { &name[..name.len() - 4] } else { name };
    stem.eq_ignore_ascii_case(brand.binary)
}

fn has_hook(brand: &Brand, hooks: Option<&Value>, spec: &HookSpec) -> bool {
    hooks.and_then(Value::as_object).is_some_and(|events| {
        events.values().filter_map(Value::as_array).flatten().any(|group| {
            group["hooks"].as_array().is_some_and(|hs| hs.iter().any(|h| is_hook(brand, h, spec)))
        })
    })
}

/// True when `hook` is codegraphV's search guard, in any spelling the installer writes or
/// rewrites. The guard itself asks this to tell whether an edit to Claude's settings would
/// remove it.
pub fn is_guard_hook(hook: &Value) -> bool {
    is_hook(&CODEGRAPHV, hook, &GUARD_HOOK)
}

/// `settings.hooks` with `brand`'s `spec` hook written (`on`) or removed; None = drop `hooks`.
/// Unchanged input comes back equal, so the caller writes nothing.
/// `command` is what the hook runs; an older spelling of `brand`'s hook is rewritten in place.
fn command_hooks(brand: &Brand, hooks: Option<&Value>, spec: &HookSpec, on: bool, command: &str) -> Option<Value> {
    if on {
        let mut hooks = hooks.filter(|h| h.is_object()).cloned().unwrap_or_else(|| json!({}));
        if !hooks[spec.event].is_array() {
            hooks[spec.event] = json!([]);
        }
        let groups = hooks[spec.event].as_array_mut().unwrap();
        let mut already = false;
        for hook in groups.iter_mut().filter_map(|g| g.get_mut("hooks").and_then(Value::as_array_mut)).flatten() {
            if is_hook(brand, hook, spec) {
                already = true;
                if hook["command"] != command {
                    hook["command"] = json!(command);
                }
                hook["args"] = json!([spec.arg]);
            }
        }
        // The group fields are ours too: a matcher that no longer covers a tool, or a timeout,
        // only reaches an existing install when they are rewritten in place.
        if already {
            if let Some(matcher) = spec.matcher {
                for group in groups.iter_mut().filter(|g| {
                    g["hooks"].as_array().is_some_and(|hs| hs.iter().any(|h| is_hook(brand, h, spec)))
                }) {
                    if group.get("matcher").is_some_and(|m| m != matcher) {
                        group["matcher"] = json!(matcher);
                    }
                }
            }
        }
        if !already {
            let mut hook = json!({"type": "command", "command": command, "args": [spec.arg]});
            if let Some(timeout) = spec.timeout {
                hook["timeout"] = json!(timeout);
            }
            let mut group = serde_json::Map::new();
            if let Some(matcher) = spec.matcher {
                group.insert("matcher".into(), json!(matcher));
            }
            group.insert("hooks".into(), json!([hook]));
            groups.push(Value::Object(group));
        }
        return Some(hooks);
    }
    let original = hooks?;
    let mut hooks = original.clone();
    let Some(events) = hooks.as_object_mut() else { return Some(hooks) };
    let mut removed = false;
    events.retain(|_, groups| {
        let Some(groups) = groups.as_array_mut() else { return true; };
        let was_empty = groups.is_empty();
        groups.retain_mut(|group| {
            let mut changed = false;
            if let Some(hs) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = hs.len();
                hs.retain(|h| !is_hook(brand, h, spec));
                changed = hs.len() != before;
                removed |= changed;
            }
            // An emptied group goes, unless it carries settings beyond the matcher we wrote.
            !changed || !group["hooks"].as_array().is_some_and(|hs| hs.is_empty())
                || group.as_object().is_some_and(|g| g.keys().any(|k| k != "hooks" && k != "matcher"))
        });
        was_empty || !groups.is_empty()
    });
    if !removed {
        return Some(original.clone());
    }
    (!events.is_empty()).then_some(hooks)
}
/// @param executable: installing binary path.
fn codex_hook_entry(executable: &str) -> Value {
    let windows = if executable.to_ascii_lowercase().ends_with(".exe") || executable.to_ascii_lowercase().ends_with(".cmd") { executable.to_owned() } else { format!("{executable}.cmd") };
    json!({"type": "command", "command": format!("'{}' prompt-hook", executable.replace('\'', "'\\''")), "commandWindows": format!("\"{windows}\" prompt-hook"), "timeout": 60, "statusMessage": "Checking CodeGraphV", "additionalContextLimit": 10000})
}
/// @param text: hooks.json content.
fn parse_codex_hooks(text: &str) -> Option<Value> {
    if text.trim().is_empty() { return Some(json!({})); }
    let data: Value = serde_json::from_str(text).ok()?;
    if !data.is_object() { return None; }
    if data.get("hooks").is_some_and(|h| !h.is_object()) { return None; }
    if data["hooks"].get("UserPromptSubmit").is_some_and(|g| !g.is_array()) { return None; }
    Some(data)
}
/// @param brand: hook owner. @param hook: one handler.
fn is_codex_hook(brand: &Brand, hook: &Value) -> bool {
    hook["type"] == "command" && (is_hook_command(brand, &hook["command"], PROMPT_HOOK.arg) || is_hook_command(brand, &hook["commandWindows"], PROMPT_HOOK.arg))
}
/// @param brand: hook owner. @param data: parsed hooks.json.
fn codex_hook_present(brand: &Brand, data: &Value) -> bool {
    data["hooks"]["UserPromptSubmit"].as_array().is_some_and(|groups| groups.iter().any(|g| g["hooks"].as_array().is_some_and(|hs| hs.iter().any(|h| is_codex_hook(brand, h)))))
}
/// @param brand: hook owner. @param data: parsed hooks.json.
fn codex_hooks_without(brand: &Brand, data: &Value) -> Option<Value> {
    let mut hooks = data["hooks"].clone();
    let events = hooks.as_object_mut()?;
    if let Some(groups) = events.get_mut("UserPromptSubmit").and_then(Value::as_array_mut) {
        groups.retain_mut(|group| {
            let Some(hs) = group.get_mut("hooks").and_then(Value::as_array_mut) else { return true };
            let before = hs.len();
            hs.retain(|h| !is_codex_hook(brand, h));
            hs.len() == before || !hs.is_empty() || group.as_object().is_some_and(|g| g.keys().any(|k| k != "hooks" && k != "matcher"))
        });
        if groups.is_empty() { events.remove("UserPromptSubmit"); }
    }
    (!events.is_empty()).then_some(hooks)
}
enum TomlHooks { None, Ours, Others }
/// @param brand: hook owner. @param text: config.toml content.
fn toml_hooks_state(brand: &Brand, text: &str) -> TomlHooks {
    let mut table = String::new();
    let mut declared = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        if line.starts_with('[') {
            table = line.trim_matches(['[', ']', ' ']).replace(['"', '\'', ' '], "");
            if table.starts_with("hooks.") && &table["hooks.".len()..] != "state" && !table["hooks.".len()..].starts_with("state.") { declared = true; }
            continue;
        }
        let Some(key) = line.split('=').next().map(|k| k.trim().replace(['"', '\''], "")) else { continue };
        if table == "hooks" && key != "state" && !key.starts_with("state.") { declared = true; }
        if table.is_empty() && (key == "hooks" || (key.starts_with("hooks.") && &key["hooks.".len()..] != "state" && !key["hooks.".len()..].starts_with("state."))) { declared = true; }
    }
    if !declared { return TomlHooks::None; }
    let ours = brand.hook_forms.iter().any(|f| text.contains(f)) || text.lines().any(|l| l.contains(brand.binary) && l.contains("prompt-hook"));
    if ours { TomlHooks::Ours } else { TomlHooks::Others }
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct WriteResult {
    pub files: Vec<FileChange>,
    pub notes: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct FileChange {
    pub path: PathBuf,
    pub action: String,
}
/// `text` (`original` after earlier edits) without the value at `path` and without the
/// objects that removal leaves empty; `None` when the document is then empty.
fn remove_json(original: &str, text: &str, path: &[&str]) -> Result<Option<String>> {
    let parse = |t: &str| -> Result<Value> {
        Ok(jsonc_parser::parse_to_serde_value(t, &Default::default())?.unwrap_or(Value::Null))
    };
    let mut out = edit::json(text, path, None)?;
    for depth in (1..path.len()).rev() {
        let parsed = parse(&out)?;
        let parent = path[..depth].iter().fold(&parsed, |v, k| &v[k]);
        if !parent.as_object().is_some_and(|o| o.is_empty()) {
            break;
        }
        out = edit::json(&out, &path[..depth], None)?;
    }
    let empty = !out.trim().is_empty() && parse(&out)?.as_object().is_some_and(|o| o.is_empty());
    Ok(if out != original && empty { None } else { Some(out) })
}
