//! `cargo xtask sync-equivalence BASE HEAD`: a one-file sync must leave the same graph on two
//! builds; the sync-equivalence workflow's gate. Ported from the former
//! `scripts/bench/sync_equivalence.py`.
//!
//! For every repository of `queries.json` (or `--repos`, `name[@rev]`), each build indexes a
//! fresh copy, then appends a comment to one file and syncs, `--rounds` times. Every sync must
//! rerun synthesis (with `CODEGRAPHV_SYNTH_TIMINGS` set it prints `synthesis passes on N
//! threads`), and the two final databases must hold the same nodes, edges, unresolved references
//! and synthesis inputs. Reported, not judged: each sync's wall time and the part no
//! `[phase-timing]` line accounts for, the peak RSS and, on Linux, the kernel's peak (`VmHWM`)
//! and the sampled peaks of anonymous and file-backed memory, plus each build's phase lines from
//! its last sync. Exit 0 when every repository is IDENTICAL, or EXPECTED: a change that means to
//! alter the graph declares each row it adds or drops in [`EXPECTED_FILE`] ([`judge`]); the file
//! counts only when the change edits it (`--expect-base`, [`expectations`]).

use crate::compare_index::{self, DiffRow};
use crate::corpus::{self, Source};
use crate::measure::{measure, measure_main_with, TIMEOUT};
use crate::verify_identical::{parse_target, source_for};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The file each repository's sync edits: one whose edit reruns synthesis.
pub const EDIT_FILES: [(&str, &str); 3] = [
    ("serde_json", "src/de.rs"),
    ("tokio", "src/sync/mutex.rs"),
    ("codegraph", "crates/codegraph-types/src/kinds.rs"),
];

/// The `/proc/<pid>/status` fields sampled, in report order.
pub const MEMORY_FIELDS: [&str; 3] = ["VmHWM", "RssAnon", "RssFile"];

/// Synthesized edges by the pass that made them.
const SYNTHESIZED_BY: &str = "SELECT CASE WHEN json_valid(metadata) THEN json_extract(metadata, '$.synthesizedBy') END AS by, \
     count(*) FROM edges WHERE by IS NOT NULL GROUP BY by";

/// Distinct rows listed each way per table when the graphs differ.
const SHOW: usize = 5;

/// Lines of declared or undeclared rows a repository writes to the step summary; the log has all.
const SUMMARY_NOTES: usize = 200;

/// Undeclared rows of one table and sign that are listed; more of them go by a digest of them all.
const LISTED: usize = 200;

/// Where a change declares the graph differences it intends, relative to the repository root, blank and `#` lines aside:
/// `<repo> <table> <-|+> <row as the report prints it>`, or `<repo> <table> <-|+> <count> rows sha256:<digest>` for all the others of that table and sign.
pub const EXPECTED_FILE: &str = "scripts/bench/sync-equivalence-expected.txt";

/// One declared difference: repository, table, sign and row.
pub type Declared = (String, String, char, String);

pub struct Options {
    pub base: PathBuf,
    pub head: PathBuf,
    pub queries: PathBuf,
    pub repos: Vec<String>,
    pub rounds: usize,
    pub work: PathBuf,
    pub summary: Option<PathBuf>,
    pub repo_root: PathBuf,
    /// The base revision's copy of [`EXPECTED_FILE`] (it may not exist). Without it nothing is
    /// declared.
    pub expect_base: Option<PathBuf>,
}

/// The rows of an [`EXPECTED_FILE`] text. A line that is not a row of a known repository and
/// table is an error. @param text: the file's text.
pub fn parse_expected(text: &str) -> Result<Vec<Declared>, String> {
    let tables: Vec<&str> =
        compare_index::TABLES.iter().map(|(t, _)| *t).chain(["synthesis_inputs"]).collect();
    let mut out = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line).trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |why: &str| format!("{EXPECTED_FILE}:{}: {why}: {line}", i + 1);
        let mut parts = line.splitn(4, ' ');
        let (Some(repo), Some(table), Some(sign), Some(row)) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(bad("not `<repo> <table> <-|+> <row>`"));
        };
        if !EDIT_FILES.iter().any(|(r, _)| *r == repo) {
            return Err(bad("unknown repository"));
        }
        if !tables.contains(&table) {
            return Err(bad("unknown table"));
        }
        let sign = match sign {
            "-" => '-',
            "+" => '+',
            _ => return Err(bad("the sign is - or +")),
        };
        let row = row.trim();
        if !(row.starts_with('(') && row.ends_with(')') || is_digest(row)) {
            return Err(bad("a row is written as the report prints it, in parentheses, or as `<count> rows sha256:<digest>`"));
        }
        out.push((repo.to_string(), table.to_string(), sign, row.to_string()));
    }
    Ok(out)
}

/// Whether a declared row stands for many: `<count> rows sha256:<digest>`. @param row: the row.
fn is_digest(row: &str) -> bool {
    let Some((count, digest)) = row.split_once(" rows sha256:") else { return false };
    count.parse::<usize>().is_ok() && digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// What stands for all of `rows`, which are in order. @param rows: the rows, each with how often it is there.
fn digest(rows: &[(&str, usize)]) -> String {
    let mut hash = Sha256::new();
    for (row, count) in rows {
        hash.update(format!("{count} {row}\n"));
    }
    let sum: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{} rows sha256:{sum}", rows.iter().map(|(_, count)| count).sum::<usize>())
}

/// The differences the change declares: the head's `expected` when it differs from the base's
/// copy. A file the change leaves as it found it declares nothing, so rows a merged change left
/// behind never excuse a later one; without `base`, nothing is declared either.
pub fn expectations(expected: &Path, base: Option<&Path>) -> Result<Vec<Declared>, String> {
    let read = |p: &Path| -> Result<Option<Vec<u8>>, String> {
        match std::fs::read(p) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    };
    let Some(base) = base else { return Ok(Vec::new()) };
    let Some(head) = read(expected)? else { return Ok(Vec::new()) };
    if read(base)?.as_deref() == Some(head.as_slice()) {
        return Ok(Vec::new());
    }
    let text = String::from_utf8(head).map_err(|_| format!("{}: not UTF-8", expected.display()))?;
    parse_expected(&text)
}

/// `repo`'s `diff` against the rows `declared` for it, counted: the rows it holds beyond what is declared, as declaration lines ready to paste, and the declared rows it lacks. Both empty: the difference is exactly the declared one.
/// @param repo: the repository; @param diff: the differences of its graphs; @param declared: every declared row.
pub fn judge(repo: &str, diff: &[DiffRow], declared: &[Declared]) -> (Vec<String>, Vec<String>) {
    type Rows<'a> = BTreeMap<&'a str, usize>;
    let mut groups: BTreeMap<(&str, char), (Rows, Rows)> = BTreeMap::new();
    for d in diff {
        *groups.entry((&d.table, d.sign)).or_default().0.entry(&d.row).or_default() += d.count;
    }
    for (_, table, sign, row) in declared.iter().filter(|d| d.0 == repo) {
        *groups.entry((table, *sign)).or_default().1.entry(row).or_default() += 1;
    }
    let (mut undeclared, mut absent) = (Vec::new(), Vec::new());
    for ((table, sign), (have, mut want)) in groups {
        // @param from: rows; @param less: the rows to take away from them.
        let beyond = |from: &Rows<'_>, less: &Rows<'_>| from.iter().map(|(row, n)| ((*row).to_string(), n.saturating_sub(less.get(row).copied().unwrap_or(0)))).filter(|(_, n)| *n > 0).collect::<Vec<_>>();
        let mut left = beyond(&have, &want);
        let sum = digest(&left.iter().map(|(row, n)| (row.as_str(), *n)).collect::<Vec<_>>());
        if want.remove(sum.as_str()).is_some() {
            left.clear();
        }
        if left.iter().map(|(_, n)| n).sum::<usize>() > LISTED {
            left = vec![(sum, 1)];
        }
        // @param rows: rows and how often each is there.
        let lines = |rows: Vec<(String, usize)>| rows.into_iter().flat_map(|(row, n)| std::iter::repeat_n(format!("{repo} {table} {sign} {row}"), n)).collect::<Vec<_>>();
        undeclared.extend(lines(left));
        absent.extend(lines(beyond(&want, &have)));
    }
    (undeclared, absent)
}

/// Every row the two databases do not share, in the compared tables and the synthesis inputs.
fn differences(base: &Path, head: &Path) -> Result<Vec<DiffRow>, String> {
    let mut tables = compare_index::TABLES.to_vec();
    tables.push(("synthesis_inputs", "file_path"));
    compare_index::diff_tables(base, head, &tables)
}

/// One measured sync.
pub struct SyncRun {
    pub code: i32,
    pub wall_ms: f64,
    pub peak_rss_mb: f64,
    /// The thread count of every synthesis run the sync reported: none if it reran nothing.
    pub threads: Vec<u32>,
    /// The sampled peak of each of [`MEMORY_FIELDS`], in MB; empty off Linux.
    pub memory: BTreeMap<&'static str, f64>,
    pub phases: Vec<String>,
}

impl SyncRun {
    /// Wall time no top-level phase line accounts for.
    pub fn untimed_ms(&self) -> f64 {
        self.wall_ms - top_level_ms(&self.phases) as f64
    }
}

/// The thread count of every synthesis pass run a sync's stderr reports.
pub fn pass_threads(stderr: &str) -> Vec<u32> {
    let line = regex::Regex::new(r"synthesis passes on (\d+) threads").expect("valid pattern");
    line.captures_iter(stderr).filter_map(|c| c[1].parse().ok()).collect()
}

/// The `[phase-timing]` lines of a stderr, in order.
pub fn phase_lines(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter(|line| line.starts_with("[phase-timing]"))
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect()
}

/// The time the unindented phase lines account for (an indented line is part of one).
pub fn top_level_ms(lines: &[String]) -> u64 {
    let top = regex::Regex::new(r"^\[phase-timing\] (\S[^:]*): (\d+)ms").expect("valid pattern");
    lines
        .iter()
        .filter_map(|line| top.captures(line).and_then(|c| c[2].parse::<u64>().ok()))
        .sum()
}

/// [`MEMORY_FIELDS`] from a `/proc/<pid>/status` text, in MB.
pub fn proc_status_mb(text: &str) -> BTreeMap<&'static str, f64> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let Some((key, rest)) = line.split_once(':') else { continue };
        let Some(field) = MEMORY_FIELDS.iter().find(|f| **f == key).copied() else { continue };
        if let Some(kb) = rest.split_whitespace().next().and_then(|n| n.parse::<f64>().ok()) {
            out.insert(field, kb / 1024.0);
        }
    }
    out
}

/// Samples a process's `/proc/<pid>/status` every 10 ms while it lives, keeping each field's
/// peak (Linux only; elsewhere it records nothing).
struct ProcPeaks {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<BTreeMap<&'static str, f64>>>,
}

impl ProcPeaks {
    fn new() -> Self {
        ProcPeaks { stop: Default::default(), thread: None }
    }

    fn start(&mut self, pid: u32) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let stop = self.stop.clone();
        self.thread = Some(std::thread::spawn(move || {
            let path = format!("/proc/{pid}/status");
            let mut peaks: BTreeMap<&'static str, f64> = BTreeMap::new();
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let Ok(text) = std::fs::read_to_string(&path) else { break };
                for (key, mb) in proc_status_mb(&text) {
                    let peak = peaks.entry(key).or_insert(0.0);
                    *peak = peak.max(mb);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            peaks
        }));
    }

    fn finish(mut self) -> BTreeMap<&'static str, f64> {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.thread.take().and_then(|t| t.join().ok()).unwrap_or_default()
    }
}

fn sync(binary: &Path, repo: &Path) -> Result<SyncRun, String> {
    let mut peaks = ProcPeaks::new();
    let env = [("CODEGRAPHV_SYNTH_TIMINGS".to_string(), "1".to_string())];
    let run = measure_main_with(binary, &["sync", "."], repo, &env, TIMEOUT, &mut |pid| peaks.start(pid));
    let memory = peaks.finish();
    let run = run.map_err(|e| format!("sync {}: {e}", repo.display()))?;
    Ok(SyncRun {
        code: run.code,
        wall_ms: run.wall_ms,
        peak_rss_mb: run.main.peak_ws_mb,
        threads: pass_threads(&run.stderr),
        memory,
        phases: phase_lines(&run.stderr),
    })
}

/// The synthesized edges of `db`, by the pass that made them.
pub fn synthesized_by(db: &Path) -> Result<BTreeMap<String, i64>, String> {
    let fail = |e: rusqlite::Error| format!("{}: {e}", db.display());
    let connection =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(fail)?;
    let mut statement = connection.prepare(SYNTHESIZED_BY).map_err(fail)?;
    let rows = statement
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .map_err(fail)?;
    rows.collect::<Result<_, _>>().map_err(fail)
}

/// Same nodes, edges, unresolved references and synthesis inputs? With a report line per table.
pub fn compare(base: &Path, head: &Path, show: usize) -> Result<(bool, String), String> {
    let mut tables = compare_index::TABLES.to_vec();
    tables.push(("synthesis_inputs", "file_path"));
    let (text, same) = compare_index::report_tables(base, head, show, &tables)?;
    Ok((same, text))
}

/// Index a fresh copy, then edit and sync `rounds` times: the database and the syncs, plus errors.
fn run_arm(binary: &Path, source: &Source, repo_root: &Path, dest: &Path, edit: &str, rounds: usize) -> Result<(PathBuf, Vec<SyncRun>, Vec<String>), String> {
    corpus::prepare(source, repo_root, dest).map_err(|e| format!("copy to {}: {e}", dest.display()))?;
    let db = dest.join(".codegraphV").join("codegraph.db");
    let init = measure(binary, &["init", "."], dest, TIMEOUT).map_err(|e| format!("init {}: {e}", dest.display()))?;
    if init.code != 0 {
        return Ok((db, Vec::new(), vec![format!("init exited {}", init.code)]));
    }
    let target = dest.join(edit);
    if !target.is_file() {
        return Ok((db, Vec::new(), vec![format!("missing edit file {edit}")]));
    }
    let (mut syncs, mut errors) = (Vec::new(), Vec::new());
    for n in 0..rounds {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&target)
            .map_err(|e| format!("edit {}: {e}", target.display()))?;
        file.write_all(format!("\n// sync-equivalence round {n}\n").as_bytes())
            .map_err(|e| format!("edit {}: {e}", target.display()))?;
        drop(file);
        let s = sync(binary, dest)?;
        if s.code != 0 {
            errors.push(format!("sync {n} exited {}", s.code));
        }
        if s.threads.is_empty() {
            errors.push(format!("sync {n} did not rerun synthesis"));
        }
        syncs.push(s);
    }
    Ok((db, syncs, errors))
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n == 0 {
        0.0
    } else if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

/// The report row of one build's syncs.
fn row(name: &str, arm: &str, syncs: &[SyncRun], by: &BTreeMap<String, i64>) -> String {
    let go: i64 = by.iter().filter(|(k, _)| k.starts_with("go-")).map(|(_, n)| n).sum();
    let mut threads: Vec<u32> = syncs.iter().flat_map(|s| s.threads.iter().copied()).collect();
    threads.sort_unstable();
    threads.dedup();
    let peaks: Vec<String> = MEMORY_FIELDS
        .iter()
        .map(|k| {
            let seen: Vec<f64> = syncs.iter().filter_map(|s| s.memory.get(k).copied()).collect();
            if seen.is_empty() { "n/a".to_string() } else { format!("{:.0}", seen.iter().copied().fold(f64::MIN, f64::max)) }
        })
        .collect();
    let peak_rss = syncs.iter().map(|s| s.peak_rss_mb).fold(0.0, f64::max);
    let threads: Vec<String> = threads.iter().map(u32::to_string).collect();
    format!(
        "| {name} | {arm} | {:.0} | {:.0} | {peak_rss:.0} | {} | [{}] | {} ({go}) |",
        median(syncs.iter().map(|s| s.wall_ms).collect()),
        median(syncs.iter().map(SyncRun::untimed_ms).collect()),
        peaks.join(" | "),
        threads.join(", "),
        by.values().sum::<i64>(),
    )
}

/// Runs every repository on both builds; the exit code (1 when any failed or differs).
/// @param options: the builds, the repositories, the rounds and the declared rows.
pub fn run(options: &Options) -> Result<i32, String> {
    for bin in [&options.base, &options.head] {
        if !bin.is_file() {
            return Err(format!("missing binary {}", bin.display()));
        }
    }
    let repos = crate::bench::load(&options.queries)?;
    let targets: Vec<String> = if options.repos.is_empty() {
        repos.iter().map(|r| r.name.clone()).collect()
    } else {
        options.repos.clone()
    };
    let planned = targets
        .iter()
        .map(|target| {
            let (name, rev) = parse_target(target);
            let spec = repos
                .iter()
                .find(|r| r.name == name)
                .ok_or_else(|| format!("{name}: not a repository of {}", options.queries.display()))?;
            let edit = EDIT_FILES
                .iter()
                .find(|(repo, _)| *repo == name)
                .map(|(_, file)| *file)
                .ok_or_else(|| format!("{name}: no edit file for this repository"))?;
            Ok((name.to_string(), source_for(&spec.source, rev), edit))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let declared = expectations(&options.repo_root.join(EXPECTED_FILE), options.expect_base.as_deref())?;
    let mut report = vec![
        "## Sync equivalence".to_string(),
        String::new(),
        "| repo | build | sync wall ms (median) | untimed ms (median) | peak RSS MB (max) \
         | VmHWM MB | peak RssAnon MB | peak RssFile MB | pass threads | synthesized edges (go-*) |"
            .to_string(),
        "|---|---|---|---|---|---|---|---|---|---|".to_string(),
    ];
    let (mut verdicts, mut phases, mut failed) = (Vec::new(), Vec::new(), 0);
    for (name, source, edit) in planned {
        let mut arms = Vec::new();
        for (arm, binary) in [("base", &options.base), ("head", &options.head)] {
            let dest = options.work.join(format!("{name}-{arm}"));
            let (db, syncs, errors) = run_arm(binary, &source, &options.repo_root, &dest, edit, options.rounds)?;
            for e in &errors {
                println!("{name} {arm}: {e}");
            }
            if !syncs.is_empty() {
                let by = if db.is_file() { synthesized_by(&db)? } else { BTreeMap::new() };
                let line = row(&name, arm, &syncs, &by);
                println!("{line}");
                report.push(line);
                let last = &syncs[syncs.len() - 1].phases;
                println!("{}", last.join("\n"));
                phases.push(format!("#### {name} {arm}: phases of the last sync"));
                phases.push(String::new());
                phases.push("```".to_string());
                phases.extend(last.iter().cloned());
                phases.push("```".to_string());
                phases.push(String::new());
            }
            arms.push((arm, dest, db, errors));
        }
        if arms.iter().any(|(_, _, _, errors)| !errors.is_empty()) {
            failed += 1;
            verdicts.push(format!("### {name}: FAILED"));
            verdicts.push(String::new());
            for (arm, _, _, errors) in &arms {
                verdicts.extend(errors.iter().map(|e| format!("- {arm}: {e}")));
            }
            verdicts.push(String::new());
        } else {
            let (same, text) = compare(&arms[0].2, &arms[1].2, SHOW)?;
            let declared_here: Vec<String> = declared
                .iter()
                .filter(|d| d.0 == name)
                .map(|(r, table, sign, row)| format!("{r} {table} {sign} {row}"))
                .collect();
            let (pass, verdict, mut notes) = if same && declared_here.is_empty() {
                (true, "IDENTICAL", Vec::new())
            } else {
                let diff = if same { Vec::new() } else { differences(&arms[0].2, &arms[1].2)? };
                let (undeclared, absent) = judge(&name, &diff, &declared);
                let mut notes = Vec::new();
                if !undeclared.is_empty() {
                    notes.push(format!(
                        "Undeclared differences ({} lines; to accept them, add these to {EXPECTED_FILE}):",
                        undeclared.len()
                    ));
                    notes.extend(undeclared.iter().cloned());
                }
                if !absent.is_empty() {
                    notes.push(format!("Declared in {EXPECTED_FILE} but not in the diff ({} lines):", absent.len()));
                    notes.extend(absent.iter().cloned());
                }
                let pass = notes.is_empty();
                if pass {
                    notes.push(format!("Every difference is declared in {EXPECTED_FILE} ({} lines):", declared_here.len()));
                    notes.extend(declared_here.iter().cloned());
                }
                (pass, if pass { "EXPECTED" } else { "DIFFERENT" }, notes)
            };
            if !notes.is_empty() {
                notes.insert(0, String::new());
            }
            // The table counts, then the notes, then this verdict: the comparison's own last line
            // (IDENTICAL or DIFFERENT) gives way to it.
            let counts = text
                .strip_suffix("IDENTICAL\n")
                .or_else(|| text.strip_suffix("DIFFERENT\n"))
                .unwrap_or(&text);
            println!("{name}: {verdict}");
            print!("{counts}");
            for note in &notes {
                println!("{note}");
            }
            println!("{verdict}");
            failed += usize::from(!pass);
            verdicts.push(format!("### {name}: {verdict}"));
            verdicts.push(String::new());
            verdicts.push("```".to_string());
            verdicts.extend(counts.lines().map(String::from));
            // Every row is in the job's log; the step summary has a size limit.
            let shown = notes.len().min(SUMMARY_NOTES);
            verdicts.extend(notes[..shown].iter().cloned());
            if notes.len() > shown {
                verdicts.push(format!("… and {} more lines: see the job's log", notes.len() - shown));
            }
            verdicts.push(verdict.to_string());
            verdicts.push("```".to_string());
            verdicts.push(String::new());
        }
        for (_, dest, _, _) in &arms {
            let _ = std::fs::remove_dir_all(dest);
        }
    }
    report.push(String::new());
    report.push(
        "Wall time and memory come from a shared CI runner: information, not a gate. RssAnon and \
         RssFile are separate sampled peaks: their sum can exceed VmHWM."
            .to_string(),
    );
    report.push(String::new());
    report.extend(verdicts);
    report.extend(phases);
    if let Some(summary) = &options.summary {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(summary)
            .map_err(|e| format!("{}: {e}", summary.display()))?;
        writeln!(file, "{}", report.join("\n")).map_err(|e| format!("{}: {e}", summary.display()))?;
    }
    Ok(if failed > 0 { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = include_str!("../../codegraph-db/src/schema.sql");

    fn make_db(path: &Path, edges: &[(&str, &str, &str, Option<&str>)], inputs: &[&str]) {
        let connection = rusqlite::Connection::open(path).unwrap();
        // Edges without their nodes, as the former Python control built them: its sqlite3 left
        // foreign keys off, and the bundled SQLite turns them on.
        connection.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
        connection.execute_batch(SCHEMA).unwrap();
        for (source, target, kind, metadata) in edges {
            connection
                .execute(
                    "INSERT INTO edges (source, target, kind, metadata) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![source, target, kind, metadata],
                )
                .unwrap();
        }
        for input in inputs {
            connection.execute("INSERT INTO synthesis_inputs (file_path) VALUES (?1)", [input]).unwrap();
        }
    }

    const EDGES: [(&str, &str, &str, Option<&str>); 2] =
        [("a", "b", "calls", None), ("a", "c", "calls", Some(r#"{"synthesizedBy":"go-implements"}"#))];
    const INPUTS: [&str; 1] = ["src/a.go"];

    fn pair(head_edges: &[(&str, &str, &str, Option<&str>)], head_inputs: &[&str]) -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let (base, head) = (dir.path().join("base.db"), dir.path().join("head.db"));
        make_db(&base, &EDGES, &INPUTS);
        make_db(&head, head_edges, head_inputs);
        (dir, base, head)
    }

    #[test]
    fn identical_databases_pass() {
        let (_dir, base, head) = pair(&EDGES, &INPUTS);
        assert!(compare(&base, &head, SHOW).unwrap().0);
    }

    #[test]
    fn one_missing_synthesized_edge_fails() {
        let (_dir, base, head) = pair(&EDGES[..1], &INPUTS);
        let (same, text) = compare(&base, &head, SHOW).unwrap();
        assert!(!same);
        assert!(text.contains("edges: base 2, new 1, missing 1, extra 0"), "{text}");
    }

    #[test]
    fn one_extra_synthesis_input_fails() {
        let (_dir, base, head) = pair(&EDGES, &["src/a.go", "src/b.go"]);
        let (same, text) = compare(&base, &head, SHOW).unwrap();
        assert!(!same);
        assert!(text.contains("synthesis_inputs: base 1, new 2, missing 0, extra 1"), "{text}");
    }

    fn diff_row(table: &str, sign: char, row: &str, count: usize) -> DiffRow {
        DiffRow { table: table.into(), sign, row: row.into(), count }
    }

    fn declared(lines: &str) -> Vec<Declared> {
        parse_expected(lines).unwrap()
    }

    #[test]
    fn the_diff_holds_every_row_each_way_unshown_ones_too() {
        let many: Vec<(String, String)> = (0..7).map(|i| ("a".to_string(), format!("t{i}"))).collect();
        let edges: Vec<(&str, &str, &str, Option<&str>)> =
            many.iter().map(|(s, t)| (s.as_str(), t.as_str(), "calls", None)).collect();
        let (_dir, base, head) = pair(&edges, &["src/a.go", "src/b.go"]);
        let diff = differences(&base, &head).unwrap();
        let added: Vec<&DiffRow> = diff.iter().filter(|d| d.table == "edges" && d.sign == '+').collect();
        assert_eq!(added.len(), 7, "{diff:?}");
        assert!(diff.iter().any(|d| d.table == "edges" && d.sign == '-' && d.row.starts_with(r#"('a', 'c', 'calls', '{"synthesizedBy":"go-implements"}', None, None, "#)), "{diff:?}");
        assert!(diff.contains(&diff_row("synthesis_inputs", '+', "('src/b.go')", 1)), "{diff:?}");
    }

    #[test]
    fn a_difference_declared_row_for_row_passes() {
        let (_dir, base, head) = pair(&EDGES[..1], &["src/a.go", "src/b.go"]);
        let diff = differences(&base, &head).unwrap();
        let lines: Vec<String> = diff.iter().map(|d| format!("tokio {} {} {}", d.table, d.sign, d.row)).collect();
        let (undeclared, absent) = judge("tokio", &diff, &declared(&lines.join("\n")));
        assert_eq!((undeclared, absent), (Vec::<String>::new(), Vec::<String>::new()));
    }

    #[test]
    fn an_undeclared_row_fails_and_is_printed_ready_to_paste() {
        let diff = [diff_row("edges", '-', "('a', 'c')", 1), diff_row("synthesis_inputs", '+', "('src/b.go')", 1)];
        let (undeclared, absent) = judge("tokio", &diff, &declared("tokio edges - ('a', 'c')"));
        assert_eq!(undeclared, ["tokio synthesis_inputs + ('src/b.go')"]);
        assert!(absent.is_empty());
        assert_eq!(declared(&undeclared[0]).len(), 1);
    }

    #[test]
    fn a_declared_row_the_diff_lacks_fails() {
        let diff = [diff_row("edges", '-', "('a', 'c')", 1)];
        let lines = "tokio edges - ('a', 'c')\ntokio edges + ('a', 'd')";
        let (undeclared, absent) = judge("tokio", &diff, &declared(lines));
        assert!(undeclared.is_empty());
        assert_eq!(absent, ["tokio edges + ('a', 'd')"]);
        // Declared for a repository whose graphs came out identical: every row is missing.
        assert_eq!(judge("tokio", &[], &declared(lines)).1.len(), 2);
    }

    /// One row more or less is another difference, and rows listed beside a digest are not part of it.
    #[test]
    fn many_rows_go_by_a_digest_of_them_all() {
        // @param n: how many rows.
        let rows = |n: usize| (0..n).map(|i| diff_row("edges", '+', &format!("('a', {i})"), 1)).collect::<Vec<_>>();
        let (undeclared, absent) = judge("tokio", &rows(LISTED + 1), &[]);
        assert!(undeclared.len() == 1 && undeclared[0].starts_with("tokio edges + 201 rows sha256:") && absent.is_empty(), "{undeclared:?}");
        let lines = undeclared[0].clone();
        assert_eq!(judge("tokio", &rows(LISTED + 1), &declared(&lines)), (vec![], vec![]));
        for other in [LISTED, LISTED + 2] {
            let (undeclared, absent) = judge("tokio", &rows(other), &declared(&lines));
            assert!(!undeclared.is_empty());
            assert_eq!(absent, std::slice::from_ref(&lines));
        }
        let more: Vec<DiffRow> = rows(LISTED + 1).into_iter().chain([diff_row("edges", '+', "('b')", 1)]).collect();
        assert_eq!(judge("tokio", &more, &declared(&format!("tokio edges + ('b')\n{lines}"))), (vec![], vec![]));
        assert_eq!(judge("tokio", &more, &declared(&lines)).1, [lines]);
    }

    #[test]
    fn rows_are_counted_and_kept_to_their_repository() {
        let diff = [diff_row("edges", '+', "('a', 'c')", 2)];
        // Declared once for tokio and once for another repository: one of tokio's two is undeclared.
        let (undeclared, _) = judge("tokio", &diff, &declared("tokio edges + ('a', 'c')\nserde_json edges + ('a', 'c')"));
        assert_eq!(undeclared, ["tokio edges + ('a', 'c')"]);
        let (undeclared, absent) = judge("tokio", &diff, &declared("tokio edges + ('a', 'c')\ntokio edges + ('a', 'c')"));
        assert!(undeclared.is_empty() && absent.is_empty());
    }

    #[test]
    fn the_expected_file_reads_crlf_comments_and_blank_lines() {
        let rows = parse_expected("# why\r\n\r\ntokio edges - ('a', 'b c')\r\nserde_json synthesis_inputs + ('src/x.rs')\n").unwrap();
        assert_eq!(
            rows,
            [
                ("tokio".to_string(), "edges".to_string(), '-', "('a', 'b c')".to_string()),
                ("serde_json".to_string(), "synthesis_inputs".to_string(), '+', "('src/x.rs')".to_string()),
            ]
        );
    }

    #[test]
    fn a_malformed_expected_line_is_an_error() {
        for line in [
            "nowhere edges + ('a')",
            "tokio files + ('a')",
            "tokio edges * ('a')",
            "tokio edges + a",
            "tokio edges +",
            "tokio edges + 3 rows sha256:12",
            "tokio edges + rows sha256:0000000000000000000000000000000000000000000000000000000000000000",
        ] {
            let error = parse_expected(line).unwrap_err();
            assert!(error.starts_with(&format!("{EXPECTED_FILE}:1: ")), "{line}: {error}");
        }
    }

    #[test]
    fn only_a_file_the_change_edits_declares_anything() {
        let dir = tempfile::tempdir().unwrap();
        let (head, base) = (dir.path().join("head.txt"), dir.path().join("base.txt"));
        std::fs::write(&head, "tokio edges + ('a')\n").unwrap();
        // No base copy given: nothing declared.
        assert!(expectations(&head, None).unwrap().is_empty());
        // The base revision has no file: the change added it.
        assert_eq!(expectations(&head, Some(&base)).unwrap().len(), 1);
        // The same bytes on the base: rows a merged change left behind.
        std::fs::write(&base, "tokio edges + ('a')\n").unwrap();
        assert!(expectations(&head, Some(&base)).unwrap().is_empty());
        std::fs::write(&base, "").unwrap();
        assert_eq!(expectations(&head, Some(&base)).unwrap().len(), 1);
        // The change deleted the file: nothing declared.
        assert!(expectations(&dir.path().join("gone.txt"), Some(&base)).unwrap().is_empty());
    }

    #[test]
    fn synthesized_edges_are_counted_by_pass() {
        let (_dir, base, _) = pair(&EDGES, &INPUTS);
        assert_eq!(synthesized_by(&base).unwrap(), BTreeMap::from([("go-implements".to_string(), 1)]));
    }

    #[test]
    fn a_sync_without_the_pass_line_reran_nothing() {
        assert!(pass_threads("Synced 1 file\n").is_empty());
    }

    #[test]
    fn the_pass_line_gives_its_thread_count() {
        let line = "[phase-timing]     synthesis passes on 12 threads, slowest: jsxEdges 40ms\n";
        assert_eq!(pass_threads(line), [12]);
    }

    /// The pass line as a sync prints it since the passes start slowest first, and the stage
    /// line cFnPtrEdges prints under it.
    #[test]
    fn the_current_pass_and_stage_lines_read_the_same() {
        let stderr = "[phase-timing]     synthesis passes on 4 threads, slowest: cFnPtrEdges 990ms, tierEdges 828ms; \
            started first: cFnPtrEdges, registryEdges, tierEdges\n\
            [phase-timing]       cFnPtrEdges: 39 c/c++ files (121094 KB), sweep 796ms, layouts 2ms, register 171ms, \
            propagate 0ms, dispatch 19ms; 2 registrations, 1 array registrations, 0 edges\n\
            [phase-timing] sync-ref-load: 12ms (40 refs)\n";
        assert_eq!(pass_threads(stderr), [4]);
        assert_eq!(top_level_ms(&phase_lines(stderr)), 12);
    }

    const STDERR: &str = "Synced 1 file\r\n\
        [phase-timing] sync-ref-load: 12ms (40 refs)\r\n\
        [phase-timing] sync-failed-ref-retry: 300ms (9 refs)\n\
        [phase-timing]     synthesis passes on 4 threads, slowest: cFnPtr 900ms\n";

    #[test]
    fn the_phase_lines_are_kept_in_order() {
        assert_eq!(
            phase_lines(STDERR),
            [
                "[phase-timing] sync-ref-load: 12ms (40 refs)",
                "[phase-timing] sync-failed-ref-retry: 300ms (9 refs)",
                "[phase-timing]     synthesis passes on 4 threads, slowest: cFnPtr 900ms",
            ]
        );
    }

    #[test]
    fn only_top_level_phases_add_up() {
        assert_eq!(top_level_ms(&phase_lines(STDERR)), 312);
    }

    #[test]
    fn proc_status_gives_the_memory_fields_in_mb() {
        let status = "Name:\tcodegraphV\nVmHWM:\t  204800 kB\nRssAnon:\t  102400 kB\nRssFile:\t   51200 kB\n";
        assert_eq!(
            proc_status_mb(status),
            BTreeMap::from([("RssAnon", 100.0), ("RssFile", 50.0), ("VmHWM", 200.0)])
        );
    }

    #[test]
    fn a_row_gives_medians_peaks_and_the_thread_set() {
        let run = |wall: f64, rss: f64, threads: Vec<u32>, memory: &[(&'static str, f64)]| SyncRun {
            code: 0,
            wall_ms: wall,
            peak_rss_mb: rss,
            threads,
            memory: memory.iter().copied().collect(),
            phases: vec!["[phase-timing] sync-ref-load: 50ms (1 refs)".to_string()],
        };
        let syncs = [
            run(100.0, 40.0, vec![4], &[("VmHWM", 70.0), ("RssAnon", 30.0)]),
            run(300.0, 60.0, vec![4], &[("VmHWM", 80.0)]),
            run(200.0, 50.0, vec![1], &[]),
        ];
        let by = BTreeMap::from([("go-implements".to_string(), 2), ("jsxEdges".to_string(), 5)]);
        assert_eq!(row("tokio", "head", &syncs, &by), "| tokio | head | 200 | 150 | 60 | 80 | 30 | n/a | [1, 4] | 7 (2) |");
    }

    #[test]
    fn every_edit_file_names_a_benchmark_repository() {
        let repos = crate::bench::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bench/queries.json")).unwrap();
        for (name, _) in EDIT_FILES {
            assert!(repos.iter().any(|r| r.name == name), "{name}");
        }
    }
}
