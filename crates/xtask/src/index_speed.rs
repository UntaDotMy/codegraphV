//! `cargo xtask index-speed`: times a full index with two binaries on the same source, runs
//! interleaved, and requires `median(new) <= max_ratio * median(old)`. Ported from the former
//! `scripts/bench/index_speed.py`.

use crate::gate::{median, Indexer};
use std::io::Write;
use std::path::Path;

/// The verdict line and whether it passes.
pub fn summary(old: f64, new: f64, max_ratio: f64) -> (String, bool) {
    let ratio = new / old;
    let line = format!(
        "median old {old:.1} s, new {new:.1} s, new/old {ratio:.2} ({:.0}% faster); required <= {max_ratio:.2}",
        (1.0 - ratio) * 100.0
    );
    (line, ratio <= max_ratio)
}

/// Runs the gate and returns its exit code: 0 passes, 1 fails.
pub fn run(
    old: &Path,
    new: &Path,
    source: &Path,
    runs: usize,
    max_ratio: f64,
    index: &mut Indexer,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let mut times: [Vec<f64>; 2] = [Vec::new(), Vec::new()];
    // Interleaved, so a machine slowing down over time affects both alike.
    for i in 0..runs {
        for (side, (name, exe)) in [("old", old), ("new", new)].into_iter().enumerate() {
            let wall = index(exe, source, &[], None)?.wall_s;
            times[side].push(wall);
            writeln!(out, "run {} {name}: {wall:.1} s", i + 1).map_err(|e| e.to_string())?;
        }
    }
    let (line, passed) = summary(median(&times[0]), median(&times[1]), max_ratio);
    writeln!(out, "{line}").map_err(|e| e.to_string())?;
    Ok(if passed { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Usage;

    #[test]
    fn the_summary_reads_like_the_script_s() {
        // Pinned from index_speed.py's f-string on the same numbers.
        for (old, new, limit, python, passes) in [
            (
                2.0,
                1.0,
                0.75,
                "median old 2.0 s, new 1.0 s, new/old 0.50 (50% faster); required <= 0.75",
                true,
            ),
            (
                2.0,
                2.5,
                0.75,
                "median old 2.0 s, new 2.5 s, new/old 1.25 (-25% faster); required <= 0.75",
                false,
            ),
            (
                0.25,
                0.03125,
                0.125,
                "median old 0.2 s, new 0.0 s, new/old 0.12 (88% faster); required <= 0.12",
                true,
            ),
            (
                1.0,
                1.004,
                0.75,
                "median old 1.0 s, new 1.0 s, new/old 1.00 (-0% faster); required <= 0.75",
                false,
            ),
        ] {
            assert_eq!(summary(old, new, limit), (python.to_string(), passes));
        }
    }

    /// An indexer whose wall time is 2 s for `old` and 1 s for `new`, recording the order.
    fn fake(calls: &mut Vec<String>) -> Box<Indexer<'_>> {
        Box::new(
            move |exe: &Path, _: &Path, _: &[(String, String)], _: Option<&Path>| {
                let name = exe.to_string_lossy().into_owned();
                let wall_s = if name == "old" { 2.0 } else { 1.0 };
                calls.push(name);
                Ok(Usage {
                    wall_s,
                    cpu_s: 0.0,
                    peak_commit_mb: 0.0,
                    peak_ws_mb: 0.0,
                })
            },
        )
    }

    #[test]
    fn runs_alternate_old_then_new_and_compare_new_over_old() {
        let mut calls = Vec::new();
        let mut out = Vec::new();
        let code = run(
            Path::new("old"),
            Path::new("new"),
            Path::new("src"),
            2,
            0.75,
            &mut *fake(&mut calls),
            &mut out,
        )
        .unwrap();
        assert_eq!(calls, ["old", "new", "old", "new"]);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "run 1 old: 2.0 s\nrun 1 new: 1.0 s\nrun 2 old: 2.0 s\nrun 2 new: 1.0 s\n\
             median old 2.0 s, new 1.0 s, new/old 0.50 (50% faster); required <= 0.75\n"
        );
        assert_eq!(code, 0);
        let mut calls = Vec::new();
        let code = run(
            Path::new("new"),
            Path::new("old"),
            Path::new("src"),
            1,
            0.75,
            &mut *fake(&mut calls),
            &mut Vec::new(),
        )
        .unwrap();
        assert_eq!(code, 1, "swapped, new is the slower one");
    }

    #[test]
    fn a_failed_index_stops_the_gate() {
        let mut failing =
            |_: &Path,
             _: &Path,
             _: &[(String, String)],
             _: Option<&Path>|
             -> Result<Usage, String> { Err("old init failed (3): broken".into()) };
        let error = run(
            Path::new("old"),
            Path::new("new"),
            Path::new("src"),
            3,
            0.75,
            &mut failing,
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(error.contains("broken"));
    }
}
