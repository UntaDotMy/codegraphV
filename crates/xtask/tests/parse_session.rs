//! `cargo xtask parse-session` end to end: each case in `fixtures/parse_session/` is one project's
//! log folder. The test lays it out under a temporary home at the folder Claude Code would use for
//! a temporary project, sets the files' times from `mtimes.tsv`, runs the built binary on the
//! project and compares with what Node printed for the former
//! `scripts/agent-eval/parse-session.mjs` on the same layout (`<case>.out`, Node's bytes), after
//! the label map below.
//!
//! What each case traps:
//! - `newest`: the newer of two sessions; a file that is not `.jsonl` is ignored.
//! - `tie`: two sessions with the same time keep byte order.
//! - `subs`: subagent transcripts in byte order (`B` before `a`), stitched to the Task that spawned
//!   them by `toolUseId` (the main explore's next action is that subagent's first call); a
//!   missing, an empty, an unreadable and a numeric id; a meta file with no transcript; an older
//!   session's subagents left unread; Grep plus Bash in the verdict.
//! - `one`: exactly one subagent transcript (the singular label), without a meta file.
//! - `dupe`: a message repeated across lines counts each time in the tokens.
//! - `none`: no tool calls and no usage; falsy and non-JSON lines.
//! - `junk`: partial lines and bytes that are not UTF-8.
//! - `errored`: an errored explore is not collected; both tool names count as explore.
//!
//! `errors.tsv` holds Node's exit code and message (before the path) for a project without a log
//! folder (`nolog`) and for a log folder without a session (`nosession`).

use std::path::{Path, PathBuf};
use std::process::Command;

/// The script's labels name the original product; the port's name codegraphV. Labels only.
const LABELS: &[(&str, &str)] = &[
    ("VERDICT: codegraph_explore used", "VERDICT: codegraphV_explore used"),
    ("no codegraph_explore responses", "no codegraphV_explore responses"),
    ("no answered codegraph_explore calls", "no answered codegraphV_explore calls"),
];

/// The folder name Claude Code stores a project's logs under (see `escape_project_path`).
fn escaped(project: &Path) -> String {
    let real = std::fs::canonicalize(project).unwrap().to_string_lossy().into_owned();
    let real = real.strip_prefix(r"\\?\").map_or(real.clone(), str::to_string);
    real.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else if entry.file_name() != "mtimes.tsv" {
            std::fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// A temporary home with `case` laid out as the log folder of a temporary project.
fn lay_out(case: &Path) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let logs = tmp.path().join("home").join(".claude").join("projects").join(escaped(&project));
    copy_dir(case, &logs);
    if let Ok(times) = std::fs::read_to_string(case.join("mtimes.tsv")) {
        for line in times.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()) {
            let (rel, secs) = line.split_once('\t').unwrap();
            let file = std::fs::File::options().write(true).open(logs.join(rel)).unwrap();
            file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs.parse().unwrap()))
                .unwrap();
        }
    }
    (tmp, project)
}

fn run(tmp: &Path, project: &Path) -> std::process::Output {
    let home = tmp.join("home");
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("parse-session")
        .arg(project)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .output()
        .unwrap()
}

#[test]
fn every_case_prints_what_node_printed() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("parse_session");
    let mut cases: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    cases.sort();
    let mut failures = Vec::new();
    for case in &cases {
        let name = case.file_name().unwrap().to_string_lossy().into_owned();
        let (tmp, project) = lay_out(case);
        let output = run(tmp.path(), &project);
        assert!(output.status.success(), "{name}: {}", String::from_utf8_lossy(&output.stderr));
        let got = String::from_utf8(output.stdout).unwrap();
        let golden = std::fs::read_to_string(dir.join(format!("{name}.out")))
            .unwrap_or_else(|e| panic!("{name}.out: {e}"))
            .replace("\r\n", "\n");
        let want = LABELS.iter().fold(golden, |text, (from, to)| text.replace(from, to));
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
    assert!(cases.len() >= 8, "cases: {cases:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Node's exit code and message prefix for `case`, from `errors.tsv`.
fn node_error(case: &str) -> (i32, String) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parse_session/errors.tsv");
    let text = std::fs::read_to_string(path).unwrap();
    let line = text
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .find(|l| l.starts_with(&format!("{case}\t")))
        .unwrap_or_else(|| panic!("errors.tsv: no {case}"));
    let fields: Vec<&str> = line.splitn(3, '\t').collect();
    (fields[1].parse().unwrap(), fields[2].to_string())
}

#[test]
fn a_project_without_logs_exits_1_with_the_scripts_message() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let output = run(tmp.path(), &project);
    let (code, message) = node_error("nolog");
    assert_eq!(output.status.code(), Some(code));
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(err.starts_with(&format!("{message} ")), "{err}");
    assert!(err.trim_end().ends_with(&escaped(&project)), "{err}");
}

#[test]
fn a_log_folder_without_sessions_exits_1_with_the_scripts_message() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let logs = tmp.path().join("home").join(".claude").join("projects").join(escaped(&project));
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("notes.txt"), "x").unwrap();
    let output = run(tmp.path(), &project);
    let (code, message) = node_error("nosession");
    assert_eq!(output.status.code(), Some(code));
    let err = String::from_utf8(output.stderr).unwrap();
    assert!(err.starts_with(&format!("{message} ")), "{err}");
}
