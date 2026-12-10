//! `cargo xtask check-names`: the Rust build is codegraphV, so no user-visible text may still use
//! the original's names. Checks (or with `--fix` renames, in place) the string literals of
//! `crates/*/src/**/*.rs` — never identifiers, comments or crate names — and the text assets the
//! binary embeds (`crates/*/src/assets/*`). Ported from the former `scripts/check_names.py`: the
//! same rules, scan and output, and its allowances plus those for `crates/xtask`.

#[path = "../check_names_rules.rs"]
mod rules;

use pcre2::bytes::{Regex, RegexBuilder};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// A PCRE pattern read as Python reads a `str` pattern: Unicode text, Unicode `\w` and `\b`.
fn compile(pattern: &str) -> Regex {
    RegexBuilder::new()
        .utf(true)
        .ucp(true)
        .build(pattern)
        .unwrap_or_else(|e| panic!("{pattern}: {e}"))
}

/// `pattern.sub(replacement, text)`: every non-overlapping match, lookarounds read against the
/// unchanged text, `\1` in the replacement being the first group.
fn substitute(re: &Regex, text: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    for caps in re.captures_iter(text.as_bytes()) {
        let caps = caps.expect("a PCRE match error on a literal");
        let whole = caps.get(0).expect("group 0 is the match");
        out.push_str(&text[last..whole.start()]);
        let group = caps.get(1).map_or("", |m| &text[m.start()..m.end()]);
        out.push_str(&replacement.replace(r"\1", group));
        last = whole.end();
    }
    out.push_str(&text[last..]);
    out
}

struct Checker {
    rules: Vec<(Regex, &'static str)>,
    allowed: Vec<(&'static str, Option<&'static str>, Option<Regex>)>,
}

impl Checker {
    fn new() -> Checker {
        Checker {
            rules: rules::rules()
                .iter()
                .map(|(pattern, replacement)| (compile(pattern), *replacement))
                .collect(),
            allowed: rules::ALLOWED
                .iter()
                .map(|(path, exact, line)| (*path, *exact, line.map(compile)))
                .collect(),
        }
    }

    fn rename(&self, text: &str) -> String {
        self.rules
            .iter()
            .fold(text.to_string(), |text, (re, replacement)| {
                substitute(re, &text, replacement)
            })
    }

    fn is_allowed(&self, rel: &str, body: &str, line: &str) -> bool {
        self.allowed.iter().any(|(path, exact, pin)| {
            rel.ends_with(path)
                && exact.is_none_or(|e| e == body)
                && pin
                    .as_ref()
                    .is_none_or(|re| re.is_match(line.as_bytes()).unwrap_or(false))
        })
    }
}

/// The character at byte `i`, or `None` at the end.
fn char_at(src: &str, i: usize) -> Option<char> {
    src[i..].chars().next()
}

/// The byte offset `chars` characters past `i`, or the end of `src`.
fn chars_ahead(src: &str, i: usize, chars: usize) -> usize {
    src[i..]
        .char_indices()
        .nth(chars)
        .map_or(src.len(), |(j, _)| i + j)
}

/// (start, end) byte offsets of every string literal body, skipping comments and char
/// literals. A literal with no closing quote is an error (the script indexed past the end).
fn literals(src: &str) -> Result<Vec<(usize, usize)>, String> {
    let raw = regex::Regex::new(r#"^b?r(#*)""#).unwrap();
    let char_literal = regex::Regex::new(r#"^'(\\u\{[0-9a-fA-F]+\}|\\.|[^\\'])'"#).unwrap();
    let line_of = |i: usize| src[..i].matches('\n').count() + 1;
    let mut spans = Vec::new();
    let mut i = 0;
    while let Some(c) = char_at(src, i) {
        let rest = &src[i..];
        if rest.starts_with("//") {
            i = rest.find('\n').map_or(src.len(), |j| i + j);
            continue;
        }
        if rest.starts_with("/*") {
            let mut depth = 1;
            i += 2;
            while i < src.len() && depth > 0 {
                if src[i..].starts_with("/*") {
                    depth += 1;
                    i += 2;
                } else if src[i..].starts_with("*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += char_at(src, i).map_or(1, char::len_utf8);
                }
            }
            continue;
        }
        let word_start = src[..i]
            .chars()
            .next_back()
            .is_none_or(|p| !(p.is_alphanumeric() || p == '_'));
        if (c == 'b' || c == 'r') && word_start {
            if let Some(m) = raw.captures(&src[i..chars_ahead(src, i, 40)]) {
                let hashes = m[1].len();
                let start = i + m[0].len();
                let close = format!("\"{}", "#".repeat(hashes));
                let end = src[start..]
                    .find(&close)
                    .map(|j| start + j)
                    .ok_or_else(|| {
                        format!("unterminated raw string literal at line {}", line_of(i))
                    })?;
                spans.push((start, end));
                i = end + 1 + hashes;
                continue;
            }
        }
        if c == '"' || (c == 'b' && rest.starts_with("b\"") && word_start) {
            let start = i + if c == 'b' { 2 } else { 1 };
            let mut j = start;
            loop {
                match char_at(src, j) {
                    Some('"') => break,
                    Some('\\') => {
                        j += 1;
                        j += char_at(src, j).map_or(1, char::len_utf8);
                    }
                    Some(other) => j += other.len_utf8(),
                    None => {
                        return Err(format!(
                            "unterminated string literal at line {}",
                            line_of(i)
                        ))
                    }
                }
            }
            spans.push((start, j));
            i = j + 1;
            continue;
        }
        if c == '\'' {
            i += char_literal
                .find(&src[i..chars_ahead(src, i, 16)])
                .map_or(1, |m| m.end());
            continue;
        }
        i += c.len_utf8();
    }
    Ok(spans)
}

/// Python's `repr()` of a `str`, as the script printed each finding.
pub(crate) fn py_repr(s: &str) -> String {
    use unicode_general_category::{get_general_category, GeneralCategory as G};
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        let printable = c == ' '
            || !matches!(
                get_general_category(c),
                G::Control
                    | G::Format
                    | G::Surrogate
                    | G::PrivateUse
                    | G::Unassigned
                    | G::LineSeparator
                    | G::ParagraphSeparator
                    | G::SpaceSeparator
            );
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if printable => out.push(c),
            c if (c as u32) < 0x100 => write!(out, "\\x{:02x}", c as u32).unwrap(),
            c if (c as u32) < 0x10000 => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => write!(out, "\\U{:08x}", c as u32).unwrap(),
        }
    }
    out.push(quote);
    out
}

/// Files under `dir` (recursively when `deep`) whose name passes `keep`. Symlinked folders are
/// not entered, as the script's `**` did not.
fn files(dir: &Path, deep: bool, keep: &dyn Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if deep {
                files(&path, deep, keep, out);
            }
        } else if path.is_file() && keep(&path) {
            out.push(path);
        }
    }
}

/// `rel`'s sort key as Python sorts paths: component by component, case-folded on Windows.
fn path_key(rel: &str) -> Vec<String> {
    rel.split('/')
        .map(|part| {
            if cfg!(windows) {
                part.to_lowercase()
            } else {
                part.to_string()
            }
        })
        .collect()
}

/// The checked files, as `(path, path relative to root with '/')`: sources, then assets, each
/// in path order.
fn checked_files(root: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(root.join("crates")) else {
        return Vec::new();
    };
    let crate_dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    let rel = |p: &Path| {
        p.strip_prefix(root)
            .unwrap_or(p)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    };
    let sorted = |paths: Vec<PathBuf>| {
        let mut named: Vec<(PathBuf, String)> = paths
            .into_iter()
            .map(|p| {
                let r = rel(&p);
                (p, r)
            })
            .collect();
        named.sort_by_cached_key(|(_, r)| path_key(r));
        named
    };
    let mut sources = Vec::new();
    let mut assets = Vec::new();
    for dir in &crate_dirs {
        let src = dir.join("src");
        files(
            &src,
            true,
            &|p| p.extension().is_some_and(|e| e == "rs"),
            &mut sources,
        );
        files(&src.join("assets"), false, &|_| true, &mut assets);
    }
    let mut out = sorted(sources);
    out.extend(sorted(assets));
    out
}

/// Checks (or fixes) the tree at `root`: prints each finding and the count, and returns the
/// exit code (1 when a check finds names). A file that cannot be read or scanned is an error.
pub fn run(root: &Path, fix: bool) -> Result<i32, String> {
    let checker = Checker::new();
    let mut found = 0;
    for (path, rel) in checked_files(root) {
        let bytes = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
        let src = String::from_utf8(bytes).map_err(|e| format!("{rel}: not UTF-8 ({e})"))?;
        let spans = if path.extension().is_some_and(|e| e == "rs") {
            literals(&src).map_err(|e| format!("{rel}: {e}"))?
        } else {
            vec![(0, src.len())]
        };
        let mut out = String::with_capacity(src.len());
        let mut last = 0;
        for (start, end) in spans {
            let body = &src[start..end];
            // The whole source line the literal starts on (through the line it ends on), so an
            // allowance can name the declaration meant to hold it.
            let line_start = src[..start].rfind('\n').map_or(0, |j| j + 1);
            let line_end = src[end..].find('\n').map_or(src.len(), |j| end + j);
            let line = &src[line_start..line_end];
            let new = if checker.is_allowed(&rel, body, line) {
                body.to_string()
            } else {
                checker.rename(body)
            };
            if new != body {
                found += 1;
                let number = src[..start].matches('\n').count() + 1;
                let head: String = body.chars().take(100).collect();
                println!("{rel}:{number}: {}", py_repr(&head));
            }
            out.push_str(&src[last..start]);
            out.push_str(&new);
            last = end;
        }
        out.push_str(&src[last..]);
        if fix && out != src {
            std::fs::write(&path, out).map_err(|e| format!("{rel}: {e}"))?;
        }
    }
    let verb = if fix { "renamed" } else { "found" };
    println!("{found} literal(s) with the original's names {verb}");
    Ok(if fix || found == 0 { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_picks_its_quote_and_escapes_like_python() {
        assert_eq!(py_repr("plain"), "'plain'");
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("both ' and \""), "'both \\' and \"'");
        assert_eq!(py_repr("a\\b\tc\r\n"), "'a\\\\b\\tc\\r\\n'");
        assert_eq!(
            py_repr("\u{7}\u{7f}é\u{a0}\u{200b}→"),
            "'\\x07\\x7fé\\xa0\\u200b→'"
        );
        assert_eq!(py_repr("\u{e000}\u{10ffff}"), "'\\ue000\\U0010ffff'");
    }

    #[test]
    fn a_multi_byte_character_never_splits_the_scan() {
        let src = "// é\nlet a = 'é'; let s = \"ü\"; /* ß */ let t = \"x\";";
        let spans = literals(src).unwrap();
        let bodies: Vec<&str> = spans.iter().map(|&(s, e)| &src[s..e]).collect();
        assert_eq!(bodies, ["ü", "x"]);
    }
}
