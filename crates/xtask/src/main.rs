//! `cargo xtask <task>`: this repository's development tasks, in Rust.

mod bench;
mod check_names;
mod compare_arms;
mod compare_index;
mod corpus;
mod coverage;
mod efficiency_gate;
mod gate;
mod grep_arm;
mod index_speed;
mod js;
mod mcp_session;
mod measure;
mod memory_budget;
mod parse_bench_readme;
mod parse_run;
mod parse_session;
mod report_gate;
mod retrieval_audit;
mod server_memory;
mod session_audit;
mod sync_equivalence;
mod truth;
mod verify_identical;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Development tasks for this repository")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Index the benchmark repositories and measure explore answers against source-text truth.
    Bench {
        /// Comma list of the ways to answer each query.
        #[arg(long, value_enum, value_delimiter = ',', default_value = "rust")]
        arms: Vec<bench::Arm>,
        /// The codegraphV binary to measure [default: target/release/codegraphV].
        #[arg(long)]
        bin: Option<PathBuf>,
        /// Repositories and queries [default: scripts/bench/queries.json].
        #[arg(long)]
        queries: Option<PathBuf>,
        /// Work folder for the copies and the report [default: <temp>/cg-bench].
        #[arg(long)]
        work: Option<PathBuf>,
        /// Report path [default: <work>/bench-report.json]; the table goes beside it as .md.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Comma list of repository names [default: all].
        #[arg(long, value_delimiter = ',')]
        repos: Option<Vec<String>>,
        /// Measured runs per query, after one warm-up run.
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
        runs: u32,
        /// One run and no warm-up.
        #[arg(long)]
        quick: bool,
        /// Keep an existing index instead of copying and indexing again.
        #[arg(long)]
        reuse_index: bool,
        /// Print each query target's definition sites and exit.
        #[arg(long)]
        check_queries: bool,
    },
    /// Check that no string literal or embedded asset still uses the original's names; exit 1
    /// when one does.
    CheckNames {
        /// Rename them in place instead (string literals only).
        #[arg(long)]
        fix: bool,
        /// The repository to check [default: this one].
        #[arg(long)]
        root: Option<PathBuf>,
    },
    /// Diff two index databases (nodes, edges, unresolved references as multisets); exit 1 when
    /// they differ.
    CompareIndex {
        base: PathBuf,
        new: PathBuf,
        /// Distinct rows listed each way per table.
        #[arg(long, default_value_t = compare_index::DEFAULT_SHOW)]
        show: usize,
    },
    /// Index each benchmark repository with two binaries, then append a comment to one file and
    /// sync, ROUNDS times; exit 1 unless every sync reran synthesis and both builds leave the same
    /// nodes, edges, unresolved references and synthesis inputs, or differ only in the rows the
    /// change declares (--expect-base). Times and memory are reported.
    SyncEquivalence {
        base: PathBuf,
        head: PathBuf,
        /// Comma list of `repo` or `repo@rev` names [default: all].
        #[arg(long, value_delimiter = ',')]
        repos: Vec<String>,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
        rounds: u32,
        /// Work folder for the copies [default: <temp>/sync-equivalence].
        #[arg(long)]
        work: Option<PathBuf>,
        /// Append the Markdown report to this file.
        #[arg(long)]
        summary: Option<PathBuf>,
        /// Repositories [default: scripts/bench/queries.json].
        #[arg(long)]
        queries: Option<PathBuf>,
        /// The base revision's copy of the expected-differences file: the head's copy declares
        /// differences only when it is not byte-identical to this one [default: nothing declared].
        #[arg(long)]
        expect_base: Option<PathBuf>,
    },
    /// Report the MCP server's resident memory across watcher syncs on two binaries (Linux only):
    /// the server runs in direct mode while a file is edited EDITS times. Exit 1 only when a run
    /// fails outright.
    ServerMemory {
        base: PathBuf,
        head: PathBuf,
        /// Comma list of `repo` or `repo@rev` names.
        #[arg(long, value_delimiter = ',', default_value = "codegraph")]
        repos: Vec<String>,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
        edits: u32,
        /// Seconds to wait before each reading.
        #[arg(long, default_value_t = 5.0)]
        settle: f64,
        /// Seconds to wait for each sync.
        #[arg(long, default_value_t = 300.0)]
        timeout: f64,
        /// Work folder for the copies [default: <temp>/server-memory].
        #[arg(long)]
        work: Option<PathBuf>,
        /// Append the Markdown report to this file.
        #[arg(long)]
        summary: Option<PathBuf>,
        /// Repositories [default: scripts/bench/queries.json].
        #[arg(long)]
        queries: Option<PathBuf>,
    },
    /// Index benchmark repositories fresh and diff each against BASELINE_DIR/<repo>.db; exit 1
    /// when any differs.
    VerifyIdentical {
        baseline: PathBuf,
        /// `repo` or `repo@rev` names from the queries file [default: all].
        targets: Vec<String>,
        /// The codegraphV binary [default: target/release/codegraphV].
        #[arg(long)]
        bin: Option<PathBuf>,
        /// Repositories [default: scripts/bench/queries.json].
        #[arg(long)]
        queries: Option<PathBuf>,
    },
    /// Time a full index of SOURCE with two binaries, interleaved; exit 1 unless
    /// median(new) <= max-ratio * median(old).
    IndexSpeed {
        old: PathBuf,
        new: PathBuf,
        source: PathBuf,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
        runs: u32,
        /// 0.75 means at least 25% faster.
        #[arg(long, default_value_t = 0.75)]
        max_ratio: f64,
    },
    /// Require the same graph from both binaries, and new/old medians of wall time, CPU-seconds
    /// and peak commit within limits; exit 1 when a check fails.
    EfficiencyGate {
        old: PathBuf,
        new: PathBuf,
        source: PathBuf,
        #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
        runs: u32,
        #[arg(long, default_value_t = 1.0)]
        max_wall: f64,
        #[arg(long, default_value_t = 0.75)]
        max_cpu: f64,
        #[arg(long, default_value_t = 0.70)]
        max_commit: f64,
        /// Another tree for the identity check alone (repeatable).
        #[arg(long)]
        graph_also: Vec<PathBuf>,
        /// Only the identity checks.
        #[arg(long)]
        graph_only: bool,
        /// K=V set for the old binary only (repeatable).
        #[arg(long, value_name = "K=V")]
        old_env: Vec<String>,
        /// K=V set for the new binary only (repeatable).
        #[arg(long, value_name = "K=V")]
        new_env: Vec<String>,
    },
    /// Index a small project, then it plus big generated files; exit 1 when the second's peak
    /// commit exceeds the first's by more than max-extra-mb.
    MemoryBudget {
        exe: PathBuf,
        #[arg(long, default_value_t = 12)]
        big_files: usize,
        #[arg(long, default_value_t = 8.0)]
        big_mb: f64,
        #[arg(long, default_value_t = 600.0)]
        max_extra_mb: f64,
    },
    /// Judge candidate `bench` reports against baseline ones: exit 1 when a repository's median
    /// index wall, median query wall, index peak RSS or median answer tokens is over max-ratio
    /// times the baseline's, or its mean recall falls. CPU and peak commit are printed; CPU fails
    /// only against a `--cpu-budget` or `--max-core-share` given.
    ReportGate {
        /// A baseline report (repeat for each run).
        #[arg(long, required = true)]
        baseline: Vec<PathBuf>,
        /// A candidate report (repeat for each run).
        #[arg(long, required = true)]
        candidate: Vec<PathBuf>,
        /// 1.10 means at most 10% slower or larger.
        #[arg(long, default_value_t = 1.10)]
        max_ratio: f64,
        /// Reports each side needs; single runs of one binary differ by up to about 13%.
        #[arg(long, default_value_t = 3)]
        min_reports: usize,
        /// Fail when a repository's median candidate index CPU exceeds MS (repeatable).
        #[arg(long, value_name = "REPO=MS")]
        cpu_budget: Vec<String>,
        /// Fail when an index keeps more than this share of the machine's CPUs busy, in (0, 1].
        #[arg(long)]
        max_core_share: Option<f64>,
    },
    /// Compare two codegraphV binaries over real MCP sessions on synthetic repositories: warm
    /// explore round trips and returned characters. Exit 1 when an answer's source is missing or
    /// differs between the binaries.
    SessionAudit {
        /// The binary before the change.
        #[arg(long)]
        before: PathBuf,
        /// The binary after the change.
        #[arg(long)]
        after: PathBuf,
        /// Report path (JSON).
        #[arg(long)]
        out: PathBuf,
        /// Comma list of fixture sizes in files, each 2 to 50000.
        #[arg(long, value_delimiter = ',', default_value = "50,500,5000")]
        sizes: Vec<usize>,
    },
    /// Aggregate the README A/B (`bench-readme.sh` output): per repo, the median run per arm
    /// (time, tool calls, tokens, cost, residual context occupancy) and the pooled explore
    /// sufficiency and allocation. `CG_INCLUDE_RACED=1` keeps with-runs that hit the MCP cold-start
    /// race, `CG_INCLUDE_CONTAMINATED=1` keeps without-runs that reached the CLI, and
    /// `CG_WINDOW_TOKENS` sets the nominal window [default: 200000].
    ParseBenchReadme {
        /// The output root: `<root>/<repo>/run<N>/run-headless-{with,without}.jsonl`.
        #[arg(default_value = "/tmp/ab-readme")]
        root: String,
    },
    /// Report one Claude Code stream-json session: tool calls, token use, residual context
    /// occupancy per tool family, explore sufficiency and allocation. `CG_WINDOW_TOKENS` sets the
    /// nominal window [default: 200000].
    ParseRun {
        /// The session's segment files, in order (run.jsonl, run.t2.jsonl, …).
        #[arg(required = true)]
        files: Vec<String>,
        /// Leave out the numbered tool-call list.
        #[arg(long)]
        brief: bool,
        /// Also report how the explore responses divided across files.
        #[arg(long)]
        envelope: bool,
        /// A glob for the files that answer the question (repeat); implies --envelope.
        #[arg(long = "answer")]
        answers: Vec<String>,
    },
    /// Report the newest Claude Code session log of a project (`~/.claude/projects/<escaped real
    /// path>/`) with its subagent logs: tool calls, the explore verdict, token totals, explore
    /// sufficiency and allocation. Exit 1 when the project has no session log.
    ParseSession {
        /// The project folder the session ran in.
        project: PathBuf,
    },
    /// One side-by-side table of residual context occupancy, explore sufficiency and allocation
    /// across the arms of one A/B output directory (`run-<label>-<i>.jsonl` runs, or one
    /// `run-<label>.jsonl` session with `.tN` segments). Exit 2 when no arm has a run log.
    CompareArms {
        /// The A/B output directory.
        dir: String,
        /// The arms' labels, in column order.
        #[arg(required = true)]
        labels: Vec<String>,
    },
    /// Compare two `retrieval_bench` builds (the codegraph-mcp example) on one indexed project:
    /// warm query-path extraction and explore timings. Exit 1 when the two builds did different
    /// work (changed cases, query-path answers or source line counts).
    RetrievalAudit {
        /// The retrieval_bench executable before the change.
        #[arg(long)]
        before: PathBuf,
        /// The retrieval_bench executable after the change.
        #[arg(long)]
        after: PathBuf,
        /// An indexed project; use a frozen copy, since a live index can change between runs.
        #[arg(long)]
        project: PathBuf,
        /// An explore query (repeat) [default: a flow and two ranges in this repository].
        #[arg(long = "query")]
        queries: Vec<String>,
        /// Report path (JSON); without it only the table is printed.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

fn main() {
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..");
    let default_bin = repo_root
        .join("target")
        .join("release")
        .join(if cfg!(windows) {
            "codegraphV.exe"
        } else {
            "codegraphV"
        });
    let default_queries = repo_root.join("scripts").join("bench").join("queries.json");
    // The binary runs inside the copies, where a relative path would name another file (and
    // Rust leaves a relative program with a changed directory platform-specific).
    let binary = |given: Option<PathBuf>| {
        let bin = given.unwrap_or_else(|| default_bin.clone());
        std::path::absolute(&bin).unwrap_or(bin)
    };
    let result = match Cli::parse().task {
        Task::Bench {
            arms,
            bin,
            queries,
            work,
            out,
            repos,
            runs,
            quick,
            reuse_index,
            check_queries,
        } => {
            let (runs, warmup) = if quick { (1, 0) } else { (runs as usize, 1) };
            bench::run(&bench::Options {
                arms,
                bin: binary(bin),
                queries: queries.unwrap_or(default_queries),
                work: work.unwrap_or_else(|| std::env::temp_dir().join("cg-bench")),
                out,
                repos,
                runs,
                warmup,
                reuse_index,
                check_queries,
                repo_root: repo_root.clone(),
            })
            .map(|()| 0)
            .map_err(|error| (error, 1))
        }
        // Exit 1 means names were found, so a check that could not run exits 2.
        Task::CheckNames { fix, root } => {
            check_names::run(&root.unwrap_or(repo_root), fix).map_err(|error| (error, 2))
        }
        // Exit 1 means the indexes differ, so a compare that could not run exits 2.
        Task::CompareIndex { base, new, show } => compare_index::report(&base, &new, show)
            .map(|(text, same)| {
                print!("{text}");
                if same {
                    0
                } else {
                    1
                }
            })
            .map_err(|error| (error, 2)),
        // Exit 1 means a build failed or the graphs differ, so a run that could not start exits 2.
        Task::SyncEquivalence {
            base,
            head,
            repos,
            rounds,
            work,
            summary,
            queries,
            expect_base,
        } => sync_equivalence::run(&sync_equivalence::Options {
            base: binary(Some(base)),
            head: binary(Some(head)),
            queries: queries.unwrap_or_else(|| default_queries.clone()),
            repos,
            rounds: rounds as usize,
            work: work.unwrap_or_else(|| std::env::temp_dir().join("sync-equivalence")),
            summary,
            repo_root: repo_root.clone(),
            expect_base,
        })
        .map_err(|error| (error, 2)),
        Task::ServerMemory {
            base,
            head,
            repos,
            edits,
            settle,
            timeout,
            work,
            summary,
            queries,
        } => server_memory::run(&server_memory::Options {
            base: binary(Some(base)),
            head: binary(Some(head)),
            queries: queries.unwrap_or_else(|| default_queries.clone()),
            repos,
            edits: edits as usize,
            settle: std::time::Duration::from_secs_f64(settle.max(0.0)),
            timeout: std::time::Duration::from_secs_f64(timeout.max(0.0)),
            work: work.unwrap_or_else(|| std::env::temp_dir().join("server-memory")),
            summary,
            repo_root: repo_root.clone(),
        })
        .map_err(|error| (error, 2)),
        Task::VerifyIdentical {
            baseline,
            targets,
            bin,
            queries,
        } => verify_identical::run(
            &binary(bin),
            &baseline,
            &targets,
            &queries.unwrap_or(default_queries),
            &repo_root,
        )
        .map_err(|error| (error, 2)),
        // Exit 1 is a failed check, so a gate that could not run exits 2.
        Task::IndexSpeed {
            old,
            new,
            source,
            runs,
            max_ratio,
        } => (|| {
            let (old, new) = (gate::binary(&old)?, gate::binary(&new)?);
            index_speed::run(
                &old,
                &new,
                &source,
                runs as usize,
                max_ratio,
                &mut gate::index_copy,
                &mut std::io::stdout(),
            )
        })()
        .map_err(|error| (error, 2)),
        Task::EfficiencyGate {
            old,
            new,
            source,
            runs,
            max_wall,
            max_cpu,
            max_commit,
            graph_also,
            graph_only,
            old_env,
            new_env,
        } => (|| {
            let options = efficiency_gate::Options {
                old: gate::binary(&old)?,
                new: gate::binary(&new)?,
                source,
                runs: runs as usize,
                max_wall,
                max_cpu,
                max_commit,
                graph_also,
                graph_only,
                old_env: gate::parse_env(&old_env)?,
                new_env: gate::parse_env(&new_env)?,
            };
            efficiency_gate::run(&options, &mut gate::index_copy, &mut std::io::stdout())
        })()
        .map_err(|error| (error, 2)),
        Task::MemoryBudget {
            exe,
            big_files,
            big_mb,
            max_extra_mb,
        } => gate::binary(&exe)
            .and_then(|exe| {
                memory_budget::run(
                    &exe,
                    big_files,
                    big_mb,
                    max_extra_mb,
                    &mut gate::index_copy,
                    &mut std::io::stdout(),
                )
            })
            .map_err(|error| (error, 2)),
        Task::ReportGate {
            baseline,
            candidate,
            max_ratio,
            min_reports,
            cpu_budget,
            max_core_share,
        } => cpu_budget
            .iter()
            .map(|spec| report_gate::parse_budget(spec))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| (error, 2))
            .and_then(|cpu_budgets| {
                report_gate::run(
                    &baseline,
                    &candidate,
                    &report_gate::Limits {
                        max_ratio,
                        min_reports,
                        cpu_budgets,
                        max_core_share,
                    },
                    &mut std::io::stdout(),
                )
                .map_err(|error| (error, 2))
            }),
        Task::SessionAudit {
            before,
            after,
            out,
            sizes,
        } => session_audit::run(&before, &after, &out, &sizes, &mut std::io::stdout())
            .map_err(|error| (error, 2)),
        Task::RetrievalAudit {
            before,
            after,
            project,
            queries,
            out,
        } => {
            let queries = if queries.is_empty() {
                retrieval_audit::QUERIES
                    .iter()
                    .map(|q| q.to_string())
                    .collect()
            } else {
                queries
            };
            retrieval_audit::run(
                &before,
                &after,
                &project,
                &queries,
                out.as_deref(),
                &mut std::io::stdout(),
            )
            .map_err(|error| (error, 2))
        }
        Task::CompareArms { dir, labels } => {
            compare_arms::report(&dir, &labels).map(|(text, warnings)| {
                for warning in warnings {
                    eprintln!("{warning}");
                }
                print!("{text}");
                0
            })
            .map_err(|error| (error, 2))
        }
        Task::ParseBenchReadme { root } => {
            let flag = |name: &str| std::env::var(name).is_ok_and(|v| v == "1");
            parse_run::window_tokens(std::env::var("CG_WINDOW_TOKENS").ok().as_deref())
                .and_then(|window| {
                    parse_bench_readme::report(
                        &root,
                        window,
                        flag("CG_INCLUDE_RACED"),
                        flag("CG_INCLUDE_CONTAMINATED"),
                    )
                })
                .map(|output| {
                    eprint!("{}", output.stderr);
                    print!("{}", output.stdout);
                    0
                })
                .map_err(|error| (error, 2))
        }
        Task::ParseSession { project } => match parse_session::report(&project) {
            Ok(text) => {
                print!("{text}");
                Ok(0)
            }
            Err(error) => {
                // The script's own messages, bare, and its exit code.
                eprintln!("{error}");
                Ok(1)
            }
        },
        Task::ParseRun {
            files,
            brief,
            envelope,
            answers,
        } => parse_run::window_tokens(std::env::var("CG_WINDOW_TOKENS").ok().as_deref())
            .and_then(|window| parse_run::report(&files, brief, &answers, envelope, window))
            .map(|text| {
                print!("{text}");
                0
            })
            .map_err(|error| (error, 2)),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err((error, code)) => {
            eprintln!("error: {error}");
            std::process::exit(code);
        }
    }
}
