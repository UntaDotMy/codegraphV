//! `cargo xtask session-audit`: two codegraphV binaries over real MCP sessions on synthetic
//! repositories (ported from the former `scripts/bench/mcp-session-audit.mjs`). For each size, the
//! before binary indexes a fixture; then three sessions per binary, in alternating order, each send
//! `initialize`, `tools/list`, one warm-up explore and `initialize` again (resetting the session's
//! shown-source history), then time four explore calls. The source of the first flow and of the
//! exact range must be present and identical in both binaries' answers, or the audit fails. No
//! model calls: it measures round trips and returned characters, not tokens or task success.

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

/// The timed explore queries, in order: a flow (twice: the second shows the session's
/// shown-source handling), an exact range, and a range in a file that does not exist.
pub const QUERIES: [&str; 4] = [
    "entry deep leaf",
    "entry deep leaf",
    "flow.ts:1-3",
    "install.ps1:1-200",
];

/// The fixture's one real file: a flow from `entry` through `mid1`/`mid2` to `deep` and `leaf`.
pub const FLOW: &str =
    "export function entry(value: number = 1): number { return mid1(value) + mid2(value); }
function mid1(value: number): number { return deep(value); }
function mid2(value: number): number { return leaf(value); }
export function deep(value: number): number { return leaf(value); }
export function leaf(value: number): number { return value + 1; }
export function install(): number { return 123456789; }
";

/// Which binary a session runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    Before,
    After,
}

impl Arm {
    pub fn name(self) -> &'static str {
        match self {
            Arm::Before => "before",
            Arm::After => "after",
        }
    }
}

/// Each size is a file count from 2 to 50,000.
pub fn check_sizes(sizes: &[usize]) -> Result<(), String> {
    if sizes.is_empty() || sizes.iter().any(|n| !(2..=50_000).contains(n)) {
        return Err(format!(
            "sizes must be file counts from 2 to 50000, got {sizes:?}"
        ));
    }
    Ok(())
}

/// Writes `flow.ts` and `files - 1` one-function filler files into `root`.
pub fn write_fixture(root: &Path, files: usize) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(root.join("flow.ts"), FLOW)?;
    for i in 1..files {
        let text =
            format!("export function filler{i}(value: number): number {{ return value + {i}; }}\n");
        std::fs::write(root.join(format!("filler{i}.ts")), text)?;
    }
    Ok(())
}

/// The answer's numbered source lines (`<spaces><number><tab>...`), joined by newlines.
pub fn numbered_source(text: &str) -> String {
    // As the original's /^\s*\d+\t/: optional leading whitespace (a tab too), digits, a tab.
    let numbered = |line: &&str| {
        let rest = line.trim_start();
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with('\t')
    };
    text.lines().filter(numbered).collect::<Vec<_>>().join("\n")
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

/// The arms' order in a round: before first in even rounds, after first in odd ones.
pub fn order(round: usize) -> [Arm; 2] {
    if round % 2 == 1 {
        [Arm::After, Arm::Before]
    } else {
        [Arm::Before, Arm::After]
    }
}

/// One session's measurements, made through `call(method, params) -> result`.
pub fn session(
    call: &mut dyn FnMut(&str, Value) -> Result<Value, String>,
) -> Result<Value, String> {
    let explore =
        |query: &str| json!({"name": "codegraphV_explore", "arguments": {"query": query}});
    let initialized = call("initialize", json!({}))?;
    let tools = call("tools/list", json!({}))?;
    // Open and catch up outside the timed calls, then reset only the shown-source history.
    call("tools/call", explore("flow.ts:1-1"))?;
    call("initialize", json!({}))?;
    let mut rows = Vec::new();
    for query in QUERIES {
        let start = std::time::Instant::now();
        let answer = call("tools/call", explore(query))?;
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        let text: Vec<&str> = answer["content"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| c["text"].as_str().unwrap_or_default())
            .collect();
        let text = text.join("\n");
        if answer["isError"] == json!(true) {
            return Err(format!(
                "{query}: the server answered with an error: {text}"
            ));
        }
        let source = numbered_source(&text);
        rows.push(json!({
            "query": query,
            "ms": ms,
            "chars": text.chars().count(),
            "sourceHash": sha256_hex(source.as_bytes()),
            "sourceLines": source.lines().filter(|l| !l.is_empty()).count(),
            "text": text,
        }));
    }
    Ok(json!({
        "instructionsChars": initialized["instructions"].as_str().unwrap_or_default().chars().count(),
        "toolSchemaChars": tools.to_string().chars().count(),
        "rows": rows,
    }))
}

/// The failure line when the first sessions' flow or exact-range source is missing or differs.
pub fn check_sources(files: usize, before: &Value, after: &Value) -> Option<String> {
    for i in [0, 2] {
        let (old, new) = (&before["rows"][i], &after["rows"][i]);
        let query = old["query"].as_str().unwrap_or_default();
        let lines = |row: &Value| row["sourceLines"].as_u64().unwrap_or(0);
        if lines(old) == 0 || lines(new) == 0 {
            return Some(format!(
                "{files} files: {query}: source missing from an answer"
            ));
        }
        if old["sourceHash"] != new["sourceHash"] {
            return Some(format!(
                "{files} files: {query}: the source differs between the binaries"
            ));
        }
    }
    None
}

/// Indexes each size's fixture under `work` and runs three sessions per arm on it. Returns the
/// exit code (0, or 1 when a source check fails, printed as a FAIL line) and the results.
pub fn audit(
    sizes: &[usize],
    work: &Path,
    index: &mut dyn FnMut(&Path) -> Result<(), String>,
    run_session: &mut dyn FnMut(Arm, &Path) -> Result<Value, String>,
    out: &mut dyn Write,
) -> Result<(i32, Vec<Value>), String> {
    check_sizes(sizes)?;
    let mut results = Vec::new();
    for &files in sizes {
        let root = work.join(format!("files-{files}"));
        write_fixture(&root, files).map_err(|e| format!("{}: {e}", root.display()))?;
        index(&root)?;
        let mut arms = json!({"before": [], "after": []});
        for round in 0..3 {
            for arm in order(round) {
                let measured = run_session(arm, &root)
                    .map_err(|e| format!("{} files, {}: {e}", files, arm.name()))?;
                arms[arm.name()]
                    .as_array_mut()
                    .expect("an array")
                    .push(measured);
            }
        }
        if let Some(line) = check_sources(files, &arms["before"][0], &arms["after"][0]) {
            writeln!(out, "FAIL {line}").map_err(|e| e.to_string())?;
            return Ok((1, results));
        }
        writeln!(out, "Compared {files} files, three sessions per binary.")
            .map_err(|e| e.to_string())?;
        results.push(json!({"files": files, "arms": arms}));
    }
    Ok((0, results))
}

/// Runs the audit with real binaries and writes the report to `output`: exit 0 when every size's
/// source matched, 1 when one did not (no report is written then).
pub fn run(
    before: &Path,
    after: &Path,
    output: &Path,
    sizes: &[usize],
    out: &mut dyn Write,
) -> Result<i32, String> {
    use crate::mcp_session::Server;
    use std::time::Duration;
    check_sizes(sizes)?;
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("read {}: {e}", p.display()));
    let (before_bytes, after_bytes) = (read(before)?, read(after)?);
    // Outside the checkout: a folder under target/ would inherit its ignore rules and index empty.
    let work = tempfile::Builder::new()
        .prefix("session-audit-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let mut index = |root: &Path| -> Result<(), String> {
        let root_arg = root.to_string_lossy();
        let run = crate::measure::measure(
            before,
            &["init", "--yes", &root_arg],
            root,
            Duration::from_secs(300),
        )
        .map_err(|e| format!("init {}: {e}", root.display()))?;
        if run.code != 0 {
            return Err(format!("init {} exited {}", root.display(), run.code));
        }
        Ok(())
    };
    let mut run_session = |arm: Arm, root: &Path| -> Result<Value, String> {
        let binary = if arm == Arm::Before { before } else { after };
        let root_arg = root.to_string_lossy();
        let mut server = Server::start(
            binary,
            &["serve", "--mcp", "--no-watch", "--path", &root_arg],
            &[
                ("CODEGRAPHV_DAEMON", "0"),
                ("CODEGRAPHV_NO_UPDATE_CHECK", "1"),
            ],
            // The schema size then means the default tool list.
            &["CODEGRAPHV_MCP_TOOLS"],
            Duration::from_secs(90),
        )?;
        session(&mut |method, params| server.session.request(method, params))
    };
    let (code, results) = audit(sizes, work.path(), &mut index, &mut run_session, out)?;
    if code != 0 {
        return Ok(code);
    }
    let since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let report = json!({
        "dateUnixSeconds": since_epoch,
        "platform": crate::bench::platform(),
        "beforeSha256": sha256_hex(&before_bytes),
        "afterSha256": sha256_hex(&after_bytes),
        "queries": QUERIES,
        "results": results,
        "scope": "Warm MCP round trips and returned characters, three sessions per binary per synthetic repository. Not provider token usage, model task success, indexing speed, or a real-repository agent A/B.",
    });
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        output,
        serde_json::to_string_pretty(&report).unwrap() + "\n",
    )
    .map_err(|e| format!("write {}: {e}", output.display()))?;
    writeln!(out, "{}", output.display()).map_err(|e| e.to_string())?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const ANSWER: &str =
        "**Explore: entry deep leaf**\n\n```ts\n     1\tline one\n     2\tline two\n```\n";

    /// A fake server: records each call and answers from `answer(method, params)`.
    fn fake<'a>(
        calls: &'a RefCell<Vec<(String, Value)>>,
        answer: impl Fn(&str, &Value) -> Value + 'a,
    ) -> impl FnMut(&str, Value) -> Result<Value, String> + 'a {
        move |method: &str, params: Value| {
            let reply = answer(method, &params);
            calls.borrow_mut().push((method.to_string(), params));
            Ok(reply)
        }
    }

    fn reply(method: &str, _: &Value) -> Value {
        match method {
            "initialize" => json!({"instructions": "abc"}),
            "tools/list" => json!({"tools": [{"name": "x"}]}),
            _ => json!({"content": [{"type": "text", "text": ANSWER}]}),
        }
    }

    #[test]
    fn numbered_source_keeps_only_numbered_lines() {
        let text = "**x**\n    12\tfn a()\n13\tb\nno\tnumber\n12 no tab\n\t14\tc\n";
        assert_eq!(numbered_source(text), "    12\tfn a()\n13\tb\n\t14\tc");
        assert_eq!(numbered_source("crlf\r\n 7\tx\r\n"), " 7\tx");
    }

    #[test]
    fn the_fixture_has_the_flow_and_its_fillers() {
        let dir = tempfile::tempdir().unwrap();
        write_fixture(dir.path(), 3).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("flow.ts")).unwrap(),
            FLOW
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("filler2.ts")).unwrap(),
            "export function filler2(value: number): number { return value + 2; }\n"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn sizes_outside_2_to_50000_are_refused() {
        assert!(check_sizes(&[2, 50_000]).is_ok());
        for bad in [&[1usize][..], &[50_001], &[]] {
            assert!(check_sizes(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rounds_alternate_which_arm_goes_first() {
        assert_eq!(order(0), [Arm::Before, Arm::After]);
        assert_eq!(order(1), [Arm::After, Arm::Before]);
        assert_eq!(order(2), [Arm::Before, Arm::After]);
    }

    #[test]
    fn a_session_warms_up_resets_history_and_times_every_query() {
        let calls = RefCell::new(Vec::new());
        let result = session(&mut fake(&calls, reply)).unwrap();
        let calls = calls.into_inner();
        let methods: Vec<&str> = calls.iter().map(|(m, _)| m.as_str()).collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "tools/list",
                "tools/call",
                "initialize",
                "tools/call",
                "tools/call",
                "tools/call",
                "tools/call"
            ]
        );
        assert_eq!(calls[2].1["arguments"]["query"], "flow.ts:1-1");
        assert_eq!(calls[2].1["name"], "codegraphV_explore");
        let asked: Vec<&Value> = calls[4..]
            .iter()
            .map(|(_, p)| &p["arguments"]["query"])
            .collect();
        assert_eq!(asked, QUERIES);
        assert_eq!(result["instructionsChars"], 3);
        assert_eq!(
            result["toolSchemaChars"],
            r#"{"tools":[{"name":"x"}]}"#.len()
        );
        let rows = result["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["query"], "entry deep leaf");
        assert_eq!(rows[0]["chars"], ANSWER.chars().count());
        assert_eq!(rows[0]["sourceLines"], 2);
        assert_eq!(
            rows[0]["sourceHash"],
            sha256_hex(numbered_source(ANSWER).as_bytes())
        );
        assert_eq!(rows[0]["text"], ANSWER);
        assert!(rows[0]["ms"].as_f64().unwrap() >= 0.0);
    }

    #[test]
    fn an_is_error_answer_stops_the_session() {
        let calls = RefCell::new(Vec::new());
        let error = session(&mut fake(&calls, |method, params| {
            if method == "tools/call" && params["arguments"]["query"] == "flow.ts:1-3" {
                json!({"isError": true, "content": [{"type": "text", "text": "boom"}]})
            } else {
                reply(method, params)
            }
        }))
        .unwrap_err();
        assert!(
            error.contains("flow.ts:1-3") && error.contains("boom"),
            "{error}"
        );
    }

    fn first_session(text: &str) -> Value {
        let calls = RefCell::new(Vec::new());
        let result = session(&mut fake(&calls, |method, params| match method {
            "tools/call" => json!({"content": [{"type": "text", "text": text}]}),
            _ => reply(method, params),
        }))
        .unwrap();
        result
    }

    /// A first session whose answer to `QUERIES[index]` is `text` and to every other query is
    /// [`ANSWER`]. Queries 0 and 1 are the same text, so `index` must be 2 or 3.
    fn session_with(index: usize, text: &'static str) -> Value {
        let calls = RefCell::new(Vec::new());
        let result = session(&mut fake(&calls, |method, params| {
            let answer = if params["arguments"]["query"] == QUERIES[index] {
                text
            } else {
                ANSWER
            };
            match method {
                "tools/call" => json!({"content": [{"type": "text", "text": answer}]}),
                _ => reply(method, params),
            }
        }))
        .unwrap();
        result
    }

    #[test]
    fn only_the_flow_and_the_exact_range_are_checked() {
        let same = first_session(ANSWER);
        let changed = "     1\tline one\n     2\tline TWO\n";
        // The exact range (query 2) alone differing fails and names it.
        let line = check_sources(50, &same, &session_with(2, changed)).unwrap();
        assert!(line.contains("flow.ts:1-3"), "{line}");
        // The missing file's range (query 3) and the repeated flow (query 1) may differ.
        assert_eq!(check_sources(50, &same, &session_with(3, changed)), None);
        let mut repeat_differs = same.clone();
        repeat_differs["rows"][1]["sourceHash"] = json!("different");
        assert_eq!(check_sources(50, &same, &repeat_differs), None);
    }

    #[test]
    fn the_source_check_refuses_missing_or_changed_source() {
        let same = first_session(ANSWER);
        assert_eq!(check_sources(50, &same, &same), None);
        let missing = first_session("no numbered lines here");
        let line = check_sources(50, &same, &missing).unwrap();
        assert!(line.contains("missing"), "{line}");
        let changed = first_session("     1\tline one\n     2\tline TWO\n");
        let line = check_sources(50, &same, &changed).unwrap();
        assert!(
            line.contains("50 files") && line.contains("entry deep leaf"),
            "{line}"
        );
    }

    fn fake_session<'a>(
        arms: &'a RefCell<Vec<Arm>>,
        after_text: &'static str,
    ) -> impl FnMut(Arm, &Path) -> Result<Value, String> + 'a {
        move |arm: Arm, _root: &Path| {
            arms.borrow_mut().push(arm);
            Ok(first_session(if arm == Arm::After {
                after_text
            } else {
                ANSWER
            }))
        }
    }

    #[test]
    fn an_audit_runs_three_interleaved_sessions_per_arm_and_passes_on_equal_source() {
        let work = tempfile::tempdir().unwrap();
        let arms = RefCell::new(Vec::new());
        let mut indexed = Vec::new();
        let mut out = Vec::new();
        let (code, results) = audit(
            &[2, 3],
            work.path(),
            &mut |root: &Path| {
                indexed.push(std::fs::read_dir(root).unwrap().count());
                Ok(())
            },
            &mut fake_session(&arms, ANSWER),
            &mut out,
        )
        .unwrap();
        assert_eq!(code, 0, "{}", String::from_utf8_lossy(&out));
        assert_eq!(indexed, [2, 3]);
        use Arm::{After as A, Before as B};
        assert_eq!(arms.into_inner(), [B, A, A, B, B, A, B, A, A, B, B, A]);
        assert_eq!(results.len(), 2);
        assert_eq!(results[1]["files"], 3);
        assert_eq!(results[0]["arms"]["before"].as_array().unwrap().len(), 3);
        assert_eq!(results[0]["arms"]["after"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn changed_source_exits_1_with_a_fail_line() {
        let work = tempfile::tempdir().unwrap();
        let arms = RefCell::new(Vec::new());
        let mut out = Vec::new();
        let (code, _) = audit(
            &[2],
            work.path(),
            &mut |_: &Path| Ok(()),
            &mut fake_session(&arms, "     1\tline one\n     2\tline TWO\n"),
            &mut out,
        )
        .unwrap();
        assert_eq!(code, 1);
        assert!(String::from_utf8_lossy(&out).contains("FAIL"));
    }

    #[test]
    fn bad_sizes_and_a_failed_index_cannot_run() {
        let work = tempfile::tempdir().unwrap();
        let arms = RefCell::new(Vec::new());
        let mut out = Vec::new();
        assert!(audit(
            &[1],
            work.path(),
            &mut |_: &Path| Ok(()),
            &mut fake_session(&arms, ANSWER),
            &mut out
        )
        .is_err());
        let error = audit(
            &[2],
            work.path(),
            &mut |_: &Path| Err("init exit 1".to_string()),
            &mut fake_session(&arms, ANSWER),
            &mut out,
        )
        .unwrap_err();
        assert!(error.contains("init exit 1"), "{error}");
    }
}
