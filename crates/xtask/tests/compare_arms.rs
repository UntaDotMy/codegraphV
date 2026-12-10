//! `cargo xtask compare-arms` end to end: every case in `fixtures/compare_arms/cases.tsv` runs the
//! built binary in that folder and must print what Node printed for the former
//! `scripts/agent-eval/compare-arms.mjs` on the same arguments: `<case>.out` (stdout), `<case>.err`
//! (stderr) and `<case>.code` (exit status), Node's bytes, after the label map below. Where Node
//! exits 1 (no arm has a run log), the port exits 2 and prefixes its message with `error: `.
//!
//! What the `ab/` runs trap:
//! - `new`: numbered runs 1, 2 and 10 are all found (no printed figure depends on their order),
//!   and `run-new-02.jsonl` names run 2 and reads `run-new-2.jsonl`, as the script does.
//! - `solo`: a session (`run-solo.jsonl` + `.t2` + `.t02`) that wins over `run-solo-1.jsonl`; `t2`
//!   and `t02` tie on `Number()`, so directory order picks the last segment and the final context
//!   (Node's is byte order: `t2` is last).
//! - `seg`: `.t2` and `.t10`, which byte order puts the other way round: segments are in turn
//!   (number) order, so `t10`'s context is the final one.
//! - `a.b+c`: a label with regex metacharacters beside a decoy (`run-aXbbc-1`); a contaminated and
//!   raced run.
//! - `codegraph-x`: a label holding the product name (printed as given); a killed run and a
//!   session whose first segment failed.
//! - `tools`: ToolSearch (not a tool call), Glob (a grep), the codegraphV tool and another MCP
//!   tool; durations 1.2 s and 1.4 s (one number), tool calls 2 and 1 (`2 [1–2]`).
//! - `empty`: no logs, a warning on stderr. `allempty`: no arm has logs.

use std::path::Path;
use std::process::Command;

/// Line prefixes and suffixes whose labels name the original product; the port's name codegraphV.
/// Row labels are padded to 36, so a mapped label keeps the row's width.
fn labels() -> Vec<(String, String)> {
    let row = |label: &str| format!("  {label:<36}");
    vec![
        (row("  codegraph calls"), row("  codegraphV calls")),
        (row("  codegraph residual (tok)"), row("  codegraphV residual (tok)")),
        (
            "  contamination — the CLI must never be how codegraph is reached".into(),
            "  contamination — the CLI must never be how codegraphV is reached".into(),
        ),
        (
            "     (a without-arm was not without codegraph; a with-arm has bytes attributed to Bash, not codegraph)".into(),
            "     (a without-arm was not without codegraphV; a with-arm has bytes attributed to Bash, not codegraphV)".into(),
        ),
        (
            "    occupancy  compare each arm's RETRIEVAL residual (codegraph in a with-arm,".into(),
            "    occupancy  compare each arm's RETRIEVAL residual (codegraphV in a with-arm,".into(),
        ),
        (
            "               question; never quote it as \"codegraph wastes N% of what it returns.\"".into(),
            "               question; never quote it as \"codegraphV wastes N% of what it returns.\"".into(),
        ),
    ]
}

/// The contamination verdict names the arms first, so it maps by suffix.
const VERDICT: (&str, &str) = (
    " reached codegraph through Bash — those runs are CONTAMINATED",
    " reached codegraphV through Bash — those runs are CONTAMINATED",
);

fn mapped(golden: &str) -> String {
    let labels = labels();
    golden
        .split('\n')
        .map(|line| {
            if let Some((from, to)) = labels.iter().find(|(from, _)| line.starts_with(from.as_str())) {
                return format!("{to}{}", &line[from.len()..]);
            }
            match line.strip_suffix(VERDICT.0) {
                Some(arms) if line.starts_with("  !! ") => format!("{arms}{}", VERDICT.1),
                _ => line.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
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
        .join("compare_arms");
    let cases = read(&dir, "cases.tsv");
    let mut failures = Vec::new();
    let mut ran = 0;
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let (name, args) = line.split_once('\t').unwrap_or_else(|| panic!("cases.tsv: {line:?}"));
        let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("compare-arms")
            .args(args.split(' '))
            .current_dir(&dir)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let node_code: i32 = read(&dir, &format!("{name}.code")).trim().parse().unwrap();
        let (want_code, want_err) = match node_code {
            0 => (0, mapped(&read(&dir, &format!("{name}.err")))),
            _ => (2, format!("error: {}", read(&dir, &format!("{name}.err")))),
        };
        ran += 1;
        if output.status.code() != Some(want_code) {
            failures.push(format!("{name}: exit {:?}, want {want_code}; stderr {stderr:?}", output.status.code()));
            continue;
        }
        failures.extend(first_difference(name, "stdout", &stdout, &mapped(&read(&dir, &format!("{name}.out")))));
        failures.extend(first_difference(name, "stderr", &stderr, &want_err));
    }
    assert!(ran > 0, "no cases in cases.tsv");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
