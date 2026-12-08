//! Ground truth for the benchmark: definition sites read from source text only, never from an
//! index. A port of `scripts/bench/bench.py` (`_def_patterns`, `find_definitions`).

use regex::Regex;
use std::path::Path;

/// Folder names never walked: index data, VCS metadata and build output.
pub const SKIP_DIRS: [&str; 5] = [".codegraphV", ".git", "node_modules", "target", "dist"];

/// A definition site: posix path relative to the root, and its 1-based line.
pub type Site = (String, u32);

/// The pattern family for a source file, by extension; `None` for files the benchmark ignores.
pub fn language_of(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "rs" => Some("rust"),
        "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Some("ts"),
        "py" => Some("python"),
        _ => None,
    }
}

/// Every source file under `root` the benchmark reads, sorted, skipping [`SKIP_DIRS`] at any depth.
/// A link to a folder is not followed; a link to a file is read.
pub fn source_files(root: &Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let is_dir = if kind.is_symlink() {
                false
            } else {
                kind.is_dir()
            };
            if is_dir {
                if !SKIP_DIRS.contains(&entry.file_name().to_string_lossy().as_ref()) {
                    walk(&path, out);
                }
            } else if path.is_file() && language_of(&path).is_some() {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut out);
    out.sort();
    out
}

/// The lines of a file, split on `\n` with a trailing `\r` dropped, as the engine numbers them.
/// Invalid UTF-8 is replaced, not fatal.
pub fn read_lines(path: &Path) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<String> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

/// Definition sites of `name`, restricted to paths containing `path_hint` when given.
pub fn find_definitions(root: &Path, name: &str, path_hint: Option<&str>) -> Vec<Site> {
    let not_declaration =
        Regex::new(r"^\s*(?:return|await|if|while|for|switch|catch|new|throw|else|yield|case)\b")
            .unwrap();
    let mut sites = Vec::new();
    for path in source_files(root) {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if path_hint.is_some_and(|hint| !rel.contains(hint)) {
            continue;
        }
        let language = language_of(&path).expect("source_files keeps known languages");
        let patterns = patterns(language, name);
        for (i, line) in read_lines(&path).iter().enumerate() {
            if line.contains(name)
                && !not_declaration.is_match(line)
                && patterns.iter().any(|p| p.is_match(line))
            {
                sites.push((rel.clone(), i as u32 + 1));
            }
        }
    }
    sites
}

/// `name@path-substring` → (name, hint).
pub fn parse_target(spec: &str) -> (&str, Option<&str>) {
    match spec.split_once('@') {
        Some((name, hint)) => (name, Some(hint).filter(|h| !h.is_empty())),
        None => (spec, None),
    }
}

/// Lines that declare `name` in `language`, matching bench.py's `_def_patterns` exactly.
fn patterns(language: &str, name: &str) -> Vec<Regex> {
    let n = regex::escape(name);
    let sources: Vec<String> = match language {
        "rust" => {
            let vis = r"(?:pub(?:\s*\([^)]*\))?\s+)?";
            vec![
                format!(
                    r#"^\s*{vis}(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+"[^"]*"\s+)?fn\s+{n}\b"#
                ),
                format!(
                    r"^\s*{vis}(?:unsafe\s+|auto\s+)?(?:struct|enum|trait|union|type|mod|static|const)\s+(?:mut\s+)?{n}\b"
                ),
                format!(r"^\s*macro_rules!\s*{n}\b"),
            ]
        }
        "ts" => {
            let mods = r"(?:(?:public|private|protected|static|readonly|async|abstract|override|declare|get|set)\s+)*";
            vec![
                format!(
                    r"^\s*(?:export\s+)?(?:default\s+)?(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?:function\s*\*?|class|interface|type|enum|const|let|var|namespace)\s+{n}\b"
                ),
                // A class member `name(…) {` or `name<T>(…): R {`, not a call statement.
                format!(r"^\s*{mods}\*?{n}\s*(?:<[^>]*>)?\s*\([^;]*$"),
                // A property holding a function: `name = (…) =>` or `name: async (…) =>`.
                format!(r"^\s*{mods}{n}\s*[:=]\s*(?:async\s+)?(?:\([^)]*\)|\w+)\s*(?::[^=]*)?=>"),
            ]
        }
        "python" => vec![
            format!(r"^\s*(?:async\s+)?def\s+{n}\b"),
            format!(r"^\s*class\s+{n}\b"),
        ],
        _ => Vec::new(),
    };
    sources
        .iter()
        .map(|s| Regex::new(s).expect("definition pattern"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUST: &str = "\
pub struct Deserializer<R> {
    read: R,
}

impl<R> Deserializer<R> {
    pub(crate) fn parse_number(&mut self) -> u64 {
        self.parse_number_inner()
    }
}

pub fn from_str(s: &str) -> u64 {
    let d = Deserializer::from_str(s);
    parse_number(d)
}
macro_rules! tri { () => {} }
";

    const TS: &str = "\
export class ToolHandler {
  private async handleExplore(args: Record<string, unknown>): Promise<string> {
    return this.handleExplore(args);
  }
  getBudget = (n: number): number => n * 2;
}
export function getExploreBudget(fileCount: number): number {
  if (fileCount < 500) return 1;
  return getExploreBudget(fileCount - 1);
}
export const INSTRUCTIONS_BLOCK = `x`;
";

    fn fixture() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("de.rs"), RUST).unwrap();
        std::fs::write(src.join("tools.ts"), TS).unwrap();
        // The index folder must never be read as source.
        let index = dir.path().join(".codegraphV");
        std::fs::create_dir(&index).unwrap();
        std::fs::write(index.join("decoy.rs"), "pub fn from_str() {}\n").unwrap();
        dir
    }

    fn site(path: &str, line: u32) -> Vec<Site> {
        vec![(path.to_string(), line)]
    }

    #[test]
    fn rust_definitions_not_calls() {
        let dir = fixture();
        assert_eq!(
            find_definitions(dir.path(), "Deserializer", None),
            site("src/de.rs", 1)
        );
        assert_eq!(
            find_definitions(dir.path(), "parse_number", None),
            site("src/de.rs", 6)
        );
        assert_eq!(
            find_definitions(dir.path(), "from_str", None),
            site("src/de.rs", 11)
        );
        assert_eq!(
            find_definitions(dir.path(), "tri", None),
            site("src/de.rs", 15)
        );
    }

    #[test]
    fn ts_definitions_not_calls() {
        let dir = fixture();
        assert_eq!(
            find_definitions(dir.path(), "ToolHandler", None),
            site("src/tools.ts", 1)
        );
        assert_eq!(
            find_definitions(dir.path(), "handleExplore", None),
            site("src/tools.ts", 2)
        );
        assert_eq!(
            find_definitions(dir.path(), "getBudget", None),
            site("src/tools.ts", 5)
        );
        assert_eq!(
            find_definitions(dir.path(), "getExploreBudget", None),
            site("src/tools.ts", 7)
        );
        assert_eq!(
            find_definitions(dir.path(), "INSTRUCTIONS_BLOCK", None),
            site("src/tools.ts", 11)
        );
    }

    #[test]
    fn python_definitions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("m.py"),
            "x = run()\nasync def run():\n    pass\nclass Run:\n    pass\n",
        )
        .unwrap();
        assert_eq!(find_definitions(dir.path(), "run", None), site("m.py", 2));
        assert_eq!(find_definitions(dir.path(), "Run", None), site("m.py", 4));
    }

    #[test]
    fn path_hint_filters() {
        let dir = fixture();
        assert_eq!(
            find_definitions(dir.path(), "from_str", Some("src/tools")),
            vec![]
        );
        assert_eq!(
            find_definitions(dir.path(), "from_str", Some("src/de")),
            site("src/de.rs", 11)
        );
    }

    #[test]
    fn index_and_build_folders_are_never_walked() {
        let dir = fixture();
        for skipped in ["target", "node_modules", ".git", "dist"] {
            let nested = dir.path().join("src").join(skipped);
            std::fs::create_dir(&nested).unwrap();
            std::fs::write(nested.join("x.rs"), "pub fn from_str() {}\n").unwrap();
        }
        let files = source_files(dir.path());
        assert_eq!(files.len(), 2, "{files:?}");
    }

    #[test]
    fn crlf_lines_are_numbered_like_lf() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "// x\r\n\r\npub fn go() {}\r\n").unwrap();
        assert_eq!(find_definitions(dir.path(), "go", None), site("a.rs", 3));
    }

    #[test]
    fn a_target_names_its_path_hint() {
        assert_eq!(
            parse_target("from_str@src/de.rs"),
            ("from_str", Some("src/de.rs"))
        );
        assert_eq!(parse_target("from_str"), ("from_str", None));
        assert_eq!(parse_target("from_str@"), ("from_str", None));
    }
}
