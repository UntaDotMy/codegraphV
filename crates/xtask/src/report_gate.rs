//! `cargo xtask report-gate`: judges a candidate against a baseline by their `cargo xtask bench`
//! reports, with the rules the owner set on 2026-12-08 (`audit/2026-11-30-baseline/README.md`).
//!
//! For every repository, the median over each side's reports of the index wall time, the median
//! query wall time, the index peak RSS and the median answer tokens (characters / 4 of the CLI
//! `explore` answer; tokens joined the rules on 2026-12-09) may be at most `max_ratio` times the
//! baseline's, and the mean recall may not fall. CPU time and peak commit are printed but do not
//! fail, unless asked: `--cpu-budget REPO=MS` caps a repository's median index CPU, and
//! `--max-core-share F` caps the cores an index used (each report's CPU over its wall, then the
//! median) at that share of the machine's CPUs. Both came from the former
//! `scripts/bench/gate_index.py`. Identical binaries differ by up to about 13% between single
//! runs, so each side needs several reports, taken on the same machine.

use crate::gate::median;
use serde_json::Value;
use std::io::Write;
use std::path::PathBuf;

/// What a candidate may cost, and how many reports per side make a median.
pub struct Limits {
    pub max_ratio: f64,
    pub min_reports: usize,
    /// Repositories whose candidate median index CPU may be at most this many milliseconds.
    pub cpu_budgets: Vec<(String, f64)>,
    /// The share of the machine's CPUs the candidate's index may keep busy, in (0, 1].
    pub max_core_share: Option<f64>,
}

/// Reads a `--cpu-budget` value: `REPO=MS`.
pub fn parse_budget(spec: &str) -> Result<(String, f64), String> {
    let (repo, ms) = spec
        .split_once('=')
        .filter(|(repo, _)| !repo.is_empty())
        .ok_or_else(|| format!("--cpu-budget {spec}: expected REPO=MS"))?;
    let ms = ms
        .parse::<f64>()
        .map_err(|e| format!("--cpu-budget {spec}: {e}"))?;
    Ok((repo.to_string(), ms))
}

/// Refuses CPU limits that could never mean anything: a budget that is not a positive number, a
/// share outside (0, 1], a repository budgeted twice.
fn check_limits(limits: &Limits) -> Result<(), String> {
    for (n, (repo, ms)) in limits.cpu_budgets.iter().enumerate() {
        if !(ms.is_finite() && *ms > 0.0) {
            return Err(format!("CPU budget for {repo}: {ms} is not a positive number of ms"));
        }
        if limits.cpu_budgets[..n].iter().any(|(r, _)| r == repo) {
            return Err(format!("CPU budget for {repo} is given twice"));
        }
    }
    if let Some(share) = limits.max_core_share {
        if !(share > 0.0 && share <= 1.0) {
            return Err(format!("max core share {share} is not in (0, 1]"));
        }
    }
    Ok(())
}

/// Loads the reports and judges them: 0 when every check passes, 1 when one fails.
pub fn run(
    baseline: &[PathBuf],
    candidate: &[PathBuf],
    limits: &Limits,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let load = |paths: &[PathBuf]| -> Result<Vec<Value>, String> {
        paths
            .iter()
            .map(|path| {
                let text = std::fs::read_to_string(path)
                    .map_err(|e| format!("read {}: {e}", path.display()))?;
                serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
            })
            .collect()
    };
    judge(&load(baseline)?, &load(candidate)?, limits, out)
}

/// Judges parsed reports; one line per check. Reports that cannot be compared (too few, from
/// different machines, a repository or query set that differs) are refused with a FAIL line.
pub fn judge(
    baseline: &[Value],
    candidate: &[Value],
    limits: &Limits,
    out: &mut dyn Write,
) -> Result<i32, String> {
    check_limits(limits)?;
    let mut lines = Lines { out, failed: 0 };
    let sides = [("baseline", baseline), ("candidate", candidate)];
    for (side, reports) in sides {
        if reports.len() < limits.min_reports {
            let n = reports.len();
            let need = limits.min_reports;
            lines.check(
                false,
                &format!("reports: the {side} has {n}, at least {need} are needed"),
            )?;
        }
    }
    let machines: Vec<&Value> = baseline
        .iter()
        .chain(candidate)
        .map(|r| &r["machine"])
        .collect();
    if machines.windows(2).any(|pair| pair[0] != pair[1]) {
        lines.check(false, "machine: the reports come from different machines")?;
    }
    if lines.failed > 0 {
        return Ok(1);
    }
    let mut repos: Vec<&str> = Vec::new();
    for report in baseline.iter().chain(candidate) {
        for name in report["repos"]
            .as_object()
            .into_iter()
            .flat_map(|m| m.keys())
        {
            if !repos.contains(&name.as_str()) {
                repos.push(name);
            }
        }
    }
    for (repo, _) in &limits.cpu_budgets {
        if !repos.contains(&repo.as_str()) {
            lines.check(false, &format!("{repo}: a CPU budget is set, but no report has it"))?;
        }
    }
    for repo in repos {
        judge_repo(repo, baseline, candidate, limits, &mut lines)?;
    }
    Ok(if lines.failed > 0 { 1 } else { 0 })
}

struct Lines<'a> {
    out: &'a mut dyn Write,
    failed: usize,
}

impl Lines<'_> {
    fn check(&mut self, ok: bool, text: &str) -> Result<(), String> {
        self.failed += usize::from(!ok);
        self.put(if ok { "PASS" } else { "FAIL" }, text)
    }

    fn info(&mut self, text: &str) -> Result<(), String> {
        self.put("INFO", text)
    }

    fn put(&mut self, tag: &str, text: &str) -> Result<(), String> {
        writeln!(self.out, "{tag} {text}").map_err(|e| e.to_string())
    }
}

/// One repository's numbers in one report: the index's and the answered queries'.
struct Numbers<'a> {
    index: &'a Value,
    rows: Vec<&'a Value>,
}

fn numbers<'a>(report: &'a Value, repo: &str) -> Option<Numbers<'a>> {
    let data = &report["repos"][repo];
    let index = &data["index"]["rust"];
    let rows = data["arms"]["rust"].as_array()?;
    index.is_object().then(|| Numbers {
        index,
        rows: rows
            .iter()
            .filter(|row| row.get("recall").is_some())
            .collect(),
    })
}

/// The numbers every report must carry: the index's, and each answered query's.
const INDEX_KEYS: [&str; 3] = ["wall_ms", "cpu_ms", "peak_rss_mb"];
const ROW_KEYS: [&str; 3] = ["wall_ms", "recall", "out_tokens"];

/// Each query id some report lacks, with how many reports of each side lack it. A query that
/// failed has no recall, so it shows up here as missing.
fn differing_queries(sides: &[Vec<Numbers>]) -> Vec<String> {
    let id = |row: &&Value| row["id"].as_str().unwrap_or_default().to_string();
    let mut all: Vec<String> = Vec::new();
    for n in sides.iter().flatten() {
        for row in &n.rows {
            let row_id = id(row);
            if !all.contains(&row_id) {
                all.push(row_id);
            }
        }
    }
    all.into_iter()
        .filter_map(|query| {
            let missing: Vec<String> = ["baseline", "candidate"]
                .iter()
                .zip(sides)
                .filter_map(|(side, reports)| {
                    let n = reports
                        .iter()
                        .filter(|r| !r.rows.iter().any(|row| id(row) == query))
                        .count();
                    (n > 0).then(|| format!("{n} {side}"))
                })
                .collect();
            (!missing.is_empty())
                .then(|| format!("{query} (missing from {} report(s))", missing.join(" and ")))
        })
        .collect()
}

fn num(value: &Value) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

fn mean(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

fn ratio(new: f64, old: f64) -> f64 {
    if old > 0.0 {
        new / old
    } else {
        f64::INFINITY
    }
}

/// A measurement that has a limit: its name, its unit and how to read it.
type Gated<'a> = (&'a str, &'a str, &'a dyn Fn(&Numbers) -> f64);

/// @param repo: the repository's name; @param baseline: the runs to compare with; @param candidate: the runs to judge; @param limits: how much worse a run may be; @param lines: takes the report.
fn judge_repo(
    repo: &str,
    baseline: &[Value],
    candidate: &[Value],
    limits: &Limits,
    lines: &mut Lines,
) -> Result<(), String> {
    let max_ratio = limits.max_ratio;
    let mut sides: Vec<Vec<Numbers>> = Vec::new();
    for (side, reports) in [("baseline", baseline), ("candidate", candidate)] {
        let Some(found) = reports
            .iter()
            .map(|r| numbers(r, repo))
            .collect::<Option<Vec<_>>>()
        else {
            return lines.check(false, &format!("{repo}: missing from a {side} report"));
        };
        if found.iter().any(|n| n.rows.is_empty()) {
            return lines.check(
                false,
                &format!("{repo}: a {side} report has no answered query"),
            );
        }
        // A number left out would become NaN, which sorts last and so hides in a median.
        let lacking = found.iter().find_map(|n| {
            let index = INDEX_KEYS.iter().find(|k| !n.index[**k].is_number());
            let row = || {
                n.rows
                    .iter()
                    .find_map(|row| ROW_KEYS.iter().find(|k| !row[**k].is_number()))
            };
            index.or_else(row)
        });
        if let Some(key) = lacking {
            return lines.check(false, &format!("{repo}: a {side} report lacks {key}"));
        }
        sides.push(found);
    }
    let differing = differing_queries(&sides);
    if !differing.is_empty() {
        let text = format!(
            "{repo}: the reports ask different queries: {}",
            differing.join(", ")
        );
        return lines.check(false, &text);
    }
    // A side's value: the median over its reports of each report's own number.
    let side = |s: usize, of: &dyn Fn(&Numbers) -> f64| -> f64 {
        median(&sides[s].iter().map(of).collect::<Vec<_>>())
    };
    let index = |key: &'static str| move |n: &Numbers| num(&n.index[key]);
    let query_median = |key: &'static str| {
        move |n: &Numbers| median(&n.rows.iter().map(|row| num(&row[key])).collect::<Vec<_>>())
    };
    let gated: [Gated; 4] = [
        ("index wall", "ms", &index("wall_ms")),
        ("median query wall", "ms", &query_median("wall_ms")),
        ("index peak RSS", "MB", &index("peak_rss_mb")),
        ("median answer", "tokens", &query_median("out_tokens")),
    ];
    for (label, unit, of) in gated {
        let (old, new) = (side(0, of), side(1, of));
        let r = ratio(new, old);
        // The limit itself passes: a hair of slack absorbs the float error of `limit * old`.
        let ok = new <= max_ratio * old * (1.0 + 1e-12);
        let text = format!(
            "{repo}: {label} {new:.0} {unit} vs {old:.0} {unit} = {r:.2}x (limit {max_ratio:.2}x)"
        );
        lines.check(ok, &text)?;
    }
    let recall = |n: &Numbers| {
        mean(
            &n.rows
                .iter()
                .map(|row| num(&row["recall"]))
                .collect::<Vec<_>>(),
        )
    };
    let (old, new) = (mean_of(&sides[0], &recall), mean_of(&sides[1], &recall));
    let ok = new >= old - 1e-9;
    let op = if ok { ">=" } else { "<" };
    lines.check(ok, &format!("{repo}: mean recall {new:.3} {op} {old:.3}"))?;
    let cpu = index("cpu_ms");
    let (old, new) = (side(0, &cpu), side(1, &cpu));
    lines.info(&format!(
        "{repo}: index CPU {new:.0} ms vs {old:.0} ms = {:.2}x",
        ratio(new, old)
    ))?;
    if let Some((_, budget)) = limits.cpu_budgets.iter().find(|(r, _)| r == repo) {
        let ok = new <= budget * (1.0 + 1e-12);
        let verdict = if ok { "within" } else { "over" };
        lines.check(ok, &format!("{repo}: index CPU {new:.0} ms {verdict} budget {budget:.0} ms"))?;
    }
    if let Some(share) = limits.max_core_share {
        // The machines matched above, so the first report's count stands for all.
        let cpus = candidate.first().and_then(|r| r["machine"]["cpus"].as_f64());
        match cpus.filter(|n| *n > 0.0) {
            None => lines.check(false, &format!("{repo}: the reports carry no machine CPU count"))?,
            Some(cpus) => {
                // Each report's own ratio: a median CPU over a median wall would pair numbers
                // from different runs.
                let cores = side(1, &|n: &Numbers| {
                    let wall = num(&n.index["wall_ms"]);
                    if wall > 0.0 { num(&n.index["cpu_ms"]) / wall } else { f64::INFINITY }
                });
                let limit = share * cpus;
                let ok = cores <= limit * (1.0 + 1e-12);
                lines.check(
                    ok,
                    &format!("{repo}: index used {cores:.2} cores, limit {limit:.2} of {cpus:.0}"),
                )?;
            }
        }
    }
    let has_commit = sides
        .iter()
        .flatten()
        .all(|n| n.index["peak_commit_mb"].is_number());
    if has_commit {
        let commit = index("peak_commit_mb");
        let (old, new) = (side(0, &commit), side(1, &commit));
        let r = ratio(new, old);
        lines.info(&format!(
            "{repo}: index peak commit {new:.0} MB vs {old:.0} MB = {r:.2}x"
        ))?;
    }
    for row in &sides[0][0].rows {
        let id = &row["id"];
        let of = |n: &Numbers| {
            n.rows
                .iter()
                .find(|r| &r["id"] == id)
                .map_or(f64::NAN, |r| num(&r["recall"]))
        };
        let (old, new) = (mean_of(&sides[0], &of), mean_of(&sides[1], &of));
        if new < old - 1e-9 {
            let name = id.as_str().unwrap_or_default();
            lines.info(&format!("{repo}: {name} recall {new:.2} < {old:.2}"))?;
        }
    }
    Ok(())
}

/// The mean over a side's reports of each report's own number.
fn mean_of(side: &[Numbers], of: &dyn Fn(&Numbers) -> f64) -> f64 {
    mean(&side.iter().map(of).collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// One query row: id, wall ms, recall, answer tokens.
    type Row = (&'static str, f64, f64, f64);

    struct Repo {
        name: &'static str,
        wall: f64,
        cpu: f64,
        rss: f64,
        commit: Option<f64>,
        rows: Vec<Row>,
    }

    fn repo(name: &'static str) -> Repo {
        Repo {
            name,
            wall: 1000.0,
            cpu: 2000.0,
            rss: 100.0,
            commit: Some(150.0),
            rows: vec![
                ("q1", 50.0, 1.0, 800.0),
                ("q2", 60.0, 1.0, 900.0),
                ("q3", 70.0, 0.5, 1000.0),
            ],
        }
    }

    fn report(repos: &[Repo]) -> Value {
        report_on(json!({"cpus": 12, "platform": "win32"}), repos)
    }

    fn report_on(machine: Value, repos: &[Repo]) -> Value {
        let mut map = serde_json::Map::new();
        for r in repos {
            let rows: Vec<Value> = r
                .rows
                .iter()
                .map(|(id, wall, recall, tokens)| {
                    json!({"id": id, "query": "q", "wall_ms": wall, "cpu_ms": 1.0,
                           "peak_rss_mb": 10.0, "peak_commit_mb": 12.0, "procs": 1,
                           "recall": recall, "located": recall, "out_tokens": tokens})
                })
                .collect();
            map.insert(
                r.name.into(),
                json!({
                    "index": {"rust": {"wall_ms": r.wall, "cpu_ms": r.cpu, "peak_rss_mb": r.rss,
                                       "peak_commit_mb": r.commit, "procs": 3,
                                       "counts": {"files": 1, "nodes": 2, "edges": 3}}},
                    "arms": {"rust": rows},
                }),
            );
        }
        json!({"machine": machine, "settings": {}, "repos": map})
    }

    const LIMITS: Limits = Limits {
        max_ratio: 1.10,
        min_reports: 3,
        cpu_budgets: Vec::new(),
        max_core_share: None,
    };

    fn gate_with(baseline: &[Value], candidate: &[Value], limits: &Limits) -> (i32, String) {
        let mut out = Vec::new();
        let code = judge(baseline, candidate, limits, &mut out).unwrap();
        (code, String::from_utf8(out).unwrap())
    }

    fn budget(repo: &str, ms: f64) -> Limits {
        Limits {
            cpu_budgets: vec![(repo.to_string(), ms)],
            ..LIMITS
        }
    }

    fn share(share: f64) -> Limits {
        Limits {
            max_core_share: Some(share),
            ..LIMITS
        }
    }

    #[test]
    fn a_cpu_budget_passes_at_the_limit_and_fails_just_over() {
        // The candidate's median index CPU is 2000 ms.
        let reports = three(|| vec![repo("tokio")]);
        let (code, text) = gate_with(&reports, &reports, &budget("tokio", 2000.0));
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("PASS tokio: index CPU 2000 ms within budget 2000 ms"), "{text}");
        let (code, text) = gate_with(&reports, &reports, &budget("tokio", 1999.0));
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("FAIL tokio: index CPU 2000 ms over budget 1999 ms"), "{text}");
    }

    #[test]
    fn a_cpu_budget_for_a_repository_no_report_has_fails() {
        let reports = three(|| vec![repo("tokio")]);
        let (code, text) = gate_with(&reports, &reports, &budget("ripgrep", 5000.0));
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("FAIL ripgrep: a CPU budget is set, but no report has it"), "{text}");
    }

    #[test]
    fn the_core_share_passes_at_the_limit_and_fails_just_under_it() {
        // 2000 ms of CPU over 1000 ms of wall is 2 cores; the machine has 12.
        let reports = three(|| vec![repo("tokio")]);
        let (code, text) = gate_with(&reports, &reports, &share(2.0 / 12.0));
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("PASS tokio: index used 2.00 cores, limit 2.00 of 12"), "{text}");
        let (code, text) = gate_with(&reports, &reports, &share(0.16));
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("FAIL tokio: index used 2.00 cores, limit 1.92 of 12"), "{text}");
    }

    #[test]
    fn the_core_share_is_each_reports_own_ratio_then_the_median() {
        // CPU / wall per report: 1, 3, 1, so the median is 1 core. The ratio of the medians
        // (3000 ms over 1000 ms) would pair one run's CPU with another's wall and say 3.
        let shapes = [(1000.0, 1000.0), (3000.0, 1000.0), (3000.0, 3000.0)];
        let reports: Vec<Value> = shapes
            .iter()
            .map(|&(cpu, wall)| {
                let mut r = repo("tokio");
                r.cpu = cpu;
                r.wall = wall;
                report(&[r])
            })
            .collect();
        let base = three(|| vec![repo("tokio")]);
        let (_, text) = gate_with(&base, &reports, &share(2.0 / 12.0));
        assert!(text.contains("PASS tokio: index used 1.00 cores, limit 2.00 of 12"), "{text}");
    }

    #[test]
    fn the_core_share_fails_without_a_cpu_count() {
        let reports: Vec<Value> = (0..3)
            .map(|_| report_on(json!({"platform": "win32"}), &[repo("tokio")]))
            .collect();
        let (code, text) = gate_with(&reports, &reports, &share(0.5));
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("FAIL tokio: the reports carry no machine CPU count"), "{text}");
    }

    #[test]
    fn a_budget_reads_repo_equals_ms() {
        assert_eq!(parse_budget("tokio=13141"), Ok(("tokio".to_string(), 13141.0)));
        for bad in ["tokio", "=5", "tokio=fast"] {
            assert!(parse_budget(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn invalid_cpu_limits_are_refused() {
        let reports = three(|| vec![repo("tokio")]);
        let refused = |limits: Limits| {
            let mut out = Vec::new();
            judge(&reports, &reports, &limits, &mut out).expect_err("must be refused")
        };
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(refused(budget("tokio", bad)).contains("CPU budget"), "{bad}");
        }
        for bad in [0.0, 1.5, f64::NAN] {
            assert!(refused(share(bad)).contains("core share"), "{bad}");
        }
        let twice = Limits {
            cpu_budgets: vec![("tokio".into(), 1.0), ("tokio".into(), 2.0)],
            ..LIMITS
        };
        assert!(refused(twice).contains("tokio"));
    }

    fn three(repos: impl Fn() -> Vec<Repo>) -> Vec<Value> {
        (0..3).map(|_| report(&repos())).collect()
    }

    fn gate(baseline: &[Value], candidate: &[Value]) -> (i32, String) {
        let mut out = Vec::new();
        let code = judge(baseline, candidate, &LIMITS, &mut out).unwrap();
        (code, String::from_utf8(out).unwrap())
    }

    #[test]
    fn exactly_the_limit_passes_and_just_over_fails() {
        let base = three(|| vec![repo("serde_json")]);
        // Index wall, median query wall, index peak RSS and median answer tokens, each at 1.10x
        // and just past it.
        type Bump = fn(&mut Repo, f64);
        let bumps: [(Bump, &str); 4] = [
            (|r, k| r.wall *= k, "index wall"),
            (
                |r, k| {
                    for row in &mut r.rows {
                        row.1 *= k;
                    }
                },
                "median query wall",
            ),
            (|r, k| r.rss *= k, "index peak RSS"),
            (
                |r, k| {
                    for row in &mut r.rows {
                        row.3 *= k;
                    }
                },
                "median answer",
            ),
        ];
        for (bump, label) in bumps {
            let at = three(|| {
                let mut r = repo("serde_json");
                bump(&mut r, 1.10);
                vec![r]
            });
            let (code, text) = gate(&base, &at);
            assert_eq!(code, 0, "{label} at 1.10x must pass:\n{text}");
            assert!(
                text.contains(&format!("PASS serde_json: {label} ")),
                "{text}"
            );
            let over = three(|| {
                let mut r = repo("serde_json");
                bump(&mut r, 1.1001);
                vec![r]
            });
            let (code, text) = gate(&base, &over);
            assert_eq!(code, 1, "{label} past 1.10x must fail:\n{text}");
            assert!(
                text.contains(&format!("FAIL serde_json: {label} ")),
                "{text}"
            );
        }
    }

    #[test]
    fn cpu_and_commit_are_printed_but_never_fail() {
        let base = three(|| vec![repo("tokio")]);
        let cand = three(|| {
            let mut r = repo("tokio");
            r.cpu *= 5.0;
            r.commit = Some(5000.0);
            vec![r]
        });
        let (code, text) = gate(&base, &cand);
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains("INFO tokio: index CPU 10000 ms vs 2000 ms = 5.00x"),
            "{text}"
        );
        assert!(
            text.contains("INFO tokio: index peak commit 5000 MB vs 150 MB = 33.33x"),
            "{text}"
        );
        assert!(!text.contains("FAIL"), "{text}");
    }

    #[test]
    fn a_missing_peak_commit_prints_no_commit_line() {
        let side = |_: ()| {
            three(|| {
                let mut r = repo("tokio");
                r.commit = None;
                vec![r]
            })
        };
        let (code, text) = gate(&side(()), &side(()));
        assert_eq!(code, 0, "{text}");
        assert!(!text.contains("peak commit"), "{text}");
    }

    #[test]
    fn a_recall_drop_fails_and_names_the_query() {
        let base = three(|| vec![repo("tokio")]);
        let cand = three(|| {
            let mut r = repo("tokio");
            r.rows[0].2 = 0.5;
            vec![r]
        });
        let (code, text) = gate(&base, &cand);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("FAIL tokio: mean recall 0.667 < 0.833"),
            "{text}"
        );
        assert!(text.contains("INFO tokio: q1 recall 0.50 < 1.00"), "{text}");
        // Equal recall passes.
        let (code, text) = gate(&base, &base);
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains("PASS tokio: mean recall 0.833 >= 0.833"),
            "{text}"
        );
    }

    #[test]
    fn sides_are_compared_by_their_medians() {
        // Baseline index walls 100, 300, 110 (median 110); candidate 120, 121, 50 (median 120):
        // 1.09x passes, though one candidate run is 1.21x the baseline's lowest.
        let side = |walls: [f64; 3]| -> Vec<Value> {
            walls
                .iter()
                .map(|&w| {
                    let mut r = repo("large");
                    r.wall = w;
                    report(&[r])
                })
                .collect()
        };
        let (code, text) = gate(&side([100.0, 300.0, 110.0]), &side([120.0, 121.0, 50.0]));
        assert_eq!(code, 0, "{text}");
        assert!(
            text.contains("PASS large: index wall 120 ms vs 110 ms = 1.09x (limit 1.10x)"),
            "{text}"
        );
    }

    #[test]
    fn too_few_reports_are_refused() {
        let two: Vec<Value> = three(|| vec![repo("tokio")]).into_iter().take(2).collect();
        let full = three(|| vec![repo("tokio")]);
        for (base, cand, side) in [(&two, &full, "baseline"), (&full, &two, "candidate")] {
            let (code, text) = gate(base, cand);
            assert_eq!(code, 1, "{text}");
            assert!(
                text.contains(&format!(
                    "FAIL reports: the {side} has 2, at least 3 are needed"
                )),
                "{text}"
            );
        }
    }

    #[test]
    fn reports_from_different_machines_are_refused() {
        let base = three(|| vec![repo("tokio")]);
        let mut cand = three(|| vec![repo("tokio")]);
        cand[1] = report_on(json!({"cpus": 8, "platform": "linux"}), &[repo("tokio")]);
        let (code, text) = gate(&base, &cand);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("FAIL machine: the reports come from different machines"),
            "{text}"
        );
    }

    #[test]
    fn a_repository_missing_on_one_side_is_refused() {
        let base = three(|| vec![repo("tokio"), repo("serde_json")]);
        let cand = three(|| vec![repo("tokio")]);
        let (code, text) = gate(&base, &cand);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("FAIL serde_json: missing from a candidate report"),
            "{text}"
        );
        assert!(
            text.contains("PASS tokio: index wall"),
            "the other repository is still judged: {text}"
        );
        let (code, text) = gate(&cand, &base);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("FAIL serde_json: missing from a baseline report"),
            "{text}"
        );
    }

    #[test]
    fn a_report_with_no_answered_query_is_refused() {
        // Every report with none: the query sets agree (all empty), and a median of nothing
        // must not be taken.
        let none = || {
            let mut side = three(|| vec![repo("tokio")]);
            for report in &mut side {
                report["repos"]["tokio"]["arms"]["rust"] = json!([]);
            }
            side
        };
        let (code, text) = gate(&none(), &none());
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("FAIL tokio: a baseline report has no answered query"),
            "{text}"
        );
        let base = three(|| vec![repo("tokio")]);
        let mut cand = three(|| vec![repo("tokio")]);
        // A query that failed carries no recall, so a report whose queries all failed has none.
        for row in cand[0]["repos"]["tokio"]["arms"]["rust"]
            .as_array_mut()
            .unwrap()
        {
            row.as_object_mut().unwrap().remove("recall");
        }
        let (code, text) = gate(&base, &cand);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains("FAIL tokio: a candidate report has no answered query"),
            "{text}"
        );
    }

    #[test]
    fn a_missing_number_is_refused_not_hidden_in_a_median() {
        let cases: [(&[&str], &str); 2] = [
            (&["index", "rust"], "peak_rss_mb"),
            (&["arms", "rust", "0"], "out_tokens"),
        ];
        for (path, key) in cases {
            let base = three(|| vec![repo("tokio")]);
            let mut cand = three(|| vec![repo("tokio")]);
            let mut at = &mut cand[1]["repos"]["tokio"];
            for step in path {
                at = match step.parse::<usize>() {
                    Ok(i) => &mut at[i],
                    Err(_) => &mut at[*step],
                };
            }
            at.as_object_mut().unwrap().remove(key);
            let (code, text) = gate(&base, &cand);
            assert_eq!(code, 1, "{key}: {text}");
            assert!(
                text.contains(&format!("FAIL tokio: a candidate report lacks {key}")),
                "{text}"
            );
        }
    }

    #[test]
    fn differing_query_ids_are_refused() {
        let base = three(|| vec![repo("tokio")]);
        let cand = three(|| {
            let mut r = repo("tokio");
            r.rows[2].0 = "q9";
            vec![r]
        });
        let (code, text) = gate(&base, &cand);
        assert_eq!(code, 1, "{text}");
        assert!(
            text.contains(
                "FAIL tokio: the reports ask different queries: q3 (missing from 3 candidate report(s)), q9 (missing from 3 baseline report(s))"
            ),
            "{text}"
        );
        assert!(
            !text.contains("tokio: index wall"),
            "a refused repository is not judged: {text}"
        );
    }
}
