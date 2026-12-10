//! `cargo xtask memory-budget`: big source files must not blow up indexing memory. Indexes a small
//! TypeScript project, then the same project plus generated big files, and allows the second's peak
//! commit at most `max_extra_mb` over the first's. Ported from the former
//! `scripts/bench/memory_budget_gate.py`, generated files included byte for byte.

use crate::gate::{py_g, Indexer};
use std::io::Write;
use std::path::Path;

/// The small project: 40 files of 200 one-line functions, as (file name, text with `\n`).
pub fn small_project() -> Vec<(String, String)> {
    (0..40)
        .map(|i| {
            let text: String = (0..200)
                .map(|j| format!("export function f{i}_{j}(a: number) {{ return a + {j}; }}\n"))
                .collect();
            (format!("mod{i:02}.ts"), text)
        })
        .collect()
}

/// A generated file of whole lines, at least `mb` MiB counted in characters with `\n`.
pub fn big_file(mb: f64, tag: usize) -> String {
    let target = (mb * 1_048_576.0) as usize;
    let mut text = String::new();
    let mut j = 0;
    while text.len() < target {
        text += &format!(
            "export function big{tag}_{j:07}(a: number, b: string) {{ return a + b.length + {j}; }}\n"
        );
        j += 1;
    }
    text
}

/// Writes `text` as Python's `write_text` did: each `\n` as the platform's line end.
fn write_text(path: &Path, text: &str) -> Result<(), String> {
    let text = if cfg!(windows) {
        std::borrow::Cow::Owned(text.replace('\n', "\r\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    };
    std::fs::write(path, text.as_bytes()).map_err(|e| format!("write {}: {e}", path.display()))
}

fn write_small_project(root: &Path) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("create {}: {e}", root.display()))?;
    for (name, text) in small_project() {
        write_text(&root.join(name), &text)?;
    }
    Ok(())
}

/// Runs the gate and returns its exit code: 0 passes, 1 fails.
pub fn run(
    exe: &Path,
    big_files: usize,
    big_mb: f64,
    max_extra_mb: f64,
    index: &mut Indexer,
    out: &mut dyn Write,
) -> Result<i32, String> {
    let scratch = tempfile::Builder::new()
        .prefix("cg-membudget-")
        .tempdir()
        .map_err(|e| format!("temporary folder: {e}"))?;
    let (small, big) = (scratch.path().join("small"), scratch.path().join("big"));
    write_small_project(&small)?;
    write_small_project(&big)?;
    for n in 0..big_files {
        write_text(
            &big.join(format!("generated{n:02}.ts")),
            &big_file(big_mb, n),
        )?;
    }
    let base = index(exe, &small, &[], None)?;
    let with_big = index(exe, &big, &[], None)?;
    let extra = with_big.peak_commit_mb - base.peak_commit_mb;
    let ok = extra <= max_extra_mb;
    writeln!(
        out,
        "small tree: commit {:.0} MB, wall {:.1} s\n\
         +{big_files} x {} MB files: commit {:.0} MB, wall {:.1} s\n\
         {} extra memory {extra:.0} MB (limit {max_extra_mb:.0} MB)",
        base.peak_commit_mb,
        base.wall_s,
        py_g(big_mb),
        with_big.peak_commit_mb,
        with_big.wall_s,
        if ok { "PASS" } else { "FAIL" },
    )
    .map_err(|e| e.to_string())?;
    Ok(if ok { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Usage;
    use sha2::{Digest, Sha256};

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    // Pinned from memory_budget_gate.py: hashes of its joined text, and on Windows of the files
    // its write_text wrote.
    const SMALL_LF: &str = "35c0785cb2c44360cb864bac4f5d68a8d6274e5def0e25e21589f6ea6405af47";
    const SMALL_CRLF: &str = "5825ef00f5375809803429ad9a9ca08ec18599b26665e0155678308827ef07c7";
    const BIG_LF: [(f64, usize, usize, &str); 2] = [
        (
            0.01,
            3,
            130,
            "f3120a42fe5fae45938ed3805c52fd4b89f3a74683abec382e534b4822224a4f",
        ),
        (
            0.003,
            12,
            39,
            "a40b25dfb40db3942bcdf7f1308b41a9f746a0c49f43d383c09762758751f4ad",
        ),
    ];
    const BIG_CRLF_0003_12: &str =
        "b72ed8256fc493af91786e3b227b72aa6bf9d6daf56c700faedc15ea11821daa";

    #[test]
    fn generated_text_is_the_script_s() {
        let small: String = small_project().into_iter().map(|(_, t)| t).collect();
        assert_eq!(small.len(), 429_200);
        assert_eq!(sha(small.as_bytes()), SMALL_LF);
        for (mb, tag, lines, hash) in BIG_LF {
            let text = big_file(mb, tag);
            assert_eq!(text.lines().count(), lines, "{mb} {tag}");
            assert_eq!(sha(text.as_bytes()), hash, "{mb} {tag}");
        }
    }

    #[test]
    fn a_file_that_reaches_its_size_exactly_stops_there() {
        // Python: 7.62939453125e-05 MiB is the 80 characters of tag 0's first line; one line.
        assert_eq!(big_file(7.62939453125e-05, 0).lines().count(), 1);
    }

    #[test]
    fn files_are_written_with_the_platform_s_line_ends() {
        let dir = tempfile::tempdir().unwrap();
        write_small_project(dir.path()).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        assert_eq!(names.len(), 40);
        let bytes: Vec<u8> = names
            .iter()
            .flat_map(|p| std::fs::read(p).unwrap())
            .collect();
        let big = dir.path().join("big.ts");
        write_text(&big, &big_file(0.003, 12)).unwrap();
        let big = std::fs::read(big).unwrap();
        if cfg!(windows) {
            assert_eq!(sha(&bytes), SMALL_CRLF);
            assert_eq!(sha(&big), BIG_CRLF_0003_12);
        } else {
            assert_eq!(sha(&bytes), SMALL_LF);
            assert_eq!(sha(&big), BIG_LF[1].3);
        }
    }

    fn gate(big_mb: f64, commits: [f64; 2], limit: f64) -> (String, i32, Vec<usize>) {
        let mut files = Vec::new();
        let mut index = |_: &Path,
                         tree: &Path,
                         _: &[(String, String)],
                         _: Option<&Path>|
         -> Result<Usage, String> {
            files.push(std::fs::read_dir(tree).unwrap().count());
            let n = files.len() - 1;
            Ok(Usage {
                wall_s: 0.25,
                cpu_s: 0.0,
                peak_commit_mb: commits[n],
                peak_ws_mb: 0.0,
            })
        };
        let mut out = Vec::new();
        let code = run(Path::new("exe"), 2, big_mb, limit, &mut index, &mut out).unwrap();
        (String::from_utf8(out).unwrap(), code, files)
    }

    #[test]
    fn the_small_tree_then_the_big_one_and_the_extra_commit_is_judged() {
        // Lines pinned from memory_budget_gate.py's f-strings on the same numbers.
        let (out, code, files) = gate(0.001, [12.5, 614.0], 600.0);
        assert_eq!(files, [40, 42]);
        assert_eq!(
            out,
            "small tree: commit 12 MB, wall 0.2 s\n\
             +2 x 0.001 MB files: commit 614 MB, wall 0.2 s\n\
             FAIL extra memory 602 MB (limit 600 MB)\n"
        );
        assert_eq!(code, 1);
        let (out, code, _) = gate(0.001, [12.5, 13.0], 600.0);
        assert!(
            out.ends_with("PASS extra memory 0 MB (limit 600 MB)\n"),
            "{out}"
        );
        assert_eq!(code, 0);
        let (out, code, _) = gate(0.001, [10.0, 610.0], 600.0);
        assert!(
            out.ends_with("PASS extra memory 600 MB (limit 600 MB)\n"),
            "{out}"
        );
        assert_eq!(code, 0);
    }
}
