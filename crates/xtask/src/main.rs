//! `cargo xtask <task>`: this repository's development tasks, in Rust.

mod bench;
mod check_names;
mod compare_index;
mod corpus;
mod coverage;
mod grep_arm;
mod measure;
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
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err((error, code)) => {
            eprintln!("error: {error}");
            std::process::exit(code);
        }
    }
}
