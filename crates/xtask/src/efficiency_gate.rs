//! `cargo xtask efficiency-gate`: the new binary must build the same graph as the old one, with
//! wall time, CPU-seconds and peak commit each within a ratio of the old's medians. Ported from the
//! former `scripts/bench/efficiency_gate.py`.

use crate::compare_index;
use crate::gate::{median, tail, Indexer, Usage};
use std::io::Write;
use std::path::PathBuf;

/// What the gate compares, from the command line.
pub struct Options {
    pub old: PathBuf,
    pub new: PathBuf,
    pub source: PathBuf,
    pub runs: usize,
    pub max_wall: f64,
    pub max_cpu: f64,
    pub max_commit: f64,
    /// More trees for the identity check only.
    pub graph_also: Vec<PathBuf>,
    pub graph_only: bool,
    pub old_env: Vec<(String, String)>,
    pub new_env: Vec<(String, String)>,
}

/// Reads one measure from a run.
type Measure = fn(&Usage) -> f64;

/// One measured run, as the script printed it.
pub fn run_line(i: usize, name: &str, u: &Usage) -> String {
    format!(
        "run {} {name}: wall {:.1} s, cpu {:.1} s, commit {:.0} MB, ws {:.0} MB",
        i + 1,
        u.wall_s,
        u.cpu_s,
        u.peak_commit_mb,
        u.peak_ws_mb
    )
}

/// A ratio check's line (without PASS/FAIL) and whether it passes.
pub fn ratio_check(label: &str, new: f64, old: f64, limit: f64) -> (String, bool) {
    (
        format!(
            "{label}: new {new:.1} vs old {old:.1} = {:.2}x (limit {limit:.2}x)",
            new / old
        ),
        new <= limit * old,
    )
}

/// Runs the gate and returns its exit code: 0 when every check passes, else 1.
pub fn run(o: &Options, index: &mut Indexer, out: &mut dyn Write) -> Result<i32, String> {
    let scratch = tempfile::Builder::new()
        .prefix("cg-eff-")
        .tempdir()
        .map_err(|e| format!("temporary folder: {e}"))?;
    let mut failed = 0;
    let mut check = |ok: bool, line: &str, out: &mut dyn Write| {
        failed += usize::from(!ok);
        writeln!(out, "{} {line}", if ok { "PASS" } else { "FAIL" }).map_err(|e| e.to_string())
    };
    let trees = std::iter::once(&o.source).chain(&o.graph_also);
    for (n, tree) in trees.enumerate() {
        let old_db = scratch.path().join(format!("old{n}.db"));
        let new_db = scratch.path().join(format!("new{n}.db"));
        index(&o.old, tree, &o.old_env, Some(&old_db))?;
        index(&o.new, tree, &o.new_env, Some(&new_db))?;
        // A compare that cannot run fails the check; the gate goes on.
        let same = match compare_index::report(&old_db, &new_db, compare_index::DEFAULT_SHOW) {
            Ok((text, same)) => {
                writeln!(out, "{}", tail(text.trim(), 1500)).map_err(|e| e.to_string())?;
                same
            }
            Err(error) => {
                writeln!(out, "error: {error}").map_err(|e| e.to_string())?;
                false
            }
        };
        check(same, &format!("graph identical on {}", tree.display()), out)?;
    }
    if !o.graph_only {
        let mut runs: [Vec<Usage>; 2] = [Vec::new(), Vec::new()];
        for i in 0..o.runs {
            for (side, (name, exe, env)) in
                [("old", &o.old, &o.old_env), ("new", &o.new, &o.new_env)]
                    .into_iter()
                    .enumerate()
            {
                let usage = index(exe, &o.source, env, None)?;
                writeln!(out, "{}", run_line(i, name, &usage)).map_err(|e| e.to_string())?;
                runs[side].push(usage);
            }
        }
        let medians =
            |side: usize, key: Measure| median(&runs[side].iter().map(key).collect::<Vec<_>>());
        let keys: [(Measure, &str, f64); 3] = [
            (|u| u.wall_s, "wall", o.max_wall),
            (|u| u.cpu_s, "CPU-seconds", o.max_cpu),
            (|u| u.peak_commit_mb, "peak commit", o.max_commit),
        ];
        for (key, label, limit) in keys {
            let (line, ok) = ratio_check(label, medians(1, key), medians(0, key), limit);
            check(ok, &line, out)?;
        }
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn lines_read_like_the_script_s() {
        // Pinned from efficiency_gate.py's f-strings on the same numbers.
        let u = Usage {
            wall_s: 0.25,
            cpu_s: 0.35,
            peak_commit_mb: 12.5,
            peak_ws_mb: 13.5,
        };
        assert_eq!(
            run_line(0, "old", &u),
            "run 1 old: wall 0.2 s, cpu 0.3 s, commit 12 MB, ws 14 MB"
        );
        for (label, new, old, limit, python, passes) in [
            (
                "wall",
                2.5,
                2.0,
                1.0,
                "wall: new 2.5 vs old 2.0 = 1.25x (limit 1.00x)",
                false,
            ),
            (
                "CPU-seconds",
                0.25,
                2.0,
                0.125,
                "CPU-seconds: new 0.2 vs old 2.0 = 0.12x (limit 0.12x)",
                true,
            ),
            (
                "peak commit",
                70.0,
                100.0,
                0.7,
                "peak commit: new 70.0 vs old 100.0 = 0.70x (limit 0.70x)",
                true,
            ),
        ] {
            assert_eq!(
                ratio_check(label, new, old, limit),
                (python.to_string(), passes)
            );
        }
    }

    /// A database holding one node per id, enough for the compare.
    fn write_db(path: &Path, ids: &[&str]) {
        let c = rusqlite::Connection::open(path).unwrap();
        for (table, columns) in compare_index::TABLES {
            c.execute(&format!("CREATE TABLE {table} ({columns})"), [])
                .unwrap();
        }
        for id in ids {
            c.execute("INSERT INTO nodes (id) VALUES (?1)", [id])
                .unwrap();
        }
    }

    /// Calls as `binary tree [K=V…] db?`.
    struct Fake {
        calls: Vec<String>,
        new_ids: &'static [&'static str],
        write_dbs: bool,
    }

    impl Fake {
        fn index(
            &mut self,
            exe: &Path,
            tree: &Path,
            env: &[(String, String)],
            db: Option<&Path>,
        ) -> Result<Usage, String> {
            let name = exe.to_string_lossy().into_owned();
            let env: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            self.calls.push(format!(
                "{name} {} [{}] {}",
                tree.display(),
                env.join(" "),
                db.is_some()
            ));
            if let (Some(db), true) = (db, self.write_dbs) {
                write_db(
                    db,
                    if name == "old" {
                        &["x", "y"]
                    } else {
                        self.new_ids
                    },
                );
            }
            // Ratios new/old: wall 0.9, CPU 0.7, commit 0.65.
            Ok(if name == "old" {
                Usage {
                    wall_s: 10.0,
                    cpu_s: 10.0,
                    peak_commit_mb: 100.0,
                    peak_ws_mb: 1.0,
                }
            } else {
                Usage {
                    wall_s: 9.0,
                    cpu_s: 7.0,
                    peak_commit_mb: 65.0,
                    peak_ws_mb: 1.0,
                }
            })
        }
    }

    fn options() -> Options {
        Options {
            old: "old".into(),
            new: "new".into(),
            source: "src".into(),
            runs: 2,
            // Each ratio is within its own limit and over the next lower one, so a limit
            // applied to the wrong measure fails.
            max_wall: 0.95,
            max_cpu: 0.72,
            max_commit: 0.66,
            graph_also: vec!["more".into()],
            graph_only: false,
            old_env: vec![("A".into(), "1".into())],
            new_env: vec![("B".into(), "2=3".into())],
        }
    }

    fn gate(o: &Options, fake: &mut Fake) -> (String, i32) {
        let mut out = Vec::new();
        let code = run(
            o,
            &mut |e: &Path, t: &Path, v: &[(String, String)], d: Option<&Path>| {
                fake.index(e, t, v, d)
            },
            &mut out,
        )
        .unwrap();
        (String::from_utf8(out).unwrap(), code)
    }

    #[test]
    fn graphs_then_interleaved_runs_each_side_with_its_environment() {
        let mut fake = Fake {
            calls: Vec::new(),
            new_ids: &["y", "x"],
            write_dbs: true,
        };
        let (out, code) = gate(&options(), &mut fake);
        assert_eq!(
            fake.calls,
            [
                "old src [A=1] true",
                "new src [B=2=3] true",
                "old more [A=1] true",
                "new more [B=2=3] true",
                "old src [A=1] false",
                "new src [B=2=3] false",
                "old src [A=1] false",
                "new src [B=2=3] false",
            ]
        );
        let lines: Vec<&str> = out
            .lines()
            .filter(|l| l.starts_with("PASS") || l.starts_with("FAIL"))
            .collect();
        assert_eq!(
            lines,
            [
                "PASS graph identical on src",
                "PASS graph identical on more",
                "PASS wall: new 9.0 vs old 10.0 = 0.90x (limit 0.95x)",
                "PASS CPU-seconds: new 7.0 vs old 10.0 = 0.70x (limit 0.72x)",
                "PASS peak commit: new 65.0 vs old 100.0 = 0.65x (limit 0.66x)",
            ]
        );
        assert!(
            out.contains("IDENTICAL\nPASS graph identical on src\n"),
            "{out}"
        );
        assert_eq!(code, 0);
    }

    #[test]
    fn a_different_graph_fails_and_the_timings_still_run() {
        let mut fake = Fake {
            calls: Vec::new(),
            new_ids: &["x"],
            write_dbs: true,
        };
        let (out, code) = gate(&options(), &mut fake);
        assert!(
            out.contains("DIFFERENT\nFAIL graph identical on src\n"),
            "{out}"
        );
        assert_eq!(fake.calls.len(), 8);
        assert_eq!(code, 1);
    }

    #[test]
    fn graph_only_skips_the_timings() {
        let mut fake = Fake {
            calls: Vec::new(),
            new_ids: &["x", "y"],
            write_dbs: true,
        };
        let (out, code) = gate(
            &Options {
                graph_only: true,
                ..options()
            },
            &mut fake,
        );
        assert_eq!(fake.calls.len(), 4);
        assert!(!out.contains("wall"), "{out}");
        assert_eq!(code, 0);
    }

    #[test]
    fn a_compare_that_cannot_run_is_a_failed_check_not_an_abort() {
        let mut fake = Fake {
            calls: Vec::new(),
            new_ids: &[],
            write_dbs: false,
        };
        let (out, code) = gate(&options(), &mut fake);
        assert!(out.contains("FAIL graph identical on src"), "{out}");
        assert!(out.lines().any(|l| l.starts_with("error: ")), "{out}");
        assert_eq!(fake.calls.len(), 8);
        assert_eq!(code, 1);
    }
}
