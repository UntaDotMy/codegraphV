//! Packs what the reader of Rust needs of the standard library into `codegraph-extract/src/rust/library.deflate`: the declarations, without the code in them, their documentation and their tests.
//!
//! `cargo run --release -p codegraph-resolve --example pack_rust_library -- LIBRARY OUT`, where LIBRARY is the folder `library` of Rust's source (`$(rustc --print sysroot)/lib/rustlib/src/rust/library`, from the component `rust-src`).

use codegraph_extract::rust::lex::{tokens, Kind, Tok, Tokens};
use codegraph_extract::rust::library::ROOTS;
use codegraph_resolve::rs_types::items::{self, Index, D};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

/// The attributes that say something about names.
const KEPT: [&str; 9] = ["cfg", "cfg_attr", "path", "derive", "derive_const", "macro_use", "macro_export", "unstable", "project"];
/// The words that an item begins with; what is only for tests may be a variant or a field as well.
const ITEMS: [&str; 16] = ["pub", "fn", "mod", "use", "struct", "enum", "union", "impl", "trait", "type", "unsafe", "const", "static", "async", "extern", "macro_rules"];
/// What makes a `cfg_attr` one of them.
const KEPT_UNDER_CONDITION: [&str; 4] = ["path", "derive", "macro_use", "macro_export"];

/// A file on its way to its declarations.
struct Strip<'t> {
    tokens: &'t Tokens,
    out: String,
    /// Where the last token that was put out ends.
    last: u32,
    /// Whether something was left out since.
    is_cut: bool,
}

impl Strip<'_> {
    /// Puts out a token, apart from the one before if it was. @param at: the token.
    fn put(&mut self, at: Tok) {
        let token = self.tokens.all[at as usize];
        if !self.out.is_empty() && (self.is_cut || token.start != self.last) {
            self.out.push(' ');
        }
        self.out.push_str(self.tokens.raw(token));
        (self.last, self.is_cut) = (token.end, false);
    }

    /// Puts out something in the place of what is left out. @param text: what.
    fn put_text(&mut self, text: &str) {
        self.out.push_str(text);
        self.is_cut = true;
    }

    /// A token's text; nothing past the end. @param at: the token.
    fn text(&self, at: Tok) -> &str {
        if (at as usize) < self.tokens.all.len() {
            self.tokens.text(at)
        } else {
            ""
        }
    }

    /// The token after this one, or after the bracket it opens. @param at: the token.
    fn after(&self, at: Tok) -> Tok {
        match self.text(at) {
            "(" | "[" | "{" => self.tokens.mates[at as usize] + 1,
            _ => at + 1,
        }
    }

    /// The first of some tokens that stands in no bracket; `end` without one. @param at: where to begin; @param end: where to stop; @param wanted: the tokens.
    fn find(&self, mut at: Tok, end: Tok, wanted: &[&str]) -> Tok {
        while at < end && !wanted.contains(&self.text(at)) {
            at = self.after(at);
        }
        at
    }

    /// Whether what stands at a token is a name, or what a macro puts there. @param at: the token; @param end: the end of the run.
    fn is_name(&self, at: Tok, end: Tok) -> bool {
        at < end && (self.tokens.kind(at) == Kind::Name || self.text(at) == "$")
    }

    /// Puts out a run of tokens without what says nothing about names. @param from: its first; @param end: the one after its last.
    fn run(&mut self, from: Tok, end: Tok) {
        let mut at = from;
        while at < end {
            at = if self.tokens.kind(at) == Kind::Doc {
                self.is_cut = true;
                at + 1
            } else {
                self.attribute(at, end).or_else(|| self.declaration(from, at, end)).unwrap_or_else(|| {
                    self.put(at);
                    at + 1
                })
            };
        }
    }

    /// Puts out an attribute if it says something about names, and leaves out what is only for tests; gives the token after. Documentation that a macro repeats stays, for a repetition of nothing is an error. @param at: the token it may begin at; @param end: the end of the run.
    fn attribute(&mut self, at: Tok, end: Tok) -> Option<Tok> {
        let is_inner = self.text(at + 1) == "!";
        let open = if is_inner { at + 2 } else { at + 1 };
        if self.text(at) != "#" || self.text(open) != "[" {
            return None;
        }
        let next = self.after(open);
        let name = self.text(open + 1);
        // @param is: what one of the tokens in it is to be.
        let has = |is: &dyn Fn(&str) -> bool| (open..next).any(|t| is(self.text(t)));
        let is_repeated = at > 1 && self.text(at - 2) == "$";
        if name == "cfg" && self.text(open + 3) == "test" && open + 6 == next {
            let mut item = next;
            while self.text(item) == "#" {
                item = self.after(item + 1);
            }
            self.is_cut = true;
            let is_item = ITEMS.contains(&self.text(item));
            let last = self.find(item, end, if is_item { &[";", "{"] } else { &[",", "}", ")"] });
            return Some(if matches!(self.text(last), "}" | ")") { last } else { self.after(last) });
        }
        if name == "unstable" && !is_inner {
            self.put_text(" #[unstable]");
        } else if (name != "doc" || is_repeated) && has(&|text| text == "$") || !is_inner && KEPT.contains(&name) && (name != "cfg_attr" || has(&|text| KEPT_UNDER_CONDITION.contains(&text))) {
            (at..next).for_each(|t| self.put(t));
        } else {
            self.is_cut = true;
        }
        Some(next)
    }

    /// Puts out a function without its body, a constant without its value, or a type without fields that nobody else sees; gives the token after. @param from: the beginning of the run; @param at: the token it may begin at; @param end: the end of the run.
    fn declaration(&mut self, from: Tok, at: Tok, end: Tok) -> Option<Tok> {
        if !self.is_name(at + 1, end) {
            return None;
        }
        match self.text(at) {
            "fn" => {
                let body = self.find(at, end, &["{", ";"]);
                (self.text(body) == "{" && body < end).then(|| {
                    self.put(at);
                    self.run(at + 1, body);
                    self.put_text("{}");
                    self.after(body)
                })
            }
            "const" | "static" => {
                let is_first = at == from || matches!(self.text(at - 1), ";" | "}" | "{" | "]" | "pub" | ")" | "default" | "(");
                let value = self.find(at, end, &["=", ";", "{"]);
                let is_item = is_first && !matches!(self.text(at + 1), "fn" | "unsafe" | "extern" | "async" | "trait" | "impl");
                (is_item && value < end && self.text(value) == "=" && (at..value).any(|t| self.text(t) == ":")).then(|| {
                    self.run(at, value);
                    self.is_cut = true;
                    self.find(value, end, &[";"])
                })
            }
            "struct" | "union" => {
                let fields = self.find(at, end, &["{", ";", "("]);
                let is_closed = fields < end && self.text(fields) == "{" && {
                    let next = self.after(fields);
                    self.find(fields + 1, next - 1, &["pub", "$"]) == next - 1
                };
                is_closed.then(|| {
                    self.put(at);
                    self.run(at + 1, fields);
                    self.put_text("{}");
                    self.after(fields)
                })
            }
            _ => None,
        }
    }
}

/// The Rust files below a folder. @param root: what their paths begin at; @param folder: the folder; @param out: where to.
fn walk(root: &Path, folder: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            walk(root, &path, out)?;
        } else if path.extension().is_some_and(|kind| kind == "rs") {
            out.extend(path.strip_prefix(root).ok().and_then(Path::to_str).map(|path| path.replace('\\', "/")));
        }
    }
    Ok(())
}

/// The files that somebody's code can name something of: the library's own code for systems other than Linux is not among them. @param index: the library.
fn reachable(index: &Index) -> BTreeSet<&str> {
    // @param is_off: whether those that this build leaves out are wanted.
    let files = |is_off: bool| -> BTreeSet<&str> { index.defs.iter().filter(|def| def.kind == D::Mod && def.is_off == is_off).map(|def| index.file(index.tree(def.tree).tokens.sources[0].file)).collect() };
    let mut found = files(true);
    found.retain(|file| !file.starts_with("std/src/sys/"));
    found.append(&mut files(false));
    found
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut given = std::env::args().skip(1);
    let (Some(library), Some(out)) = (given.next(), given.next()) else { return Err("give the folder `library` of Rust's source and the file to write".into()) };
    let root = Path::new(&library);
    let mut files = Vec::new();
    for (_, first) in ROOTS {
        walk(root, root.join(first).parent().unwrap_or(root), &mut files)?;
    }
    files.sort_unstable();
    let files: Vec<(String, Arc<str>)> = files.into_iter().map(|path| std::fs::read_to_string(root.join(&path)).map(|text| (path, text.into()))).collect::<Result<_, _>>()?;
    let index = items::library(&ROOTS, &files);
    let wanted = reachable(&index);
    let (mut packed, mut size, mut count) = (Vec::new(), 0, 0);
    for (path, text) in files.iter().filter(|(path, _)| !path.contains("/tests") && wanted.contains(path.as_str())) {
        (size, count) = (size + text.len(), count + 1);
        let mut tokens = tokens(text, 0).ok_or("a file cannot be read")?;
        if !tokens.pair() {
            return Err(format!("{path}: a bracket has no other").into());
        }
        let mut strip = Strip { tokens: &tokens, out: String::new(), last: 0, is_cut: true };
        strip.run(0, tokens.all.len() as Tok);
        for part in [path.as_str(), strip.out.as_str()] {
            packed.extend_from_slice(part.as_bytes());
            packed.push(0);
        }
    }
    let small = miniz_oxide::deflate::compress_to_vec(&packed, 10);
    println!("{count} files, {size} bytes: {} of declarations, {} packed", packed.len(), small.len());
    std::fs::write(out, small)?;
    Ok(())
}
