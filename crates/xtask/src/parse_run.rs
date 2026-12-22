//! `cargo xtask parse-run RUN.jsonl [RUN.t2.jsonl ...] [--brief] [--envelope] [--answer GLOB]...`:
//! read one Claude Code stream-json session (its segment files, in order) and report its tool-call
//! sequence, token use, the residual context occupancy of each tool family, what the agent did
//! after each explore call (sufficiency), and how much of what explore returned the final answer
//! drew on (allocation).
//!
//! Ported from the former `scripts/agent-eval/parse-run.mjs`;
//! `docs/benchmarks/agent-eval-feedback-metrics.md` explains each measurement. The report matches
//! Node's byte for byte, except that labels name the product codegraphV. Tool names in the
//! transcript are data and print as they are. `CG_WINDOW_TOKENS` sets the nominal window.

use crate::js;
use pcre2::bytes::{Regex, RegexBuilder};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::LazyLock;

/// The nominal window for the share-of-window column.
pub(crate) const DEFAULT_WINDOW_TOKENS: f64 = 200_000.0;
const CHARS_PER_TOKEN_FALLBACK: f64 = 3.0;
/// The product's tool and server names contain this in both spellings (`codegraph_…`,
/// `codegraphV_…`), and a transcript of either build is measured.
const NAME: &str = "codegraph";

/// The tool families occupancy is reported by, in report order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Family {
    Codegraph,
    Read,
    Search,
    Bash,
    Other,
}

/// The without-arm's way of getting the same bytes: reading and searching files.
const FILE_ACCESS: [Family; 3] = [Family::Read, Family::Search, Family::Bash];

fn family_of(name: &str) -> Family {
    if name.contains(NAME) {
        Family::Codegraph
    } else if name == "Read" || name == "NotebookRead" {
        Family::Read
    } else if name == "Grep" || name == "Glob" {
        Family::Search
    } else if name == "Bash" || name == "BashOutput" {
        Family::Bash
    } else {
        Family::Other
    }
}

/// Is this tool `explore`, by either build's name? Matched on shape: `…_explore` or
/// `…_explore_…`, never `explore_something`.
pub(crate) fn is_explore_tool(name: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| js::regex(&format!(r"{NAME}V?_explore(?:_|\z)")));
    js::test(&RE, name)
}

/// A Bash command that invokes the CLI, in any command position and by any path. Like the script,
/// it matches the original command name only.
static CLI_RE: LazyLock<Regex> = LazyLock::new(|| {
    let (s, ns) = (js::SPACE, js::NOT_SPACE);
    js::regex(&format!(
        r"(\A|[;&|(]|&&|\|\||\$\(|`){s}*(?:[A-Za-z_]\w*={ns}*{s}+)*[\w./~-]*{NAME}({s}|\z)"
    ))
});

/// The text of a tool result's `content`.
fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::Array(items)) => items
            .iter()
            .map(|c| match js::nullish(c.get("text")) {
                Some(text) => js::string(Some(text)),
                None => match c {
                    Value::String(s) => s.clone(),
                    c => js::stringify(c),
                },
            })
            .collect(),
        Some(Value::String(s)) => s.clone(),
        None | Some(Value::Null) => String::new(),
        Some(other) => js::stringify(other),
    }
}

fn str_field<'v>(v: &'v Value, key: &str) -> Option<&'v str> {
    v.get(key).and_then(Value::as_str)
}

/// Characters an assistant content block occupies once it is back in the prompt.
fn assistant_block_chars(b: &Value) -> usize {
    match str_field(b, "type") {
        Some("text") => js::text_len(b.get("text")),
        Some("thinking") => js::text_len(b.get("thinking")),
        Some("tool_use") => {
            let input = js::nullish(b.get("input"))
                .map(js::stringify)
                .unwrap_or_else(|| "{}".into());
            js::len(&input) + js::text_len(b.get("name"))
        }
        _ => js::len(&js::stringify(b)),
    }
}

enum Entry {
    /// An assistant request and its whole prompt's tokens.
    Req(f64),
    /// Characters appended to the context; a tool result carries its family.
    Add(Option<Family>, usize),
    Compact,
}

struct Gap {
    delta: f64,
    chars: usize,
    tool_chars: usize,
    /// Characters per family, in the order the families first appeared.
    by_family: Vec<(Family, usize)>,
    compacted: bool,
}

pub struct Occupancy {
    pub(crate) ctx_final: f64,
    pub(crate) ctx_base: f64,
    pub(crate) window_tokens: f64,
    measured: bool,
    chars_per_token: f64,
    calibrated: bool,
    compactions: usize,
    dispersion: Option<f64>,
    evicted: f64,
    pub(crate) residual: [f64; 5],
    contributed: [f64; 5],
    chars: [usize; 5],
    results: [usize; 5],
    pub(crate) residual_file_access: f64,
    contributed_file_access: f64,
    chars_file_access: usize,
}

pub struct Session {
    files: Vec<String>,
    tool_calls: Vec<String>,
    /// Calls per tool name, in first-call order.
    counts: Vec<(String, usize)>,
    init_tools: Option<usize>,
    result: Option<Value>,
    results: Vec<Value>,
    pub(crate) raced: bool,
    pub(crate) cli_calls: usize,
    pub(crate) cli_contaminated: usize,
    explore_texts: Vec<String>,
    pub(crate) sufficiency: Sufficiency,
    pub(crate) allocation: Allocation,
    pub(crate) turns: usize,
    pub(crate) dur: f64,
    pub(crate) cost: f64,
    pub(crate) processed: f64,
    pub(crate) occupancy: Occupancy,
}

impl Session {
    /// Calls by exact tool name (`counts.X || 0`).
    pub(crate) fn calls_named(&self, name: &str) -> usize {
        self.counts
            .iter()
            .find(|(n, _)| n == name)
            .map_or(0, |(_, c)| *c)
    }

    /// Every segment ended in success (and there was at least one result).
    pub(crate) fn ok(&self) -> bool {
        !self.results.is_empty()
            && self
                .results
                .iter()
                .all(|r| r.get("subtype").and_then(Value::as_str) == Some("success"))
    }

    /// Tool calls, leaving out ToolSearch.
    pub(crate) fn tool_count(&self) -> usize {
        self.tool_calls
            .iter()
            .filter(|t| !t.starts_with("ToolSearch"))
            .count()
    }

    pub(crate) fn reads(&self) -> usize {
        self.calls_named("Read")
    }

    /// Grep and Glob calls.
    pub(crate) fn greps(&self) -> usize {
        self.calls_named("Grep") + self.calls_named("Glob")
    }

    /// Calls to any tool whose name holds the product name.
    pub(crate) fn codegraph_calls(&self) -> usize {
        self.counts
            .iter()
            .filter(|(n, _)| n.contains(NAME))
            .map(|(_, c)| c)
            .sum()
    }
}

/// The events of one session's segment files, in order. Bytes that are not UTF-8 read as U+FFFD
/// and lines that are not JSON are skipped, as Node's `readFileSync` and `JSON.parse` leave them.
fn read_events(files: &[String]) -> Result<Vec<Value>, String> {
    let mut events = Vec::new();
    for file in files {
        let bytes = std::fs::read(Path::new(file)).map_err(|e| format!("{file}: {e}"))?;
        for line in String::from_utf8_lossy(&bytes).split('\n') {
            if line.is_empty() {
                continue;
            }
            if let Ok(event) = serde_json::from_str::<Value>(line) {
                events.push(event);
            }
        }
    }
    Ok(events)
}

/// Parse one session (its segment files, in order) into tool and occupancy figures.
pub fn parse_session(files: &[String], window_tokens: f64) -> Result<Session, String> {
    let events = read_events(files)?;
    Ok(session_of(files.to_vec(), &events, window_tokens))
}

fn session_of(files: Vec<String>, events: &[Value], window_tokens: f64) -> Session {
    let mut tool_calls = Vec::new();
    let mut name_by_id: HashMap<String, String> = HashMap::new();
    let mut cli_by_id: HashSet<String> = HashSet::new();
    let mut counts: Vec<(String, usize)> = Vec::new();
    let (mut init_tools, mut result, mut raced) = (None, None, false);
    let (mut cli_calls, mut cli_contaminated) = (0, 0);
    let mut results = Vec::new();
    let mut compactions = 0;
    let mut usage_seen = false;
    let mut explore_texts = Vec::new();
    let mut timeline: Vec<Entry> = Vec::new();
    let mut seen_msg_ids: HashSet<String> = HashSet::new();

    for ev in events {
        let kind = str_field(ev, "type");
        let subtype = str_field(ev, "subtype");
        if kind == Some("system") && subtype == Some("init") {
            let tools = ev.get("tools").and_then(Value::as_array);
            init_tools = Some(tools.map_or(0, |tools| {
                tools
                    .iter()
                    .filter(|t| js::string(Some(t)).contains(NAME))
                    .count()
            }));
        }
        if kind == Some("system") && matches!(subtype, Some("compact_boundary" | "compaction")) {
            compactions += 1;
            timeline.push(Entry::Compact);
        }
        let message = ev.get("message").filter(|m| js::truthy(Some(m)));
        if kind == Some("assistant") {
            if let Some(message) = message {
                let id = message.get("id");
                if js::truthy(id) && seen_msg_ids.insert(js::string(id)) {
                    let u = message.get("usage").filter(|u| js::truthy(Some(u)));
                    let field = |k: &str| js::number_or_zero(u.and_then(|u| u.get(k)));
                    let ctx = field("input_tokens")
                        + field("cache_read_input_tokens")
                        + field("cache_creation_input_tokens");
                    if ctx > 0.0 || field("output_tokens") > 0.0 {
                        usage_seen = true;
                    }
                    timeline.push(Entry::Req(ctx));
                }
                for b in message.get("content").and_then(Value::as_array).into_iter().flatten() {
                    timeline.push(Entry::Add(None, assistant_block_chars(b)));
                    if str_field(b, "type") != Some("tool_use") {
                        continue;
                    }
                    let name = js::string(b.get("name"));
                    let id = js::string(b.get("id"));
                    name_by_id.insert(id.clone(), name.clone());
                    match counts.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, count)) => *count += 1,
                        None => counts.push((name.clone(), 1)),
                    }
                    let input = |k: &str| js::nullish(b.get("input").and_then(|i| i.get(k)));
                    let detail = if name == "Task" {
                        let kind = input("subagent_type")
                            .map(|v| js::string(Some(v)))
                            .unwrap_or_else(|| "?".into());
                        let description =
                            input("description").map(|v| js::string(Some(v))).unwrap_or_default();
                        format!(" [subagent_type={kind}] {}", js::head(&description, 40))
                    } else if name.contains(NAME) {
                        let shown = input("query")
                            .or_else(|| input("task"))
                            .or_else(|| input("symbol"))
                            .map(js::stringify)
                            .unwrap_or_else(|| "\"\"".into());
                        format!(" {}", js::head(&shown, 60))
                    } else if name == "Bash" {
                        let command =
                            input("command").map(|v| js::string(Some(v))).unwrap_or_default();
                        // An arm without the MCP server can still shell out to the CLI.
                        if js::test(&CLI_RE, &command) {
                            cli_calls += 1;
                            cli_by_id.insert(id.clone());
                        }
                        format!(" {}", js::head(&command, 50))
                    } else if name == "Read" {
                        let path = input("file_path").map(|v| js::string(Some(v))).unwrap_or_default();
                        format!(" {}", path.rsplit('/').next().unwrap_or(""))
                    } else {
                        String::new()
                    };
                    tool_calls.push(format!("{name}{detail}"));
                }
            }
        }
        if kind == Some("user") {
            if let Some(message) = message {
                match message.get("content") {
                    Some(Value::Array(content)) => {
                        for b in content {
                            if str_field(b, "type") == Some("tool_result") {
                                let t = text_of(b.get("content"));
                                // The MCP server had not registered its tools when the agent called one.
                                if t.contains("No such tool available") {
                                    raced = true;
                                }
                                let use_id = js::string(b.get("tool_use_id"));
                                let failed = js::truthy(b.get("is_error"));
                                if cli_by_id.contains(&use_id) && !failed {
                                    cli_contaminated += 1;
                                }
                                let name = name_by_id.get(&use_id).cloned().unwrap_or_default();
                                let chars = js::len(&t);
                                if is_explore_tool(&name) && !failed {
                                    explore_texts.push(t);
                                }
                                timeline.push(Entry::Add(Some(family_of(&name)), chars));
                            } else {
                                let chars = js::len(&text_of(Some(&Value::Array(vec![b.clone()]))));
                                timeline.push(Entry::Add(None, chars));
                            }
                        }
                    }
                    Some(Value::String(content)) => timeline.push(Entry::Add(None, js::len(content))),
                    _ => {}
                }
            }
        }
        if kind == Some("result") {
            result = Some(ev.clone());
            results.push(ev.clone());
        }
    }

    // Pass 1: chars per token, calibrated on gaps that are at least 80% tool result.
    let req_idx: Vec<usize> = timeline
        .iter()
        .enumerate()
        .filter_map(|(i, t)| matches!(t, Entry::Req(_)).then_some(i))
        .collect();
    let ctx_at = |i: usize| match timeline[i] {
        Entry::Req(ctx) => ctx,
        _ => unreachable!("a request index"),
    };
    let mut gaps = Vec::new();
    for k in 1..req_idx.len() {
        let (mut chars, mut tool_chars, mut compacted) = (0, 0, false);
        let mut by_family: Vec<(Family, usize)> = Vec::new();
        for entry in &timeline[req_idx[k - 1] + 1..req_idx[k]] {
            match entry {
                Entry::Compact => compacted = true,
                Entry::Add(family, n) => {
                    chars += n;
                    if let Some(family) = family {
                        tool_chars += n;
                        match by_family.iter_mut().find(|(f, _)| f == family) {
                            Some((_, total)) => *total += n,
                            None => by_family.push((*family, *n)),
                        }
                    }
                }
                Entry::Req(_) => {}
            }
        }
        gaps.push(Gap {
            delta: ctx_at(req_idx[k]) - ctx_at(req_idx[k - 1]),
            chars,
            tool_chars,
            by_family,
            compacted,
        });
    }
    let clean: Vec<&Gap> = gaps
        .iter()
        .filter(|g| {
            !g.compacted
                && g.delta > 0.0
                && g.chars > 500
                && g.tool_chars as f64 / g.chars as f64 >= 0.8
        })
        .collect();
    // A gap where the window also shed content reads as absurdly dense text: drop anything well
    // above the lower median, then pool the rest.
    let mut ratios: Vec<f64> = clean.iter().map(|g| g.tool_chars as f64 / g.delta).collect();
    ratios.sort_by(f64::total_cmp);
    let lower_median = if ratios.is_empty() {
        0.0
    } else {
        ratios[(ratios.len() - 1) / 2]
    };
    let (mut sum_d, mut sum_c) = (0.0, 0.0);
    for g in &clean {
        if lower_median > 0.0 && g.tool_chars as f64 / g.delta > lower_median * 1.5 {
            continue;
        }
        sum_d += g.delta;
        sum_c += g.tool_chars as f64;
    }
    if sum_d == 0.0 {
        for g in &gaps {
            if !g.compacted && g.delta > 0.0 && g.chars > 0 {
                sum_d += g.delta;
                sum_c += g.chars as f64;
            }
        }
    }
    let chars_per_token = if sum_d > 0.0 {
        sum_c / sum_d
    } else {
        CHARS_PER_TOKEN_FALLBACK
    };
    let calibrated = sum_d > 0.0;

    // The median attribution error over gaps that are almost entirely one tool result.
    let mut errs = Vec::new();
    for g in &gaps {
        if g.compacted || g.delta <= 0.0 || g.chars <= 500 {
            continue;
        }
        if (g.tool_chars as f64 / g.chars as f64) < 0.95 {
            continue;
        }
        errs.push((g.tool_chars as f64 / chars_per_token - g.delta).abs() / g.delta);
    }
    errs.sort_by(f64::total_cmp);
    let dispersion = (!errs.is_empty()).then(|| errs[(errs.len() - 1) >> 1]);

    // Pass 2: attribute gap tokens, then apply evictions oldest first.
    let mut contributed = [0.0; 5];
    let mut result_chars = [0usize; 5];
    let mut result_count = [0usize; 5];
    for entry in &timeline {
        if let Entry::Add(Some(family), n) = entry {
            result_chars[*family as usize] += n;
            result_count[*family as usize] += 1;
        }
    }
    let mut queue: VecDeque<(Family, f64)> = VecDeque::new();
    let mut evicted = 0.0;
    for g in &gaps {
        if g.compacted {
            evicted += queue.iter().fold(0.0, |s, (_, t)| s + t);
            queue.clear();
        }
        let mut tool_tokens = 0.0;
        for (family, n) in &g.by_family {
            let tokens = *n as f64 / chars_per_token;
            tool_tokens += tokens;
            contributed[*family as usize] += tokens;
            queue.push_back((*family, tokens));
        }
        // A shortfall beyond attribution noise means the window shed its oldest results.
        let shortfall = tool_tokens - g.delta;
        if !g.compacted && shortfall > f64::max(200.0, tool_tokens * 0.05) {
            let mut left = shortfall;
            while left > 0.0 {
                let Some(head) = queue.front_mut() else { break };
                if head.1 <= left {
                    left -= head.1;
                    evicted += head.1;
                    queue.pop_front();
                } else {
                    head.1 -= left;
                    evicted += left;
                    left = 0.0;
                }
            }
        }
    }
    let mut residual = [0.0; 5];
    for (family, tokens) in &queue {
        residual[*family as usize] += tokens;
    }
    let ctx_final = req_idx.last().map_or(0.0, |&i| ctx_at(i));
    let ctx_base = req_idx.first().map_or(0.0, |&i| ctx_at(i));

    // Tokens processed: every request's whole prompt, once per message id.
    let mut seen_usage_ids: HashSet<String> = HashSet::new();
    let mut processed = 0.0;
    for ev in events {
        if str_field(ev, "type") != Some("assistant") {
            continue;
        }
        let Some(message) = ev.get("message") else { continue };
        let id = message.get("id");
        if !js::truthy(id) || !seen_usage_ids.insert(js::string(id)) {
            continue;
        }
        let u = message.get("usage").filter(|u| js::truthy(Some(u)));
        let field = |k: &str| js::number_or_zero(u.and_then(|u| u.get(k)));
        processed += field("input_tokens")
            + field("cache_read_input_tokens")
            + field("cache_creation_input_tokens")
            + field("output_tokens");
    }

    let rounded = |values: [f64; 5]| values.map(js::round);
    let sufficiency = classify_sufficiency(events);
    let allocation = compute_allocation(&explore_texts, &final_answer_text(events));
    let dur = results
        .iter()
        .fold(0.0, |s, r| s + js::number_or_zero(r.get("duration_ms")))
        / 1000.0;
    let cost = results
        .iter()
        .fold(0.0, |s, r| s + js::number_or_zero(r.get("total_cost_usd")));
    Session {
        files,
        tool_calls,
        counts,
        init_tools,
        result,
        results,
        raced,
        cli_calls,
        cli_contaminated,
        explore_texts,
        sufficiency,
        allocation,
        turns: req_idx.len(),
        dur,
        cost,
        processed,
        occupancy: Occupancy {
            ctx_final,
            ctx_base,
            window_tokens,
            measured: usage_seen,
            chars_per_token,
            calibrated,
            compactions,
            dispersion,
            evicted: js::round(evicted),
            residual: rounded(residual),
            contributed: rounded(contributed),
            chars: result_chars,
            results: result_count,
            residual_file_access: js::round(
                FILE_ACCESS.iter().fold(0.0, |s, f| s + residual[*f as usize]),
            ),
            contributed_file_access: js::round(
                FILE_ACCESS.iter().fold(0.0, |s, f| s + contributed[*f as usize]),
            ),
            chars_file_access: FILE_ACCESS.iter().map(|f| result_chars[*f as usize]).sum(),
        },
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// The occupancy block, as printed under a run.
fn format_occupancy(s: &Session, indent: &str) -> String {
    let o = &s.occupancy;
    let n = js::locale;
    let at = |f: Family| f as usize;
    if !o.measured {
        let file_results = o.results[at(Family::Read)] + o.results[at(Family::Search)] + o.results[at(Family::Bash)];
        let line = |label: &str, chars: usize, results: usize| {
            format!(
                "{indent}  {}{}   ({} chars, {results} result{})",
                js::pad_end(label, 18),
                js::pad_start("— tok", 12),
                n(chars as f64),
                plural(results)
            )
        };
        return [
            format!("{indent}Residual context occupancy: NOT MEASURED — the host reported no token usage"),
            format!("{indent}  (every assistant event carried input_tokens:0 / output_tokens:0, so no ctx figure is meaningful)."),
            format!("{indent}  What the transcript still records:"),
            line("codegraphV", o.chars[at(Family::Codegraph)], o.results[at(Family::Codegraph)]),
            line("Read", o.chars[at(Family::Read)], o.results[at(Family::Read)]),
            line("Grep/Glob", o.chars[at(Family::Search)], o.results[at(Family::Search)]),
            line("Bash", o.chars[at(Family::Bash)], o.results[at(Family::Bash)]),
            line("→ file-access", o.chars_file_access, file_results),
            format!(
                "{indent}  measure: turns {} · compactions {} · token occupancy unavailable",
                s.turns, o.compactions
            ),
        ]
        .join("\n");
    }
    let pct_ctx = |t: f64| {
        if o.ctx_final > 0.0 {
            js::to_fixed((t / o.ctx_final) * 100.0, 1)
        } else {
            "0.0".into()
        }
    };
    let pct_win = |t: f64| js::to_fixed((t / o.window_tokens) * 100.0, 1);
    let win_k = js::number(js::round(o.window_tokens / 1000.0));
    let row = |label: &str, tok: f64, chars: Option<(usize, usize)>| {
        let mut line = format!(
            "{indent}  {}{}  {} of ctx  {} of {win_k}k win",
            js::pad_end(label, 18),
            js::pad_start(&format!("{} tok", n(tok)), 12),
            js::pad_start(&format!("{}%", pct_ctx(tok)), 6),
            js::pad_start(&format!("{}%", pct_win(tok)), 6),
        );
        if let Some((chars, results)) = chars {
            line.push_str(&format!(
                "   ({} chars, {results} result{})",
                n(chars as f64),
                plural(results)
            ));
        }
        line
    };
    let mut out = vec![format!("{indent}Residual context occupancy at end of run:")];
    out.push(format!(
        "{indent}  {}{}  {} of {win_k}k window",
        js::pad_end("final context", 18),
        js::pad_start(&format!("{} tok", n(o.ctx_final)), 12),
        js::pad_start(&format!("{}%", pct_win(o.ctx_final)), 6),
    ));
    out.push(format!(
        "{indent}  {}{}  system + tool schemas + question, before any tool answered",
        js::pad_end("  of which fixed", 18),
        js::pad_start(&format!("{} tok", n(o.ctx_base)), 12),
    ));
    let family_row = |label: &str, f: Family| {
        row(label, o.residual[at(f)], Some((o.chars[at(f)], o.results[at(f)])))
    };
    out.push(family_row("codegraphV", Family::Codegraph));
    out.push(family_row("Read", Family::Read));
    out.push(family_row("Grep/Glob", Family::Search));
    out.push(family_row("Bash", Family::Bash));
    out.push(row(
        "→ file-access",
        o.residual_file_access,
        Some((
            o.chars_file_access,
            o.results[at(Family::Read)] + o.results[at(Family::Search)] + o.results[at(Family::Bash)],
        )),
    ));
    out.push(family_row("other tools", Family::Other));
    let tool_total = o.residual.iter().fold(0.0, |a, b| a + b);
    out.push(row(
        "base (prompt+prose)",
        f64::max(0.0, o.ctx_final - tool_total),
        None,
    ));
    let dropped = o.contributed[at(Family::Codegraph)] + o.contributed_file_access + o.contributed[at(Family::Other)]
        - (o.residual[at(Family::Codegraph)] + o.residual_file_access + o.residual[at(Family::Other)]);
    let mut measure = format!(
        "{indent}  measure: {} chars/tok {}",
        js::to_fixed(o.chars_per_token, 2),
        if o.calibrated {
            "measured"
        } else {
            "(FALLBACK — no clean gap to calibrate on)"
        }
    );
    if let Some(d) = o.dispersion {
        measure.push_str(&format!(" ±{}%", js::to_fixed(d * 100.0, 1)));
    }
    measure.push_str(&format!(" · turns {} · compactions {}", s.turns, o.compactions));
    if o.evicted > 0.0 || dropped > 1.0 {
        measure.push_str(&format!(" · evicted {} tok", n(o.evicted)));
    }
    out.push(measure);
    out.join("\n")
}

/// NodeKind values that mean "this file defines it".
const DEFINING_KINDS: [&str; 18] = [
    "module",
    "class",
    "struct",
    "interface",
    "trait",
    "protocol",
    "function",
    "method",
    "property",
    "field",
    "variable",
    "constant",
    "enum",
    "enum_member",
    "type_alias",
    "namespace",
    "route",
    "component",
];

struct ExploreFile {
    path: String,
    /// UTF-16 units from this section's header to the next section or the trailing guidance.
    chars: usize,
    /// (name, kind) of the symbols the section defines.
    symbols: Vec<(String, String)>,
}

struct ExploreCall {
    envelope: usize,
    files: Vec<ExploreFile>,
}

/// One explore response split into its per-file source sections. Both renderers' shapes parse:
/// `` **`path`** — name(kind), … `` (TypeScript) and `**path**` followed by `- name (kind) :a–b`
/// lines (Rust). A bold span counts only when it looks like a path with an extension.
fn parse_explore_call(src: &str) -> ExploreCall {
    static HEADER: LazyLock<Regex> = LazyLock::new(|| {
        js::regex(&format!(
            r"{}\*\*(`?)([^\n*]+?)\1\*\*([^\n]*){}",
            js::LINE_START,
            js::LINE_END
        ))
    });
    static PATHY: LazyLock<Regex> = LazyLock::new(|| js::regex(r"\A[\w@.+~/-]+\z"));
    static EXTENSION: LazyLock<Regex> = LazyLock::new(|| js::regex(r"\.[A-Za-z]\w*\z"));
    static INLINE: LazyLock<Regex> =
        LazyLock::new(|| js::regex(r"([A-Za-z_$][\w$.]*)\(([a-z_]+)\)"));
    static LISTED: LazyLock<Regex> = LazyLock::new(|| {
        let s = js::SPACE;
        js::regex(&format!(
            r"{}-{s}+([A-Za-z_$][\w$.]*){s}+\(([a-z_]+)\)",
            js::LINE_START
        ))
    });
    // (path, header, at, body start), in byte offsets.
    let mut marks: Vec<(String, &str, usize, usize)> = Vec::new();
    for m in js::captures(&HEADER, src) {
        let whole = m.get(0).expect("group 0");
        let path = js::trim(js::group(&m, 2)).to_string();
        if !js::test(&PATHY, &path) || !js::test(&EXTENSION, &path) {
            continue;
        }
        marks.push((path, js::group(&m, 3), whole.start(), whole.end()));
    }
    let Some(last) = marks.last() else {
        return ExploreCall {
            envelope: 0,
            files: Vec::new(),
        };
    };
    // Sections run to the next header, or to the trailing guidance quote.
    let end = src[last.2..]
        .find("\n> ")
        .map_or(src.len(), |i| last.2 + i);
    let files: Vec<ExploreFile> = marks
        .iter()
        .enumerate()
        .map(|(i, (path, header, at, body_start))| {
            let stop = marks.get(i + 1).map_or(end, |next| next.2);
            let region = if stop > *body_start {
                &src[*body_start..stop]
            } else {
                ""
            };
            let symbols = js::captures(&INLINE, header)
                .iter()
                .chain(js::captures(&LISTED, region).iter())
                .map(|c| (js::group(c, 1).to_string(), js::group(c, 2).to_string()))
                .filter(|(_, kind)| DEFINING_KINDS.contains(&kind.as_str()))
                .collect();
            ExploreFile {
                path: path.clone(),
                chars: js::len(&src[*at..stop]),
                symbols,
            }
        })
        .collect();
    ExploreCall {
        envelope: files.iter().map(|f| f.chars).sum(),
        files,
    }
}

/// `glob` as the script's regex: `**` any text, `*` any text without `/`, other regex characters
/// escaped except `?`, which stays a quantifier as it does there.
fn glob_regex(glob: &str) -> Result<Regex, String> {
    const SENTINEL: &str = "\\u0000";
    let mut escaped = String::new();
    for c in glob.chars() {
        if ".+^${}()|[]\\".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    let body = escaped
        .replace("**", SENTINEL)
        .replace('*', "[^/]*")
        .replace(SENTINEL, ".*");
    // The body is a JavaScript regex; its unescaped `.` is JavaScript's.
    let mut pattern = String::from(r"\A");
    let mut chars = body.chars().peekable();
    let mut in_class = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                pattern.push(c);
                if let Some(next) = chars.next() {
                    pattern.push(next);
                }
            }
            '[' if !in_class => {
                in_class = true;
                pattern.push(c);
            }
            ']' if in_class => {
                in_class = false;
                pattern.push(c);
            }
            '.' if !in_class => pattern.push_str(js::DOT),
            c => pattern.push(c),
        }
    }
    pattern.push_str(r"\z");
    RegexBuilder::new()
        .utf(true)
        .build(&pattern)
        .map_err(|e| format!("--answer {glob}: {e}"))
}

/// How the explore responses were divided across files; `answer_globs` mark the files that answer the question.
/// @param explore_texts: the responses; @param answer_globs: patterns of the files that answer; @param indent: what each row starts with.
fn format_envelope(explore_texts: &[String], answer_globs: &[String], indent: &str) -> Result<String, String> {
    let answers = answer_globs
        .iter()
        .map(|g| glob_regex(g))
        .collect::<Result<Vec<_>, _>>()?;
    let is_answer = |p: &str| answers.iter().any(|re| js::test(re, p));
    let mut pooled: Vec<(String, usize)> = Vec::new();
    let mut envelope = 0;
    for text in explore_texts {
        for f in parse_explore_call(text).files {
            match pooled.iter_mut().find(|(p, _)| *p == f.path) {
                Some((_, chars)) => *chars += f.chars,
                None => pooled.push((f.path.clone(), f.chars)),
            }
            envelope += f.chars;
        }
    }
    let share = |chars: usize| {
        if envelope > 0 {
            chars as f64 / envelope as f64
        } else {
            0.0
        }
    };
    let mut ranked: Vec<(String, usize, bool)> = pooled
        .into_iter()
        .map(|(path, chars)| {
            let answer = is_answer(&path);
            (path, chars, answer)
        })
        .collect();
    ranked.sort_by_key(|(_, chars, _)| std::cmp::Reverse(*chars));
    let answer_chars: usize = ranked.iter().filter(|r| r.2).map(|r| r.1).sum();
    let pct = |f: f64| format!("{}%", js::to_fixed(f * 100.0, 1));
    let mut out = vec![format!(
        "{indent}Explore envelope: {} chars over {} response(s)",
        js::locale(envelope as f64),
        explore_texts.len()
    )];
    if !answer_globs.is_empty() {
        out.push(format!(
            "{indent}  answer-set share: {} | top file answers: {}",
            pct(share(answer_chars)),
            ranked.first().is_some_and(|r| r.2)
        ));
    }
    for (path, chars, answer) in ranked.iter().take(12) {
        out.push(format!(
            "{indent}  {} {} {}  {path}",
            if *answer { '*' } else { ' ' },
            js::pad_start(&pct(share(*chars)), 6),
            js::pad_start(&chars.to_string(), 6)
        ));
    }
    if ranked.len() > 12 {
        out.push(format!("{indent}    … {} more files", ranked.len() - 12));
    }
    Ok(out.join("\n"))
}

/// Symbol tokens too common in prose and code spans to attribute a file from.
const SYMBOL_STOPWORDS: &[&str] = &[
    "function", "return", "const", "this", "true", "false", "null", "void", "undefined", "string",
    "object", "number", "boolean", "array", "class", "import", "export", "async", "await",
    "default", "type", "value", "name", "data", "self", "super", "else", "then", "case", "from",
    "with", "when", "where", "that", "they",
];
/// A name on this many of the returned files stops identifying any one of them.
const SYMBOL_AMBIGUITY_LIMIT: usize = 3;
/// Below this length a token is far more likely prose than a symbol citation.
const MIN_SYMBOL_LEN: usize = 4;

/// What the final answer cites: file paths (a bare basename only with an extension the envelope
/// shipped) and the identifiers it puts in code spans, each in first-seen order.
fn answer_citations(text: &str, extensions: &HashSet<String>) -> (Vec<String>, Vec<String>) {
    static PATH: LazyLock<Regex> =
        LazyLock::new(|| js::regex(r"(?:[\w@.+-]+/)+[\w@.+-]+\.[A-Za-z]\w*"));
    static BASENAME: LazyLock<Regex> = LazyLock::new(|| js::regex(r"\b[\w@+-]+\.[A-Za-z]\w*"));
    static SPAN: LazyLock<Regex> = LazyLock::new(|| js::regex(r"`([^`\n]+)`"));
    static TOKEN: LazyLock<Regex> = LazyLock::new(|| js::regex(r"[A-Za-z_$][\w$]*"));
    let mut paths: Vec<String> = Vec::new();
    let add = |list: &mut Vec<String>, item: &str| {
        if !list.iter().any(|p| p == item) {
            list.push(item.to_string());
        }
    };
    for m in js::captures(&PATH, text) {
        add(&mut paths, js::group(&m, 0));
    }
    for m in js::captures(&BASENAME, text) {
        let found = js::group(&m, 0);
        let ext = found[found.rfind('.').map_or(0, |i| i + 1)..].to_lowercase();
        if extensions.contains(&ext) {
            add(&mut paths, found);
        }
    }
    let mut symbols: Vec<String> = Vec::new();
    for span in js::captures(&SPAN, text) {
        for t in js::captures(&TOKEN, js::group(&span, 1)) {
            let tok = js::group(&t, 0);
            if js::len(tok) >= MIN_SYMBOL_LEN && !SYMBOL_STOPWORDS.contains(&tok.to_lowercase().as_str()) {
                add(&mut symbols, tok);
            }
        }
    }
    (paths, symbols)
}

#[derive(Clone, PartialEq, Debug)]
enum Via {
    Path,
    Symbol(String),
    None,
}

struct FileVerdict {
    chars: usize,
    via: Via,
}

struct CallAllocation {
    envelope: usize,
    used: usize,
    files: Vec<FileVerdict>,
    efficiency: f64,
}

struct PooledFile {
    path: String,
    chars: usize,
    via: Via,
}

pub struct Allocation {
    calls: Vec<CallAllocation>,
    files: Vec<PooledFile>,
    pub(crate) envelope: usize,
    pub(crate) used: usize,
    efficiency: f64,
    efficiency_path: f64,
    files_used: usize,
    has_answer: bool,
}

/// `\` to `/`, then one leading `./` dropped.
fn norm_path(p: &str) -> String {
    let p = p.replace('\\', "/");
    p.strip_prefix("./").map(str::to_string).unwrap_or(p)
}

/// Same file, with either side repo-relative and the other absolute.
fn same_path(a: &str, b: &str) -> bool {
    let (x, y) = (norm_path(a), norm_path(b));
    if x.is_empty() || y.is_empty() {
        return false;
    }
    x == y || x.ends_with(&format!("/{y}")) || y.ends_with(&format!("/{x}"))
}

/// Allocation efficiency over one session's explore responses and its final answer, per call and pooled: a file returned twice is charged twice.
/// @param explore_texts: the responses; @param answer_text: the final answer.
pub(crate) fn compute_allocation(explore_texts: &[String], answer_text: &str) -> Allocation {
    let calls: Vec<ExploreCall> = explore_texts
        .iter()
        .map(|t| parse_explore_call(t))
        .filter(|c| !c.files.is_empty())
        .collect();
    let mut extensions = HashSet::new();
    for c in &calls {
        for f in &c.files {
            if let Some(dot) = f.path.rfind('.').filter(|&d| d > 0) {
                extensions.insert(f.path[dot + 1..].to_lowercase());
            }
        }
    }
    let (cited_paths, cited_symbols) = answer_citations(answer_text, &extensions);
    // symbol -> (files defining it, files binding it as a variable or constant)
    let mut symbol_files: HashMap<&str, (HashSet<&str>, HashSet<&str>)> = HashMap::new();
    for c in &calls {
        for f in &c.files {
            for (name, kind) in &f.symbols {
                let owners = symbol_files.entry(name.as_str()).or_default();
                if kind == "variable" || kind == "constant" {
                    owners.1.insert(f.path.as_str());
                } else {
                    owners.0.insert(f.path.as_str());
                }
            }
        }
    }
    let owners_of = |name: &str| {
        symbol_files.get(name).map(|(strong, weak)| {
            if strong.is_empty() {
                weak
            } else {
                strong
            }
        })
    };
    let mut verdicts: HashMap<String, Via> = HashMap::new();
    let mut judge = |path: &str| -> Via {
        verdicts
            .entry(path.to_string())
            .or_insert_with(|| {
                if cited_paths.iter().any(|p| same_path(path, p)) {
                    return Via::Path;
                }
                for s in &cited_symbols {
                    if let Some(owners) = owners_of(s) {
                        if owners.len() < SYMBOL_AMBIGUITY_LIMIT && owners.contains(path) {
                            return Via::Symbol(s.clone());
                        }
                    }
                }
                Via::None
            })
            .clone()
    };
    let mut per_call = Vec::new();
    let mut pooled: Vec<PooledFile> = Vec::new();
    let mut envelope = 0;
    for c in &calls {
        let files: Vec<(String, FileVerdict)> = c
            .files
            .iter()
            .map(|f| {
                (
                    f.path.clone(),
                    FileVerdict {
                        chars: f.chars,
                        via: judge(&f.path),
                    },
                )
            })
            .collect();
        let used: usize = files.iter().filter(|(_, f)| f.via != Via::None).map(|(_, f)| f.chars).sum();
        for (path, f) in &files {
            match pooled.iter_mut().find(|p| p.path == *path) {
                Some(p) => p.chars += f.chars,
                None => pooled.push(PooledFile {
                    path: path.clone(),
                    chars: f.chars,
                    via: f.via.clone(),
                }),
            }
            envelope += f.chars;
        }
        per_call.push(CallAllocation {
            envelope: c.envelope,
            used,
            efficiency: if c.envelope > 0 {
                used as f64 / c.envelope as f64
            } else {
                0.0
            },
            files: files.into_iter().map(|(_, f)| f).collect(),
        });
    }
    pooled.sort_by_key(|file| std::cmp::Reverse(file.chars));
    let used: usize = pooled.iter().filter(|f| f.via != Via::None).map(|f| f.chars).sum();
    let used_path: usize = pooled.iter().filter(|f| f.via == Via::Path).map(|f| f.chars).sum();
    let ratio = |n: usize| {
        if envelope > 0 {
            n as f64 / envelope as f64
        } else {
            0.0
        }
    };
    Allocation {
        calls: per_call,
        files_used: pooled.iter().filter(|f| f.via != Via::None).count(),
        files: pooled,
        envelope,
        used,
        efficiency: ratio(used),
        efficiency_path: ratio(used_path),
        has_answer: !js::trim(answer_text).is_empty(),
    }
}

/// The text of every explore response that did not fail, in order: for callers that only have the
/// raw events (`parse-session`), as the script's `collectExploreTexts`.
pub(crate) fn collect_explore_texts(events: &[Value]) -> Vec<String> {
    let mut name_by_id: HashMap<String, String> = HashMap::new();
    let mut texts = Vec::new();
    for ev in events {
        let Some(content) = ev.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else {
            continue;
        };
        for b in content {
            match str_field(b, "type") {
                Some("tool_use") => {
                    name_by_id.insert(js::string(b.get("id")), js::string(b.get("name")));
                }
                Some("tool_result")
                    if !js::truthy(b.get("is_error"))
                        && name_by_id.get(&js::string(b.get("tool_use_id"))).is_some_and(|n| is_explore_tool(n)) =>
                {
                    texts.push(text_of(b.get("content")));
                }
                _ => {}
            }
        }
    }
    texts
}

/// The final answer: every `result` event's text, else the last main-thread assistant text.
pub(crate) fn final_answer_text(events: &[Value]) -> String {
    let answers: Vec<&str> = events
        .iter()
        .filter(|e| str_field(e, "type") == Some("result"))
        .filter_map(|e| str_field(e, "result"))
        .collect();
    if !answers.is_empty() {
        return answers.join("\n\n");
    }
    let mut last = String::new();
    for ev in events {
        if str_field(ev, "type") != Some("assistant") || js::nullish(ev.get("parent_tool_use_id")).is_some() {
            continue;
        }
        let text: String = ev
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|b| str_field(b, "type") == Some("text"))
            .map(|b| str_field(b, "text").unwrap_or("").to_string())
            .collect();
        if !js::trim(&text).is_empty() {
            last = text;
        }
    }
    last
}

/// The allocation block, as printed under a run.
pub(crate) fn format_allocation(a: &Allocation, indent: &str) -> String {
    if a.calls.is_empty() {
        return format!(
            "{indent}Explore allocation: no codegraphV_explore responses with source sections"
        );
    }
    let pct = |f: f64| format!("{}%", js::to_fixed(f * 100.0, 1));
    let n = |x: usize| js::locale(x as f64);
    let mut out = vec![
        format!(
            "{indent}Explore allocation — share of returned bytes the answer used ({} call{}, {} file{}):",
            a.calls.len(),
            plural(a.calls.len()),
            a.files.len(),
            plural(a.files.len())
        ),
        format!(
            "{indent}  efficiency {}  {} of {} chars   ({}/{} files cited; path-cited alone {})",
            js::pad_start(&pct(a.efficiency), 6),
            n(a.used),
            n(a.envelope),
            a.files_used,
            a.files.len(),
            pct(a.efficiency_path)
        ),
    ];
    if !a.has_answer {
        out.push(format!(
            "{indent}  !! no final answer text found — efficiency is not meaningful for this run"
        ));
    }
    for (i, c) in a.calls.iter().enumerate() {
        out.push(format!(
            "{indent}  call {}: {}  {}/{} chars  {}/{} files",
            i + 1,
            js::pad_start(&pct(c.efficiency), 6),
            n(c.used),
            n(c.envelope),
            c.files.iter().filter(|f| f.via != Via::None).count(),
            c.files.len()
        ));
    }
    for f in a.files.iter().take(12) {
        let share = if a.envelope > 0 {
            f.chars as f64 / a.envelope as f64
        } else {
            0.0
        };
        let why = match &f.via {
            Via::Symbol(s) => format!("symbol `{s}`"),
            Via::Path => "path".into(),
            Via::None => "—".into(),
        };
        out.push(format!(
            "{indent}  {} {} {}  {}  {why}",
            if f.via != Via::None { '*' } else { ' ' },
            js::pad_start(&pct(share), 6),
            js::pad_start(&f.chars.to_string(), 6),
            f.path
        ));
    }
    if a.files.len() > 12 {
        out.push(format!("{indent}    … {} more files", a.files.len() - 12));
    }
    out.push(format!(
        "{indent}  note: relative metric — attribution is by citation, so compare builds on the same question, not absolutes."
    ));
    out.join("\n")
}

/// Tools that carry no signal about whether the previous response was enough.
const TRANSPARENT_TOOLS: [&str; 2] = ["ToolSearch", "TodoWrite"];
/// Tools that hand the work to a subagent, whose thread is judged instead.
const DELEGATION_TOOLS: [&str; 2] = ["Agent", "Task"];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Bucket {
    ExploreAgain,
    ReadReturned,
    ReadMissed,
    Search,
    Sufficient,
}

/// Buckets, worst to best, with their summary labels.
pub(crate) const SUFFICIENCY: [(Bucket, &str, &str); 5] = [
    (Bucket::ExploreAgain, "explore again", "insufficient: did not answer"),
    (Bucket::ReadReturned, "Read a file we returned", "allocation: right file, wrong bytes"),
    (Bucket::ReadMissed, "Read a file we did not return", "recall: file never surfaced"),
    (Bucket::Search, "Grep/Glob", "recall (weak): still hunting for the file"),
    (Bucket::Sufficient, "moved on / answered", "sufficient"),
];

/// A Bash command's retrieval intent: reading a file, or searching.
enum Intent {
    Read(String),
    Search,
}

/// @param command: the shell command.
fn bash_intent(command: &str) -> Option<Intent> {
    static READ: LazyLock<Regex> = LazyLock::new(|| {
        let s = js::SPACE;
        js::regex(&format!(
            r"(?:\A|[;&|]|\$\(|`){s}*(?:sudo{s}+)?(?:cat|bat|head|tail|less|more|nl|sed|awk){s}+([^\n|;&]*)"
        ))
    });
    static SEARCH: LazyLock<Regex> = LazyLock::new(|| {
        let s = js::SPACE;
        js::regex(&format!(
            r"(?:\A|[;&|]|\$\(|`){s}*(?:sudo{s}+)?(?:grep|egrep|fgrep|rg|ag|ack|find|fd|ls|tree)\b"
        ))
    });
    static WRITES: LazyLock<Regex> =
        LazyLock::new(|| js::regex(&format!(">{}*{}", js::SPACE, js::NOT_SPACE)));
    static NUMERIC: LazyLock<Regex> = LazyLock::new(|| js::regex(r#"\A['"]?\d"#));
    // A heredoc or a redirect writes a file.
    if !command.contains("<<") && !js::test(&WRITES, command) {
        if let Some(m) = js::first(&READ, command) {
            let path = js::group(&m, 1)
                .split(js::is_space)
                .filter(|a| !a.is_empty() && !a.starts_with('-') && !js::test(&NUMERIC, a)).rfind(|a| a.contains('/') || a.contains('.'));
            if let Some(path) = path {
                let path = path.strip_prefix(['\'', '"']).unwrap_or(path);
                let path = path.strip_suffix(['\'', '"']).unwrap_or(path);
                return Some(Intent::Read(path.to_string()));
            }
        }
    }
    js::test(&SEARCH, command).then_some(Intent::Search)
}

struct Action {
    msg_id: String,
    id: String,
    name: String,
    input: Value,
}

impl Action {
    fn input(&self, key: &str) -> Option<&Value> {
        js::nullish(self.input.get(key))
    }
    fn command(&self) -> String {
        let command = self.input.get("command");
        if js::truthy(command) {
            js::string(command)
        } else {
            String::new()
        }
    }
}

struct Reaction {
    bucket: Bucket,
    next: String,
}

fn reaction_of(action: &Action, returned: &[String], mentioned: &[String], earlier: &[String]) -> Reaction {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| js::regex(r"\Amcp__[^_]*__"));
    let read_of = |path: Option<&Value>, prefix: &str| {
        let path = path.map(|p| js::string(Some(p))).unwrap_or_default();
        let normalized = norm_path(&path);
        let last = normalized.rsplit('/').next().unwrap_or("");
        let base = if last.is_empty() { path.as_str() } else { last };
        if returned.iter().any(|r| same_path(&path, r)) {
            return Reaction {
                bucket: Bucket::ReadReturned,
                next: format!("{prefix}Read {base}"),
            };
        }
        if earlier.iter().any(|r| same_path(&path, r)) {
            return Reaction {
                bucket: Bucket::ReadReturned,
                next: format!("{prefix}Read {base} (returned by an earlier explore)"),
            };
        }
        let named = mentioned.iter().any(|m| same_path(&path, m));
        Reaction {
            bucket: Bucket::ReadMissed,
            next: format!(
                "{prefix}Read {base}{}",
                if named { " (named, not returned)" } else { "" }
            ),
        }
    };
    let name = action.name.as_str();
    if name.contains(NAME) {
        let short = match js::first(&PREFIX, name) {
            Some(m) => name[m.get(0).expect("group 0").end()..].to_string(),
            None => name.to_string(),
        };
        return Reaction {
            bucket: Bucket::ExploreAgain,
            next: short,
        };
    }
    match name {
        "Read" | "NotebookRead" => {
            read_of(action.input("file_path").or_else(|| action.input("notebook_path")), "")
        }
        "Grep" | "Glob" => Reaction {
            bucket: Bucket::Search,
            next: name.to_string(),
        },
        "Bash" => match bash_intent(&action.command()) {
            Some(Intent::Read(path)) => read_of(Some(&Value::String(path)), "Bash "),
            Some(Intent::Search) => Reaction {
                bucket: Bucket::Search,
                next: "Bash search".into(),
            },
            None => Reaction {
                bucket: Bucket::Sufficient,
                next: name.to_string(),
            },
        },
        _ => Reaction {
            bucket: Bucket::Sufficient,
            next: name.to_string(),
        },
    }
}

/// Is this action one of the ways an agent gets file bytes into its context?
fn is_file_access(a: &Action) -> bool {
    matches!(a.name.as_str(), "Read" | "NotebookRead" | "Grep" | "Glob")
        || (a.name == "Bash" && bash_intent(&a.command()).is_some())
}

struct SufficiencyCall {
    thread: String,
    query: String,
    files: usize,
    bucket: Bucket,
    next: String,
}

pub struct Sufficiency {
    calls: Vec<SufficiencyCall>,
    pub(crate) errors: usize,
    concurrent: usize,
}

impl Allocation {
    /// Explore calls whose response had source sections.
    pub(crate) fn call_count(&self) -> usize {
        self.calls.len()
    }
}

impl Sufficiency {
    /// Answered explore calls: every judged call.
    pub(crate) fn answered(&self) -> usize {
        self.calls.len()
    }

    /// Answered calls whose next action fell in `bucket`.
    pub(crate) fn count(&self, bucket: Bucket) -> usize {
        self.calls.iter().filter(|c| c.bucket == bucket).count()
    }
}

/// Every explore file section path of a response.
fn explore_returned_files(text: &str) -> Vec<String> {
    parse_explore_call(text).files.into_iter().map(|f| f.path).collect()
}

/// Bucket every answered explore call by what the agent did next in the same thread: the main
/// thread, or a subagent's (`parent_tool_use_id`). A call in the same message predates the
/// response and is counted as concurrent; a delegation is judged by the subagent's first call.
pub(crate) fn classify_sufficiency(events: &[Value]) -> Sufficiency {
    static PATH_TOKEN: LazyLock<Regex> =
        LazyLock::new(|| js::regex(r"(?:[\w@.+-]+/)+[\w@.+-]+\.[A-Za-z]\w*"));
    let mut threads: Vec<(String, Vec<Action>)> = Vec::new();
    let mut name_by_id: HashMap<String, String> = HashMap::new();
    let mut text_by_id: HashMap<String, String> = HashMap::new();
    for ev in events {
        let Some(content) = ev.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else {
            continue;
        };
        let thread = js::nullish(ev.get("parent_tool_use_id"))
            .map(|t| js::string(Some(t)))
            .unwrap_or_else(|| "main".into());
        match str_field(ev, "type") {
            Some("assistant") => {
                let at = match threads.iter().position(|(t, _)| *t == thread) {
                    Some(at) => at,
                    None => {
                        threads.push((thread.clone(), Vec::new()));
                        threads.len() - 1
                    }
                };
                let message_id = ev["message"].get("id");
                for b in content {
                    if str_field(b, "type") != Some("tool_use") {
                        continue;
                    }
                    let list = &mut threads[at].1;
                    let id = js::string(b.get("id"));
                    let name = js::string(b.get("name"));
                    name_by_id.insert(id.clone(), name.clone());
                    let msg_id = if js::truthy(message_id) {
                        js::string(message_id)
                    } else {
                        format!("#{thread}-{}", list.len())
                    };
                    let input = b
                        .get("input")
                        .filter(|i| js::truthy(Some(i)))
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Default::default()));
                    list.push(Action {
                        msg_id,
                        id,
                        name,
                        input,
                    });
                }
            }
            Some("user") => {
                for b in content {
                    if str_field(b, "type") != Some("tool_result") {
                        continue;
                    }
                    let use_id = js::string(b.get("tool_use_id"));
                    let name = name_by_id.get(&use_id).cloned().unwrap_or_default();
                    if is_explore_tool(&name) && !js::truthy(b.get("is_error")) {
                        text_by_id.insert(use_id, text_of(b.get("content")));
                    }
                }
            }
            _ => {}
        }
    }

    let (mut calls, mut errors, mut concurrent) = (Vec::new(), 0, 0);
    let through_delegation = |action: &Action, returned: &[String], mentioned: &[String], earlier: &[String]| {
        let first = threads
            .iter()
            .find(|(t, _)| *t == action.id)
            .and_then(|(_, list)| {
                list.iter().find(|x| {
                    !TRANSPARENT_TOOLS.contains(&x.name.as_str())
                        && !DELEGATION_TOOLS.contains(&x.name.as_str())
                })
            });
        match first {
            None => Reaction {
                bucket: Bucket::Sufficient,
                next: action.name.clone(),
            },
            Some(first) => {
                let r = reaction_of(first, returned, mentioned, earlier);
                Reaction {
                    bucket: r.bucket,
                    next: format!("{} → {}", action.name, r.next),
                }
            }
        }
    };
    for (thread, actions) in &threads {
        let mut earlier: Vec<String> = Vec::new();
        for (i, a) in actions.iter().enumerate() {
            if !is_explore_tool(&a.name) {
                continue;
            }
            let Some(text) = text_by_id.get(&a.id) else {
                errors += 1;
                continue;
            };
            let returned = explore_returned_files(text);
            let mentioned: Vec<String> = js::captures(&PATH_TOKEN, text)
                .iter()
                .map(|m| js::group(m, 0).to_string())
                .collect();
            let mut reaction = Reaction {
                bucket: Bucket::Sufficient,
                next: "(final answer)".into(),
            };
            for b in &actions[i + 1..] {
                if b.msg_id == a.msg_id {
                    if is_file_access(b) {
                        concurrent += 1;
                    }
                    continue;
                }
                if TRANSPARENT_TOOLS.contains(&b.name.as_str()) {
                    continue;
                }
                reaction = if DELEGATION_TOOLS.contains(&b.name.as_str()) {
                    through_delegation(b, &returned, &mentioned, &earlier)
                } else {
                    reaction_of(b, &returned, &mentioned, &earlier)
                };
                break;
            }
            earlier.extend(returned.iter().cloned());
            calls.push(SufficiencyCall {
                thread: thread.clone(),
                query: a.input("query").map(|q| js::string(Some(q))).unwrap_or_default(),
                files: returned.len(),
                bucket: reaction.bucket,
                next: reaction.next,
            });
        }
    }
    Sufficiency {
        calls,
        errors,
        concurrent,
    }
}

/// The sufficiency block, as printed under a run.
pub(crate) fn format_sufficiency(f: &Sufficiency, indent: &str) -> String {
    let answered = f.answered();
    if answered == 0 {
        let errors = if f.errors > 0 {
            format!(" ({} errored or never returned)", f.errors)
        } else {
            String::new()
        };
        return format!("{indent}Explore sufficiency: no answered codegraphV_explore calls{errors}");
    }
    let pct = |n: usize| format!("{}%", js::to_fixed((n as f64 / answered as f64) * 100.0, 0));
    let mut out = vec![format!(
        "{indent}Explore sufficiency — what the agent did NEXT ({answered} answered call{}):",
        plural(answered)
    )];
    for (bucket, label, meaning) in SUFFICIENCY {
        let count = f.count(bucket);
        out.push(format!(
            "{indent}  {} {}  {}{meaning}",
            js::pad_start(&count.to_string(), 3),
            js::pad_start(&pct(count), 4),
            js::pad_end(label, 31)
        ));
    }
    for (i, c) in f.calls.iter().enumerate() {
        let q = if js::len(&c.query) > 46 {
            format!("{}…", js::head(&c.query, 45))
        } else {
            c.query.clone()
        };
        let place = if c.thread != "main" { " [subagent]" } else { "" };
        out.push(format!(
            "{indent}  {}.{place} \"{q}\" [{} file{}] → {}",
            i + 1,
            c.files,
            plural(c.files),
            c.next
        ));
    }
    let mut notes = Vec::new();
    if f.errors > 0 {
        notes.push(format!(
            "{} errored/unanswered call{} (not bucketed)",
            f.errors,
            plural(f.errors)
        ));
    }
    if f.concurrent > 0 {
        notes.push(format!(
            "{} file-access call{} in the SAME message as an explore (not a reaction)",
            f.concurrent,
            plural(f.concurrent)
        ));
    }
    if !notes.is_empty() {
        out.push(format!("{indent}  note: {}", notes.join(" · ")));
    }
    out.join("\n")
}

/// `JSON.stringify` of the per-tool call counts, in first-call order.
fn counts_json(counts: &[(String, usize)]) -> String {
    let inner: Vec<String> = counts
        .iter()
        .map(|(name, n)| format!("{}:{n}", js::quote(name)))
        .collect();
    format!("{{{}}}", inner.join(","))
}

/// The nominal window from `CG_WINDOW_TOKENS`, else 200k. Unlike the script, which reads junk as
/// NaN, a value that is not a positive number is an error.
pub fn window_tokens(value: Option<&str>) -> Result<f64, String> {
    match value.filter(|v| !v.is_empty()) {
        None => Ok(DEFAULT_WINDOW_TOKENS),
        Some(v) => js::trim(v)
            .parse::<f64>()
            .ok()
            .filter(|x| x.is_finite() && *x > 0.0)
            .ok_or_else(|| format!("CG_WINDOW_TOKENS={v}: not a positive number")),
    }
}

/// The whole report for one session, as the script prints it.
pub fn report(
    files: &[String],
    brief: bool,
    answer_globs: &[String],
    envelope: bool,
    window: f64,
) -> Result<String, String> {
    let s = parse_session(files, window)?;
    let mut out = String::new();
    let mut line = |text: &str| {
        out.push_str(text);
        out.push('\n');
    };
    let names: Vec<&str> = s
        .files
        .iter()
        .map(|f| f.rsplit('/').next().unwrap_or(""))
        .collect();
    line(&format!("\n=== {} ===", names.join(" + ")));
    line(&format!(
        "codegraphV tools exposed: {}{}",
        s.init_tools.map_or("?".into(), |n| n.to_string()),
        if s.raced {
            "  [MCP COLD-START RACE — tool call hit \"No such tool available\"]"
        } else {
            ""
        }
    ));
    if s.cli_contaminated > 0 {
        line(&format!(
            "!! {} codegraphV CLI call{} RETURNED OUTPUT via Bash — if this is a without-arm, the run is CONTAMINATED",
            s.cli_contaminated,
            plural(s.cli_contaminated)
        ));
    } else if s.cli_calls > 0 {
        line(&format!(
            "   ({} codegraphV CLI attempt{} blocked — no output entered the window)",
            s.cli_calls,
            plural(s.cli_calls)
        ));
    }
    line(&format!("\nTool calls ({}):", s.tool_calls.len()));
    line(&format!("  by type: {}", counts_json(&s.counts)));
    if !brief {
        for (i, tc) in s.tool_calls.iter().enumerate() {
            line(&format!("  {}. {tc}", i + 1));
        }
    }
    if let Some(result) = &s.result {
        let segments = if s.results.len() > 1 {
            let subtypes: Vec<String> = s
                .results
                .iter()
                .map(|r| match js::nullish(r.get("subtype")) {
                    None => String::new(),
                    some => js::string(some),
                })
                .collect();
            format!(" | {} segments ({})", s.results.len(), subtypes.join(","))
        } else {
            String::new()
        };
        line(&format!(
            "\nResult: {} | duration {}s | turns {}{segments}",
            js::string(result.get("subtype")),
            js::to_fixed(s.dur, 0),
            s.turns
        ));
        line(&format!(
            "  tokens processed: {} | cost ${}",
            js::locale(s.processed),
            js::to_fixed(s.cost, 3)
        ));
    }
    line("");
    line(&format_occupancy(&s, "  "));
    line("");
    line(&format_sufficiency(&s.sufficiency, "  "));
    line("");
    line(&format_allocation(&s.allocation, "  "));
    if envelope || !answer_globs.is_empty() {
        line("");
        line(&format_envelope(&s.explore_texts, answer_globs, "  ")?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    //! The script's `--selftest` checks, one assertion each, named as there; the builders write
    //! the event shapes Claude Code emits, as the script's do.
    use super::*;
    use serde_json::json;

    const EXPLORE: &str = "mcp__codegraph__codegraph_explore";
    const EXPLORE_V: &str = "mcp__codegraphV__codegraphV_explore";

    /// A request: one assistant event per content block, all with the same id and usage.
    fn req(ctx: u64, id: &str, blocks: Vec<Value>) -> Vec<String> {
        blocks
            .into_iter()
            .map(|b| {
                json!({"type": "assistant", "message": {"id": id, "content": [b], "usage": {
                    "input_tokens": ctx, "cache_read_input_tokens": 0,
                    "cache_creation_input_tokens": 0, "output_tokens": 2}}})
                .to_string()
            })
            .collect()
    }
    fn tool(id: &str, name: &str, input: Value) -> Value {
        json!({"type": "tool_use", "id": id, "name": name, "input": input})
    }
    fn text(t: &str) -> Value {
        json!({"type": "text", "text": t})
    }
    fn res(id: &str, chars: usize) -> Vec<String> {
        vec![json!({"type": "user", "message": {"content": [{"type": "tool_result",
            "tool_use_id": id, "content": [{"type": "text", "text": "x".repeat(chars)}]}]}})
        .to_string()]
    }
    fn done() -> Vec<String> {
        vec![json!({"type": "result", "subtype": "success", "duration_ms": 1000,
            "total_cost_usd": 0.1, "usage": {}})
        .to_string()]
    }
    fn result_with(answer: &str) -> Vec<String> {
        vec![json!({"type": "result", "subtype": "success", "duration_ms": 1000,
            "total_cost_usd": 0.1, "usage": {}, "result": answer})
        .to_string()]
    }
    fn tool_result(id: &str, body: &str, is_error: bool) -> Vec<String> {
        let mut result = json!({"type": "tool_result", "tool_use_id": id,
            "content": [{"type": "text", "text": body}]});
        if is_error {
            result["is_error"] = json!(true);
        }
        vec![json!({"type": "user", "message": {"content": [result]}}).to_string()]
    }
    /// An explore response: one `` **`path`** `` section per returned file, then `extra`.
    fn explore_res(id: &str, paths: &[&str], extra: &str, is_error: bool) -> Vec<String> {
        let body = paths
            .iter()
            .map(|p| format!("**`{p}`** — fn(function)\n\n1\tcode here\n"))
            .collect::<Vec<_>>()
            .join("\n")
            + extra;
        tool_result(id, &body, is_error)
    }
    /// The same events, interleaved from a subagent's thread.
    fn sub(parent: &str, lines: Vec<String>) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                let mut v: Value = serde_json::from_str(l).unwrap();
                v["parent_tool_use_id"] = json!(parent);
                v.to_string()
            })
            .collect()
    }
    fn events(parts: Vec<Vec<String>>) -> Vec<Value> {
        parts
            .concat()
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
    fn session(parts: Vec<Vec<String>>) -> Session {
        session_of(Vec::new(), &events(parts), DEFAULT_WINDOW_TOKENS)
    }
    fn suff(parts: Vec<Vec<String>>) -> Sufficiency {
        classify_sufficiency(&events(parts))
    }
    fn near(name: &str, got: f64, want: f64, tol: f64) {
        assert!((got - want).abs() <= tol, "{name}: got {got}, want {want} ±{tol}");
    }
    fn residual(o: &Occupancy, f: Family) -> f64 {
        o.residual[f as usize]
    }

    #[test]
    fn attribution_splits_each_gap_by_measured_chars_per_token() {
        let s = session(vec![
            req(10000, "m1", vec![tool("t1", EXPLORE, json!({}))]),
            res("t1", 10000),
            req(14000, "m2", vec![tool("t2", "Read", json!({}))]),
            res("t2", 5000),
            req(16000, "m3", vec![text("done")]),
            done(),
        ]);
        let o = &s.occupancy;
        near("chars/token", o.chars_per_token * 1000.0, 2500.0, 30.0);
        near("codegraph residual", residual(o, Family::Codegraph), 4000.0, 60.0);
        near("Read residual", residual(o, Family::Read), 2000.0, 40.0);
        near("file-access residual", o.residual_file_access, 2000.0, 40.0);
        near("final context", o.ctx_final, 16000.0, 0.0);
        near("fixed base", o.ctx_base, 10000.0, 0.0);
        near("nothing evicted", o.evicted, 0.0, 1.0);
    }

    #[test]
    fn usage_counts_once_per_message_id() {
        let thinking = || json!({"type": "thinking", "thinking": ""});
        let s = session(vec![
            req(10000, "m1", vec![thinking(), tool("t1", EXPLORE, json!({}))]),
            res("t1", 10000),
            req(14000, "m2", vec![thinking(), tool("t2", "Read", json!({}))]),
            res("t2", 5000),
            req(16000, "m3", vec![text("done")]),
            done(),
        ]);
        near("turns deduped by message.id", s.turns as f64, 3.0, 0.0);
        near(
            "codegraph residual (deduped)",
            residual(&s.occupancy, Family::Codegraph),
            4000.0,
            60.0,
        );
    }

    #[test]
    fn a_compaction_clears_everything_resident_before_it() {
        let s = session(vec![
            req(10000, "m1", vec![tool("t1", EXPLORE, json!({}))]),
            res("t1", 10000),
            req(14000, "m2", vec![tool("t2", EXPLORE, json!({}))]),
            vec![json!({"type": "system", "subtype": "compact_boundary"}).to_string()],
            res("t2", 5000),
            req(8000, "m3", vec![text("done")]),
            done(),
        ]);
        let o = &s.occupancy;
        near(
            "post-compaction residual = last result only",
            residual(o, Family::Codegraph),
            2000.0,
            40.0,
        );
        near(
            "contributed still counts both",
            o.contributed[Family::Codegraph as usize],
            6000.0,
            80.0,
        );
    }

    #[test]
    fn a_shedding_gap_evicts_the_oldest_results_first() {
        let s = session(vec![
            req(10000, "m1", vec![tool("t1", EXPLORE, json!({}))]),
            res("t1", 10000),
            req(14000, "m2", vec![tool("t2", "Read", json!({}))]),
            res("t2", 10000),
            req(14500, "m3", vec![text("done")]),
            done(),
        ]);
        let o = &s.occupancy;
        near(
            "FIFO evicted the older codegraph result",
            residual(o, Family::Codegraph),
            500.0,
            60.0,
        );
        near("newer Read result survives", residual(o, Family::Read), 4000.0, 60.0);
        near("eviction recorded", o.evicted, 3500.0, 60.0);
    }

    #[test]
    fn families_queue_in_the_order_they_first_appear_in_a_gap() {
        // Bash before explore in one gap: a later shed evicts Bash first, not by report order.
        let s = session(vec![
            req(
                10000,
                "m1",
                vec![
                    tool("b1", "Bash", json!({})),
                    tool("e1", EXPLORE, json!({})),
                ],
            ),
            res("b1", 5000),
            res("e1", 5000),
            req(14000, "m2", vec![tool("r1", "Read", json!({}))]),
            res("r1", 5000),
            req(14500, "m3", vec![text("done")]),
            done(),
        ]);
        let o = &s.occupancy;
        near(
            "Bash, first in the gap, is evicted first",
            residual(o, Family::Bash),
            500.0,
            60.0,
        );
        near(
            "explore survives whole",
            residual(o, Family::Codegraph),
            2000.0,
            60.0,
        );
    }

    #[test]
    fn segments_stitch_into_one_context() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, parts: Vec<Vec<String>>| {
            let path = dir.path().join(name);
            std::fs::write(&path, parts.concat().join("\n") + "\n").unwrap();
            path.to_string_lossy().into_owned()
        };
        let a = write(
            "seg1.jsonl",
            vec![
                req(10000, "m1", vec![tool("t1", EXPLORE, json!({}))]),
                res("t1", 10000),
                req(14000, "m2", vec![text("answer one")]),
                done(),
            ],
        );
        let b = write(
            "seg2.jsonl",
            vec![
                req(
                    14600,
                    "m3",
                    vec![text("answer two, from what is already here")],
                ),
                done(),
            ],
        );
        let s = parse_session(&[a, b], DEFAULT_WINDOW_TOKENS).unwrap();
        near("stitched turns", s.turns as f64, 3.0, 0.0);
        near(
            "residual carries into turn 2",
            residual(&s.occupancy, Family::Codegraph),
            4000.0,
            60.0,
        );
        near("stitched final context", s.occupancy.ctx_final, 14600.0, 0.0);
        near("stitched cost sums segments", s.cost * 100.0, 20.0, 0.1);
    }

    fn one_shot(next: Value) -> SufficiencyCall {
        let id = next["id"].as_str().unwrap().to_string();
        suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(12000, "m2", vec![next]),
            res(&id, 100),
            done(),
        ])
        .calls
        .remove(0)
    }

    #[test]
    fn each_explore_is_bucketed_by_the_next_action() {
        let f = suff(vec![
            req(
                10000,
                "m1",
                vec![tool(
                    "e1",
                    EXPLORE,
                    json!({"query": "res.send Content-Type ETag generation"}),
                )],
            ),
            explore_res("e1", &["lib/response.js", "lib/utils.js"], "", false),
            req(
                12000,
                "m2",
                vec![tool(
                    "e2",
                    EXPLORE,
                    json!({"query": "response.js res.send function body"}),
                )],
            ),
            explore_res("e2", &["lib/response.js"], "", false),
            req(
                14000,
                "m3",
                vec![tool(
                    "r1",
                    "Read",
                    json!({"file_path": "/private/tmp/t-base/lib/response.js"}),
                )],
            ),
            res("r1", 3722),
            req(15000, "m4", vec![text("done")]),
            done(),
        ]);
        assert_eq!(f.calls.len(), 2, "two answered explore calls");
        assert_eq!(
            f.calls[0].bucket,
            Bucket::ExploreAgain,
            "explore → explore = insufficient"
        );
        assert_eq!(
            f.calls[1].bucket,
            Bucket::ReadReturned,
            "explore → Read of a returned file (abs path)"
        );

        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res(
                "e1",
                &["lib/response.js"],
                "\n**Flow**\n1. lib/router/index.js:42 handle\n",
                false,
            ),
            req(
                12000,
                "m2",
                vec![tool("r1", "Read", json!({"file_path": "/t/lib/router/index.js"}))],
            ),
            res("r1", 100),
            done(),
        ]);
        assert_eq!(
            f.calls[0].bucket,
            Bucket::ReadMissed,
            "explore → Read of a named-but-unreturned file"
        );
        assert!(
            f.calls[0].next.ends_with("(named, not returned)"),
            "  …flagged as named"
        );

        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(
                12000,
                "m2",
                vec![tool("r1", "Read", json!({"file_path": "/t/lib/never/mentioned.js"}))],
            ),
            res("r1", 100),
            done(),
        ]);
        assert_eq!(
            f.calls[0].bucket,
            Bucket::ReadMissed,
            "explore → Read of a file never surfaced"
        );
        assert!(!f.calls[0].next.contains("(named"), "  …not flagged as named");

        let bash = |command: &str| tool("b1", "Bash", json!({ "command": command }));
        assert_eq!(
            one_shot(tool("g1", "Grep", json!({"pattern": "send"}))).bucket,
            Bucket::Search,
            "explore → Grep"
        );
        assert_eq!(
            one_shot(tool("g1", "Glob", json!({"pattern": "**/*.js"}))).bucket,
            Bucket::Search,
            "explore → Glob"
        );
        assert_eq!(
            one_shot(bash("sed -n '100,200p' lib/response.js")).bucket,
            Bucket::ReadReturned,
            "explore → Bash sed of a returned file"
        );
        assert_eq!(
            one_shot(bash("grep -rn send lib/")).bucket,
            Bucket::Search,
            "explore → Bash grep"
        );
        assert_eq!(
            one_shot(bash("cat > /tmp/note.md <<'EOF'\nx\nEOF")).bucket,
            Bucket::Sufficient,
            "explore → Bash that writes a file is not a read"
        );
        assert_eq!(
            one_shot(bash("npm test")).bucket,
            Bucket::Sufficient,
            "explore → Bash npm test = moved on"
        );
        assert_eq!(
            one_shot(tool("x1", "Edit", json!({"file_path": "/t/lib/response.js"}))).bucket,
            Bucket::Sufficient,
            "explore → Edit = sufficient"
        );
    }

    #[test]
    fn an_answer_a_same_message_read_and_bookkeeping_are_not_reactions() {
        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(12000, "m2", vec![text("here is how it works")]),
            done(),
        ]);
        assert_eq!(f.calls[0].bucket, Bucket::Sufficient, "explore → final answer");
        assert_eq!(
            f.calls[0].next, "(final answer)",
            "  …labelled as the final answer"
        );

        let f = suff(vec![
            req(
                10000,
                "m1",
                vec![
                    tool("e1", EXPLORE, json!({"query": "q"})),
                    tool("r1", "Read", json!({"file_path": "/t/lib/response.js"})),
                ],
            ),
            explore_res("e1", &["lib/response.js"], "", false),
            res("r1", 100),
            req(
                12000,
                "m2",
                vec![tool("x1", "Edit", json!({"file_path": "/t/lib/response.js"}))],
            ),
            res("x1", 20),
            done(),
        ]);
        assert_eq!(
            f.calls[0].bucket,
            Bucket::Sufficient,
            "same-message Read is not a reaction"
        );
        assert_eq!(f.concurrent, 1, "  …counted as concurrent instead");

        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(12000, "m2", vec![tool("t1", "TodoWrite", json!({}))]),
            res("t1", 20),
            req(
                13000,
                "m3",
                vec![tool("r1", "Read", json!({"file_path": "/t/lib/response.js"}))],
            ),
            res("r1", 100),
            done(),
        ]);
        assert_eq!(
            f.calls[0].bucket,
            Bucket::ReadReturned,
            "bookkeeping tools are stepped over"
        );

        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "first"}))]),
            explore_res("e1", &["lib/response.js", "lib/utils.js"], "", false),
            req(11000, "m2", vec![tool("e2", EXPLORE, json!({"query": "second"}))]),
            explore_res("e2", &["lib/response.js"], "", false),
            req(
                12000,
                "m3",
                vec![tool("r1", "Read", json!({"file_path": "/t/lib/utils.js"}))],
            ),
            res("r1", 400),
            done(),
        ]);
        assert_eq!(
            f.calls[1].bucket,
            Bucket::ReadReturned,
            "re-read of an earlier explore’s file is allocation, not recall"
        );
        assert_eq!(
            f.calls[1].next, "Read utils.js (returned by an earlier explore)",
            "  …and says which explore returned it"
        );
    }

    #[test]
    fn subagent_threads_are_judged_apart() {
        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(
                12000,
                "m2",
                vec![tool("a1", "Agent", json!({"subagent_type": "Explore"}))],
            ),
            sub(
                "a1",
                req(
                    0,
                    "sm1",
                    vec![tool("sb1", "Bash", json!({"command": "grep -rn nonce lib/"}))],
                ),
            ),
            sub("a1", res("sb1", 400)),
            req(14000, "m3", vec![text("done")]),
            res("a1", 900),
            done(),
        ]);
        assert_eq!(
            f.calls[0].bucket,
            Bucket::Search,
            "delegation is judged by what the subagent did"
        );
        assert_eq!(f.calls[0].next, "Agent → Bash search", "  …and says so");

        let f = suff(vec![
            req(
                10000,
                "m1",
                vec![tool("a1", "Agent", json!({"subagent_type": "Explore"}))],
            ),
            sub(
                "a1",
                req(0, "sm1", vec![tool("e1", EXPLORE, json!({"query": "sub q"}))]),
            ),
            sub("a1", explore_res("e1", &["lib/response.js"], "", false)),
            req(
                11000,
                "m2",
                vec![tool("e2", EXPLORE, json!({"query": "parent q"}))],
            ),
            explore_res("e2", &["lib/other.js"], "", false),
            sub(
                "a1",
                req(
                    0,
                    "sm2",
                    vec![tool("sr1", "Read", json!({"file_path": "/t/lib/response.js"}))],
                ),
            ),
            sub("a1", res("sr1", 400)),
            req(13000, "m3", vec![text("done")]),
            done(),
        ]);
        assert_eq!(f.calls.len(), 2, "both threads bucketed");
        let by_query = |q: &str| f.calls.iter().find(|c| c.query == q).unwrap().bucket;
        assert_eq!(
            by_query("parent q"),
            Bucket::Sufficient,
            "parent explore is not blamed for a subagent Read"
        );
        assert_eq!(
            by_query("sub q"),
            Bucket::ReadReturned,
            "subagent explore is judged in its own thread"
        );

        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            explore_res("e1", &[], "not indexed", true),
            req(
                12000,
                "m2",
                vec![tool("r1", "Read", json!({"file_path": "/t/lib/response.js"}))],
            ),
            res("r1", 100),
            done(),
        ]);
        assert_eq!(f.calls.len(), 0, "errored explore is not bucketed");
        assert_eq!(f.errors, 1, "  …but is counted");
    }

    fn alloc(files: &[(&str, &str, usize)], answer: &str) -> Allocation {
        let text = files
            .iter()
            .map(|(p, syms, size)| {
                format!("**`{p}`** — {syms}\n\n```js\n{}\n```\n", "x".repeat(*size))
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n> Treat the code above as already read.\n";
        compute_allocation(&[text], answer)
    }
    fn pct(f: f64) -> f64 {
        js::round(f * 1000.0) / 10.0
    }
    fn via<'a>(a: &'a Allocation, part: &str) -> &'a Via {
        &a.files.iter().find(|f| f.path.contains(part)).unwrap().via
    }

    #[test]
    fn allocation_credits_the_files_the_answer_cites() {
        let a = alloc(
            &[
                ("lib/response.js", "send(function)", 4000),
                ("lib/express.js", "app(variable)", 3000),
                ("lib/view.js", "View(class)", 3000),
            ],
            "The Content-Type is decided in `lib/response.js:126` by `res.send`.",
        );
        near("allocation: one of three files cited", pct(a.efficiency), 40.1, 0.6);
        assert_eq!(*via(&a, "response"), Via::Path, "  …cited file is flagged path");
        assert_eq!(*via(&a, "view"), Via::None, "  …noise file is not");
        assert_eq!(a.files_used, 1, "  …files cited");

        let two = [
            ("lib/response.js", "send(function)", 4000),
            ("lib/view.js", "View(class)", 4000),
        ];
        let a = alloc(&two, "It happens in response.js:134, inside `res.send`.");
        near("bare basename counts as a path citation", pct(a.efficiency), 50.0, 0.6);
        let a = alloc(&two, "The `res.send` and `mime.contentType` calls do it.");
        assert!(
            a.files.iter().all(|f| f.via != Via::Path),
            "a dotted expression is not a file citation"
        );

        let a = alloc(
            &[
                ("src/mutateElement.ts", "mutateElement(function)", 4000),
                (
                    "src/dragElements.ts",
                    "mutateElement(calls), updateCoords(function)",
                    4000,
                ),
            ],
            "Mutation goes through `mutateElement`.",
        );
        assert_eq!(
            *via(&a, "mutateElement.ts"),
            Via::Symbol("mutateElement".into()),
            "symbol citation credits the definer"
        );
        assert_eq!(*via(&a, "dragElements"), Via::None, "  …and not a caller of it");

        let a = alloc(
            &[
                ("lib/utils.js", "compileETag(function)", 4000),
                ("lib/application.js", "compileETag(variable), set(calls)", 4000),
            ],
            "The generator comes from `compileETag`.",
        );
        assert_eq!(
            *via(&a, "utils"),
            Via::Symbol("compileETag".into()),
            "a definition beats an import alias of the same name"
        );
        assert_eq!(
            *via(&a, "application"),
            Via::None,
            "  …and the aliasing file is not credited"
        );

        let a = alloc(
            &[
                ("a/one.js", "handle(function)", 3000),
                ("a/two.js", "handle(function)", 3000),
                ("a/three.js", "handle(function)", 3000),
            ],
            "It all runs through `handle`.",
        );
        near("a symbol on 3 files attributes none of them", a.efficiency, 0.0, 0.001);

        let a = alloc(
            &[
                ("lib/response.js", "sendResponse(function)", 4000),
                ("lib/view.js", "View(class)", 4000),
            ],
            "The sendResponse path handles it.",
        );
        near("an unquoted symbol in prose does not count", a.efficiency, 0.0, 0.001);
    }

    #[test]
    fn allocation_reports_each_call_and_charges_repeats() {
        let section = |path: &str, sym: &str, fence: bool| {
            let body = "x".repeat(4000);
            if fence {
                format!("**`{path}`** — {sym}\n\n```js\n{body}\n```\n\n> guidance\n")
            } else {
                format!("**`{path}`** — {sym}\n\n{body}\n\n> g\n")
            }
        };
        let two = compute_allocation(
            &[
                section("lib/response.js", "send(function)", true),
                section("lib/view.js", "View(class)", true),
            ],
            "See `lib/response.js`.",
        );
        near("per-call: call 1 fully used", pct(two.calls[0].efficiency), 100.0, 0.1);
        near("per-call: call 2 fully wasted", pct(two.calls[1].efficiency), 0.0, 0.1);
        near("run pools both calls", pct(two.efficiency), 50.0, 0.6);

        let twice = compute_allocation(
            &[
                section("lib/response.js", "send(function)", false),
                section("lib/response.js", "send(function)", false),
            ],
            "See `lib/response.js`.",
        );
        near(
            "a re-returned file is charged both times",
            twice.envelope as f64,
            8078.0,
            120.0,
        );
        near("  …and credited both times", pct(twice.efficiency), 100.0, 0.1);
    }

    #[test]
    fn the_answer_is_the_result_event_else_the_last_main_thread_text() {
        let answer = events(vec![
            done(),
            vec![json!({"type": "result", "result": "the answer"}).to_string()],
        ]);
        assert_eq!(
            final_answer_text(&answer),
            "the answer",
            "final answer comes from the result event"
        );
        let interactive = vec![
            json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "text", "text": "let me look"}]}}),
            json!({"type": "assistant", "parent_tool_use_id": "a1", "message": {"id": "s1", "content": [{"type": "text", "text": "subagent report"}]}}),
            json!({"type": "assistant", "message": {"id": "m2", "content": [{"type": "text", "text": "the answer"}]}}),
        ];
        assert_eq!(
            final_answer_text(&interactive),
            "the answer",
            "…else the last main-thread assistant text"
        );
    }

    #[test]
    fn a_session_reports_allocation_end_to_end() {
        let body = format!(
            "**`lib/response.js`** — send(function)\n\n{}\n\n**`lib/view.js`** — View(class)\n\n{}\n\n> guidance\n",
            "x".repeat(4000),
            "x".repeat(4000)
        );
        let s = session(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE, json!({"query": "q"}))]),
            tool_result("e1", &body, false),
            req(20000, "m2", vec![text("done")]),
            result_with("It is decided in `lib/response.js` by `res.send`."),
        ]);
        near("parseSession reports allocation", pct(s.allocation.efficiency), 50.0, 0.6);
        let block = format_allocation(&s.allocation, "  ");
        assert!(
            js::test(&js::regex(r"efficiency\s+50\.\d%"), &block),
            "  …and the block renders"
        );
        assert!(
            format_allocation(&compute_allocation(&[], "answer"), "  ")
                .contains("no codegraphV_explore responses"),
            "a run with no explore says so"
        );
    }

    #[test]
    fn the_rust_tool_name_is_measured_like_the_original() {
        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE_V, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(
                12000,
                "m2",
                vec![tool("r1", "Read", json!({"file_path": "/t/lib/response.js"}))],
            ),
            res("r1", 100),
            done(),
        ]);
        assert_eq!(
            f.calls.len(),
            1,
            "codegraphV_explore is classified (Rust tool name)"
        );
        assert_eq!(
            f.calls[0].bucket,
            Bucket::ReadReturned,
            "  …and bucketed like the old name"
        );
        let names = [EXPLORE, EXPLORE_V, "mcp__codegraph__codegraph_search"].map(is_explore_tool);
        assert_eq!(
            names,
            [true, true, false],
            "explore matcher accepts both names, rejects others"
        );

        let s = session(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE_V, json!({"query": "q"}))]),
            explore_res("e1", &["lib/response.js"], "", false),
            req(12000, "m2", vec![text("done")]),
            result_with("It is `lib/response.js`."),
        ]);
        near(
            "allocation sees the Rust tool name",
            pct(s.allocation.efficiency),
            100.0,
            0.6,
        );
    }

    fn rust_section(path: &str, symbols: &[(&str, &str, u32, u32)], body: usize) -> String {
        let lines: String = symbols
            .iter()
            .map(|(n, k, a, b)| format!("- {n} ({k}) :{a}–{b}\n"))
            .collect();
        format!("**{path}**\n{lines}\n\n```rust\n{}\n```\n\n", "x".repeat(body))
    }
    fn rust_text() -> String {
        "**Explore: q**\n\n**Blast radius — what depends on these**\n\n- `Foo` (src/a.rs:1) — 2 callers\n\n"
            .to_string()
            + &rust_section(
                "src/a.rs",
                &[("Foo", "struct", 3, 9), ("run", "function", 12, 20)],
                4000,
            )
            + &rust_section("src/b.rs", &[("Bar", "trait", 1, 5)], 4000)
    }

    #[test]
    fn both_renderers_file_sections_parse() {
        let parsed = parse_explore_call(&rust_text());
        let paths: Vec<&str> = parsed.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            ["src/a.rs", "src/b.rs"],
            "Rust file sections parse (bold path, no backticks)"
        );
        let names: Vec<&str> = parsed.files[0].symbols.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(names, ["Foo", "run"], "  …symbols come from the following - lines");
        assert!(
            !parsed.files.iter().any(|f| f.path.contains("Blast radius")),
            "  …a bold prose heading is not a file"
        );
        assert!(parsed.envelope > 7900, "  …envelope counts both sections");

        let ts = parse_explore_call(&format!(
            "**`lib/response.js`** — send(function), util(constant)\n\n{}\n\n> guidance\n",
            "x".repeat(4000)
        ));
        assert_eq!(
            ts.files[0].path, "lib/response.js",
            "the TypeScript section shape still parses"
        );
        let names: Vec<&str> = ts.files[0].symbols.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(names, ["send", "util"], "  …with its header symbols");

        assert_eq!(
            explore_returned_files(&rust_text()),
            ["src/a.rs", "src/b.rs"],
            "returned files come from a Rust response"
        );
        let f = suff(vec![
            req(10000, "m1", vec![tool("e1", EXPLORE_V, json!({"query": "q"}))]),
            tool_result("e1", &rust_text(), false),
            req(
                12000,
                "m2",
                vec![tool("r1", "Read", json!({"file_path": "/t/src/a.rs"}))],
            ),
            res("r1", 100),
            done(),
        ]);
        assert_eq!(
            f.calls[0].bucket,
            Bucket::ReadReturned,
            "  …so a Read of a returned file is an allocation miss, not a recall miss"
        );
    }

    #[test]
    fn section_sizes_count_utf16_units() {
        // The Rust renderer's `:a–b` lines carry an en dash: 3 bytes, 1 unit.
        let text = rust_section("src/a.rs", &[("Foo", "struct", 3, 9)], 10);
        let parsed = parse_explore_call(&text);
        assert_eq!(parsed.files[0].chars, text.encode_utf16().count());
        assert_ne!(parsed.files[0].chars, text.len());
    }

    #[test]
    fn a_run_without_usage_says_it_was_not_measured() {
        let zero = |id: &str, b: Value| {
            vec![json!({"type": "assistant", "message": {"id": id, "content": [b], "usage": {
                "input_tokens": 0, "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0, "output_tokens": 0}}})
            .to_string()]
        };
        let s = session(vec![
            zero("n1", tool("e1", EXPLORE, json!({"query": "q"}))),
            explore_res("e1", &["lib/response.js"], "", false),
            zero("n2", text("done")),
            done(),
        ]);
        assert!(!s.occupancy.measured, "a usage-less run is flagged unmeasured");
        assert!(
            format_occupancy(&s, "  ")
                .to_lowercase()
                .contains("not measured"),
            "  …and the block says so instead of printing zeros"
        );
        let s = session(vec![
            req(10000, "m1", vec![tool("t1", EXPLORE, json!({}))]),
            res("t1", 1000),
            req(11000, "m2", vec![text("done")]),
            done(),
        ]);
        assert!(s.occupancy.measured, "a run with usage is measured");
    }

    #[test]
    fn the_window_comes_from_the_environment_and_rejects_junk() {
        assert_eq!(window_tokens(None), Ok(200_000.0));
        assert_eq!(window_tokens(Some("")), Ok(200_000.0));
        assert_eq!(window_tokens(Some(" 1000000 ")), Ok(1_000_000.0));
        assert!(window_tokens(Some("abc")).is_err());
        assert!(window_tokens(Some("0")).is_err());
    }

    #[test]
    fn answer_globs_read_as_the_script_reads_them() {
        let matches = |glob: &str, path: &str| js::test(&glob_regex(glob).unwrap(), path);
        assert!(matches("src/**", "src/a/b.rs"));
        assert!(matches("src/*.rs", "src/a.rs"));
        assert!(!matches("src/*.rs", "src/x/a.rs"));
        assert!(matches("a.b", "a.b") && !matches("a.b", "axb"));
        assert!(matches("**/response.js", "lib/response.js"));
        assert!(!matches("**/response.js", "response.js"));
    }

    #[test]
    fn serde_rejects_a_lone_surrogate_escape_that_json_parse_accepts() {
        // Such a line is dropped here, where Node keeps the event: a listed difference.
        assert!(serde_json::from_str::<Value>(r#"{"t":"\ud83d"}"#).is_err());
    }
}
