//! What a file of any language declares and which of its names each line reads, without a parser: from its nodes and its text (`docs/design/type-aware-sync.md`).
//! Each line belongs to the innermost declarations on it. Where that takes in too much, a reference is asked again for nothing; none is left out.

use crate::rsshape::{is_moved, Parts};
use crate::shape::{hash_of, mixed};
use codegraph_types::{Language, Node, NodeKind};
use std::collections::HashSet;

/// The hashes of some identifiers.
pub type Names = HashSet<u64>;

/// How a language writes its identifiers.
#[derive(Clone, Copy)]
struct Spelling {
    /// Two spellings that differ in case are one name.
    folds_case: bool,
    /// `$` is a letter.
    has_dollar: bool,
}

impl Spelling {
    /// @param language: the language.
    fn of(language: Language) -> Spelling {
        Spelling {
            folds_case: matches!(language, Language::Php | Language::VbNet | Language::Pascal | Language::Cobol | Language::Cfml | Language::CfScript | Language::CfQuery),
            has_dollar: is_script(language),
        }
    }

    /// Call `visit` with the hash of each identifier of `text` until it answers true; whether it did. @param text: the text; @param visit: asked about a hash.
    fn any(self, text: &str, mut visit: impl FnMut(u64) -> bool) -> bool {
        let mut hash = None;
        let mut utf8 = [0; 4];
        for c in text.chars().chain(std::iter::once(' ')) {
            if c.is_alphanumeric() || c == '_' || c == '$' && self.has_dollar {
                if hash.is_none() && c.is_ascii_digit() {
                    hash = Some(None);
                }
                let so_far = hash.unwrap_or(Some(hash_of("")));
                let c = if self.folds_case { c.to_ascii_lowercase() } else { c };
                hash = Some(so_far.map(|h| mixed(h, c.encode_utf8(&mut utf8).as_bytes())));
            } else if hash.take().flatten().is_some_and(&mut visit) {
                return true;
            }
        }
        false
    }

    /// Add the hashes of a text's identifiers. @param text: the text; @param names: where to.
    fn add(self, text: &str, names: &mut Names) {
        self.any(text, |hash| {
            names.insert(hash);
            false
        });
    }

    /// What a name goes by: its longest run of letters, for a text that holds the name holds that too. @param name: the name.
    fn key(self, name: &str) -> u64 {
        // @param c: a character.
        let is_letter = |c: char| c.is_alphanumeric() || c == '_' || c == '$' && self.has_dollar;
        let run = name.split(|c| !is_letter(c)).rev().max_by_key(|run| run.len()).filter(|run| !run.is_empty()).unwrap_or(name);
        if self.folds_case {
            hash_of(&run.to_ascii_lowercase())
        } else {
            hash_of(run)
        }
    }
}

/// Whether a language is one of the JavaScript family. @param language: the language.
pub fn is_script(language: Language) -> bool {
    matches!(
        language,
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx | Language::ArkTs | Language::Vue | Language::Svelte | Language::Astro
    )
}

/// Whether a function's own text says what it returns, for a language that does not write it down. @param language: the language.
fn infers_returns(language: Language) -> bool {
    is_script(language) || matches!(language, Language::Python | Language::Ruby | Language::Php | Language::Lua | Language::Luau)
}

/// Whether a text names one of `names`. @param text: the text; @param language: its language; @param names: the hashes of the names.
pub fn mentions(text: &str, language: Language, names: &Names) -> bool {
    Spelling::of(language).any(text, |hash| if language == Language::Rust { is_moved(hash, names) } else { names.contains(&hash) })
}

/// A name and what says what it is.
struct Declaration {
    names: Vec<u64>,
    /// The identifiers in there.
    words: Names,
    /// All of it, but for the spaces.
    text: u64,
}

/// A function that no other holds.
struct Body {
    lines: (u32, u32),
    /// The identifiers in it, functions inside included, and the names of what it belongs to.
    words: Names,
}

/// A file as its declarations and its functions.
pub struct Declared {
    declarations: Vec<Declaration>,
    /// Those of a Rust file, which has a parser of its own.
    rust: Option<Parts>,
    bodies: Vec<Body>,
}

/// Whether a kind is a function's. @param kind: the kind.
fn is_function(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Function | NodeKind::Method | NodeKind::Component)
}

/// Whether a kind is a type's. @param kind: the kind.
fn is_type(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Class
            | NodeKind::Struct
            | NodeKind::Interface
            | NodeKind::Trait
            | NodeKind::Protocol
            | NodeKind::Enum
            | NodeKind::Union
            | NodeKind::TypeAlias
            | NodeKind::Module
            | NodeKind::Namespace
    )
}

/// How far a function's head reaches: to the line its body opens on. @param lines: the function's lines; @param language: its language.
fn head(lines: &[&str], language: Language) -> usize {
    let mut depth = 0i32;
    for (i, line) in lines.iter().enumerate() {
        let mut opens = false;
        for c in line.chars() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => depth -= 1,
                '{' if depth <= 0 => opens = true,
                _ => {}
            }
        }
        if opens || depth <= 0 && language == Language::Python && line.trim_end().ends_with(':') {
            return i + 1;
        }
    }
    lines.len()
}

/// The names a line gives a value: those it writes before its first `=`, and after `as`. @param line: the line; @param spelling: how names are written; @param members_only: only what is written behind a `.`, `->`, `::` or `@`.
fn assigned(line: &str, spelling: Spelling, members_only: bool) -> Vec<u64> {
    let bytes = line.as_bytes();
    let equals = bytes.iter().enumerate().position(|(i, b)| *b == b'=' && bytes.get(i + 1) != Some(&b'=') && !(i > 0 && b"=!<>".contains(&bytes[i - 1])));
    let mut names = Vec::new();
    // @param c: a character.
    let is_letter = |c: char| c.is_alphanumeric() || c == '_';
    if let Some(equals) = equals {
        let left = &line[..equals];
        let mut at = 0;
        for run in left.split(|c| !is_letter(c)) {
            let is_member = left[..at].ends_with(['.', '@']) || left[..at].ends_with("->") || left[..at].ends_with("::");
            if !run.is_empty() && (is_member || !members_only) {
                names.push(spelling.key(run));
            }
            at += run.len();
            at += left[at..].chars().next().map_or(0, char::len_utf8);
        }
    }
    if !members_only {
        let mut words = line.split(|c| !is_letter(c)).filter(|w| !w.is_empty());
        while let Some(word) = words.next() {
            if word.eq_ignore_ascii_case("as") {
                names.extend(words.next().map(|name| spelling.key(name)));
            }
        }
    }
    names
}

impl Declared {
    /// @param nodes: the file's nodes; @param source: its text; @param language: its language.
    pub fn new<'a>(nodes: impl Iterator<Item = &'a Node>, source: &str, language: Language) -> Declared {
        let spelling = Spelling::of(language);
        let lines: Vec<&str> = source.lines().collect();
        let last = lines.len() as u32;
        let mut nodes: Vec<&Node> = nodes.filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Parameter)).collect();
        nodes.sort_by_key(|n| (std::cmp::Reverse(n.end_line.saturating_sub(n.start_line)), n.start_line));
        let mut on: Vec<Vec<u32>> = vec![Vec::new(); lines.len()];
        let mut around: Vec<Option<u32>> = vec![None; lines.len()];
        for (n, node) in nodes.iter().enumerate() {
            for line in node.start_line.max(1)..=node.end_line.min(last) {
                let line = line as usize - 1;
                let shares = on[line].last().is_some_and(|other| {
                    let other = nodes[*other as usize];
                    (other.start_line, other.end_line) == (node.start_line, node.end_line) || other.start_line == other.end_line
                });
                if !shares {
                    on[line].clear();
                }
                on[line].push(n as u32);
                if is_function(node.kind) && around[line].is_none() {
                    around[line] = Some(n as u32);
                }
            }
        }
        let (declarations, rust) = match language {
            Language::Rust => (Vec::new(), Some(Parts::new(source))),
            _ => (Declared::declarations(&nodes, &lines, &on, &around, language), None),
        };
        let mut bodies: Vec<Body> = Vec::new();
        for (n, node) in nodes.iter().enumerate().filter(|(_, node)| is_function(node.kind)) {
            let first = node.start_line.max(1) as usize - 1;
            if around.get(first).copied().flatten() != Some(n as u32) {
                continue;
            }
            let mut words = Names::new();
            lines[first..node.end_line.min(last) as usize].iter().for_each(|line| spelling.add(line, &mut words));
            spelling.add(&node.qualified_name, &mut words);
            bodies.push(Body { lines: (node.start_line, node.end_line), words });
        }
        bodies.sort_by_key(|body| body.lines);
        Declared { declarations, rust, bodies }
    }

    /// The declarations as the nodes and the lines have them. @param nodes: the nodes, the longest first; @param lines: the file's lines; @param on: the innermost nodes on each line; @param around: the function around each line; @param language: the file's language.
    fn declarations(nodes: &[&Node], lines: &[&str], on: &[Vec<u32>], around: &[Option<u32>], language: Language) -> Vec<Declaration> {
        let spelling = Spelling::of(language);
        let last = lines.len() as u32;
        let mut found: Vec<Declaration> = nodes
            .iter()
            .map(|node| {
                let mut names = vec![spelling.key(&node.name)];
                let mut first = node.name.chars();
                if let Some(small) = first.next().filter(|c| is_type(node.kind) && c.is_uppercase()) {
                    names.push(spelling.key(&small.to_lowercase().chain(first).collect::<String>()));
                }
                let mut words = Names::new();
                let mut text = mixed(hash_of(node.kind.as_str()), &[0]);
                let said = [Some(&node.qualified_name), node.signature.as_ref(), node.return_type.as_ref()];
                let lists = [node.decorators.as_ref(), node.type_parameters.as_ref()];
                for said in said.into_iter().flatten().chain(lists.into_iter().flatten().flatten()) {
                    text = mixed(mixed(text, said.as_bytes()), &[0]);
                }
                for said in [node.signature.as_ref(), node.return_type.as_ref()].into_iter().flatten().chain(lists.into_iter().flatten().flatten()) {
                    spelling.add(said, &mut words);
                }
                let marks = [node.is_exported, node.is_static, node.is_abstract, node.is_async].map(|mark| mark.map_or(2, u8::from));
                text = mixed(text, &marks);
                text = mixed(text, node.visibility.map_or("", |v| v.as_str()).as_bytes());
                Declaration { names, words, text }
            })
            .collect();
        // @param declaration: what is declared; @param line: one of its lines.
        let say = |declaration: &mut Declaration, line: &str| {
            spelling.add(line, &mut declaration.words);
            line.split_whitespace().for_each(|word| declaration.text = mixed(declaration.text, word.as_bytes()));
        };
        let heads: Vec<u32> = nodes
            .iter()
            .map(|node| {
                let (from, to) = (node.start_line.max(1) as usize - 1, node.end_line.min(last) as usize);
                if is_function(node.kind) && from < to { node.start_line + head(&lines[from..to], language) as u32 } else { u32::MAX }
            })
            .collect();
        let mut loose: Vec<Declaration> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let number = i as u32 + 1;
            for n in &on[i] {
                let says = number < heads[*n as usize] || infers_returns(language) && ["return", "yield"].iter().any(|word| line.trim_start().starts_with(word));
                if says {
                    say(&mut found[*n as usize], line);
                }
            }
            let is_loose = on[i].is_empty();
            let names = if is_loose || around[i].is_some() { assigned(line, spelling, !is_loose) } else { Vec::new() };
            if !names.is_empty() {
                let mut declaration = Declaration { names, words: Names::new(), text: hash_of("=") };
                say(&mut declaration, line);
                loose.push(declaration);
            }
        }
        found.extend(loose);
        found
    }

    /// The names it declares and what they are declared as, as rows of two hashes (see [`crate::shape::rows`]).
    pub fn rows(&self) -> Vec<u8> {
        let mut rows: Vec<(u64, u64)> = self.declarations.iter().flat_map(|d| d.names.iter().map(|name| (*name, d.text))).collect();
        rows.extend(self.rust.iter().flat_map(Parts::rows));
        rows.sort_unstable();
        crate::shape::bytes_of(&rows)
    }

    /// Add to `found` what it declares by one of `names`. @param names: the hashes of names that moved; @param found: where to.
    pub fn moved(&self, names: &Names, found: &mut Names) {
        for declaration in self.declarations.iter().filter(|d| !d.words.is_disjoint(names)) {
            found.extend(&declaration.names);
        }
        self.rust.iter().for_each(|parts| parts.moved(names, found));
    }

    /// Add to `found` every name a Rust file declares, for all of them stand for something else when the module that the file is does. @param found: where to.
    pub fn all(&self, found: &mut Names) {
        self.rust.iter().for_each(|parts| parts.all(found));
    }

    /// Whether the answer to a reference can be read from one of `names`: its function names one, or a class around it is one. Nothing if no function holds it. @param line: the reference's; @param names: the hashes of names that moved.
    pub fn reads(&self, line: u32, names: &Names) -> Option<bool> {
        let after = self.bodies.partition_point(|body| body.lines.0 <= line);
        let mut around = self.bodies[..after].iter().rev().take_while(|body| body.lines.1 >= line).peekable();
        around.peek()?;
        Some(around.any(|body| if self.rust.is_some() { body.words.iter().any(|word| is_moved(*word, names)) } else { !body.words.is_disjoint(names) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @param source: a Java file.
    fn declared(source: &str) -> Declared {
        let result = crate::extract_source("src/Reader.java", source, Language::Java).expect("it parses");
        Declared::new(result.nodes.iter(), source, Language::Java)
    }

    /// @param names: names.
    fn hashes(names: &[&str]) -> Names {
        names.iter().map(|name| hash_of(name)).collect()
    }

    const FILE: &str = "class Reader {\n    Source inner;\n\n    static Result<Reader> open(\n        String path\n    ) throws Failure {\n        Other source = Other.at(path);\n        return source.check();\n    }\n\n    void close() {\n        this.inner.end();\n    }\n}\n";

    #[test]
    fn a_name_moves_with_what_its_declaration_names() {
        let file = declared(FILE);
        // @param names: names.
        let moved = |names: &[&str]| {
            let mut found = Names::new();
            file.moved(&hashes(names), &mut found);
            found
        };
        assert!(moved(&["Source"]).is_superset(&hashes(&["inner"])));
        assert!(!moved(&["Other"]).contains(&hash_of("open")), "a type only a body names says nothing of what the function returns");
        assert!(moved(&["Failure"]).is_superset(&hashes(&["open"])));
        assert!(moved(&["elsewhere"]).is_empty());
    }

    #[test]
    fn a_reference_reads_its_own_function_and_its_class() {
        let file = declared(FILE);
        assert_eq!(file.reads(8, &hashes(&["Other"])), Some(true));
        assert_eq!(file.reads(12, &hashes(&["Source"])), Some(false), "`close` names the field and not its type");
        assert_eq!(file.reads(12, &hashes(&["inner"])), Some(true));
        assert_eq!(file.reads(12, &hashes(&["Reader"])), Some(true));
        assert_eq!(file.reads(12, &hashes(&["Failure"])), Some(false));
        assert_eq!(file.reads(1, &hashes(&["anything"])), None, "no function holds it");
    }

    #[test]
    fn only_what_is_declared_another_way_moves() {
        // @param source: a text.
        let rows = |source: &str| declared(source).rows();
        // @param after: the text of the file now.
        let changed = |after: &str| crate::shape::changed(&rows(FILE), &rows(after));
        assert!(changed(&FILE.replace("source.check()", "source.check().again()")).is_empty(), "a body");
        assert!(changed(&FILE.replace("    Source inner", "      Source inner")).is_empty(), "spaces");
        assert!(changed(&FILE.replace("Source inner", "Other inner")).contains(&hash_of("inner")));
        assert!(changed(&FILE.replace("Result<Reader>", "Reader")).contains(&hash_of("open")));
        assert!(changed(&FILE.replace("class Reader", "class Writer")).is_superset(&hashes(&["Reader", "Writer", "reader", "writer"])));
    }

    #[test]
    fn names_are_read_as_their_language_writes_them() {
        let text = "$user->Save(3x, x3); $a$b";
        assert!(mentions(text, Language::Php, &hashes(&["save"])));
        assert!(!mentions(text, Language::Java, &hashes(&["save"])));
        assert!(mentions(text, Language::Java, &hashes(&["user"])));
        assert!(!mentions(text, Language::JavaScript, &hashes(&["user"])));
        assert!(mentions(text, Language::JavaScript, &hashes(&["$a$b"])));
        assert!(mentions(text, Language::Java, &hashes(&["x3"])));
        assert!(!mentions(text, Language::Java, &hashes(&["x"])), "a number's tail is no name");
        assert_eq!(Spelling::of(Language::Ruby).key("save!"), hash_of("save"));
        assert_eq!(Spelling::of(Language::ObjC).key("set:forKey:"), hash_of("forKey"));
    }

    #[test]
    fn a_line_gives_a_value_to_what_it_writes_first() {
        let spelling = Spelling::of(Language::Python);
        assert_eq!(assigned("self.client = make(x=1)", spelling, true), [hash_of("client")]);
        assert_eq!(assigned("client = make()", spelling, true), [0u64; 0]);
        assert_eq!(assigned("client = make()", spelling, false), [hash_of("client")]);
        assert_eq!(assigned("if a.b == c:", spelling, false), [0u64; 0]);
        assert_eq!(assigned("from x import Error as Failure", spelling, false), [hash_of("Failure")]);
    }
}
