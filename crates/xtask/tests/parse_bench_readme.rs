//! `cargo xtask parse-bench-readme` end to end: every case in
//! `fixtures/parse_bench_readme/cases.tsv` (name, env or `-`, root) runs the built binary in that
//! folder and must print what Node printed for the former
//! `scripts/agent-eval/parse-bench-readme.mjs` with the same root and env: `<case>.out` (stdout),
//! `<case>.err` (stderr) and `<case>.code` (exit status), Node's bytes, after the label map below.
//! `CG_INCLUDE_RACED`, `CG_INCLUDE_CONTAMINATED` and `CG_WINDOW_TOKENS` are unset unless the case
//! sets one.
//!
//! What the roots trap:
//! - `single`: every row single-turn (the caveat); the with-arm holds more (`HIGHER`, the
//!   front-load note) and starts larger (`+` overhead).
//!   - `tokio`: `run1`, `run2`, `run10`, listed in string order (1, 10, 2) with different cells.
//!   - `okhttp`: with-runs of 2 and 3 turns (`2.5/…`); a Bash read in the without-arm.
//!   - `django`: two raced with-runs beside a clean one (`[2 raced runs excluded]`), a
//!     contaminated without-run (`[excluded]` on stderr); `raced` and `contaminated` keep them,
//!     and `racedtrue` (`CG_INCLUDE_RACED=true`, not `1`) prints what `single` prints.
//!   - `excalidraw`: 95 s and a million-token with-run (`1m 35s`, `M`), 119.6 s without (`1m
//!     60s`), a failed with-run, a `runX` directory and a `run3` file that are not runs.
//!   - `gin`: a with-arm only (incomplete in the first two tables); its explores' next actions put
//!     a different count in every sufficiency column (1, 2, 3, 4, 5).
//!   - `vscode` and `alamofire` are absent and print incomplete.
//! - `window`: `single` with a 1M window (the `% of window` column).
//! - `multi`: two-turn sessions; the with-arm holds less (`lower`) and starts smaller.
//! - `half`: base differences of -3 and -2, whose average -2.5 prints `-2` (`Math.round`).
//! - `missing`: a root that does not exist.

use std::path::Path;
use std::process::Command;

/// Phrases naming the original product; the port's name codegraphV. No printed data can hold the
/// name (the repo list is fixed and run directories are `run<N>`), so phrases map anywhere.
const LABELS: &[(&str, &str)] = &[
    ("got codegraph CLI output", "got codegraphV CLI output"),
    ("(WITH = codegraph responses", "(WITH = codegraphV responses"),
    ("with codegraph  ·  share-of-context", "with codegraphV  ·  share-of-context"),
    ("  ^ codegraph front-loads", "  ^ codegraphV front-loads"),
    ("FIXED overhead: codegraph's tool schema", "FIXED overhead: codegraphV's tool schema"),
    ("ever calls codegraph.", "ever calls codegraphV."),
    ("claim that codegraph wasted", "claim that codegraphV wasted"),
];

const ENV: [&str; 3] = ["CG_INCLUDE_RACED", "CG_INCLUDE_CONTAMINATED", "CG_WINDOW_TOKENS"];

fn mapped(golden: &str) -> String {
    LABELS
        .iter()
        .fold(golden.to_string(), |text, (from, to)| text.replace(from, to))
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
        .replace("\r\n", "\n")
}

fn first_difference(name: &str, stream: &str, got: &str, want: &str) -> Option<String> {
    if got == want {
        return None;
    }
    let at = got
        .lines()
        .zip(want.lines())
        .position(|(g, w)| g != w)
        .unwrap_or_else(|| got.lines().count().min(want.lines().count()));
    Some(format!(
        "{name} {stream}, line {}:\n  got:  {:?}\n  want: {:?}",
        at + 1,
        got.lines().nth(at).unwrap_or("<end>"),
        want.lines().nth(at).unwrap_or("<end>")
    ))
}

#[test]
fn every_case_prints_what_node_printed() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("parse_bench_readme");
    let cases = read(&dir, "cases.tsv");
    let mut failures = Vec::new();
    let mut ran = 0;
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, env, root] = fields[..] else {
            panic!("cases.tsv: {line:?}");
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
        command.arg("parse-bench-readme").arg(root).current_dir(&dir);
        for var in ENV {
            command.env_remove(var);
        }
        if env != "-" {
            let (key, value) = env.split_once('=').unwrap_or_else(|| panic!("cases.tsv env: {env:?}"));
            command.env(key, value);
        }
        let output = command.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let node_code: i32 = read(&dir, &format!("{name}.code")).trim().parse().unwrap();
        let want_code = if node_code == 0 { 0 } else { 2 };
        ran += 1;
        if output.status.code() != Some(want_code) {
            failures.push(format!(
                "{name}: exit {:?}, want {want_code}; stderr {stderr:?}",
                output.status.code()
            ));
            continue;
        }
        let want_out = mapped(&read(&dir, &format!("{name}.out")));
        let want_err = mapped(&read(&dir, &format!("{name}.err")));
        failures.extend(first_difference(name, "stdout", &stdout, &want_out));
        failures.extend(first_difference(name, "stderr", &stderr, &want_err));
    }
    assert!(ran > 0, "no cases in cases.tsv");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
