//! What the index gates share: indexing a fresh copy of a source tree with one binary, as the
//! former `scripts/bench/proc_measure.py` did, and the arithmetic and formatting of their verdicts.

use crate::corpus::{copy_tree, GATE_SKIP};
use crate::measure::{measure_main, TIMEOUT};
use std::path::{Path, PathBuf};

/// One full index, as the gates compare it: the main process's numbers (see
/// [`crate::measure::Main`]) and the wall time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Usage {
    pub wall_s: f64,
    pub cpu_s: f64,
    pub peak_commit_mb: f64,
    pub peak_ws_mb: f64,
}

/// How a gate indexes: `(binary, source tree, extra environment, where to save the database)`.
/// The gates take it as a parameter so tests can stand in for the binary.
pub type Indexer<'a> =
    dyn FnMut(&Path, &Path, &[(String, String)], Option<&Path>) -> Result<Usage, String> + 'a;

/// Indexes a fresh copy of `source` with `exe init .`, without `.git`, `.codegraphV` or
/// `node_modules`; saves the database to `db_out` when one was written. A failed index is an
/// error carrying the last 2,000 characters of its stderr.
pub fn index_copy(
    exe: &Path,
    source: &Path,
    env: &[(String, String)],
    db_out: Option<&Path>,
) -> Result<Usage, String> {
    let work = tempfile::Builder::new()
        .prefix("cg-proc-")
        .tempdir()
        .map_err(|e| format!("temporary folder: {e}"))?;
    let repo = work.path().join("repo");
    copy_tree(source, &repo, &GATE_SKIP).map_err(|e| format!("copy {}: {e}", source.display()))?;
    let run = measure_main(exe, &["init", "."], &repo, env, TIMEOUT)
        .map_err(|e| format!("{} init: {e}", exe.display()))?;
    if run.code != 0 {
        return Err(format!(
            "{} init failed ({}): {}",
            exe.display(),
            run.code,
            tail(&run.stderr, 2000)
        ));
    }
    if let Some(db_out) = db_out {
        let db = repo.join(".codegraphV").join("codegraph.db");
        if db.exists() {
            std::fs::copy(&db, db_out).map_err(|e| format!("save {}: {e}", db.display()))?;
        }
    }
    Ok(Usage {
        wall_s: run.wall_ms / 1000.0,
        cpu_s: run.main.cpu_ms / 1000.0,
        peak_commit_mb: run.main.peak_commit_mb,
        peak_ws_mb: run.main.peak_ws_mb,
    })
}

/// A binary given on the command line, made absolute (each index runs inside a copy).
pub fn binary(path: &Path) -> Result<PathBuf, String> {
    if !path.is_file() {
        return Err(format!("missing binary {}", path.display()));
    }
    std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// `K=V` arguments as environment pairs; the value may itself hold `=`.
pub fn parse_env(pairs: &[String]) -> Result<Vec<(String, String)>, String> {
    pairs
        .iter()
        .map(|pair| {
            pair.split_once('=')
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .ok_or_else(|| format!("{pair}: expected K=V"))
        })
        .collect()
}

/// The median as Python's `statistics.median` takes it: the mean of the middle two for an
/// even count. `values` is not empty.
pub fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

/// The last `chars` characters of `text`, as Python's `text[-chars:]`.
pub fn tail(text: &str, chars: usize) -> &str {
    let count = text.chars().count();
    match text.char_indices().nth(count.saturating_sub(chars)) {
        Some((start, _)) if count > chars => &text[start..],
        _ => text,
    }
}

/// `x` as Python's `format(x, 'g')`: six significant digits, trailing zeros dropped, and
/// scientific notation below 1e-4 or from 1e6.
pub fn py_g(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.into();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0" } else { "0" }.into();
    }
    let scientific = format!("{x:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("{:e} has an exponent");
    let exponent: i32 = exponent.parse().expect("{:e} exponent is a number");
    let trim = |s: &str| {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s.to_string()
        }
    };
    if (-4..6).contains(&exponent) {
        trim(&format!("{x:.*}", (5 - exponent) as usize))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exponent.abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn g_formats_like_python() {
        // Pinned from Python's f'{x:g}'.
        for (x, python) in [
            (8.0, "8"),
            (0.5, "0.5"),
            (1e-05, "1e-05"),
            (1234567.0, "1.23457e+06"),
            (100000.0, "100000"),
            (2.25, "2.25"),
            (0.0001, "0.0001"),
            (1e16, "1e+16"),
            (123456.0, "123456"),
        ] {
            assert_eq!(py_g(x), python, "{x}");
        }
    }

    #[test]
    fn median_averages_the_middle_two_of_an_even_count() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
    }

    #[test]
    fn tail_counts_characters_not_bytes() {
        assert_eq!(tail("abcdé", 2), "dé");
        assert_eq!(tail("abc", 5), "abc");
        assert_eq!(tail("abc", 3), "abc");
        assert_eq!(tail("", 3), "");
    }

    #[test]
    fn an_environment_pair_keeps_equals_signs_in_its_value() {
        let pairs = ["A=b=c".to_string(), "B=".to_string()];
        assert_eq!(
            parse_env(&pairs).unwrap(),
            [("A".into(), "b=c".into()), ("B".into(), String::new())]
        );
        assert!(parse_env(&["A".to_string()]).unwrap_err().contains("K=V"));
    }

    #[test]
    fn a_failed_index_is_an_error_with_the_end_of_its_stderr() {
        let src = tempfile::tempdir().unwrap();
        let (exe, script) = if cfg!(windows) {
            ("fail.cmd", "@echo off\r\necho broken 1>&2\r\nexit /b 4\r\n")
        } else {
            ("fail.sh", "#!/bin/sh\necho broken >&2\nexit 4\n")
        };
        let bin = tempfile::tempdir().unwrap();
        let exe = bin.path().join(exe);
        std::fs::write(&exe, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let error = index_copy(&exe, src.path(), &[], None).unwrap_err();
        assert!(error.contains("init failed (4): broken"), "{error}");
    }

    #[test]
    fn a_missing_binary_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(binary(&dir.path().join("nope")).is_err());
    }
}
