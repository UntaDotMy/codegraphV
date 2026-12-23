//! `cargo xtask parse-session <project-dir>`: the newest Claude Code session log of a project and
//! its subagent logs, reported as the tool-call breakdown (main thread and subagents), the explore
//! verdict, token totals, explore sufficiency and explore allocation. Ported from the former
//! `scripts/agent-eval/parse-session.mjs`; the same output, byte for byte.
//!
//! Two deliberate differences:
//! - The script named the log folder by replacing each `/` of the project's real path with `-`,
//!   which finds nothing on Windows (`D:\a` is stored as `D--a`). The port replaces every
//!   character that is not an ASCII letter or digit. Claude Code's own folders confirm `\` and `:`,
//!   and `/` is the script's rule; other characters follow it by assumption.
//! - A `null` line, on which the script threw, is skipped like any line without a message.

use crate::js;
use crate::parse_run::{
    classify_sufficiency, collect_explore_texts, compute_allocation, final_answer_text,
    format_allocation, format_sufficiency, is_explore_tool,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The folder name Claude Code stores a project's logs under: its real path with every character
/// that is not an ASCII letter or digit replaced by `-` (confirmed for `\` and `:`; `/` is the
/// script's rule).
pub fn escape_project_path(real: &str) -> String {
    real.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// `path` resolved to its real form, without Windows' verbatim prefix (`\\?\C:\a` reads `C:\a`).
/// @param path: the path.
fn real_path(path: &Path) -> Result<String, String> {
    let real = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = real.to_string_lossy().into_owned();
    Ok(match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").map_or(text.clone(), str::to_string),
    })
}

/// The home folder Node's `os.homedir()` reads: `USERPROFILE` on Windows, `HOME` elsewhere.
fn home_dir() -> Result<PathBuf, String> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is not set"))
}

/// The names in `dir` ending `.jsonl`, in byte order (as Node's `readdirSync` lists them).
fn jsonl_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".jsonl"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// Every line of `file` that parses as JSON, as the script's `JSON.parse` loop reads it.
fn json_lines(file: &Path) -> Result<Vec<Value>, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(String::from_utf8_lossy(&bytes)
        .split('\n')
        .filter(|l| !l.is_empty())
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect())
}

/// Tool calls by name, in first-seen order.
fn tally(events: &[Value], counts: &mut Vec<(String, usize)>) {
    for ev in events {
        let Some(content) = ev.get("message").and_then(|m| m.get("content")).and_then(Value::as_array) else {
            continue;
        };
        for b in content.iter().filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_use")) {
            let name = js::string(b.get("name"));
            match counts.iter_mut().find(|(n, _)| *n == name) {
                Some((_, count)) => *count += 1,
                None => counts.push((name, 1)),
            }
        }
    }
}

/// Output, uncached input (input + cache creation) and cache reads, over every line with a usage
/// block. Like the script it does not drop a message repeated across lines, so a repeat counts twice.
#[derive(Default)]
struct Tokens {
    gen: f64,
    fresh: f64,
    cached: f64,
}

impl Tokens {
    fn add(&mut self, events: &[Value]) {
        for ev in events {
            let Some(u) = ev.get("message").and_then(|m| m.get("usage")).filter(|u| js::truthy(Some(u))) else {
                continue;
            };
            let field = |k: &str| js::number_or_zero(u.get(k));
            self.gen += field("output_tokens");
            self.fresh += field("input_tokens") + field("cache_creation_input_tokens");
            self.cached += field("cache_read_input_tokens");
        }
    }
}

/// The counts, most first (ties in first-seen order), one per line.
fn format_counts(counts: &[(String, usize)]) -> String {
    let mut sorted = counts.to_vec();
    sorted.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    if sorted.is_empty() {
        return "    (none)".into();
    }
    sorted
        .iter()
        .map(|(name, n)| format!("    {}  {name}", js::pad_start(&n.to_string(), 3)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A subagent's events, each tagged with the tool use that spawned it, as the script's `parseLines`.
/// A falsy id (none, empty) leaves the events untagged.
fn tagged(events: Vec<Value>, parent: &Value) -> Vec<Value> {
    if !js::truthy(Some(parent)) {
        return events;
    }
    events
        .into_iter()
        .map(|ev| {
            let mut object = match ev {
                Value::Object(map) => map,
                _ => serde_json::Map::new(),
            };
            object.insert("parent_tool_use_id".into(), parent.clone());
            Value::Object(object)
        })
        .collect()
}

/// The report for the newest session under `logs` (a project's log folder).
pub fn report_logs(logs: &Path) -> Result<String, String> {
    let mut sessions: Vec<(String, std::time::SystemTime)> = jsonl_names(logs)
        .into_iter()
        .map(|f| {
            let modified = std::fs::metadata(logs.join(&f))
                .and_then(|m| m.modified())
                .map_err(|e| format!("{f}: {e}"))?;
            Ok((f, modified))
        })
        .collect::<Result<_, String>>()?;
    // Stable: a tie keeps byte order.
    sessions.sort_by_key(|(_, changed)| std::cmp::Reverse(*changed));
    let Some((newest, _)) = sessions.first() else {
        return Err(format!("no .jsonl sessions in {}", logs.display()));
    };
    let session_id = newest.replacen(".jsonl", "", 1);
    let main_file = logs.join(format!("{session_id}.jsonl"));
    let main_events = json_lines(&main_file)?;
    let sub_dir = logs.join(&session_id).join("subagents");
    let sub_names = if sub_dir.exists() { jsonl_names(&sub_dir) } else { Vec::new() };

    let mut main_counts = Vec::new();
    tally(&main_events, &mut main_counts);
    let mut sub_counts = Vec::new();
    let mut tokens = Tokens::default();
    tokens.add(&main_events);
    let mut events = main_events;
    // The meta file's `toolUseId` is the Task that spawned the subagent: the thread the
    // classifier keys its calls on. Without one, the transcript is a thread of its own.
    for f in &sub_names {
        let sub_events = json_lines(&sub_dir.join(f))?;
        tally(&sub_events, &mut sub_counts);
        tokens.add(&sub_events);
        let meta = sub_dir.join(format!("{}.meta.json", f.strip_suffix(".jsonl").unwrap_or(f)));
        let parent = std::fs::read(&meta)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|v| js::nullish(v.get("toolUseId")).cloned());
        let parent = parent.unwrap_or_else(|| Value::String(format!("subagent:{f}")));
        events.extend(tagged(sub_events, &parent));
    }

    let mut out = vec![
        format!("session: {session_id}"),
        String::new(),
        format!("MAIN thread tools:\n{}", format_counts(&main_counts)),
        String::new(),
        format!(
            "SUBAGENT tools ({} subagent transcript{}):\n{}",
            sub_names.len(),
            if sub_names.len() == 1 { "" } else { "s" },
            format_counts(&sub_counts)
        ),
    ];
    let count = |name: &str| {
        main_counts.iter().chain(&sub_counts).filter(|(n, _)| n == name).map(|(_, v)| v).sum::<usize>()
    };
    let explore: usize = main_counts
        .iter()
        .chain(&sub_counts)
        .filter(|(n, _)| is_explore_tool(n))
        .map(|(_, v)| v)
        .sum();
    out.push(String::new());
    out.push(format!(
        "VERDICT: codegraphV_explore used {explore}x | Read {} | Grep/Bash {}",
        count("Read"),
        count("Grep") + count("Bash")
    ));
    let k = |n: f64| format!("{}k", js::to_fixed(n / 1000.0, 1));
    out.push(format!(
        "TOKENS: gen {} | fresh-in {} | cached-in {} | billable≈ {}",
        k(tokens.gen),
        k(tokens.fresh),
        k(tokens.cached),
        k(tokens.gen + tokens.fresh)
    ));
    out.push(String::new());
    out.push(format_sufficiency(&classify_sufficiency(&events), ""));
    out.push(String::new());
    out.push(format_allocation(
        &compute_allocation(&collect_explore_texts(&events), &final_answer_text(&events)),
        "",
    ));
    Ok(out.join("\n") + "\n")
}

/// The report for the newest session of the project at `project`, from the logs under the home
/// folder.
pub fn report(project: &Path) -> Result<String, String> {
    let logs = home_dir()?
        .join(".claude")
        .join("projects")
        .join(escape_project_path(&real_path(project)?));
    if !logs.exists() {
        return Err(format!("no session logs at {}", logs.display()));
    }
    report_logs(&logs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_path_escapes_to_its_log_folder_name() {
        // Windows paths of the shapes Claude Code's own folders show: a drive, nested folders,
        // digits, a hyphen already in a name.
        assert_eq!(escape_project_path(r"D:\work\app"), "D--work-app");
        assert_eq!(escape_project_path(r"D:\games\v24\Engine24"), "D--games-v24-Engine24");
        assert_eq!(escape_project_path(r"C:\Users\dev\Temp\a-run\t-new"), "C--Users-dev-Temp-a-run-t-new");
        // The script's own rule on a POSIX path.
        assert_eq!(escape_project_path("/home/u/proj"), "-home-u-proj");
    }

    #[test]
    fn counts_sort_most_first_and_keep_first_seen_order_on_a_tie() {
        let counts = vec![("Read".to_string(), 1), ("Grep".to_string(), 3), ("Bash".to_string(), 1)];
        assert_eq!(format_counts(&counts), "      3  Grep\n      1  Read\n      1  Bash");
        assert_eq!(format_counts(&[]), "    (none)");
    }

    #[test]
    fn a_null_line_counts_nothing() {
        let mut counts = Vec::new();
        tally(&[Value::Null], &mut counts);
        assert!(counts.is_empty());
        let mut tokens = Tokens::default();
        tokens.add(&[Value::Null]);
        assert_eq!((tokens.gen, tokens.fresh, tokens.cached), (0.0, 0.0, 0.0));
    }

    #[test]
    fn a_falsy_parent_leaves_events_untagged() {
        let ev = vec![serde_json::json!({"type": "user"})];
        assert_eq!(tagged(ev.clone(), &Value::String(String::new())), ev);
        let got = tagged(ev, &Value::String("t1".into()));
        assert_eq!(got[0]["parent_tool_use_id"], "t1");
    }
}
