//! `cargo xtask bench`: index each benchmark repository with the codegraphV binary, ask every
//! flow query of `scripts/bench/queries.json` through `codegraphV explore`, and report recall
//! against definitions read from source text, answer size, time and memory.
//!
//! A port of the `rust` and `rg` arms of `scripts/bench/bench.py`; its JSON report and Markdown
//! table keep that tool's shape, so reports from either compare directly.

use crate::corpus::{self, Source};
use crate::coverage::{parse_explore_output, score, tokens, Coverage};
use crate::grep_arm;
use crate::measure::{measure, Run, TIMEOUT};
use crate::truth::{find_definitions, parse_target, Site};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// The engine this harness measures, as it names it in reports.
const ARM: &str = "rust";
/// The folder the binary writes its index to, inside an indexed repository.
const INDEX_DIR: &str = ".codegraphV";

/// A way of answering the queries.
#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Arm {
    /// `codegraphV explore` over an index built first.
    Rust,
    /// `rg` for each identifier, then a Read of the files whose hits look like declarations.
    Rg,
}

impl Arm {
    fn name(self) -> &'static str {
        match self {
            Arm::Rust => ARM,
            Arm::Rg => grep_arm::ARM,
        }
    }
}

pub struct Options {
    pub arms: Vec<Arm>,
    pub bin: PathBuf,
    pub queries: PathBuf,
    pub work: PathBuf,
    pub out: Option<PathBuf>,
    pub repos: Option<Vec<String>>,
    pub runs: usize,
    pub warmup: usize,
    pub reuse_index: bool,
    pub check_queries: bool,
    pub repo_root: PathBuf,
}

struct Query {
    id: String,
    q: String,
    targets: Vec<String>,
}

pub(crate) struct Repo {
    pub(crate) name: String,
    pub(crate) source: Source,
    queries: Vec<Query>,
}

/// The repositories and queries of `queries.json`.
pub(crate) fn load(path: &Path) -> Result<Vec<Repo>, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let config: Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let repos = config["repos"]
        .as_array()
        .ok_or_else(|| format!("{}: no \"repos\" array", path.display()))?;
    repos
        .iter()
        .map(|spec| {
            let name = spec["name"]
                .as_str()
                .ok_or("a repo without a name")?
                .to_string();
            let source = if let Some(krate) = spec["cargo"].as_str() {
                Source::Cargo(krate.to_string())
            } else if spec["git"].as_str() == Some("HEAD") {
                Source::Git {
                    rev: spec["rev"].as_str().unwrap_or("HEAD").to_string(),
                }
            } else {
                return Err(format!("{name}: set \"cargo\" or \"git\": \"HEAD\""));
            };
            let queries = spec["queries"]
                .as_array()
                .ok_or_else(|| format!("{name}: no queries"))?
                .iter()
                .map(|q| {
                    Ok(Query {
                        id: q["id"].as_str().ok_or("a query without an id")?.to_string(),
                        q: q["q"].as_str().ok_or("a query without text")?.to_string(),
                        targets: q["targets"]
                            .as_array()
                            .ok_or("a query without targets")?
                            .iter()
                            .filter_map(|t| t.as_str().map(String::from))
                            .collect(),
                    })
                })
                .collect::<Result<_, String>>()?;
            Ok(Repo {
                name,
                source,
                queries,
            })
        })
        .collect()
}

/// Every target's definition sites; a target with none is an error in queries.json.
fn ground_truth(root: &Path, query: &Query) -> Result<Vec<Vec<Site>>, String> {
    query
        .targets
        .iter()
        .map(|spec| {
            let (name, hint) = parse_target(spec);
            let sites = find_definitions(root, name, hint);
            if sites.is_empty() {
                Err(format!(
                    "{}: target {spec:?} has no definition in source — fix queries.json",
                    query.id
                ))
            } else {
                Ok(sites)
            }
        })
        .collect()
}

fn aggregate_only(options: &Options) -> bool {
    options
        .queries
        .file_name()
        .is_some_and(|name| name == "questions_heldout.json")
}

fn aggregate_report(metrics: &[(f64, f64)], n: usize, error_count: usize) -> Value {
    let mean_recall = if metrics.is_empty() {
        0.0
    } else {
        metrics.iter().map(|(recall, _)| recall).sum::<f64>() / metrics.len() as f64
    };
    let median_tokens = median(metrics.iter().map(|(_, tokens)| *tokens).collect());
    json!({
        "aggregate_only": true,
        "n": n,
        "mean_recall": mean_recall,
        "median_tokens": median_tokens,
        "error_count": error_count,
    })
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    let n = values.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

/// Median wall and CPU, largest memory, of measured runs.
fn summary(runs: &[Run]) -> serde_json::Map<String, Value> {
    let max = |f: fn(&Run) -> f64| runs.iter().map(f).fold(0.0, f64::max);
    let commit = runs[0].peak_commit_mb.map(|_| {
        round1(
            runs.iter()
                .filter_map(|r| r.peak_commit_mb)
                .fold(0.0, f64::max),
        )
    });
    let mut out = serde_json::Map::new();
    out.insert(
        "wall_ms".into(),
        json!(round1(median(runs.iter().map(|r| r.wall_ms).collect()))),
    );
    out.insert(
        "cpu_ms".into(),
        json!(round1(median(runs.iter().map(|r| r.cpu_ms).collect()))),
    );
    out.insert("peak_rss_mb".into(), json!(round1(max(|r| r.peak_rss_mb))));
    out.insert("peak_commit_mb".into(), json!(commit));
    out.insert("procs".into(), json!(runs[0].procs));
    out
}

/// Rows in the index's files, nodes and edges tables, read without opening it for writing.
fn index_counts(repo: &Path) -> Value {
    let db = repo.join(INDEX_DIR).join("codegraph.db");
    let Ok(connection) =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return json!({});
    };
    let mut counts = serde_json::Map::new();
    for table in ["files", "nodes", "edges"] {
        let n: i64 = connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
            .unwrap_or(-1);
        counts.insert(table.into(), json!(n));
    }
    Value::Object(counts)
}

/// Copies the repository and indexes it, or reuses an existing index when asked to.
fn build_index(options: &Options, spec: &Repo, repo: &Path) -> Result<Value, String> {
    if options.reuse_index && repo.join(INDEX_DIR).exists() {
        return Ok(
            json!({"reused": true, "wall_ms": 0, "cpu_ms": 0, "peak_rss_mb": 0, "peak_commit_mb": 0, "counts": index_counts(repo)}),
        );
    }
    corpus::prepare(&spec.source, &options.repo_root, repo)
        .map_err(|e| format!("{}: {e}", spec.name))?;
    let r = measure(&options.bin, &["init", "."], repo, TIMEOUT)
        .map_err(|e| format!("index {}: {e}", spec.name))?;
    if r.code != 0 {
        return Err(format!(
            "{ARM} index failed on {} (exit {})",
            spec.name, r.code
        ));
    }
    println!(
        "  index {ARM}: {:.0} ms wall, {:.0} ms cpu, {:.0} MB",
        r.wall_ms, r.cpu_ms, r.peak_rss_mb
    );
    let mut ix = summary(std::slice::from_ref(&r));
    ix.insert("counts".into(), index_counts(repo));
    Ok(Value::Object(ix))
}

fn explore(
    options: &Options,
    repo: &Path,
    query: &Query,
    truth: &[Vec<Site>],
) -> Result<Value, String> {
    let run =
        |_| measure(&options.bin, &["explore", &query.q], repo, TIMEOUT).map_err(|e| e.to_string());
    for i in 0..options.warmup {
        run(i)?;
    }
    let runs = (0..options.runs).map(run).collect::<Result<Vec<_>, _>>()?;
    if runs[0].code != 0 {
        return Err(format!("exit {}", runs[0].code));
    }
    let text = &runs[0].stdout;
    let (recall, located) = score(&parse_explore_output(text), truth);
    let mut row = summary(&runs);
    row.insert("recall".into(), json!(recall));
    row.insert("located".into(), json!(located));
    row.insert("out_tokens".into(), json!(tokens(text)));
    Ok(Value::Object(row))
}

/// Measures the `rg` arm on one query into `row`. Every run must read the same text, or the
/// score would describe whichever run came first: answers that differ are an error, reported
/// with the measures already taken, as `bench.py` does.
fn grep_row(
    runs: usize,
    warmup: usize,
    repo: &Path,
    query: &Query,
    truth: &[Vec<Site>],
    grep: &mut dyn FnMut(&str) -> std::io::Result<Run>,
    row: &mut serde_json::Map<String, Value>,
) -> Result<(), String> {
    let mut answer = || grep_arm::answer(repo, &query.q, grep).map_err(|e| e.to_string());
    for _ in 0..warmup {
        answer()?;
    }
    let measured = (0..runs).map(|_| answer()).collect::<Result<Vec<_>, _>>()?;
    let (answers, coverages): (Vec<Run>, Vec<Coverage>) = measured.into_iter().unzip();
    row.extend(summary(&answers));
    let distinct = answers
        .iter()
        .map(|a| &a.stdout)
        .collect::<HashSet<_>>()
        .len();
    if distinct > 1 {
        return Err(format!("{distinct} different outputs over {runs} runs"));
    }
    let (recall, located) = score(&coverages[0], truth);
    row.insert("recall".into(), json!(recall));
    row.insert("located".into(), json!(located));
    row.insert("out_tokens".into(), json!(tokens(&answers[0].stdout)));
    Ok(())
}

pub(crate) fn platform() -> &'static str {
    // Python's sys.platform names, as earlier reports carry them.
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

pub fn run(options: &Options) -> Result<(), String> {
    let repos: Vec<Repo> = load(&options.queries)?
        .into_iter()
        .filter(|r| {
            options
                .repos
                .as_ref()
                .is_none_or(|names| names.contains(&r.name))
        })
        .collect();

    if options.check_queries {
        let aggregate = aggregate_only(options);
        let mut checked = 0usize;
        let mut errors = 0usize;
        for spec in &repos {
            let src = options.work.join(&spec.name).join("src");
            corpus::prepare(&spec.source, &options.repo_root, &src)
                .map_err(|e| format!("{}: {e}", spec.name))?;
            for query in &spec.queries {
                checked += 1;
                match ground_truth(&src, query) {
                    Ok(truths) => {
                        if !aggregate {
                            for (target, sites) in query.targets.iter().zip(truths) {
                                let all: Vec<String> = sites
                                    .iter()
                                    .map(|(path, line)| format!("{path}:{line}"))
                                    .collect();
                                println!(
                                    "{} {} {target}: {} site(s) {}",
                                    spec.name,
                                    query.id,
                                    sites.len(),
                                    all.join(" ")
                                );
                            }
                        }
                    }
                    Err(error) => {
                        if aggregate {
                            errors += 1;
                        } else {
                            return Err(error);
                        }
                    }
                }
            }
        }
        if aggregate {
            println!("heldout aggregate check: n={checked} error_count={errors}");
            if errors > 0 {
                return Err(format!("heldout aggregate check failed: error_count={errors}"));
            }
        }
        return Ok(());
    }

    let indexed = options.arms.contains(&Arm::Rust);
    if indexed && !options.bin.is_file() {
        return Err(format!("missing {}: build it with `cargo build --release --locked -p codegraph-cli`, or pass --bin", options.bin.display()));
    }
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let aggregate = aggregate_only(options);
    let mut aggregate_metrics: Vec<(f64, f64)> = Vec::new();
    let mut aggregate_n = 0usize;
    let mut aggregate_errors = 0usize;
    if aggregate && options.arms != [Arm::Rust] {
        return Err("heldout aggregate requires exactly the rust arm".into());
    }
    let mut report_repos = serde_json::Map::new();
    for spec in &repos {
        println!("== {}", spec.name);
        let mut index = serde_json::Map::new();
        // The indexed copy also serves as the ground truth and the grep arm's tree; without
        // one, a plain copy does.
        let repo = if indexed {
            let repo = options.work.join(&spec.name).join(ARM);
            index.insert(ARM.into(), build_index(options, spec, &repo)?);
            repo
        } else {
            let repo = options.work.join(&spec.name).join("src");
            corpus::prepare(&spec.source, &options.repo_root, &repo)
                .map_err(|e| format!("{}: {e}", spec.name))?;
            repo
        };
        let mut results: serde_json::Map<String, Value> = options
            .arms
            .iter()
            .map(|arm| (arm.name().to_string(), json!([])))
            .collect();
        for query in &spec.queries {
            if aggregate {
                aggregate_n += 1;
            }
            let truth = match ground_truth(&repo, query) {
                Ok(truth) => truth,
                Err(error) => {
                    if aggregate {
                        aggregate_errors += 1;
                        println!("heldout completed {aggregate_n}");
                        continue;
                    }
                    return Err(error);
                }
            };
            let mut progress = if aggregate {
                String::new()
            } else {
                format!("  {}", query.id)
            };
            for &arm in &options.arms {
                let mut row = serde_json::Map::new();
                if !aggregate {
                    row.insert("id".into(), json!(query.id));
                    row.insert("query".into(), json!(query.q));
                }
                let outcome = match arm {
                    Arm::Rust => explore(options, &repo, query, &truth).map(|measured| {
                        if let Value::Object(measured) = measured {
                            row.extend(measured);
                        }
                    }),
                    Arm::Rg => {
                        let mut grep = |ident: &str| {
                            measure(Path::new("rg"), &grep_arm::rg_args(ident), &repo, TIMEOUT)
                        };
                        grep_row(
                            options.runs,
                            options.warmup,
                            &repo,
                            query,
                            &truth,
                            &mut grep,
                            &mut row,
                        )
                    }
                };
                if let Err(error) = outcome {
                    if aggregate {
                        aggregate_errors += 1;
                    } else {
                        row.insert("error".into(), json!(error));
                    }
                }
                if aggregate {
                    if let (Some(recall), Some(tokens)) = (
                        row.get("recall").and_then(Value::as_f64),
                        row.get("out_tokens").and_then(Value::as_f64),
                    ) {
                        aggregate_metrics.push((recall, tokens));
                    }
                } else {
                    let shown = |k: &str| {
                        row.get(k)
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "-".into())
                    };
                    progress += &format!(
                        " {}={}/{}t/{}ms",
                        arm.name(),
                        row.get("recall")
                            .map(|v| format!("{:.4}", v.as_f64().unwrap_or(0.0)))
                            .unwrap_or_else(|| "ERR".into()),
                        shown("out_tokens"),
                        shown("wall_ms")
                    );
                    results[arm.name()]
                        .as_array_mut()
                        .expect("an arm's rows are an array")
                        .push(Value::Object(row));
                }
            }
            if aggregate {
                println!("heldout completed {aggregate_n}");
            } else {
                println!("{progress}");
            }
        }
        report_repos.insert(spec.name.clone(), json!({"index": index, "arms": results}));
    }
    let arm_names: Vec<&str> = options.arms.iter().map(|a| a.name()).collect();
    let machine = json!({"cpus": cpus, "platform": platform()});
    let settings = json!({"runs": options.runs, "warmup": options.warmup, "arms": arm_names});
    let report = if aggregate {
        aggregate_report(&aggregate_metrics, aggregate_n, aggregate_errors)
    } else {
        json!({
            "machine": machine,
            "settings": settings,
            "repos": report_repos,
        })
    };
    let out = options
        .out
        .clone()
        .unwrap_or_else(|| options.work.join("bench-report.json"));
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&out, serde_json::to_string_pretty(&report).unwrap())
        .map_err(|e| format!("write {}: {e}", out.display()))?;
    let table = if aggregate {
        format!(
            "heldout aggregate: n={} mean_recall={} median_tokens={} error_count={}",
            report["n"], report["mean_recall"], report["median_tokens"], report["error_count"]
        )
    } else {
        table(&report)
    };
    std::fs::write(out.with_extension("md"), format!("{table}\n")).map_err(|e| e.to_string())?;
    println!("{table}\n\nreport: {}", out.display());
    Ok(())
}

/// The report's two Markdown tables: per-repository answers, then indexing.
pub fn table(report: &Value) -> String {
    let mut rows = vec![
        "| repo | arm | queries | recall | located | wall ms (med) | cpu ms (med) | peak RSS MB | tokens (med) |".to_string(),
        "|---|---|---|---|---|---|---|---|---|".to_string(),
    ];
    let repos = report["repos"].as_object().cloned().unwrap_or_default();
    for (repo, data) in &repos {
        for (arm, queries) in data["arms"].as_object().into_iter().flatten() {
            let ok: Vec<&Value> = queries
                .as_array()
                .into_iter()
                .flatten()
                .filter(|q| q.get("error").is_none())
                .collect();
            if ok.is_empty() {
                rows.push(format!("| {repo} | {arm} | 0 | - | - | - | - | - | - |"));
                continue;
            }
            let values = |k: &str| {
                ok.iter()
                    .map(|q| q[k].as_f64().unwrap_or(0.0))
                    .collect::<Vec<_>>()
            };
            let mean = |k: &str| values(k).iter().sum::<f64>() / ok.len() as f64;
            rows.push(format!(
                "| {repo} | {arm} | {} | {:.2} | {:.2} | {:.0} | {:.0} | {:.0} | {:.0} |",
                ok.len(),
                mean("recall"),
                mean("located"),
                median(values("wall_ms")),
                median(values("cpu_ms")),
                values("peak_rss_mb").into_iter().fold(0.0, f64::max),
                median(values("out_tokens")),
            ));
        }
    }
    rows.push(String::new());
    rows.push("| repo | engine | files | nodes | edges | index wall ms | index cpu ms | avg cores | peak RSS MB | peak commit MB |".into());
    rows.push("|---|---|---|---|---|---|---|---|---|---|".into());
    for (repo, data) in &repos {
        for (engine, ix) in data["index"].as_object().into_iter().flatten() {
            let count = |k: &str| {
                ix["counts"]
                    .get(k)
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "-".into())
            };
            let n = |k: &str| ix[k].as_f64().unwrap_or(0.0);
            rows.push(format!(
                "| {repo} | {engine} | {} | {} | {} | {:.0} | {:.0} | {:.2} | {:.0} | {:.0} |",
                count("files"),
                count("nodes"),
                count("edges"),
                n("wall_ms"),
                n("cpu_ms"),
                n("cpu_ms") / n("wall_ms").max(1.0),
                n("peak_rss_mb"),
                n("peak_commit_mb"),
            ));
        }
    }
    rows.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_of_even_and_odd_counts() {
        assert_eq!(median(vec![3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), 2.5);
        assert_eq!(median(vec![]), 0.0);
    }

    #[test]
    fn aggregate_report_contains_no_per_question_fields() {
        let report = aggregate_report(&[(1.0, 100.0), (0.5, 300.0)], 2, 0);
        assert_eq!(report["n"], json!(2));
        assert_eq!(report["mean_recall"], json!(0.75));
        assert_eq!(report["median_tokens"], json!(200.0));
        assert_eq!(report["error_count"], json!(0));
        let text = report.to_string();
        assert!(!text.contains("query"));
        assert!(!text.contains("\"id\""));
        assert!(!text.contains("recall\":1"));
    }

    #[test]
    fn the_checked_in_queries_load() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let repos = load(&root.join("scripts/bench/queries.json")).unwrap();
        assert!(repos.iter().any(|r| matches!(r.source, Source::Git { .. })));
        assert!(repos.iter().any(|r| matches!(r.source, Source::Cargo(_))));
        assert!(repos
            .iter()
            .all(|r| !r.queries.is_empty() && r.queries.iter().all(|q| !q.targets.is_empty())));
    }

    fn grep_run(stdout: &str) -> Run {
        Run {
            stdout: stdout.to_string(),
            code: 0,
            wall_ms: 2.0,
            cpu_ms: 1.0,
            peak_rss_mb: 3.0,
            peak_commit_mb: None,
            procs: 1,
        }
    }

    fn query() -> Query {
        Query {
            id: "q-01".into(),
            q: "alpha".into(),
            targets: vec!["alpha".into()],
        }
    }

    #[test]
    fn a_grep_answer_is_scored_like_an_explore_answer() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn alpha() {}\n").unwrap();
        let mut grep = |_: &str| Ok(grep_run("a.rs:1:fn alpha() {}\n"));
        let mut row = serde_json::Map::new();
        let truth = vec![vec![("a.rs".to_string(), 1)]];
        grep_row(3, 1, dir.path(), &query(), &truth, &mut grep, &mut row).unwrap();
        let keys: Vec<&str> = row.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "wall_ms",
                "cpu_ms",
                "peak_rss_mb",
                "peak_commit_mb",
                "procs",
                "recall",
                "located",
                "out_tokens"
            ]
        );
        assert_eq!(row["recall"], json!(1.0));
        assert_eq!(row["peak_commit_mb"], Value::Null);
    }

    #[test]
    fn grep_answers_that_differ_between_runs_are_an_error_with_their_measures() {
        let dir = tempfile::tempdir().unwrap();
        let mut n = 0;
        let mut grep = |_: &str| {
            n += 1;
            Ok(grep_run(&format!("a.rs:{n}:x\n")))
        };
        let mut row = serde_json::Map::new();
        let error = grep_row(3, 1, dir.path(), &query(), &[], &mut grep, &mut row).unwrap_err();
        assert_eq!(error, "3 different outputs over 3 runs");
        assert!(row.contains_key("wall_ms") && row.contains_key("procs"));
        assert!(!row.contains_key("recall"));
    }

    #[test]
    fn a_grep_that_cannot_run_is_an_error_without_measures() {
        let dir = tempfile::tempdir().unwrap();
        let mut grep = |_: &str| Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        let mut row = serde_json::Map::new();
        assert!(grep_row(1, 0, dir.path(), &query(), &[], &mut grep, &mut row).is_err());
        assert!(row.is_empty());
    }

    #[test]
    fn the_table_lists_arms_in_report_order_and_a_grep_only_report_has_no_index_rows() {
        let row = json!({"recall": 1.0, "located": 1.0, "wall_ms": 50.0, "cpu_ms": 40.0, "peak_rss_mb": 30.0, "out_tokens": 700});
        let both = json!({"repos": {"r": {"index": {}, "arms": {"rust": [row], "rg": [row]}}}});
        let table = table(&both);
        let rust = table.find("| r | rust |").unwrap();
        let rg = table.find("| r | rg |").unwrap();
        assert!(rust < rg, "{table}");
        let alone = json!({"repos": {"r": {"index": {}, "arms": {"rg": [{"error": "x"}]}}}});
        let table = super::table(&alone);
        assert!(
            table.contains("| r | rg | 0 | - | - | - | - | - | - |"),
            "{table}"
        );
        assert!(
            table.ends_with("|---|---|---|---|---|---|---|---|---|---|"),
            "{table}"
        );
    }

    #[test]
    fn the_table_keeps_the_python_layout() {
        let report = json!({"repos": {"r": {
            "index": {"rust": {"wall_ms": 1000.0, "cpu_ms": 2500.0, "peak_rss_mb": 60.4, "peak_commit_mb": 150.6, "counts": {"files": 2, "nodes": 3, "edges": 4}}},
            "arms": {"rust": [
                {"recall": 1.0, "located": 1.0, "wall_ms": 50.0, "cpu_ms": 40.0, "peak_rss_mb": 30.0, "out_tokens": 700},
                {"recall": 0.5, "located": 1.0, "wall_ms": 70.0, "cpu_ms": 60.0, "peak_rss_mb": 31.0, "out_tokens": 900},
                {"error": "exit 1"}
            ]}
        }}});
        let table = table(&report);
        assert!(
            table.contains("| r | rust | 2 | 0.75 | 1.00 | 60 | 50 | 31 | 800 |"),
            "{table}"
        );
        assert!(
            table.contains("| r | rust | 2 | 3 | 4 | 1000 | 2500 | 2.50 | 60 | 151 |"),
            "{table}"
        );
    }
}
