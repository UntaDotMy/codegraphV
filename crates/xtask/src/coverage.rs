//! What an explore answer shows: the source lines it prints and the `path:line` pointers it
//! gives, scored against the ground truth. A port of `scripts/bench/bench.py`
//! (`parse_explore_output`, `score`, `tokens`).

use crate::truth::Site;
use regex::Regex;
use std::collections::HashSet;

/// Lines an answer printed (`shown`) or only pointed at (`located`, `ranges`).
#[derive(Debug, Default)]
pub struct Coverage {
    pub shown: HashSet<Site>,
    pub located: HashSet<Site>,
    /// (path, first line, last line) of a listed symbol.
    pub ranges: Vec<(String, u32, u32)>,
}

impl Coverage {
    pub fn is_shown(&self, site: &Site) -> bool {
        self.shown.contains(site)
    }

    pub fn is_located(&self, site: &Site) -> bool {
        self.shown.contains(site)
            || self.located.contains(site)
            || self
                .ranges
                .iter()
                .any(|(path, start, end)| *path == site.0 && (*start..=*end).contains(&site.1))
    }
}

/// Python's `str.splitlines()`, which bench.py used to read an answer: it also breaks at the
/// vertical tab, form feed, file/group/record separators, NEL and the Unicode line separators.
pub(crate) fn py_splitlines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = match c {
            '\r' if matches!(chars.peek(), Some((_, '\n'))) => {
                chars.next();
                i + 2
            }
            '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => i + c.len_utf8(),
            _ => continue,
        };
        lines.push(&text[start..i]);
        start = end;
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// Reads an explore answer: numbered lines inside a fence belong to the file header above them,
/// `path:line` anywhere locates a line, and a listed symbol's `:start–end` locates its range.
pub fn parse_explore_output(text: &str) -> Coverage {
    let header = Regex::new(r"^\*\*`?([^`*\s]+?)`?\*\*(?:\s|$)").unwrap();
    let numbered = Regex::new(r"^\s*(\d+)\t").unwrap();
    let pointer = Regex::new(r"([\w./@-]+\.\w+):(\d+)").unwrap();
    let range = Regex::new(r":(\d+)(?:[–-](\d+))?").unwrap();
    let mut coverage = Coverage::default();
    let mut current: Option<String> = None;
    let mut in_fence = false;
    for line in py_splitlines(text) {
        if line.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            if let (Some(m), Some(file)) = (numbered.captures(line), &current) {
                if let Ok(n) = m[1].parse() {
                    coverage.shown.insert((file.clone(), n));
                }
            }
            continue;
        }
        if let Some(h) = header.captures(line) {
            if h[1].contains('/') || h[1].contains('.') {
                current = Some(h[1].to_string());
                continue;
            }
        }
        for p in pointer.captures_iter(line) {
            if let Ok(n) = p[2].parse() {
                coverage.located.insert((p[1].to_string(), n));
            }
        }
        if let Some(file) = &current {
            if line.trim_start().starts_with("- ") {
                for r in range.captures_iter(line) {
                    let (Ok(start), end) = (
                        r[1].parse::<u32>(),
                        r.get(2).map(|e| e.as_str().parse::<u32>()),
                    ) else {
                        continue;
                    };
                    let end = match end {
                        Some(Ok(end)) => end,
                        Some(Err(_)) => continue,
                        None => start,
                    };
                    coverage.ranges.push((file.clone(), start, end));
                }
            }
        }
    }
    coverage
}

/// (share of targets shown, share located). Each target counts once when any of its sites does.
pub fn score(coverage: &Coverage, targets: &[Vec<Site>]) -> (f64, f64) {
    if targets.is_empty() {
        return (0.0, 0.0);
    }
    let shown = targets
        .iter()
        .filter(|sites| sites.iter().any(|s| coverage.is_shown(s)))
        .count();
    let located = targets
        .iter()
        .filter(|sites| sites.iter().any(|s| coverage.is_located(s)))
        .count();
    (
        shown as f64 / targets.len() as f64,
        located as f64 / targets.len() as f64,
    )
}

/// What reading `text` costs an agent, as characters / 4 rounded up.
pub fn tokens(text: &str) -> u64 {
    (text.chars().count() as u64).div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TS_OUT: &str = "**Exploration: q**\n\n- `Deserializer` (src/de.rs:31) — 6 callers\n\n**`src/de.rs`** — eat_char(calls)\n\n```rust\n28\t//\n31\tpub struct Deserializer<R> {\n```\n";
    const RUST_OUT: &str = "**Explore: q**\n\n**src/de.rs**\n- parse_number (method) :509–528 `(..)`\n\n```rust\n    29\t\n    31\tpub struct Deserializer<R> {\n```\n";

    fn at(path: &str, line: u32) -> Site {
        (path.to_string(), line)
    }

    #[test]
    fn backticked_file_headers_and_pointers() {
        let cov = parse_explore_output(TS_OUT);
        assert!(cov.shown.contains(&at("src/de.rs", 31)));
        assert!(!cov.shown.contains(&at("src/de.rs", 29)));
        assert!(cov.is_located(&at("src/de.rs", 31)));
    }

    #[test]
    fn listed_ranges_locate_without_showing() {
        let cov = parse_explore_output(RUST_OUT);
        assert!(cov.shown.contains(&at("src/de.rs", 31)));
        assert!(!cov.is_shown(&at("src/de.rs", 509)));
        assert!(cov.is_located(&at("src/de.rs", 509)));
        assert!(cov.is_located(&at("src/de.rs", 528)));
        assert!(!cov.is_located(&at("src/de.rs", 529)));
    }

    #[test]
    fn score_counts_each_target_once() {
        let cov = parse_explore_output(RUST_OUT);
        let (shown, located) = score(
            &cov,
            &[
                vec![at("src/de.rs", 31)],
                vec![at("src/de.rs", 509)],
                vec![at("src/x.rs", 1)],
            ],
        );
        assert!((shown - 1.0 / 3.0).abs() < 1e-12);
        assert!((located - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(score(&cov, &[]), (0.0, 0.0));
    }

    #[test]
    fn a_fence_with_no_file_header_shows_nothing() {
        let cov = parse_explore_output("**Explore: q**\n\n```rust\n    31\tfn x() {}\n```\n");
        assert!(cov.shown.is_empty());
    }

    #[test]
    fn tokens_count_characters_not_bytes() {
        assert_eq!(tokens(""), 0);
        assert_eq!(tokens("abcd"), 1);
        assert_eq!(tokens("abcde"), 2);
        // Four characters, ten UTF-8 bytes: the answer's dashes and arrows are one character each.
        assert_eq!(tokens("a–→⚠"), 1);
    }
}
