use codegraph_core::{
    directory::{is_initialized, resolve_server_root},
    utils::{sensitive_directory_refusal, validate_project_path},
    CodeGraph, OpenOptions, WatchOptions,
};
use codegraph_types::{nodepath, NodeKind};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

pub const TOOLS_JSON: &str = include_str!("assets/tools.json");
pub const INSTRUCTIONS: &str = include_str!("assets/server_instructions.md");
pub const NO_INDEX_INSTRUCTIONS: &str = include_str!("assets/server_instructions_no_root_index.md");

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    pub content: Vec<Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    /// The symbol asked about is not in the index. Never sent over MCP, where
    /// a miss is guidance, not an error; the CLI exits 1 on it.
    #[serde(skip)]
    pub not_found: bool,
}
impl ToolResult {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![json!({"type":"text","text":text.into()})],
            is_error: false,
            not_found: false,
        }
    }
    /// A success-shaped answer that the symbol asked about is not indexed.
    pub fn not_found(text: impl Into<String>) -> Self {
        Self {
            not_found: true,
            ..Self::text(text)
        }
    }
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(text)
        }
    }
    pub fn message(&self) -> String {
        self.content
            .iter()
            .filter_map(|v| v["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Whether this session answers in the exact v2 grammar
/// (`CODEGRAPHV_MCP_EXACT=1`/`true`). Read per call from the serving
/// process environment; exact sessions stay in-process, never proxied
/// through the shared daemon, so one client's profile cannot leak into
/// another client's session.
pub fn mcp_exact() -> bool {
    matches!(
        std::env::var("CODEGRAPHV_MCP_EXACT").as_deref(),
        Ok("1") | Ok("true")
    )
}

/// @param require_project - inject a compact `projectPath` property into every tool schema.
/// @returns the advertised MCP tool definitions.
pub fn tool_definitions(require_project: bool) -> Vec<Value> {
    let mut definitions: Vec<Value> =
        serde_json::from_str(TOOLS_JSON).expect("bundled tool definitions");
    let raw = std::env::var("CODEGRAPHV_MCP_TOOLS").unwrap_or_default();
    let selected: Vec<_> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_prefix("codegraphV_").unwrap_or(s))
        .collect();
    definitions.retain(|t| {
        let name = t["name"].as_str().unwrap().trim_start_matches("codegraphV_");
        // Every tool by default (owner 2026-12-11, real-usage report 0.0.14, findings 10/11/16);
        // `CODEGRAPHV_MCP_TOOLS=explore,…` narrows the list.
        if raw.trim().is_empty() {
            true
        } else {
            selected.is_empty() || selected.contains(&name)
        }
    });
    if require_project {
        for definition in &mut definitions {
            let schema = &mut definition["inputSchema"];
            if !schema["properties"].is_object() {
                schema["properties"] = json!({});
            }
            if schema["properties"].get("projectPath").is_none() {
                schema["properties"]["projectPath"] = json!({});
            }
            let required: Vec<String> = schema["required"]
                .as_array()
                .map(|values| {
                    values
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(properties) = schema["properties"].as_object_mut() {
                for (name, property) in properties {
                    let compact_type = name != "line"
                        && (name == "offset"
                            || matches!(property["type"].as_str(), Some("number" | "boolean" | "string")));
                    if compact_type && !required.contains(name) {
                        if let Some(property) = property.as_object_mut() {
                            property.remove("type");
                            property.remove("minimum");
                        }
                    }
                }
            }
        }
    }
    definitions
}

pub struct ToolHandler {
    pub default_path: Option<String>,
    pub watch: bool,
    /// Reconcile a project with the files on disk when it opens (the MCP server's catch-up).
    /// Off for the one-shot CLI commands, which answer from the index as it is, like the
    /// TypeScript CLI: a full sync before every query cost most of its time (BUG-99).
    pub catch_up: bool,
    /// Open every project read-only, for the one-shot CLI commands: migrations, bulk-load repair
    /// and WAL maintenance stay with the writer, so a command never disturbs a full index that is
    /// running (upstream 475e56b2). Such a handler neither watches nor catches up.
    pub read_only: bool,
    pub(crate) projects: IndexMap<String, CodeGraph>,
    /// When each open project last answered a call.
    pub(crate) used_at: HashMap<String, Instant>,
    /// How long a project other than the default one may go unused before it is released; `None`
    /// never releases.
    pub idle_timeout: Option<Duration>,
    pub(crate) shown: std::collections::HashMap<String, std::collections::HashSet<u32>>,
    pub(crate) cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// Project roots this session has already been told were indexed by an older engine
    /// (upstream 737ee961). Per session, never swapped with the daemon's project pool: one
    /// daemon serves many clients and each is warned once.
    index_version_warned: std::collections::HashSet<String>,
}

/// Starts the one-time warning for a project indexed by an older extraction engine.
pub const INDEX_VERSION_WARNING_PREFIX: &str =
    "⚠ This project's CodeGraphV index predates the running extraction engine.";

/// The warning for an index whose build stamp is `build`, worded as the user's decision.
pub fn index_version_warning(build: &codegraph_core::codegraph::IndexBuildInfo) -> String {
    let extraction = build.extraction_version.map_or_else(|| "unknown".to_string(), |v| v.to_string());
    let built = match build.version.as_deref().filter(|v| !v.is_empty()) {
        Some(v) => format!("CodeGraphV v{} (extraction {extraction})", v.trim_start_matches('v')),
        None => format!("an earlier CodeGraphV version (extraction {extraction})"),
    };
    format!(
        "{INDEX_VERSION_WARNING_PREFIX} It was built with {built}; the running engine is CodeGraphV v{} (extraction {}). Answers can miss symbols and relationships this engine adds. Indexing is the user's decision: they can run `codegraphV index` in the project to rebuild it.",
        env!("CARGO_PKG_VERSION"),
        codegraph_core::codegraph::EXTRACTION_VERSION
    )
}

/// How long an explicit-`projectPath` project may go unused before the handler releases it
/// (#2087). Releasing frees its SQLite handle, its watcher and the writer lock it may hold, which
/// otherwise stay held for the whole session and lock the project's own daemon and `codegraph
/// index` out. The next call reopens it and catches up. `CODEGRAPH_PROJECT_IDLE_TIMEOUT_MS`
/// overrides the 10-minute default; `0` never releases.
pub fn project_idle_timeout() -> Option<Duration> {
    const DEFAULT_MS: u64 = 600_000;
    let ms = match std::env::var("CODEGRAPHV_PROJECT_IDLE_TIMEOUT_MS") {
        Ok(raw) if !raw.is_empty() => match raw.trim().parse::<f64>() {
            Ok(n) if n.is_finite() && n >= 0.0 => n.floor() as u64,
            _ => DEFAULT_MS,
        },
        _ => DEFAULT_MS,
    };
    (ms > 0).then(|| Duration::from_millis(ms))
}
/// @param raw: CODEGRAPHV_WATCH_DEBOUNCE_MS value.
pub fn parse_debounce_env(raw: Option<&str>) -> Option<u64> {
    let n: f64 = raw?.trim().parse().ok()?;
    (n.is_finite() && n.fract() == 0.0 && (100.0..=60000.0).contains(&n)).then_some(n as u64)
}
/// Watch options with the debounce env override (upstream #403); invalid values keep 2000ms.
fn watch_options() -> WatchOptions {
    let mut options = WatchOptions::default();
    if let Some(ms) = parse_debounce_env(std::env::var("CODEGRAPHV_WATCH_DEBOUNCE_MS").ok().as_deref()) {
        eprintln!("[CodeGraphV MCP] File watcher debounce: {ms}ms (CODEGRAPHV_WATCH_DEBOUNCE_MS)");
        options.debounce_ms = ms;
    }
    options
}
/// @param text: tool response. @param path: pending project-relative path.
fn mentions_path(text: &str, path: &str) -> bool {
    /// @param c: candidate delimiter.
    fn delim(c: char) -> bool { c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '*') }
    for (at, _) in text.match_indices(path) {
        if at > 0 && !text[..at].chars().next_back().is_some_and(delim) { continue; }
        let suffix = &text[at + path.len()..];
        if suffix.is_empty() || suffix.chars().next().is_some_and(delim) { return true; }
        let rest = suffix.strip_prefix(':').map(|r| {
            let digits = r.chars().take_while(char::is_ascii_digit).count();
            if digits == 0 { return r; }
            let tail = &r[digits..];
            let tail = tail.strip_prefix(':').map_or(tail, |t| &t[t.chars().take_while(char::is_ascii_digit).count()..]);
            let tail = tail.strip_prefix(['-', '–']).map_or(tail, |t| &t[t.chars().take_while(char::is_ascii_digit).count()..]);
            tail
        });
        if rest.is_some_and(|r| r.is_empty() || r.chars().next().is_some_and(delim)) { return true; }
        if suffix.strip_prefix(['.', ',', ';']).is_some_and(|r| r.is_empty() || r.chars().next().is_some_and(char::is_whitespace)) { return true; }
        if suffix.strip_prefix(':').is_some_and(|r| r.is_empty() || r.chars().next().is_some_and(char::is_whitespace)) { return true; }
    }
    false
}
/// @param text: tool response. @param pending: pending files. @param degraded: degraded reason. @param recovering: watcher recovering.
fn staleness_notice(text: &str, pending: &[codegraph_core::PendingFile], degraded: Option<&str>, recovering: bool) -> Option<(String, String)> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    if recovering {
        return Some(("⚠️ CodeGraphV auto-sync is RECOVERING — file watching restarted, but the full index catch-up has not completed. Read files directly to confirm current content before relying on these results.".into(), String::new()));
    }
    if let Some(reason) = degraded {
        return Some((format!("⚠️ CodeGraphV auto-sync is DISABLED — live file watching stopped, so the index is frozen and any file edited since then is stale here. Read files directly to confirm current content before relying on it.\n  Reason: {reason}"), String::new()));
    }
    if pending.is_empty() { return None; }
    let (referenced, elsewhere): (Vec<_>, Vec<_>) = pending.iter().partition(|p| mentions_path(text, &p.path));
    let banner = if referenced.is_empty() { String::new() } else {
        let lines: Vec<_> = referenced.iter().map(|p| format!("  - {} (edited {}ms ago, {})", p.path, (now - p.last_seen_ms).max(0), if p.indexing { "indexing in progress" } else { "pending sync" })).collect();
        format!("⚠️ Some files referenced below were edited since the last index sync — their codegraphV entries may be stale:\n{}\nFor accurate content of those specific files, Read them directly. The rest of this response is fresh.", lines.join("\n"))
    };
    let footer = if elsewhere.is_empty() { String::new() } else {
        let lines: Vec<_> = elsewhere.iter().take(5).map(|p| format!("  - {} (edited {}ms ago)", p.path, (now - p.last_seen_ms).max(0))).collect();
        let more = if elsewhere.len() > 5 { format!("\n  - …and {} more", elsewhere.len() - 5) } else { String::new() };
        format!("(Note: {} file(s) elsewhere in this project are pending index sync but were not referenced above:\n{}{more})", elsewhere.len(), lines.join("\n"))
    };
    Some((banner, footer))
}
impl ToolHandler {
    pub fn new(default_path: Option<String>, watch: bool) -> Self {
        Self {
            default_path,
            watch,
            catch_up: true,
            read_only: false,
            projects: IndexMap::new(),
            used_at: HashMap::new(),
            idle_timeout: project_idle_timeout(),
            shown: Default::default(),
            cancellation: None,
            index_version_warned: Default::default(),
        }
    }

    /// Whether another live process is rebuilding any project this handler has open.
    pub fn rebuild_in_progress(&self) -> bool {
        self.projects.values().any(CodeGraph::is_rebuild_in_progress)
    }

    /// The open projects' table, swapped with another handler's (the daemon lends its pool to
    /// each client's session for one request).
    pub fn swap_projects(&mut self, other: &mut ToolHandler) {
        std::mem::swap(&mut self.projects, &mut other.projects);
        std::mem::swap(&mut self.used_at, &mut other.used_at);
    }

    /// How many projects are open.
    pub fn open_project_count(&self) -> usize {
        self.projects.len()
    }

    /// The default project's root as the project table keys it, if there is one.
    fn default_key(&self) -> Option<String> {
        let root = self.default_root()?;
        Some(codegraph_types::paths::real_path(Path::new(&root)).map(|p| p.to_string_lossy().into_owned()).unwrap_or(root))
    }

    /// When the next project other than the default one is due for release.
    pub fn next_release_due(&self) -> Option<Instant> {
        let timeout = self.idle_timeout?;
        let default = self.default_key();
        self.projects
            .keys()
            .filter(|root| default.as_deref() != Some(root.as_str()))
            .filter_map(|root| self.used_at.get(root))
            .min()
            .map(|used| *used + timeout)
    }

    /// Close every project other than the default one whose idle deadline has passed at `now`,
    /// each on its own deadline. Returns the roots released.
    pub fn release_idle(&mut self, now: Instant) -> Vec<String> {
        let Some(timeout) = self.idle_timeout else { return Vec::new() };
        let default = self.default_key();
        let due: Vec<String> = self
            .projects
            .keys()
            .filter(|root| default.as_deref() != Some(root.as_str()))
            .filter(|root| self.used_at.get(*root).is_some_and(|used| *used + timeout <= now))
            .cloned()
            .collect();
        for root in &due {
            if let Some(cg) = self.projects.shift_remove(root) {
                cg.close();
            }
            self.used_at.remove(root);
        }
        due
    }
    pub fn default_root(&self) -> Option<String> {
        self.default_path
            .as_deref()
            .and_then(|p| resolve_server_root(p, true).root)
    }
    pub fn list_tools(&self) -> Vec<Value> {
        tool_definitions(self.default_root().is_none())
    }
    pub fn reset_session(&mut self) {
        self.shown.clear();
    }
    /// @param name: tool name. @param args: tool arguments.
    pub fn call(&mut self, name: &str, args: &Value) -> ToolResult {
        if !args.is_object() {
            return ToolResult::text("Tool arguments must be an object.");
        }
        let explicit = match args.get("projectPath") {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.as_str()),
            Some(Value::Null) | None => None,
            _ => return ToolResult::text("projectPath must be a non-empty string."),
        };
        let input = explicit
            .or(self.default_path.as_deref())
            .map(str::to_string)
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
        let input = nodepath::resolve(&[&input]);
        // Upstream #2982: hosts sometimes pass the file being edited. Apply all
        // normal project and sensitive-directory checks to its containing folder.
        let input = if Path::new(&input).is_file() {
            Path::new(&input).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or(input)
        } else {
            input
        };
        if explicit.is_none() {
            // A default project in a sensitive folder gets the refusal a projectPath gets, but as
            // the usual success-shaped "pass projectPath" guidance: the agent can still query
            // every other project, and an error here would teach it to stop calling.
            let refusal = sensitive_directory_refusal(&input).or_else(|| resolve_server_root(&input, true).refusal);
            if let Some(refusal) = refusal {
                return ToolResult::text(format!(
                    "{refusal}. CodeGraphV never uses a credential, config or system folder as a project, so this session has no default project. Pass projectPath to an indexed project outside such folders (one containing .codegraphV/)."
                ));
            }
        }
        if let Some(reason) = validate_project_path(&input) {
            return if reason.starts_with("Refusing") {
                ToolResult::error(reason)
            } else {
                ToolResult::text(reason)
            };
        }
        let resolution = resolve_server_root(&input, true);
        // The root the walk landed on gets the same refusal: a path that doesn't exist skips the
        // check above, so `~/.config/no-such-dir` would otherwise walk up into `~/.config` (#1930).
        if let Some(refusal) = resolution.refusal {
            return ToolResult::error(refusal);
        }
        let Some(root) = resolution.root else {
            return ToolResult::text(format!("No CodeGraphV index is available for {input}. Pass projectPath to an indexed project (one containing .codegraphV/). Indexing is the user's decision; do not initialize a project automatically."));
        };
        if !is_initialized(&root) {
            return ToolResult::text(format!("Project is not indexed: {root}. Ask the user to run `codegraphV init` if they want to index it."));
        }
        let root = codegraph_types::paths::real_path(Path::new(&root))
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(root);
        if !self.projects.contains_key(&root) {
            match CodeGraph::open(&root,OpenOptions{read_only:self.read_only,..OpenOptions::default()}){
                Ok(mut cg)=>{
                    if self.watch&&!self.read_only{let _=cg.watch(watch_options());}
                    if self.catch_up&&!self.read_only {
                        catch_up(&mut cg, &root);
                    }
                    if self.projects.len()>=8{if let Some((old_root,old))=self.projects.shift_remove_index(0){self.used_at.remove(&old_root);old.close();}}
                    self.projects.insert(root.clone(),cg);
                },Err(error)=>return ToolResult::error(format!("Could not open CodeGraphV: {error}. Retry once; if it persists, report the failure."))
            }
        }
        let (_, mut cg) = self.projects.shift_remove_entry(&root).unwrap();
        cg.reopen_if_replaced();
        let scope = self.cancellation.clone().map(codegraph_types::request::Scope::enter);
        let result = self.dispatch(&cg, name, args);
        let cancelled = codegraph_types::request::cancelled();
        drop(scope);
        let result = if cancelled {
            self.shown.clear();
            Ok(ToolResult::text("Request cancelled; no complete answer was produced."))
        } else { result };
        let result = match result {
            Ok(result) => result,
            Err(error) => ToolResult::error(format!(
                "CodeGraphV failed: {error}. Retry once; if it persists, report the failure."
            )),
        };
        let pending = cg.get_pending_files();
        let degraded = cg.get_watcher_degraded_reason();
        let recovering = cg.is_watcher_recovering();
        // Read-only handlers are the one-shot CLI commands, where `codegraphV status` says this.
        let version_warning = (!self.read_only && !result.is_error && cg.is_index_stale()
            && self.index_version_warned.insert(root.clone()))
            .then(|| index_version_warning(&cg.get_index_build_info()));
        self.used_at.insert(root.clone(), Instant::now());
        self.projects.insert(root, cg);
        if result.is_error {
            return result;
        }
        let mut text = String::new();
        if let Some(warning) = version_warning {
            text.push_str(&warning);
            text.push_str("

");
        }
        let notice = if name == "codegraphV_status" { None } else { staleness_notice(&result.message(), &pending, degraded.as_deref(), recovering) };
        if let Some((banner, _)) = &notice {
            if !banner.is_empty() { text.push_str(banner); text.push_str("\n\n"); }
        }
        if let Some(m) =
            codegraph_sync_notice(&input, self.projects.last().unwrap().1.project_root())
        {
            text.push_str(&m);
            text.push_str("\n\n");
        }
        text.push_str(&result.message());
        if let Some((_, footer)) = &notice {
            if !footer.is_empty() { text.push_str("\n\n"); text.push_str(footer); }
        }
        ToolResult { not_found: result.not_found, ..ToolResult::text(text) }
    }
    /// @param cg: indexed graph; @param name: tool name; @param args: tool arguments.
    fn dispatch(
        &mut self,
        cg: &CodeGraph,
        name: &str,
        args: &Value,
    ) -> Result<ToolResult, Box<dyn std::error::Error>> {
        use crate::render;
        if mcp_exact() {
            // Exact session profile (`CODEGRAPHV_MCP_EXACT=1`, operator
            // opt-in like `CODEGRAPHV_MCP_TOOLS`): the five fact tools
            // answer in the CLI exact v2 grammar. The schema has one token
            // of margin under its 500-token budget, so an `exact` property
            // on five tools cannot be advertised without breaking it; a
            // session profile keeps tools/list and the initialize envelope
            // byte-identical and the default human surface unchanged.
            // Exact sessions never proxy through the shared daemon (see the
            // serve path), so the profile cannot leak to other clients.
            // node/files/status/context have no exact grammar and keep
            // their human surface.
            match name {
                "codegraphV_search" => {
                    let query = match required(args, "query") {
                        Ok(s) => s,
                        Err(e) => return Ok(e),
                    };
                    if query.trim().is_empty() {
                        return Ok(ToolResult::text("query must be a non-empty string."));
                    }
                    let kind = args["kind"]
                        .as_str()
                        .and_then(|k| NodeKind::parse(if k == "type" { "type_alias" } else { k }));
                    let limit = number(args, "limit", 10, 1, 100);
                    return Ok(ToolResult::text(crate::exact::query(cg, query, limit, kind)?));
                }
                "codegraphV_callers" | "codegraphV_callees" => {
                    // An exact answer must not silently cap at the human
                    // default of 20 (same rule as the CLI exact surface).
                    let mut args = args.clone();
                    if args.get("limit").is_none() {
                        args["limit"] = json!(100);
                    }
                    return crate::exact::relations(cg, &args, name == "codegraphV_callers");
                }
                "codegraphV_impact" => return crate::exact::impact(cg, args),
                "codegraphV_explore" => {
                    let query = match required(args, "query") {
                        Ok(s) => s,
                        Err(e) => return Ok(e),
                    };
                    return Ok(ToolResult::text(crate::exact_paths::explore(cg, query)?));
                }
                _ => {}
            }
        }
        let text = match name {
            "codegraphV_search" => render::search(cg, args)?,
            "codegraphV_callers" => return render::relations(cg, args, true),
            "codegraphV_callees" => return render::relations(cg, args, false),
            "codegraphV_impact" => return render::impact(cg, args),
            "codegraphV_node" => return render::node(cg, args),
            "codegraphV_explore" => return render::explore(cg, args, &mut self.shown),
            "codegraphV_files" => render::files(cg, args)?,
            "codegraphV_status" => serde_json::to_string_pretty(&render::status(cg)?)?,
            "codegraphV_context" => return render::context(cg, args),
            _ => return Ok(ToolResult::text(format!("Unknown tool: {name}"))),
        };
        Ok(ToolResult::text(text))
    }
}
impl Drop for ToolHandler {
    fn drop(&mut self) {
        for (_, cg) in std::mem::take(&mut self.projects) {
            cg.close();
        }
    }
}
fn codegraph_sync_notice(start: &str, index: &str) -> Option<String> {
    codegraph_core::sync::worktree::detect_worktree_index_mismatch(start, index)
        .map(|m| codegraph_core::sync::worktree::worktree_mismatch_notice(&m))
}

pub fn number(args: &Value, name: &str, default: usize, min: usize, max: usize) -> usize {
    args.get(name)
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .filter(|n| n.is_finite() && *n > 0.0)
        .map(|n| n as usize)
        .unwrap_or(default)
        .clamp(min, max)
}
/// @param args: tool arguments. @param name: argument name. @param default: fallback value.
pub(crate) fn boolean(args: &Value, name: &str, default: bool) -> bool {
    match args.get(name) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) if value == "true" => true,
        Some(Value::String(value)) if value == "false" => false,
        _ => default,
    }
}
/// The longest string argument a tool takes, a query included.
pub const MAX_ARGUMENT_CHARS: usize = 10_000;

pub fn required<'a>(args: &'a Value, name: &str) -> Result<&'a str, ToolResult> {
    args.get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= MAX_ARGUMENT_CHARS)
        .ok_or_else(|| {
            ToolResult::text(format!(
                "{name} must be a non-empty string (at most {MAX_ARGUMENT_CHARS} characters)."
            ))
        })
}

/// The post-open reconcile (TS `catchUpSync` + `awaitCatchUpGate`): edits, adds and deletes
/// made while no server watched the project are synced before the first tool call is served.
/// The wait is time-boxed — CODEGRAPH_CATCHUP_GATE_TIMEOUT_MS, default 3000, 0 = always wait —
/// so a huge reconcile never reads as a hang; it then finishes in the background.
fn catch_up(cg: &mut CodeGraph, root: &str) {
    let timeout_ms = std::env::var("CODEGRAPHV_CATCHUP_GATE_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n >= 0.0)
        .unwrap_or(3000.0);
    let wait = (timeout_ms > 0.0).then(|| std::time::Duration::from_millis(timeout_ms as u64));
    match cg.catch_up(wait) {
        Ok(true) => {}
        Ok(false) => eprintln!(
            "[CodeGraphV MCP] Catch-up reconcile still running after {timeout_ms}ms; serving this tool call now and finishing the reconcile in the background. Set CODEGRAPHV_CATCHUP_GATE_TIMEOUT_MS=0 to always wait for it."
        ),
        Err(error) => eprintln!("[CodeGraphV MCP] Catch-up sync failed for {root}: {error}"),
    }
}

#[cfg(test)]
mod staleness_tests {
    use super::*;
    /// @param path: pending path.
    fn pending(path: &str) -> codegraph_core::PendingFile {
        codegraph_core::PendingFile { path: path.into(), first_seen_ms: 0, last_seen_ms: 0, indexing: false }
    }
    #[test]
    fn debounce_env_matches_upstream_clamp() {
        assert_eq!(parse_debounce_env(None), None);
        assert_eq!(parse_debounce_env(Some("  ")), None);
        assert_eq!(parse_debounce_env(Some("100")), Some(100));
        assert_eq!(parse_debounce_env(Some("1e3")), Some(1000));
        assert_eq!(parse_debounce_env(Some("60000")), Some(60000));
        for raw in ["0", "99", "60001", "-500", "abc", "500.5", "NaN", "Infinity"] {
            assert_eq!(parse_debounce_env(Some(raw)), None, "{raw}");
        }
    }
    #[test]
    fn banner_names_referenced_and_footer_names_elsewhere() {
        let files = vec![pending("src/app.ts"), pending("src/other.ts")];
        let (banner, footer) = staleness_notice("see src/app.ts:12 for details", &files, None, false).unwrap();
        assert!(banner.starts_with("⚠️ Some files referenced below"), "{banner}");
        assert!(banner.contains("src/app.ts") && !banner.contains("src/other.ts"), "{banner}");
        assert!(footer.contains("1 file(s) elsewhere") && footer.contains("src/other.ts"), "{footer}");
        let (banner, footer) = staleness_notice("see src/app.tsx", &files[..1], None, false).unwrap();
        assert!(banner.is_empty() && footer.contains("src/app.ts"), "{banner} {footer}");
        assert!(mentions_path("`src/app.ts`", "src/app.ts"));
        assert!(!mentions_path("xsrc/app.ts", "src/app.ts"));
    }
    #[test]
    fn degraded_and_recovering_replace_the_per_file_notice() {
        let files = vec![pending("src/app.ts")];
        let (banner, footer) = staleness_notice("src/app.ts", &files, Some("watcher stopped"), false).unwrap();
        assert!(banner.contains("auto-sync is DISABLED") && banner.contains("watcher stopped") && footer.is_empty(), "{banner}");
        let (banner, _) = staleness_notice("src/app.ts", &files, Some("watcher stopped"), true).unwrap();
        assert!(banner.contains("RECOVERING"), "{banner}");
        assert!(staleness_notice("src/app.ts", &[], None, false).is_none());
    }
}
