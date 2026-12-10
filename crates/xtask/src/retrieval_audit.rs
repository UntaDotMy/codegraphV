//! `cargo xtask retrieval-audit`: two `retrieval_bench` builds (the `codegraph-mcp` example)
//! compared on one indexed project (ported from the former `scripts/bench/retrieval_audit.mjs`).
//! Each build runs three times, in alternating order; every run times query-path extraction on
//! synthetic path lists and complete explore calls on the project (the build sets its samples and
//! repetitions; the report records them). The comparison is refused when the cases or their inputs
//! differ between runs, when a query-path answer changes, or when an explore answer's source line
//! count changes: a speed comparison of different work means nothing.

use crate::gate::median;
// The same two arms and alternation as the session audit.
pub use crate::session_audit::{order, Arm};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;

/// The default explore queries: a flow in this repository and two ranges of one file.
pub const QUERIES: [&str; 3] = [
    "sync index_all",
    "crates/codegraph-core/src/codegraph.rs:667-698",
    "crates/codegraph-core/src/codegraph.rs:667-667",
];

/// Runs each arm three times through `run`, interleaved. Returns the before and after runs.
pub fn collect(
    run: &mut dyn FnMut(Arm) -> Result<Value, String>,
) -> Result<(Vec<Value>, Vec<Value>), String> {
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for round in 0..3 {
        for arm in order(round) {
            let output = run(arm)?;
            match arm {
                Arm::Before => before.push(output),
                Arm::After => after.push(output),
            }
        }
    }
    Ok((before, after))
}

/// One row per benchmark case, or the reason the runs cannot be compared.
pub fn compare(before: &[Value], after: &[Value]) -> Result<Vec<Value>, String> {
    let rows_of = |run: &Value| run["rows"].as_array().cloned().unwrap_or_default();
    let first_rows = before.first().map(rows_of).unwrap_or_default();
    if first_rows.is_empty()
        || before
            .iter()
            .chain(after)
            .any(|r| rows_of(r).len() != first_rows.len())
    {
        return Err("Benchmark case order or inputs changed: the runs have different cases".into());
    }
    let mut rows = Vec::new();
    for (index, first) in first_rows.iter().enumerate() {
        let side = |runs: &[Value]| -> Vec<Value> {
            runs.iter().map(|r| r["rows"][index].clone()).collect()
        };
        let (left, right) = (side(before), side(after));
        let operation = first["operation"].as_str().unwrap_or_default();
        let query = first["query"].as_str().unwrap_or_default();
        for row in left.iter().chain(&right) {
            if row["operation"] != first["operation"]
                || row["query"] != first["query"]
                || row["files"] != first["files"]
            {
                return Err("Benchmark case order or inputs changed".into());
            }
            if operation == "queryPaths" && row["resultSha256"] != first["resultSha256"] {
                return Err(format!(
                    "Path recognition changed for {query}; do not compare speed"
                ));
            }
            if operation == "explore" && row["sourceLines"] != first["sourceLines"] {
                return Err(format!(
                    "Source line count changed for {query}; inspect before comparing speed"
                ));
            }
        }
        let samples = |rows: &[Value]| -> Vec<f64> {
            rows.iter()
                .flat_map(|row| row["samplesMs"].as_array().cloned().unwrap_or_default())
                .filter_map(|v| v.as_f64())
                .collect()
        };
        let (old, new) = (samples(&left), samples(&right));
        if old.is_empty() || new.is_empty() {
            return Err(format!("{operation} {query}: a run has no samples"));
        }
        let (before_ms, after_ms) = (median(&old), median(&new));
        rows.push(json!({
            "operation": first["operation"],
            "files": first["files"],
            "query": first["query"],
            "beforeMedianMs": before_ms,
            "afterMedianMs": after_ms,
            "speedup": before_ms / after_ms,
            "beforeChars": first["responseChars"],
            "afterChars": right[0]["responseChars"],
            "sourceLines": first["sourceLines"],
            "answerHashesEqual": left.iter().chain(&right).all(|row| row["resultSha256"] == first["resultSha256"]),
        }));
    }
    Ok(rows)
}

/// Compares the runs and prints one line per case: exit 0, or 1 with a FAIL line when the runs
/// cannot be compared.
pub fn judge(
    before: &[Value],
    after: &[Value],
    out: &mut dyn Write,
) -> Result<(i32, Vec<Value>), String> {
    let write =
        |out: &mut dyn Write, line: String| writeln!(out, "{line}").map_err(|e| e.to_string());
    let rows = match compare(before, after) {
        Ok(rows) => rows,
        Err(reason) => {
            write(out, format!("FAIL {reason}"))?;
            return Ok((1, Vec::new()));
        }
    };
    for row in &rows {
        let files = row["files"]
            .as_u64()
            .map(|n| n.to_string())
            .unwrap_or_default();
        let chars = match (row["beforeChars"].as_u64(), row["afterChars"].as_u64()) {
            (Some(old), Some(new)) => format!("; {old} -> {new} chars"),
            _ => String::new(),
        };
        let ms = |key: &str| row[key].as_f64().unwrap_or(f64::NAN);
        write(
            out,
            format!(
                "{} {files} {}: {:.3} -> {:.3} ms ({:.2}x){chars}",
                row["operation"].as_str().unwrap_or_default(),
                row["query"].as_str().unwrap_or_default(),
                ms("beforeMedianMs"),
                ms("afterMedianMs"),
                ms("speedup"),
            ),
        )?;
    }
    Ok((0, rows))
}

/// Runs both builds on `project` and writes the report to `output` when given.
pub fn run(
    before: &Path,
    after: &Path,
    project: &Path,
    queries: &[String],
    output: Option<&Path>,
    out: &mut dyn Write,
) -> Result<i32, String> {
    use crate::session_audit::sha256_hex;
    let read = |p: &Path| std::fs::read(p).map_err(|e| format!("read {}: {e}", p.display()));
    let (before_bytes, after_bytes) = (read(before)?, read(after)?);
    if !project.join(".codegraphV").is_dir() {
        return Err(format!(
            "{} is not indexed (no .codegraphV folder)",
            project.display()
        ));
    }
    let mut runner = |arm: Arm| -> Result<Value, String> {
        let binary = if arm == Arm::Before { before } else { after };
        let project_arg = project.to_string_lossy();
        let mut args = vec![project_arg.as_ref()];
        args.extend(queries.iter().map(String::as_str));
        // The original's limit per run: 120 s.
        let run =
            crate::measure::measure(binary, &args, project, std::time::Duration::from_secs(120))
                .map_err(|e| format!("run {}: {e}", binary.display()))?;
        if run.code != 0 {
            return Err(format!("{} exited {}", binary.display(), run.code));
        }
        serde_json::from_str(&run.stdout).map_err(|e| format!("{}: {e}", binary.display()))
    };
    let (before_runs, after_runs) = collect(&mut runner)?;
    let (code, rows) = judge(&before_runs, &after_runs, out)?;
    if code != 0 {
        return Ok(code);
    }
    if let Some(output) = output {
        let revision = std::process::Command::new("git")
            .arg("-C")
            .arg(project)
            .args(["rev-parse", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "aarch64" => "arm64",
            other => other,
        };
        let binary = |path: &Path, bytes: &[u8]| json!({"file": path.file_name().map(|n| n.to_string_lossy()), "sha256": sha256_hex(bytes)});
        let since_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let report = json!({
            "collectedAtUnixSeconds": since_epoch,
            "baselineRevision": revision,
            "platform": format!("{}-{arch}", crate::bench::platform()),
            "binaries": {"before": binary(before, &before_bytes), "after": binary(after, &after_bytes)},
            "queries": queries,
            "rounds": 3,
            "samplesPerRound": before_runs[0]["samples"],
            "repetitionsPerSample": before_runs[0]["repeats"],
            "rows": rows,
            "runs": {"before": before_runs, "after": after_runs},
            "scope": "Warm in-process retrieval of two retrieval_bench builds, three interleaved runs each: query-path extraction on synthetic path lists of 100, 5,000 and 40,000 files, and complete explore calls on the given indexed project. Excludes process start-up, indexing, MCP transport, model tokens and agent task success.",
        });
        if let Some(parent) = output.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(
            output,
            serde_json::to_string_pretty(&report).unwrap() + "\n",
        )
        .map_err(|e| format!("write {}: {e}", output.display()))?;
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One run's output: a query-path case and an explore case, with `ms` as every sample.
    fn output(ms: f64, paths_hash: &str, source_lines: u64, explore_hash: &str) -> Value {
        json!({"rows": [
            {"operation": "queryPaths", "files": 100, "query": "index_all sync",
             "samplesMs": [ms, ms, ms], "resultSha256": paths_hash},
            {"operation": "explore", "query": "sync index_all", "samplesMs": [ms * 10.0, ms * 10.0],
             "resultSha256": explore_hash, "responseChars": 900 + source_lines,
             "sourceLines": source_lines},
        ]})
    }

    fn three(make: impl Fn(usize) -> Value) -> Vec<Value> {
        (0..3).map(make).collect()
    }

    #[test]
    fn collect_runs_each_build_three_times_interleaved() {
        let mut arms = Vec::new();
        let (before, after) = collect(&mut |arm| {
            arms.push(arm);
            Ok(json!({"arm": format!("{arm:?}")}))
        })
        .unwrap();
        use Arm::{After as A, Before as B};
        assert_eq!(arms, [B, A, A, B, B, A]);
        assert_eq!((before.len(), after.len()), (3, 3));
        assert!(before.iter().all(|r| r["arm"] == "Before"));
    }

    #[test]
    fn rows_take_the_median_over_every_sample_of_every_run() {
        let before = three(|i| output(2.0 + i as f64, "p", 30, "e"));
        let after = three(|_| output(1.0, "p", 30, "e"));
        let rows = compare(&before, &after).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["operation"], "queryPaths");
        assert_eq!(rows[0]["files"], 100);
        assert_eq!(rows[0]["beforeMedianMs"], 3.0);
        assert_eq!(rows[0]["afterMedianMs"], 1.0);
        assert_eq!(rows[0]["speedup"], 3.0);
        assert_eq!(rows[0]["answerHashesEqual"], true);
        assert_eq!(rows[1]["operation"], "explore");
        assert_eq!(rows[1]["beforeChars"], 930);
        assert_eq!(rows[1]["afterChars"], 930);
        assert_eq!(rows[1]["sourceLines"], 30);
    }

    #[test]
    fn a_changed_explore_answer_is_reported_not_refused() {
        let before = three(|_| output(1.0, "p", 30, "e"));
        let after = three(|_| output(1.0, "p", 30, "other"));
        let rows = compare(&before, &after).unwrap();
        assert_eq!(rows[1]["answerHashesEqual"], false);
    }

    #[test]
    fn changed_cases_or_inputs_are_refused() {
        let before = three(|_| output(1.0, "p", 30, "e"));
        let mut after = three(|_| output(1.0, "p", 30, "e"));
        after[2]["rows"][0]["files"] = json!(5000);
        let error = compare(&before, &after).unwrap_err();
        assert!(error.contains("order or inputs changed"), "{error}");
        let mut fewer = three(|_| output(1.0, "p", 30, "e"));
        fewer[1]["rows"].as_array_mut().unwrap().pop();
        assert!(compare(&before, &fewer).is_err());
    }

    #[test]
    fn a_changed_query_path_answer_is_refused() {
        let before = three(|_| output(1.0, "p", 30, "e"));
        let after = three(|_| output(1.0, "changed", 30, "e"));
        let error = compare(&before, &after).unwrap_err();
        assert!(
            error.contains("Path recognition changed for index_all sync"),
            "{error}"
        );
    }

    #[test]
    fn a_changed_source_line_count_is_refused() {
        let before = three(|_| output(1.0, "p", 30, "e"));
        let after = three(|_| output(1.0, "p", 31, "e"));
        let error = compare(&before, &after).unwrap_err();
        assert!(
            error.contains("Source line count changed for sync index_all"),
            "{error}"
        );
    }

    #[test]
    fn judge_prints_each_case_and_exits_1_on_a_refusal() {
        let before = three(|_| output(2.0, "p", 30, "e"));
        let mut out = Vec::new();
        let (code, rows) = judge(&before, &three(|_| output(1.0, "p", 30, "e")), &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!((code, rows.len()), (0, 2), "{text}");
        assert!(
            text.contains("queryPaths 100 index_all sync: 2.000 -> 1.000 ms (2.00x)"),
            "{text}"
        );
        assert!(
            text.contains("explore  sync index_all: 20.000 -> 10.000 ms (2.00x); 930 -> 930 chars"),
            "{text}"
        );
        let mut out = Vec::new();
        let (code, _) = judge(&before, &three(|_| output(1.0, "p", 31, "e")), &mut out).unwrap();
        assert_eq!(code, 1);
        assert!(String::from_utf8(out).unwrap().starts_with("FAIL "));
    }
}
