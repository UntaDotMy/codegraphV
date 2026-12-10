//! `cargo xtask parse-bench-readme`: aggregate the README A/B (`bench-readme.sh` output). Per
//! repo it takes the median of N runs per arm: time, tool calls, tokens, cost, % saved, and
//! residual context occupancy, plus an average row. Then it pools explore sufficiency and
//! allocation over the with-arm runs.
//!
//! Tokens are the sum of per-turn assistant usage (`parse_run`'s "tokens processed"), not
//! `result.usage`, which some Claude Code versions report for the last turn only.
//!
//! Ported 1:1 from the former `scripts/agent-eval/parse-bench-readme.mjs`; its labels name
//! codegraphV. Layout: `<root>/<repo>/run<N>/run-headless-{with,without}.jsonl` (plus `.tN`
//! segments).

use crate::compare_arms::{entries, join, segments_of};
use crate::js;
use crate::parse_run::{self, Family, SUFFICIENCY};

const REPOS: [&str; 7] = ["vscode", "excalidraw", "django", "tokio", "okhttp", "gin", "alamofire"];

/// What one arm's session contributes.
struct Run {
    dur: f64,
    tools: usize,
    reads: usize,
    grep: usize,
    cg: usize,
    bash: usize,
    cli_contaminated: usize,
    tokens: f64,
    cost: f64,
    raced: bool,
    turns: usize,
    segments: usize,
    ctx: f64,
    ctx_base: f64,
    /// The arm's own retrieval residual: codegraphV in the with-arm, Read/Grep/Bash in the
    /// without-arm. Comparing these is the apples-to-apples pair.
    occ_self: f64,
    occ_share_ctx: f64,
    occ_share_win: f64,
    suff_answered: usize,
    suff_counts: [usize; 5],
    /// Byte-weighted: a run with no explore contributes nothing rather than a zero.
    alloc_used: usize,
    alloc_envelope: usize,
    alloc_calls: usize,
}

/// One arm's session in `dir`, or `None` when it has no log or did not succeed.
fn parse(dir: &str, label: &str, window: f64) -> Result<Option<Run>, String> {
    let Some(files) = segments_of(dir, &format!("run-{label}"))? else {
        return Ok(None);
    };
    let s = parse_run::parse_session(&files, window)?;
    if !s.ok() {
        return Ok(None);
    }
    let o = &s.occupancy;
    let occ_self = o.residual[Family::Codegraph as usize] + o.residual_file_access;
    let a = &s.allocation;
    Ok(Some(Run {
        dur: s.dur,
        tools: s.tool_count(),
        reads: s.reads(),
        grep: s.greps(),
        cg: s.codegraph_calls(),
        bash: s.calls_named("Bash"),
        cli_contaminated: s.cli_contaminated,
        tokens: s.processed,
        cost: s.cost,
        raced: s.raced,
        turns: s.turns,
        segments: files.len(),
        ctx: o.ctx_final,
        ctx_base: o.ctx_base,
        occ_self,
        occ_share_ctx: if o.ctx_final > 0.0 {
            (occ_self / o.ctx_final) * 100.0
        } else {
            0.0
        },
        occ_share_win: (occ_self / o.window_tokens) * 100.0,
        suff_answered: s.sufficiency.answered(),
        suff_counts: SUFFICIENCY.map(|(bucket, _, _)| s.sufficiency.count(bucket)),
        alloc_used: if a.envelope > 0 { a.used } else { 0 },
        alloc_envelope: a.envelope,
        alloc_calls: a.call_count(),
    }))
}

/// The median, or 0 for none.
fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut v: Vec<f64> = values.collect();
    v.sort_by(f64::total_cmp);
    let n = v.len();
    match n {
        0 => 0.0,
        _ if n % 2 == 1 => v[(n - 1) / 2],
        _ => (v[n / 2 - 1] + v[n / 2]) / 2.0,
    }
}

fn fmt_time(s: f64) -> String {
    if s >= 60.0 {
        format!(
            "{}m {}s",
            js::number((s / 60.0).floor()),
            js::number(js::round(s % 60.0))
        )
    } else {
        format!("{}s", js::number(js::round(s)))
    }
}

fn fmt_tok(t: f64) -> String {
    if t >= 1e6 {
        format!("{}M", js::to_fixed(t / 1e6, 1))
    } else {
        format!("{}k", js::number(js::round(t / 1000.0)))
    }
}

/// The reduction going with → without, in whole percent.
fn pct(w: f64, wo: f64) -> f64 {
    if wo > 0.0 {
        js::round((1.0 - w / wo) * 100.0)
    } else {
        0.0
    }
}

fn avg(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        js::round(values.iter().sum::<f64>() / values.len() as f64)
    }
}

fn percent_of(n: usize, of: usize) -> String {
    js::number(js::round((n as f64 / of as f64) * 100.0))
}

/// One repo: its with-arm and without-arm runs and how many raced with-runs were left out.
struct Row {
    repo: &'static str,
    with: Vec<Run>,
    without: Vec<Run>,
    raced_excluded: usize,
}

/// What `report` prints: stdout and stderr.
pub struct Output {
    pub stdout: String,
    pub stderr: String,
}

/// The aggregate for `root`. Raced with-runs and contaminated without-runs are left out unless
/// `include_raced` / `include_contaminated`; `window` is the nominal context window.
pub fn report(
    root: &str,
    window: f64,
    include_raced: bool,
    include_contaminated: bool,
) -> Result<Output, String> {
    let mut stderr = String::new();
    let mut rows = Vec::new();
    let mut contaminated = 0;
    for repo in REPOS {
        let dir = join(root, repo);
        let run_dirs: Vec<String> = if std::path::Path::new(&dir).exists() {
            entries(&dir)?
                .into_iter()
                .filter(|d| {
                    d.strip_prefix("run")
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                })
                .collect()
        } else {
            Vec::new()
        };
        let (mut with, mut without, mut raced_excluded) = (Vec::new(), Vec::new(), 0);
        for rd in &run_dirs {
            let run_dir = join(&dir, rd);
            if let Some(w) = parse(&run_dir, "headless-with", window)? {
                if w.raced && !include_raced {
                    raced_excluded += 1;
                } else {
                    with.push(w);
                }
            }
            if let Some(wo) = parse(&run_dir, "headless-without", window)? {
                if wo.cli_contaminated > 0 && !include_contaminated {
                    contaminated += 1;
                    stderr.push_str(&format!(
                        "[excluded] {repo}/{rd} without-arm got codegraphV CLI output {}x\n",
                        wo.cli_contaminated
                    ));
                } else {
                    without.push(wo);
                }
            }
        }
        rows.push(Row {
            repo,
            with,
            without,
            raced_excluded,
        });
    }
    if contaminated > 0 {
        stderr.push_str(&format!(
            "[excluded] {contaminated} contaminated without-arm run(s); CG_INCLUDE_CONTAMINATED=1 keeps them\n\n"
        ));
    }

    let mut out = String::new();
    let mut line = |text: &str| {
        out.push_str(text);
        out.push('\n');
    };
    let median_of = |runs: &[Run], pick: fn(&Run) -> f64| median(runs.iter().map(pick));

    // Table 1: throughput.
    line("repo        n(w/wo)  time WITH→WITHOUT      tools W→WO   tokens W→WO (saved)     cost W→WO (saved)");
    let (mut saved_cost, mut saved_tokens, mut saved_time, mut saved_tools) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for row in &rows {
        let (w, wo) = (&row.with, &row.without);
        if w.is_empty() || wo.is_empty() {
            line(&format!(
                "{} (incomplete: w={} wo={})",
                js::pad_end(row.repo, 11),
                w.len(),
                wo.len()
            ));
            continue;
        }
        let (w_t, wo_t) = (median_of(w, |r| r.dur), median_of(wo, |r| r.dur));
        let (w_tok, wo_tok) = (median_of(w, |r| r.tokens), median_of(wo, |r| r.tokens));
        let (w_c, wo_c) = (median_of(w, |r| r.cost), median_of(wo, |r| r.cost));
        let (w_tl, wo_tl) = (
            median_of(w, |r| r.tools as f64),
            median_of(wo, |r| r.tools as f64),
        );
        saved_time.push(pct(w_t, wo_t));
        saved_tokens.push(pct(w_tok, wo_tok));
        saved_cost.push(pct(w_c, wo_c));
        saved_tools.push(pct(w_tl, wo_tl));
        let raced = match row.raced_excluded {
            0 => String::new(),
            n => format!("  [{n} raced run{} excluded]", if n == 1 { "" } else { "s" }),
        };
        line(&format!(
            "{} {}/{}      {}{}{}${}→${} ({}%){raced}",
            js::pad_end(row.repo, 11),
            w.len(),
            wo.len(),
            js::pad_end(&format!("{}→{}", fmt_time(w_t), fmt_time(wo_t)), 22),
            js::pad_end(
                &format!(
                    "{}→{}",
                    js::number(js::round(w_tl)),
                    js::number(js::round(wo_tl))
                ),
                12
            ),
            js::pad_end(
                &format!(
                    "{}→{} ({}%)",
                    fmt_tok(w_tok),
                    fmt_tok(wo_tok),
                    js::number(pct(w_tok, wo_tok))
                ),
                24
            ),
            js::to_fixed(w_c, 2),
            js::to_fixed(wo_c, 2),
            js::number(pct(w_c, wo_c)),
        ));
    }
    line(&format!(
        "\nAVERAGE saved:  cost {}%  ·  tokens {}%  ·  time {}%  ·  tool calls {}%",
        js::number(avg(&saved_cost)),
        js::number(avg(&saved_tokens)),
        js::number(avg(&saved_time)),
        js::number(avg(&saved_tools))
    ));

    // Table 2: residual context occupancy. WITH's retrieval residual is codegraphV's tool output;
    // WITHOUT's is Read + Grep/Glob + Bash. Same question, same window: the pair is comparable.
    let any_multi = rows
        .iter()
        .any(|r| r.with.iter().chain(&r.without).any(|run| run.segments > 1));
    line("\n\nRESIDUAL CONTEXT OCCUPANCY — retrieval tokens still in the window at end of run");
    line("(WITH = codegraphV responses · WITHOUT = Read + Grep/Glob + Bash responses)");
    line(&format!(
        "{}\n",
        if any_multi {
            "multi-turn sessions"
        } else {
            "SINGLE-TURN sessions — see the caveat below"
        }
    ));
    line("repo        turns   final ctx W→WO        residual W→WO         % of ctx W→WO     % of window W→WO");
    let (mut resid, mut share_ctx, mut fixed) = (Vec::new(), Vec::new(), Vec::new());
    for row in &rows {
        let (w, wo) = (&row.with, &row.without);
        if w.is_empty() || wo.is_empty() {
            line(&format!("{} (incomplete)", js::pad_end(row.repo, 11)));
            continue;
        }
        fixed.push(median_of(w, |r| r.ctx_base) - median_of(wo, |r| r.ctx_base));
        let (w_r, wo_r) = (median_of(w, |r| r.occ_self), median_of(wo, |r| r.occ_self));
        let (w_ctx, wo_ctx) = (median_of(w, |r| r.ctx), median_of(wo, |r| r.ctx));
        let (w_sc, wo_sc) = (
            median_of(w, |r| r.occ_share_ctx),
            median_of(wo, |r| r.occ_share_ctx),
        );
        let (w_sw, wo_sw) = (
            median_of(w, |r| r.occ_share_win),
            median_of(wo, |r| r.occ_share_win),
        );
        resid.push(pct(w_r, wo_r));
        share_ctx.push(pct(w_sc, wo_sc));
        line(&format!(
            "{} {} {}{}{}{}%→{}%",
            js::pad_end(row.repo, 11),
            js::pad_end(
                &format!(
                    "{}/{}",
                    js::number(median_of(w, |r| r.turns as f64)),
                    js::number(median_of(wo, |r| r.turns as f64))
                ),
                7
            ),
            js::pad_end(&format!("{}→{}", fmt_tok(w_ctx), fmt_tok(wo_ctx)), 21),
            js::pad_end(
                &format!(
                    "{}→{} ({}%)",
                    fmt_tok(w_r),
                    fmt_tok(wo_r),
                    js::number(pct(w_r, wo_r))
                ),
                22
            ),
            js::pad_end(
                &format!("{}%→{}%", js::to_fixed(w_sc, 1), js::to_fixed(wo_sc, 1)),
                18
            ),
            js::to_fixed(w_sw, 1),
            js::to_fixed(wo_sw, 1),
        ));
    }
    // Direction follows the sign: `pct` is the reduction going with → without, so a negative
    // value means the with-arm's residual is larger. Say which way it went, in words.
    let direction = |v: f64| if v < 0.0 { "HIGHER" } else { "lower" };
    let (avg_resid, avg_share) = (avg(&resid), avg(&share_ctx));
    line(&format!(
        "\nAVERAGE: retrieval residual {}% {} with codegraphV  ·  share-of-context {}% {}",
        js::number(avg_resid.abs()),
        direction(avg_resid),
        js::number(avg_share.abs()),
        direction(avg_share)
    ));
    if avg_resid < 0.0 {
        line(concat!(
            "  ^ codegraphV front-loads one large verbatim payload that STAYS resident, where Read/Grep\n",
            "    churn many small results that evict. Read alongside the cost/token table above: fewer\n",
            "    total tokens processed can coexist with a larger persistent footprint. This is the axis\n",
            "    issue #1500 reported."
        ));
    }
    let avg_fixed = avg(&fixed);
    line(&format!(
        "FIXED overhead: codegraphV's tool schema + MCP instructions cost {}{} tok\n  of context before any tool is called (median WITH ctxBase - median WITHOUT ctxBase, averaged\n  over repos). It is paid whether or not the agent ever calls codegraphV.",
        if avg_fixed >= 0.0 { "+" } else { "" },
        js::number(avg_fixed)
    ));

    // Every run: medians over 2-3 runs hide swings big enough to flip a repo's sign.
    line("\nper run (retrieval residual · tool mix — cg=explore rd=Read gr=Grep bs=Bash):");
    let one = |r: &Run| {
        let mut cell = fmt_tok(r.occ_self);
        for (n, tag) in [(r.cg, "cg"), (r.reads, "rd"), (r.grep, "gr"), (r.bash, "bs")] {
            if n > 0 {
                cell.push_str(&format!(" {tag}{n}"));
            }
        }
        cell
    };
    for row in &rows {
        if row.with.is_empty() && row.without.is_empty() {
            continue;
        }
        let cells = |runs: &[Run]| runs.iter().map(one).collect::<Vec<_>>().join(" | ");
        line(&format!(
            "  {} W: {} WO: {}",
            js::pad_end(row.repo, 11),
            js::pad_end(&cells(&row.with), 46),
            cells(&row.without)
        ));
    }
    if !any_multi {
        line(concat!(
            "\nCAVEAT: every row is a SINGLE-turn session, so the residual is measured at the\n",
            "moment the one question is answered. Occupancy is a cost that compounds over the turns\n",
            "that FOLLOW; a single-turn number does not settle it. Re-run with \"||\"-separated\n",
            "follow-ups (see run-all.sh) to measure the regime this metric is actually about."
        ));
    }

    // Table 3: sufficiency + allocation, with-arm only, pooled per repo (both are per-call).
    line("\n\nEXPLORE SUFFICIENCY + ALLOCATION EFFICIENCY — with-arm only, pooled over runs");
    line("(sufficiency = what the agent did NEXT · allocation = share of returned bytes the answer cited)\n");
    line("repo        calls   again  read-ret  read-miss  grep   MOVED ON     alloc eff   envelope");
    let (mut t_answered, mut t_counts, mut t_used, mut t_env, mut t_calls) = (0, [0usize; 5], 0, 0, 0);
    for row in &rows {
        let w = &row.with;
        if w.is_empty() {
            line(&format!("{} (no with-arm runs)", js::pad_end(row.repo, 11)));
            continue;
        }
        let answered: usize = w.iter().map(|r| r.suff_answered).sum();
        let cnt = |at: usize| w.iter().map(|r| r.suff_counts[at]).sum::<usize>();
        let env: usize = w.iter().map(|r| r.alloc_envelope).sum();
        let used: usize = w.iter().map(|r| r.alloc_used).sum();
        t_answered += answered;
        t_used += used;
        t_env += env;
        t_calls += w.iter().map(|r| r.alloc_calls).sum::<usize>();
        for (at, total) in t_counts.iter_mut().enumerate() {
            *total += cnt(at);
        }
        let share = |at: usize| match answered {
            0 => "—".to_string(),
            _ => format!("{} {}%", cnt(at), percent_of(cnt(at), answered)),
        };
        // Buckets in SUFFICIENCY order: explore again, read returned, read missed, search,
        // sufficient.
        line(&format!(
            "{} {} {}{}{}{}{}{}{}",
            js::pad_end(row.repo, 11),
            js::pad_end(&answered.to_string(), 7),
            js::pad_end(&share(0), 9),
            js::pad_end(&share(1), 9),
            js::pad_end(&share(2), 9),
            js::pad_end(&share(3), 9),
            js::pad_end(&share(4), 13),
            js::pad_end(
                &match env {
                    0 => "—".to_string(),
                    _ => format!("{}%", js::to_fixed((used as f64 / env as f64) * 100.0, 1)),
                },
                12
            ),
            fmt_tok(env as f64)
        ));
    }
    let pooled: Vec<String> = SUFFICIENCY
        .iter()
        .zip(t_counts)
        .map(|((_, label, _), n)| match t_answered {
            0 => format!("{label} —"),
            _ => format!("{label} {n} ({}%)", percent_of(n, t_answered)),
        })
        .collect();
    line(&format!(
        "\nPOOLED ({t_answered} answered explore calls): {}",
        pooled.join(" · ")
    ));
    line(&format!(
        "POOLED allocation efficiency: {} over {t_calls} calls / {} chars",
        match t_env {
            0 => "—".to_string(),
            _ => format!("{}%", js::to_fixed((t_used as f64 / t_env as f64) * 100.0, 1)),
        },
        fmt_tok(t_env as f64)
    ));
    line(concat!(
        "\nHOW TO READ: \"read-ret\" (Read a file we RETURNED) is an allocation miss — right file,\n",
        "wrong bytes; \"read-miss\" and \"grep\" are recall misses. \"again\" is ambiguous by construction.\n",
        "Allocation efficiency is RELATIVE — attribution is by citation, so it compares BUILDS on the\n",
        "same questions and is not a claim that codegraphV wasted the remainder. Full guidance:\n",
        "docs/benchmarks/agent-eval-feedback-metrics.md"
    ));
    Ok(Output { stdout: out, stderr })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_tokens_print_as_the_script_prints_them() {
        assert_eq!(fmt_time(59.4), "59s");
        assert_eq!(fmt_time(59.6), "60s");
        assert_eq!(fmt_time(95.0), "1m 35s");
        // Rounding the seconds after taking the minutes can print 60s.
        assert_eq!(fmt_time(119.6), "1m 60s");
        assert_eq!(fmt_tok(999_499.0), "999k");
        assert_eq!(fmt_tok(1_049_999.0), "1.0M");
        assert_eq!(fmt_tok(2_500.0), "3k");
    }

    #[test]
    fn savings_round_halves_up_as_math_round_does() {
        assert_eq!(pct(1.0, 0.0), 0.0);
        assert_eq!(pct(3.0, 2.0), -50.0);
        assert_eq!(avg(&[-3.0, -2.0]), -2.0);
        assert_eq!(avg(&[]), 0.0);
        assert_eq!(js::number(avg(&[-0.4])), "0");
    }

    #[test]
    fn the_median_of_none_is_zero() {
        assert_eq!(median([].into_iter()), 0.0);
        assert_eq!(median([3.0, 2.0].into_iter()), 2.5);
        assert_eq!(median([3.0, 1.0, 2.0].into_iter()), 2.0);
    }

    #[test]
    fn a_repo_path_that_is_a_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("tokio"), "").unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        assert!(report(&root, 200_000.0, false, false).is_err());
    }
}
