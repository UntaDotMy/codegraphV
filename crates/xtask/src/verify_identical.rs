//! `cargo xtask verify-identical BASELINE_DIR [repo[@rev] ...]`: index benchmark repositories fresh
//! and diff each against a known-good index. A port of the former
//! `scripts/bench/verify_identical.py`.
//!
//! BASELINE_DIR holds `<repo>.db` files (copies of a known-good `.codegraphV/codegraph.db`); the
//! fresh copies go next to it and are deleted afterwards. `codegraph@<rev>` indexes this
//! repository at that commit, which must be the source the baseline was built from.

use crate::bench;
use crate::compare_index;
use crate::corpus::{self, Source};
use crate::measure::{measure, TIMEOUT};
use std::path::Path;

/// `name` or `name@rev`: a repository of `queries.json`, optionally at another revision.
pub(crate) fn parse_target(target: &str) -> (&str, Option<&str>) {
    match target.split_once('@') {
        Some((name, rev)) if !rev.is_empty() => (name, Some(rev)),
        Some((name, _)) => (name, None),
        None => (target, None),
    }
}

/// The source a target indexes: a revision overrides a git repository's; a crate from the
/// registry has one version and ignores it, as the script did.
pub(crate) fn source_for(source: &Source, rev: Option<&str>) -> Source {
    match (source, rev) {
        (Source::Git { .. }, Some(rev)) => Source::Git {
            rev: rev.to_string(),
        },
        (source, _) => source.clone(),
    }
}

/// Indexes each target and compares it; returns the exit code (1 when any differs or fails).
/// Every target is looked up before anything is indexed.
pub fn run(
    bin: &Path,
    baseline: &Path,
    targets: &[String],
    queries: &Path,
    repo_root: &Path,
) -> Result<i32, String> {
    if !bin.is_file() {
        return Err(format!(
            "missing {}: run `cargo build --release -p codegraph-cli` first, or pass --bin",
            bin.display()
        ));
    }
    let repos = bench::load(queries)?;
    let targets: Vec<String> = if targets.is_empty() {
        repos.iter().map(|r| r.name.clone()).collect()
    } else {
        targets.to_vec()
    };
    let planned = targets
        .iter()
        .map(|target| {
            let (name, rev) = parse_target(target);
            repos
                .iter()
                .find(|r| r.name == name)
                .map(|spec| (name, source_for(&spec.source, rev)))
                .ok_or_else(|| format!("{name}: not a repository of {}", queries.display()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let work = baseline.parent().unwrap_or(Path::new("."));
    let mut failed = 0;
    for (name, source) in planned {
        let dest = work.join(format!("verify-{name}"));
        corpus::prepare(&source, repo_root, &dest).map_err(|e| format!("{name}: {e}"))?;
        let run = measure(bin, &["init", "."], &dest, TIMEOUT)
            .map_err(|e| format!("index {name}: {e}"))?;
        println!(
            "{name}: index exit {}, wall {:.0}ms, cpu {:.0}ms",
            run.code, run.wall_ms, run.cpu_ms
        );
        let compared = compare_index::report(
            &baseline.join(format!("{name}.db")),
            &dest.join(".codegraphV").join("codegraph.db"),
            compare_index::DEFAULT_SHOW,
        );
        let same = match compared {
            Ok((text, same)) => {
                println!("{}", text.trim());
                same
            }
            Err(error) => {
                println!("error: {error}");
                false
            }
        };
        failed += usize::from(run.code != 0 || !same);
        let _ = std::fs::remove_dir_all(&dest);
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_target_may_name_a_revision() {
        assert_eq!(parse_target("tokio"), ("tokio", None));
        assert_eq!(
            parse_target("codegraphV@937a233f"),
            ("codegraphV", Some("937a233f"))
        );
        assert_eq!(parse_target("tokio@"), ("tokio", None));
    }

    #[test]
    fn an_unknown_repository_is_an_error_before_anything_is_indexed() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::write(&bin, "").unwrap();
        let queries = dir.path().join("queries.json");
        std::fs::write(
            &queries,
            r#"{"repos": [{"name": "a", "cargo": "a-1.0", "queries": []}]}"#,
        )
        .unwrap();
        let baseline = dir.path().join("base");
        let targets = ["a".to_string(), "nope".to_string()];
        let error = run(&bin, &baseline, &targets, &queries, dir.path()).unwrap_err();
        assert!(error.contains("nope"), "{error}");
        assert!(!dir.path().join("verify-a").exists());
    }

    #[test]
    fn a_revision_overrides_a_git_source_and_a_crate_ignores_it() {
        let git = Source::Git { rev: "HEAD".into() };
        let krate = Source::Cargo("a-1.0".into());
        assert_eq!(
            source_for(&git, Some("937a233f")),
            Source::Git {
                rev: "937a233f".into()
            }
        );
        assert_eq!(source_for(&git, None), git);
        assert_eq!(source_for(&krate, Some("937a233f")), krate);
    }
}
