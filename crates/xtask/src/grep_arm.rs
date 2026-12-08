//! The `rg` arm: what an agent without the index does for a query. It greps each identifier,
//! then reads the files whose hits look like declarations. A port of `run_rg_arm` in
//! `scripts/bench/bench.py`.

use crate::coverage::{py_splitlines, Coverage};
use crate::measure::Run;
use regex::Regex;
use std::collections::HashSet;
use std::path::Path;
use std::time::Instant;

/// The arm's name in reports.
pub const ARM: &str = "rg";
/// Hits of one `rg` run that the arm reads.
const GREP_HEAD_LIMIT: usize = 250;
/// Lines read from one file.
const READ_LINE_LIMIT: usize = 2000;
/// Files read for one identifier.
const READ_FILES_PER_IDENT: usize = 2;

/// `rg`'s arguments for one identifier: whole-word hits with line numbers, the index skipped.
pub fn rg_args(ident: &str) -> [&str; 10] {
    [
        "-n",
        "-w",
        "--no-heading",
        "--color",
        "never",
        "-g",
        "!.codegraphV",
        "--",
        ident,
        ".",
    ]
}

/// The identifiers of a query that the arm greps for: whole tokens of three or more word
/// characters, first occurrence only.
pub fn query_identifiers(q: &str) -> Vec<String> {
    let identifier = Regex::new(r"^[A-Za-z_]\w{2,}$").unwrap();
    let mut out: Vec<String> = Vec::new();
    for token in Regex::new(r"[\s.:]+").unwrap().split(q) {
        if identifier.is_match(token) && !out.iter().any(|t| t == token) {
            out.push(token.to_string());
        }
    }
    out
}

/// The first hits of an `rg` run, chosen by rank (path, then line number) rather than by
/// arrival order. An answer within the limit keeps `rg`'s arrival order, as `bench.py` does.
fn head_lines(text: &str) -> Vec<&str> {
    let mut lines = py_splitlines(text);
    if lines.len() <= GREP_HEAD_LIMIT {
        return lines;
    }
    let hit = Regex::new(r"(?s)^(.*?):(\d+):(.*)$").unwrap();
    // Python ranks an unparsable line as (line, 0, line); a number too long for u128 cannot
    // come from rg, so it ranks as 0 too.
    lines.sort_by_cached_key(|line| match hit.captures(line) {
        Some(m) => {
            let path = m[1].replace('\\', "/");
            let path = path.strip_prefix("./").unwrap_or(&path).to_string();
            (path, m[2].parse::<u128>().unwrap_or(0), m[3].to_string())
        }
        None => (line.to_string(), 0, line.to_string()),
    });
    lines.truncate(GREP_HEAD_LIMIT);
    lines
}

/// The files to read for one identifier, with the hit line of each, in hit order: the first
/// hit per file that looks like a declaration or opens a call to the identifier.
fn declarations(lines: &[&str], ident: &str) -> Vec<(String, usize)> {
    let declish = Regex::new(
        r"\b(?:fn|struct|enum|trait|type|class|interface|function|def|const|let|var|mod|impl|macro_rules!)\s",
    )
    .unwrap();
    let opens = Regex::new(&format!(
        r"\b{}\s*(?:<[^>]*>)?\s*\([^;]*$",
        regex::escape(ident)
    ))
    .unwrap();
    let mut picked: Vec<(String, usize)> = Vec::new();
    for line in lines {
        let (path, rest) = line.split_once(':').unwrap_or((line, ""));
        let (number, body) = rest.split_once(':').unwrap_or((rest, ""));
        let path = path.replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path);
        if picked.iter().any(|(p, _)| p == path)
            || number.is_empty()
            || !number.bytes().all(|b| b.is_ascii_digit())
            || !(declish.is_match(body) || opens.is_match(body))
        {
            continue;
        }
        let Ok(hit) = number.parse() else { continue };
        picked.push((path.to_string(), hit));
        if picked.len() >= READ_FILES_PER_IDENT {
            break;
        }
    }
    picked
}

/// First line of the window read around `hit` in a file of `len` lines.
fn window_start(len: usize, hit: usize) -> usize {
    if len <= READ_LINE_LIMIT {
        return 1;
    }
    let centred = hit as i64 - (READ_LINE_LIMIT / 2) as i64;
    let last = (len - READ_LINE_LIMIT + 1) as i64;
    centred.min(last).max(1) as usize
}

/// Answers `q` the way the arm does, with `grep` running `rg` for one identifier in `repo`.
///
/// The answer's time is the greps' plus the reads'; its CPU and processes are the greps',
/// summed, and its memory the largest grep's. `rg` exiting 1 for no hits is not a failure.
pub fn answer(
    repo: &Path,
    q: &str,
    grep: &mut dyn FnMut(&str) -> std::io::Result<Run>,
) -> std::io::Result<(Run, Coverage)> {
    let mut texts: Vec<String> = Vec::new();
    let mut coverage = Coverage::default();
    let mut opened: HashSet<String> = HashSet::new();
    let mut total = Run {
        stdout: String::new(),
        code: 0,
        wall_ms: 0.0,
        cpu_ms: 0.0,
        peak_rss_mb: 0.0,
        peak_commit_mb: None,
        procs: 0,
    };
    for ident in query_identifiers(q) {
        let r = grep(&ident)?;
        let lines = head_lines(&r.stdout);
        texts.push(lines.join("\n"));
        total.wall_ms += r.wall_ms;
        total.cpu_ms += r.cpu_ms;
        total.peak_rss_mb = total.peak_rss_mb.max(r.peak_rss_mb);
        total.procs += r.procs;
        let started = Instant::now();
        for (path, hit) in declarations(&lines, &ident) {
            if !opened.insert(path.clone()) {
                continue;
            }
            let bytes = std::fs::read(repo.join(&path)).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes);
            let source = py_splitlines(&text);
            let start = window_start(source.len(), hit);
            let chunk = source.iter().skip(start - 1).take(READ_LINE_LIMIT);
            let numbered: Vec<String> = chunk
                .enumerate()
                .map(|(i, line)| {
                    coverage.shown.insert((path.clone(), (start + i) as u32));
                    format!("{}\t{line}", start + i)
                })
                .collect();
            texts.push(numbered.join("\n"));
        }
        total.wall_ms += started.elapsed().as_secs_f64() * 1000.0;
    }
    total.stdout = texts.join("\n");
    Ok((total, coverage))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(stdout: &str, wall_ms: f64, cpu_ms: f64, peak_rss_mb: f64) -> Run {
        Run {
            stdout: stdout.to_string(),
            code: 0,
            wall_ms,
            cpu_ms,
            peak_rss_mb,
            peak_commit_mb: Some(9.0),
            procs: 1,
        }
    }

    #[test]
    fn identifiers_are_whole_tokens_of_three_or_more_characters_once() {
        assert_eq!(
            query_identifiers("Map.entry or_insert a Map"),
            ["Map", "entry", "or_insert"]
        );
        assert_eq!(query_identifiers("a::bc::Def ghi:jk"), ["Def", "ghi"]);
    }

    fn hits(n: usize) -> String {
        (0..n)
            .map(|i| format!("src/f{i:03}.rs:{}:fn alpha{i}() {{\n", i + 1))
            .collect()
    }

    #[test]
    fn the_same_hits_in_another_order_pick_the_same_lines() {
        let text = hits(300);
        let forward: Vec<&str> = text.lines().collect();
        let backward: Vec<&str> = forward.iter().rev().copied().collect();
        let forward_text = forward.join("\n");
        let picked = head_lines(&forward_text);
        assert_eq!(picked.len(), 250);
        assert_eq!(picked, head_lines(&backward.join("\n")));
    }

    #[test]
    fn the_first_limit_lines_are_kept_in_a_stable_path_order() {
        let text = hits(300);
        let got = head_lines(&text);
        assert_eq!(got.len(), 250);
        assert_eq!(got[0], "src/f000.rs:1:fn alpha0() {");
        assert_eq!(got[249], "src/f249.rs:250:fn alpha249() {");
    }

    #[test]
    fn a_short_answer_is_returned_whole_in_arrival_order() {
        assert_eq!(
            head_lines("src/b.rs:2:y\nsrc/a.rs:1:x\n"),
            ["src/b.rs:2:y", "src/a.rs:1:x"]
        );
    }

    #[test]
    fn crlf_is_not_a_new_line() {
        assert_eq!(
            head_lines("src/a.rs:1:x\r\nsrc/b.rs:2:y\r\n"),
            ["src/a.rs:1:x", "src/b.rs:2:y"]
        );
    }

    #[test]
    fn the_limit_is_stable_when_two_identifiers_see_different_orders() {
        let interleaved: Vec<String> = (0..400)
            .map(|i| format!("dir{}/f{i:03}.rs:{i}:fn a() {{", i % 4))
            .collect();
        let mut file_major = interleaved.clone();
        file_major.sort_by_key(|l| {
            let mut parts = l.split(':');
            let path = parts.next().unwrap().to_string();
            (path, parts.next().unwrap().parse::<u32>().unwrap())
        });
        let interleaved_text = interleaved.join("\n");
        let picked = head_lines(&interleaved_text);
        assert_eq!(picked.len(), 250);
        assert_eq!(picked, head_lines(&file_major.join("\n")));
    }

    #[test]
    fn a_line_number_ranks_as_a_number_not_as_text() {
        let text = format!("{}src/a.rs:10:fn x() {{\nsrc/a.rs:9:fn y() {{", hits(250));
        let got = head_lines(&text);
        assert_eq!(got[0], "src/a.rs:9:fn y() {");
        assert_eq!(got[1], "src/a.rs:10:fn x() {");
    }

    #[test]
    fn a_declaration_or_an_open_call_is_picked_and_a_finished_call_is_not() {
        let lines = [
            "src/use.rs:3:    total += parse(x);",
            "src/def.rs:7:pub fn parse(x: &str) -> u32 {",
            "src/multi.rs:12:    parse(",
        ];
        assert_eq!(
            declarations(&lines, "parse"),
            [
                ("src/def.rs".to_string(), 7),
                ("src/multi.rs".to_string(), 12)
            ]
        );
    }

    #[test]
    fn at_most_two_files_are_picked_each_at_its_first_hit() {
        let lines = [
            "a.rs:1:fn parse() {}",
            "a.rs:5:struct Parse;",
            "./b.rs:2:fn parse() {}",
            r".\c.rs:3:fn parse() {}",
        ];
        assert_eq!(
            declarations(&lines, "parse"),
            [("a.rs".to_string(), 1), ("b.rs".to_string(), 2)]
        );
        assert_eq!(
            declarations(&[r".\c\d.rs:3:fn parse() {}"], "parse"),
            [("c/d.rs".to_string(), 3)]
        );
    }

    #[test]
    fn a_line_without_a_number_is_never_picked() {
        assert!(declarations(&["a.rs:x:fn parse() {}", "fn parse"], "parse").is_empty());
        assert_eq!(
            declarations(&["a.rs:x:fn parse() {}", "a.rs:4:fn parse() {}"], "parse"),
            [("a.rs".to_string(), 4)]
        );
    }

    #[test]
    fn a_short_file_is_read_whole_and_a_long_one_around_the_hit() {
        assert_eq!(window_start(2000, 1900), 1);
        assert_eq!(window_start(5000, 10), 1);
        assert_eq!(window_start(5000, 2500), 1500);
        assert_eq!(window_start(5000, 4990), 3001);
    }

    #[test]
    fn the_answer_greps_each_identifier_then_reads_each_declaration_file_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(
            dir.path().join("src/a.rs"),
            "fn alpha() {}\r\nfn beta() {}\n",
        )
        .unwrap();
        let mut grepped = Vec::new();
        let mut grep = |ident: &str| {
            grepped.push(ident.to_string());
            Ok(match ident {
                "alpha" => run("src/a.rs:1:fn alpha() {}\n", 10.0, 4.0, 5.0),
                "beta" => run("./src/a.rs:2:fn beta() {}\n", 20.0, 6.0, 7.0),
                // rg exits 1 when nothing matches: no text, and not an error.
                _ => Run {
                    code: 1,
                    ..run("", 3.0, 1.0, 2.0)
                },
            })
        };
        let (answer, coverage) = answer(dir.path(), "alpha beta gamma", &mut grep).unwrap();
        assert_eq!(grepped, ["alpha", "beta", "gamma"]);
        assert_eq!(
            answer.stdout,
            "src/a.rs:1:fn alpha() {}\n1\tfn alpha() {}\n2\tfn beta() {}\n./src/a.rs:2:fn beta() {}\n"
        );
        assert!(coverage.is_shown(&("src/a.rs".to_string(), 2)));
        assert!(!coverage.is_shown(&("src/a.rs".to_string(), 3)));
        assert_eq!(answer.code, 0);
        assert!(answer.wall_ms >= 33.0);
        assert_eq!(answer.cpu_ms, 11.0);
        assert_eq!(answer.peak_rss_mb, 7.0);
        assert_eq!(answer.peak_commit_mb, None);
        assert_eq!(answer.procs, 3);
    }

    #[test]
    fn an_unreadable_file_reads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let mut grep = |_: &str| Ok(run("gone.rs:4:fn alpha() {}", 1.0, 1.0, 1.0));
        let (answer, coverage) = answer(dir.path(), "alpha", &mut grep).unwrap();
        assert_eq!(answer.stdout, "gone.rs:4:fn alpha() {}\n");
        assert!(coverage.shown.is_empty());
    }

    #[test]
    fn a_grep_that_cannot_run_fails_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let mut grep = |_: &str| Err(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(answer(dir.path(), "alpha", &mut grep).is_err());
    }
}
