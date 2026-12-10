//! `cargo xtask compare-arms`: one side-by-side table of the three feedback metrics across the arms
//! of one A/B output directory — residual context occupancy (how much window the arm's retrieval
//! still holds), explore sufficiency (whether a response was enough: the agent's next act) and
//! allocation efficiency (what share of returned bytes the answer used). The per-run blocks
//! `parse-run` prints are the "why did it move?" view; this is the "did it move?" view.
//!
//! Ported 1:1 from the former `scripts/agent-eval/compare-arms.mjs`; its labels name codegraphV.
//!
//! Run discovery handles both shapes the harnesses write, per label:
//! - `run-<label>-<i>.jsonl`: N independent runs;
//! - `run-<label>.jsonl` plus `.tN` segments: one session of N turns.
//!
//! A `.tN` file is always a resumed segment of the run it hangs off, never a run of its own:
//! reading it as one would report a three-turn session as three runs and average away the residual
//! the later turns exist to charge.

use std::path::Path;

use crate::js;
use crate::parse_run::{self, Family, SUFFICIENCY};

/// One run of an arm: its segment files, in turn order. (The script also names each run; no
/// figure prints the name.)
struct Run {
    files: Vec<String>,
}

/// A directory's entry names, in the order Node's `readdirSync` gives them: sorted by bytes (the
/// compare-arms goldens show it, where `t02` must come before `t2`).
pub(crate) fn entries(dir: &str) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{dir}: {e}"))? {
        let entry = entry.map_err(|e| format!("{dir}: {e}"))?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

pub(crate) fn join(dir: &str, name: &str) -> String {
    Path::new(dir).join(name).to_string_lossy().into_owned()
}

/// The digits of `name` between `prefix` and `suffix` (the script's `(\d+)`), as `Number()` reads
/// them.
fn index_between(name: &str, prefix: &str, suffix: &str) -> Option<f64> {
    let digits = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<f64>().ok()
}

/// Segment files of one run, in turn order: `run-X.jsonl`, `run-X.t2.jsonl`, … `None` when the
/// first is missing.
pub(crate) fn segments_of(dir: &str, stem: &str) -> Result<Option<Vec<String>>, String> {
    let first = join(dir, &format!("{stem}.jsonl"));
    if !Path::new(&first).exists() {
        return Ok(None);
    }
    let prefix = format!("{stem}.t");
    let mut rest: Vec<(f64, String)> = entries(dir)?
        .into_iter()
        .filter_map(|f| index_between(&f, &prefix, ".jsonl").map(|i| (i, f)))
        .collect();
    // A stable sort: segments whose numbers tie (t2, t02) keep directory order.
    rest.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut files = vec![first];
    files.extend(rest.into_iter().map(|(_, f)| join(dir, &f)));
    Ok(Some(files))
}

/// Every run of one arm: the session when `run-<label>.jsonl` exists, else the numbered runs in
/// number order. A run's number is read with `Number()` and written back, so `run-x-01.jsonl`
/// names run `x-1` and reads `run-x-1.jsonl`, as the script does.
fn discover_runs(dir: &str, label: &str) -> Result<Vec<Run>, String> {
    if let Some(files) = segments_of(dir, &format!("run-{label}"))? {
        return Ok(vec![Run { files }]);
    }
    let prefix = format!("run-{label}-");
    let mut indexed: Vec<f64> = entries(dir)?
        .iter()
        .filter_map(|f| index_between(f, &prefix, ".jsonl"))
        .collect();
    indexed.sort_by(f64::total_cmp);
    indexed
        .into_iter()
        .map(|i| {
            let stem = format!("run-{label}-{}", js::number(i));
            match segments_of(dir, &stem)? {
                Some(files) => Ok(Run { files }),
                None => Err(format!("{}: no such run log", join(dir, &format!("{stem}.jsonl")))),
            }
        })
        .collect()
}

/// The numbers one run contributes to the table.
struct Measure {
    ok: bool,
    raced: bool,
    dur: f64,
    tools: usize,
    reads: usize,
    grep: usize,
    bash: usize,
    cg: usize,
    cli_calls: usize,
    cli_contaminated: usize,
    ctx: f64,
    occ_cg: f64,
    occ_file: f64,
    /// The arm's own retrieval residual: codegraphV in a with-arm, Read/Grep/Bash in a
    /// without-arm. Comparing these two is the apples-to-apples pair.
    occ_self: f64,
    occ_share: f64,
    suff_answered: usize,
    suff_counts: [usize; 5],
    suff_errors: usize,
    /// Allocation is byte-weighted, so a run with no explore contributes nothing rather than a
    /// zero, which would drag the pooled number toward "wasteful" for a run that never spent a
    /// byte.
    alloc_used: Option<f64>,
    alloc_envelope: Option<f64>,
    alloc_calls: usize,
}

fn measure(run: &Run) -> Result<Measure, String> {
    let s = parse_run::parse_session(&run.files, parse_run::DEFAULT_WINDOW_TOKENS)?;
    let o = &s.occupancy;
    let a = &s.allocation;
    let occ_cg = o.residual[Family::Codegraph as usize];
    Ok(Measure {
        ok: s.ok(),
        raced: s.raced,
        dur: s.dur,
        tools: s.tool_count(),
        reads: s.reads(),
        grep: s.greps(),
        bash: s.calls_named("Bash"),
        cg: s.codegraph_calls(),
        cli_calls: s.cli_calls,
        cli_contaminated: s.cli_contaminated,
        ctx: o.ctx_final,
        occ_cg,
        occ_file: o.residual_file_access,
        occ_self: occ_cg + o.residual_file_access,
        occ_share: if o.ctx_final > 0.0 {
            ((occ_cg + o.residual_file_access) / o.ctx_final) * 100.0
        } else {
            0.0
        },
        suff_answered: s.sufficiency.answered(),
        suff_counts: SUFFICIENCY.map(|(bucket, _, _)| s.sufficiency.count(bucket)),
        suff_errors: s.sufficiency.errors,
        alloc_used: (a.envelope > 0).then_some(a.used as f64),
        alloc_envelope: (a.envelope > 0).then_some(a.envelope as f64),
        alloc_calls: a.call_count(),
    })
}

fn median(xs: &[f64]) -> f64 {
    let mut a = xs.to_vec();
    a.sort_by(f64::total_cmp);
    let m = a.len() >> 1;
    if a.len() % 2 == 1 {
        a[m]
    } else {
        (a[m - 1] + a[m]) / 2.0
    }
}

fn rounded(x: f64) -> String {
    js::number(js::round(x))
}

fn int(x: f64) -> String {
    js::locale(js::round(x))
}

fn pct1(x: f64) -> String {
    format!("{}%", js::to_fixed(x, 1))
}

/// `median [min–max]` over runs; the range is the point — never quote one run.
fn span(runs: &[Measure], pick: impl Fn(&Measure) -> Option<f64>, fmt: fn(f64) -> String) -> String {
    let xs: Vec<f64> = runs.iter().filter_map(&pick).filter(|x| x.is_finite()).collect();
    if xs.is_empty() {
        return "—".into();
    }
    let m = fmt(median(&xs));
    if xs.len() == 1 {
        return m;
    }
    let lo = fmt(xs.iter().copied().fold(f64::INFINITY, f64::min));
    let hi = fmt(xs.iter().copied().fold(f64::NEG_INFINITY, f64::max));
    if lo == hi {
        m
    } else {
        format!("{m} [{lo}–{hi}]")
    }
}

/// One arm: its label and its runs.
struct Arm {
    label: String,
    runs: Vec<Measure>,
}

fn format_comparison(arms: &[Arm]) -> String {
    const W: usize = 36;
    const C: usize = 24;
    let mut out: Vec<String> = Vec::new();
    // The leading space is a separator, not padding: a `median [min–max]` cell can fill its
    // column, and two of those with only padStart between them run together into one number.
    let row = |out: &mut Vec<String>, label: &str, cells: Vec<String>| {
        let cells: String = cells
            .iter()
            .map(|c| format!(" {}", js::pad_start(c, C - 1)))
            .collect();
        out.push(format!("  {}{cells}", js::pad_end(label, W)));
    };
    let each = |f: &dyn Fn(&Arm) -> String| arms.iter().map(f).collect::<Vec<_>>();
    let total = |a: &Arm, f: &dyn Fn(&Measure) -> usize| a.runs.iter().map(f).sum::<usize>();

    row(&mut out, "", each(&|a| a.label.clone()));
    row(&mut out, "runs", each(&|a| a.runs.len().to_string()));
    if arms.iter().any(|a| a.runs.iter().any(|r| !r.ok)) {
        row(
            &mut out,
            "  of which non-success",
            each(&|a| a.runs.iter().filter(|r| !r.ok).count().to_string()),
        );
    }
    if arms.iter().any(|a| a.runs.iter().any(|r| r.raced)) {
        row(
            &mut out,
            "  MCP cold-start race",
            each(&|a| a.runs.iter().filter(|r| r.raced).count().to_string()),
        );
    }
    out.push(String::new());

    out.push("  behavior".into());
    let count_row = |out: &mut Vec<String>, label: &str, pick: fn(&Measure) -> f64| {
        row(out, label, each(&|a| span(&a.runs, |r| Some(pick(r)), rounded)));
    };
    count_row(&mut out, "  duration (s)", |r| r.dur);
    count_row(&mut out, "  tool calls", |r| r.tools as f64);
    count_row(&mut out, "  Read", |r| r.reads as f64);
    count_row(&mut out, "  Grep/Glob", |r| r.grep as f64);
    count_row(&mut out, "  Bash", |r| r.bash as f64);
    count_row(&mut out, "  codegraphV calls", |r| r.cg as f64);
    out.push(String::new());

    out.push("  residual context occupancy (CG-7) — tokens still resident at end of run".into());
    let token_row = |out: &mut Vec<String>, label: &str, pick: fn(&Measure) -> f64| {
        row(out, label, each(&|a| span(&a.runs, |r| Some(pick(r)), int)));
    };
    token_row(&mut out, "  final context (tok)", |r| r.ctx);
    token_row(&mut out, "  codegraphV residual (tok)", |r| r.occ_cg);
    token_row(&mut out, "  file-access residual (tok)", |r| r.occ_file);
    token_row(&mut out, "  → retrieval residual (tok)", |r| r.occ_self);
    row(
        &mut out,
        "  → share of final context",
        each(&|a| span(&a.runs, |r| Some(r.occ_share), pct1)),
    );
    out.push(String::new());

    out.push("  explore sufficiency (CG-8) — pooled over every answered explore call".into());
    row(
        &mut out,
        "  answered explore calls",
        each(&|a| total(a, &|r| r.suff_answered).to_string()),
    );
    for (at, (_, label, _)) in SUFFICIENCY.iter().enumerate() {
        row(
            &mut out,
            &format!("  {label}"),
            each(&|a| {
                let n = total(a, &|r| r.suff_counts[at]);
                let tot = total(a, &|r| r.suff_answered);
                if tot > 0 {
                    format!("{n}  {}%", js::to_fixed((n as f64 / tot as f64) * 100.0, 0))
                } else {
                    "—".into()
                }
            }),
        );
    }
    if arms.iter().any(|a| a.runs.iter().any(|r| r.suff_errors > 0)) {
        row(
            &mut out,
            "  errored/unanswered (not bucketed)",
            each(&|a| total(a, &|r| r.suff_errors).to_string()),
        );
    }
    out.push(String::new());

    out.push(
        "  explore allocation efficiency (CG-9) — share of returned bytes the answer cited".into(),
    );
    let envelope = |a: &Arm| a.runs.iter().map(|r| r.alloc_envelope.unwrap_or(0.0)).sum::<f64>();
    row(
        &mut out,
        "  explore calls with source",
        each(&|a| total(a, &|r| r.alloc_calls).to_string()),
    );
    row(
        &mut out,
        "  pooled efficiency",
        each(&|a| {
            let env = envelope(a);
            let used = a.runs.iter().map(|r| r.alloc_used.unwrap_or(0.0)).sum::<f64>();
            if env != 0.0 {
                pct1((used / env) * 100.0)
            } else {
                "—".into()
            }
        }),
    );
    row(
        &mut out,
        "  per-run efficiency",
        each(&|a| {
            span(
                &a.runs,
                |r| match (r.alloc_envelope, r.alloc_used) {
                    (Some(env), Some(used)) => Some((used / env) * 100.0),
                    _ => None,
                },
                pct1,
            )
        }),
    );
    row(&mut out, "  envelope (chars)", each(&|a| int(envelope(a))));
    out.push(String::new());

    out.push("  contamination — the CLI must never be how codegraphV is reached".into());
    row(
        &mut out,
        "  CLI calls that RETURNED output",
        each(&|a| total(a, &|r| r.cli_contaminated).to_string()),
    );
    row(
        &mut out,
        "  CLI attempts blocked",
        each(&|a| total(a, &|r| r.cli_calls).to_string()),
    );
    let contaminated: Vec<&str> = arms
        .iter()
        .filter(|a| a.runs.iter().any(|r| r.cli_contaminated > 0))
        .map(|a| a.label.as_str())
        .collect();
    if !contaminated.is_empty() {
        out.push(format!(
            "  !! {} reached codegraphV through Bash — those runs are CONTAMINATED",
            contaminated.join(", ")
        ));
        out.push(
            "     (a without-arm was not without codegraphV; a with-arm has bytes attributed to Bash, not codegraphV)"
                .into(),
        );
    }
    out.push(String::new());

    for line in [
        "  how to read this",
        "    occupancy  compare each arm's RETRIEVAL residual (codegraphV in a with-arm,",
        "               file-access in a without-arm). Shares are Claude Code on a 200k",
        "               window and do NOT transfer to another host; the ratio does.",
        "    sufficiency  pooled across runs because it is per-CALL. \"explore again\" is",
        "               ambiguous by construction; \"Read a file we returned\" is an",
        "               allocation miss, the two recall rows are recall misses.",
        "    allocation  RELATIVE, not absolute — attribution is by citation, and an agent",
        "               can use a file without naming it. Compare builds on the SAME",
        "               question; never quote it as \"codegraphV wastes N% of what it returns.\"",
        "    all three  small-n. Runs make 1–5 explore calls, so read the range, not the",
        "               median of one run. RUNS>=2, and the 7-repo campaign for a verdict.",
    ] {
        out.push(line.into());
    }
    out.join("\n")
}

/// The comparison for `labels` in `dir`: the report, and a warning per arm with no run logs.
/// An error when no arm has any.
pub fn report(dir: &str, labels: &[String]) -> Result<(String, Vec<String>), String> {
    let mut arms = Vec::new();
    for label in labels {
        let runs = discover_runs(dir, label)?
            .iter()
            .map(measure)
            .collect::<Result<Vec<_>, _>>()?;
        arms.push(Arm {
            label: label.clone(),
            runs,
        });
    }
    if arms.iter().all(|a| a.runs.is_empty()) {
        return Err(format!("no run logs for {} in {dir}", labels.join("/")));
    }
    let warnings = arms
        .iter()
        .filter(|a| a.runs.is_empty())
        .map(|a| format!("  WARN: no run logs for arm '{}' in {dir}", a.label))
        .collect();
    arms.retain(|a| !a.runs.is_empty());
    Ok((
        format!("\n====== ARM COMPARISON — {dir} ======\n{}\n", format_comparison(&arms)),
        warnings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_number_is_read_as_number_does() {
        assert_eq!(index_between("run-x-007.jsonl", "run-x-", ".jsonl"), Some(7.0));
        assert_eq!(index_between("run-x-.jsonl", "run-x-", ".jsonl"), None);
        assert_eq!(index_between("run-x-1a.jsonl", "run-x-", ".jsonl"), None);
        assert_eq!(index_between("run-x-1.jsonl.bak", "run-x-", ".jsonl"), None);
        // `\d` is ASCII: an Arabic-Indic digit is not a run number.
        assert_eq!(index_between("run-x-\u{0661}.jsonl", "run-x-", ".jsonl"), None);
    }

    #[test]
    fn a_missing_directory_or_run_log_is_an_error_naming_it() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope").to_string_lossy().into_owned();
        let error = discover_runs(&missing, "x").err().unwrap();
        assert!(error.starts_with(&missing), "{error}");
        // `run-x-01.jsonl` names run 1, whose own log is `run-x-1.jsonl`.
        std::fs::write(dir.path().join("run-x-01.jsonl"), "").unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let error = discover_runs(&root, "x").err().unwrap();
        assert!(error.contains("run-x-1.jsonl: no such run log"), "{error}");
    }

    #[test]
    fn no_logs_for_any_arm_is_an_error_and_an_empty_arm_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let labels = vec!["a".to_string(), "b".to_string()];
        assert_eq!(
            report(&root, &labels).err().unwrap(),
            format!("no run logs for a/b in {root}")
        );
        std::fs::write(dir.path().join("run-a.jsonl"), "").unwrap();
        let (text, warnings) = report(&root, &labels).unwrap();
        assert_eq!(warnings, [format!("  WARN: no run logs for arm 'b' in {root}")]);
        assert!(text.starts_with(&format!("\n====== ARM COMPARISON — {root} ======\n")));
    }

    #[test]
    fn a_span_prints_the_median_and_the_range_unless_they_agree() {
        let at = |xs: &[f64]| {
            let runs: Vec<Measure> = xs
                .iter()
                .map(|&dur| Measure {
                    dur,
                    ..blank()
                })
                .collect();
            span(&runs, |r| Some(r.dur), rounded)
        };
        assert_eq!(at(&[]), "—");
        assert_eq!(at(&[1.2]), "1");
        assert_eq!(at(&[1.2, 1.4]), "1");
        assert_eq!(at(&[1.0, 2.0]), "2 [1–2]");
        assert_eq!(at(&[3.0, 1.0, 2.0]), "2 [1–3]");
        assert_eq!(at(&[f64::NAN, 4.0]), "4");
    }

    fn blank() -> Measure {
        Measure {
            ok: true,
            raced: false,
            dur: 0.0,
            tools: 0,
            reads: 0,
            grep: 0,
            bash: 0,
            cg: 0,
            cli_calls: 0,
            cli_contaminated: 0,
            ctx: 0.0,
            occ_cg: 0.0,
            occ_file: 0.0,
            occ_self: 0.0,
            occ_share: 0.0,
            suff_answered: 0,
            suff_counts: [0; 5],
            suff_errors: 0,
            alloc_used: None,
            alloc_envelope: None,
            alloc_calls: 0,
        }
    }
}
