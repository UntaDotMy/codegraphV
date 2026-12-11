//! `codegraph prompt-hook` (hidden; src/bin/codegraph.ts): Claude Code's `UserPromptSubmit`
//! hook. It reads `{prompt, cwd}` JSON on stdin and, when the prompt names an indexed symbol as
//! code, prints one line naming it and the `codegraphV_explore` call that answers it.
//!
//! LOAD-BEARING: it must never break the user's prompt. Every failure path — kill-switch,
//! prompt naming no indexed symbol, no index, engine error — prints nothing and exits 0.
use codegraph_core::{
    directory::plan_frontload,
    prompt_hook::{
        extract_code_tokens, is_agent_message, is_cross_session_message, is_task_notification, is_turn_taking_reply,
        strip_system_reminders,
    },
    CodeGraph, OpenOptions,
};
use codegraph_types::NodeKind;
use serde_json::Value;
use std::io::{IsTerminal, Read};

/// What the hook prints for `prompt` issued from `cwd`; None prints nothing.
///
/// Only a name written as code (`parseToken`, `fail_fast`, `run(`) that names a definition in the
/// index earns anything, and then one line: what it is, where, and the call that answers it.
/// Owner 2026-12-11: every injected byte is re-read on every later turn, and plain words
/// ("usage") matched unrelated names (`UsageText`, `usage_errors`) and sent the agent on
/// explores it did not need, so prose, keyword-only prompts and workspace nudges get nothing.
pub fn frontload(cwd: &str, prompt: &str) -> Option<String> {
    // The desktop app's <system-reminder> blocks are host status, not what the user typed.
    let prompt = strip_system_reminders(prompt);
    // Task notifications, subagent hand-backs, cross-session messages and nothing at all are
    // not user prompts.
    if prompt.is_empty()
        || is_task_notification(&prompt)
        || is_agent_message(&prompt)
        || is_cross_session_message(&prompt)
        || is_turn_taking_reply(&prompt)
    {
        return None;
    }
    // A pasted wall of text is longer than any explore query; nothing here can scope it.
    if prompt.chars().count() > codegraph_mcp::tools::MAX_ARGUMENT_CHARS {
        return None;
    }
    let code_tokens = extract_code_tokens(&prompt);
    if code_tokens.is_empty() {
        return None;
    }
    let root = plan_frontload(cwd, &prompt).explore_root?;
    // Read-only: the hook runs on its own for every prompt, so it must never run the writer's
    // repairs inside a full index, and it stays out of a running rebuild altogether: the index is
    // half-built until it ends, and the hook would hold the file the rebuild replaces.
    let cg = CodeGraph::open(&root, OpenOptions { read_only: true, ..OpenOptions::default() }).ok()?;
    if cg.is_rebuild_in_progress() {
        cg.close();
        return None;
    }
    let out = named_line(&cg, &code_tokens);
    cg.close();
    out
}

/// One line naming the definitions `tokens` name exactly (at most three), or None.
fn named_line(cg: &CodeGraph, tokens: &[String]) -> Option<String> {
    let mut found = Vec::new();
    for token in tokens {
        // A one- or two-letter token (`e.g.`, `a.b`) is too short to be a confident name.
        if token.chars().count() < 3 || found.len() == 3 {
            continue;
        }
        let Ok(nodes) = cg.get_nodes_by_name(token) else { continue };
        let definition = nodes.into_iter().find(|n| {
            !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Export | NodeKind::Parameter | NodeKind::Variable)
        });
        if let Some(n) = definition {
            found.push((n.name, n.kind, n.file_path, n.start_line));
        }
    }
    if found.is_empty() {
        return None;
    }
    let names = found.iter().map(|(name, ..)| name.as_str()).collect::<Vec<_>>().join(" ");
    let listed = found
        .iter()
        .map(|(name, kind, file, line)| format!("{name} ({}, {file}:{line})", kind.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let query = serde_json::to_string(&names).ok()?;
    Some(format!("codegraphV: {listed} is indexed; codegraphV_explore(query: {query}) returns the source and callers in one call.\n"))
}

/// The command: reads the hook payload and prints the context, never failing.
pub fn run() {
    // Kill-switch: disable the nudge without uninstalling or editing settings.json.
    if std::env::var("CODEGRAPHV_NO_PROMPT_HOOK").as_deref() == Ok("1")
        || std::env::var("CODEGRAPHV_PROMPT_HOOK").as_deref() == Ok("0")
    {
        return;
    }
    let timeout_ms = std::env::var("CODEGRAPHV_PROMPT_HOOK_TIMEOUT_MS").ok()
        .and_then(|s| s.parse::<u64>().ok()).unwrap_or(2_000).clamp(100, 5_000);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    // This hidden command owns its process. Returning on timeout ends the process,
    // including a reader blocked on stdin or a slow read-only query.
    std::thread::spawn(move || {
        let _ = sender.send(run_payload());
    });
    if let Ok(Some(text)) = receiver.recv_timeout(std::time::Duration::from_millis(timeout_ms)) {
        print!("{text}");
    }
}

fn run_payload() -> Option<String> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return None; // invoked by hand, no piped payload
    }
    let mut raw = String::new();
    const MAX_INPUT: u64 = 1_048_576;
    if stdin.lock().take(MAX_INPUT + 1).read_to_string(&mut raw).is_err() || raw.len() as u64 > MAX_INPUT {
        return None;
    }
    let Ok(input) = serde_json::from_str::<Value>(&raw) else { return None };
    let prompt = match &input["prompt"] {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let cwd = input["cwd"]
        .as_str()
        .filter(|c| !c.is_empty())
        .map(String::from)
        .or_else(|| std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned()))
        .unwrap_or_default();
    // Degradable by contract: a panic anywhere below prints nothing, not even its message.
    std::panic::set_hook(Box::new(|_| {}));
    std::panic::catch_unwind(|| frontload(&cwd, &prompt)).ok().flatten()
}
