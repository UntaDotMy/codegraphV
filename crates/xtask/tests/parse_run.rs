//! `cargo xtask parse-run` end to end: every case in `fixtures/parse_run/cases.tsv` runs the built
//! binary and must print what Node printed for the former `scripts/agent-eval/parse-run.mjs` on the
//! same arguments (the `.out` goldens, Node's bytes), after the label map below.
//!
//! What each case traps:
//! - `basic`, `dupe`, `compact`, `micro`, `stitched` (seg1 + seg2), `alloc`, `alloc-v`, `nousage`,
//!   `meas`: the script's own self-test transcripts.
//! - `window`: `basic` with `CG_WINDOW_TOKENS` set.
//! - `suff`, `suff-brief`: every sufficiency bucket, an earlier explore's file, a named file,
//!   bookkeeping, a same-message read, an errored explore, a subagent, a query cut at 46.
//! - `rust`: the Rust renderer's sections (bold paths, `:a–b` lines), CRLF inside a body, a U+2028
//!   that JavaScript reads as a line start, `--answer` globs.
//! - `unicode`: UTF-16 cuts at 40/50/60 that split an emoji, first-seen family order before an
//!   eviction, an envelope sort tie, `toFixed` on an exact half (0.0625), 2500 ms.
//! - `cli`: CLI calls by both names, a cold-start "No such tool available", old tool names.
//! - `blocked`: only blocked CLI attempts.
//! - `nosub` (nosub1 + nosub2): two segments, the last result without a subtype.
//! - `junk`: partial and non-JSON lines, a blank line, bytes that are not UTF-8.
//! - `many`: fourteen returned files ("more files"), a file cited by a symbol alone.
//! - `noanswer`: sections but no answer text and one request (the fallback ratio).
//! - `lengths`: every gap under 80% tool result, so assistant blocks, string and text user content
//!   and string tool results all count, at a ratio one UTF-16 unit moves.
//! - `noresult`: a killed run (no result event). `empty`: a zero-byte segment.

use std::path::Path;
use std::process::Command;

/// The script's labels name the original product; the port's labels name codegraphV. Labels only:
/// tool names in a transcript print as they are.
const LABELS: &[(&str, &str)] = &[
    ("codegraph tools exposed:", "codegraphV tools exposed:"),
    (" codegraph CLI call", " codegraphV CLI call"),
    (" codegraph CLI attempt", " codegraphV CLI attempt"),
    // The occupancy row's label, padded to 18.
    ("    codegraph         ", "    codegraphV        "),
    ("no codegraph_explore responses", "no codegraphV_explore responses"),
    ("no answered codegraph_explore calls", "no answered codegraphV_explore calls"),
];

#[test]
fn every_case_prints_what_node_printed() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("parse_run");
    let cases = std::fs::read_to_string(dir.join("cases.tsv")).unwrap();
    let mut failures = Vec::new();
    let mut ran = 0;
    for line in cases.lines().map(|l| l.trim_end_matches('\r')) {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.splitn(3, '\t').collect();
        let [name, window, args] = fields[..] else {
            panic!("cases.tsv: {line:?}");
        };
        let mut command = Command::new(env!("CARGO_BIN_EXE_xtask"));
        command
            .arg("parse-run")
            .args(args.split(' '))
            .current_dir(&dir)
            .env_remove("CG_WINDOW_TOKENS");
        if window != "-" {
            command.env("CG_WINDOW_TOKENS", window);
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let got = String::from_utf8(output.stdout).unwrap();
        let golden = std::fs::read_to_string(dir.join(format!("{name}.out")))
            .unwrap_or_else(|e| panic!("{name}.out: {e}"))
            .replace("\r\n", "\n");
        let want = LABELS
            .iter()
            .fold(golden, |text, (from, to)| text.replace(from, to));
        ran += 1;
        if got != want {
            let at = got
                .lines()
                .zip(want.lines())
                .position(|(g, w)| g != w)
                .unwrap_or_else(|| got.lines().count().min(want.lines().count()));
            failures.push(format!(
                "{name}, line {}:\n  got:  {:?}\n  want: {:?}",
                at + 1,
                got.lines().nth(at).unwrap_or("<end>"),
                want.lines().nth(at).unwrap_or("<end>")
            ));
        }
    }
    assert!(ran > 0, "no cases in cases.tsv");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
