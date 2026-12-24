//! Answers the resolver's questions about Rust: the project is read once for all threads, and a function is gone through when a call in it is first asked about.

use super::cargo;
use super::check::{Answer as Meaning, Checker};
use super::code::has_code;
use super::items::{self, name, DefId, FileText, Index, Name};
use crate::ctx::Ctx;
use crate::type_answers::Answer;
use crate::types::{NodeRef, UnresolvedRef};
use codegraph_extract::rust::library;
use codegraph_types::{EdgeKind, Language, NodeKind, ReferenceKind};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;

/// What the calls in a function mean: for each place where a call or its name begins, the names of the calls there, where those stand, and what they mean, inner calls first. What is named there without being called stands apart.
type Calls = HashMap<(u32, u32, bool), Vec<(Name, u32, Meaning)>>;

/// The Rust code of a project, for all threads of a run.
#[derive(Default)]
pub struct Shared {
    project: OnceLock<Option<Project>>,
    /// The standard library, if another part of the run has begun to read it.
    library: Mutex<Option<Library>>,
}

impl Shared {
    /// Take the library that was begun. @param library: the library.
    pub fn hand_on(&self, library: Option<Library>) {
        *self.library.lock().unwrap_or_else(PoisonError::into_inner) = library;
    }

    /// The index of the standard library.
    fn standard(&self) -> Arc<Index> {
        let begun = self.library.lock().unwrap_or_else(PoisonError::into_inner).take();
        begun.and_then(|library| library.0.join().ok()).unwrap_or_else(|| Arc::new(standard()))
    }
}

/// The standard library's index in the making, by a thread of its own: a run begins it once it knows that there are Rust files, and by the time the first call is asked about it is there.
pub struct Library(JoinHandle<Arc<Index>>);

impl Library {
    /// Begins it if there is anything to use it for. @param files: the files of the run.
    pub fn begin(files: &[String]) -> Option<Library> {
        let is_needed = files.iter().any(|path| path.ends_with(".rs"));
        let thread = std::thread::Builder::new().name("rust-library".to_string());
        is_needed.then(|| thread.spawn(|| Arc::new(standard())).ok().map(Library)).flatten()
    }
}

/// A project that was read.
struct Project {
    index: Arc<Index>,
    files: HashMap<String, File>,
    calls: Mutex<HashMap<DefId, Arc<Calls>>>,
}

/// A file of it.
struct File {
    number: u32,
    text: Arc<str>,
    /// Where each line begins.
    lines: OnceLock<Vec<u32>>,
}

impl File {
    /// @param line: a line, from 1; @param column: a place in it, in the units of UTF-16.
    fn byte_at(&self, line: u32, column: u32) -> Option<u32> {
        let from = *self.lines().get(line.checked_sub(1)? as usize)?;
        let mut left = column as usize;
        let mut byte = from;
        for c in self.text[from as usize..].chars() {
            if left == 0 || c == '\n' {
                break;
            }
            left = left.saturating_sub(c.len_utf16());
            byte += c.len_utf8() as u32;
        }
        (left == 0).then_some(byte)
    }

    fn lines(&self) -> &[u32] {
        self.lines.get_or_init(|| std::iter::once(0).chain(self.text.bytes().zip(1..).filter(|(b, _)| *b == b'\n').map(|(_, next)| next)).collect())
    }

    /// The line a place is on, from 1. @param byte: the place.
    fn line_of(&self, byte: u32) -> u32 {
        self.lines().partition_point(|from| *from <= byte) as u32
    }

    /// The name that begins at a place as it is written, with its `r#` if it has one, which the graph keeps. @param byte: the place.
    fn written_at(&self, byte: u32) -> &str {
        let text = &self.text[byte as usize..];
        let from = if text.starts_with("r#") { 2 } else { 0 };
        &text[..text[from..].find(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(text.len(), |end| from + end)]
    }

    /// The name that begins at a place, without `r#`. @param byte: the place.
    fn name_at(&self, byte: u32) -> &str {
        let name = self.written_at(byte);
        name.strip_prefix("r#").unwrap_or(name)
    }
}

/// The checker of one thread, for one project.
#[derive(Default)]
struct Thread(RefCell<Option<Checker>>);

/// Whether a reference is one the types can settle: a call, a struct that is made, or a function given as a value, in a Rust file. @param r: the reference.
pub fn is_read(r: &UnresolvedRef) -> bool {
    r.language == Language::Rust && r.file_path.ends_with(".rs") && (r.is_kind(EdgeKind::Calls) || r.is_kind(EdgeKind::Instantiates) || r.reference_kind == ReferenceKind::FunctionRef)
}

/// What the types say about a reference. A place that the reader never came to, such as code that the build for Linux with every feature leaves out, is left to the name rules; one that it came to is not, and where it does not know what is called, nothing in the project is.
/// A chain stands at its beginning, and a name in the code of a macro, written `().name`, at itself. @param r: the reference; @param ctx: the resolver's view.
pub fn answer(r: &UnresolvedRef, ctx: &Ctx) -> Answer {
    let parsed = ctx.parsed();
    let Some(project) = parsed.rust.project.get_or_init(|| read(ctx, &parsed.rust)) else { return Answer::Unknown };
    let Some(file) = project.files.get(&r.file_path) else { return Answer::Unknown };
    let Some(byte) = file.byte_at(r.line, r.column) else { return Answer::Unknown };
    let before = r.reference_name.matches("()").count();
    let is_chain = r.reference_name.contains(['.', ':']);
    let is_named = r.reference_name.starts_with("().");
    let tail = r.reference_name.rsplit(['.', ':']).next().unwrap_or("");
    let own = name(tail.strip_prefix("r#").unwrap_or(tail));
    let mut found = Vec::new();
    for body in project.index.body_at(file.number, byte) {
        let calls = project.calls(body, ctx);
        let Some(here) = calls.get(&(file.number, byte, !r.is_kind(EdgeKind::Calls))) else { continue };
        let placed = if is_named { here.iter().find(|(of, at, _)| *of == own && *at == byte) } else { here.get(before).filter(|(of, ..)| is_chain && *of == own) };
        match placed {
            Some((_, _, meaning)) => found.push(*meaning),
            None => found.extend(here.iter().filter(|(of, ..)| *of == own).map(|(_, _, meaning)| *meaning)),
        }
    }
    let mut nodes: Vec<NodeRef> = Vec::new();
    for node in found.iter().filter_map(|meaning| project.node(*meaning, ctx)) {
        if !nodes.iter().any(|known| known.id == node.id) {
            nodes.push(node);
        }
    }
    if !nodes.is_empty() {
        Answer::Declared(nodes)
    } else if found.is_empty() {
        Answer::Unknown
    } else {
        Answer::Outside
    }
}

/// Reads the project's Rust files and its manifests. @param ctx: the resolver's view; @param shared: what the run has.
fn read(ctx: &Ctx, shared: &Shared) -> Option<Project> {
    let mut files: Vec<String> = ctx.get_all_files().into_iter().filter(|path| path.ends_with(".rs")).collect();
    files.sort_unstable();
    // @param path: the file.
    let read = |path: &str| ctx.scan_file(path);
    let packages = cargo::packages(&files, &|path| read(path).map(|text| text.to_string()));
    let texts: Vec<FileText> = files.into_iter().filter_map(|path| read(&path).map(|text| (path, Arc::from(&*text)))).collect();
    let index = Arc::new(items::project(&shared.standard(), &packages, &texts));
    let files = (index.first_file()..).zip(texts).map(|(number, (path, text))| (path, File { number, text, lines: OnceLock::new() })).collect();
    Some(Project { files, index, calls: Mutex::default() })
}

/// What the manifests of a project say about names: its packages, their libraries, their dependencies and the files they name. @param files: the project's files; @param read: reads one.
pub fn crates_said(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> String {
    let mut files: Vec<String> = files.iter().filter(|path| path.ends_with(".rs")).cloned().collect();
    if files.is_empty() {
        return String::new();
    }
    files.sort_unstable();
    let mut packages = cargo::packages(&files, read);
    packages.iter_mut().for_each(|package| package.roots.clear());
    format!("{packages:?}")
}

/// The index of the standard library that comes with the program.
fn standard() -> Index {
    items::library(&library::ROOTS, &library::files())
}

impl Project {
    /// What the calls in a function mean. @param body: the function, constant or static; @param ctx: the resolver's view, which keeps this thread's checker.
    fn calls(&self, body: DefId, ctx: &Ctx) -> Arc<Calls> {
        if let Some(known) = self.calls.lock().unwrap_or_else(PoisonError::into_inner).get(&body) {
            return Arc::clone(known);
        }
        let thread = ctx.memo::<Thread>();
        let mut checker = thread.0.borrow_mut();
        let checker = checker.get_or_insert_with(|| Checker::new(Arc::clone(&self.index)));
        let mut calls = Calls::new();
        if has_code(&self.index, body) {
            checker.check(body);
            let starts = std::mem::take(&mut checker.starts);
            let values = std::mem::take(&mut checker.values);
            let mut answers: Vec<((u32, u32), Meaning)> = std::mem::take(&mut checker.answers).into_iter().collect();
            answers.sort_unstable_by_key(|(place, _)| *place);
            for (place, meaning) in answers {
                let Some(file) = self.files.get(self.index.file(place.0)) else { continue };
                let entry = (name(file.name_at(place.1)), place.1, meaning);
                let is_value = values.contains(&place);
                calls.entry((place.0, place.1, is_value)).or_default().push(entry);
                if let Some(start) = starts.get(&place).filter(|start| **start != place.1) {
                    calls.entry((place.0, *start, is_value)).or_default().push(entry);
                }
            }
        }
        let calls = Arc::new(calls);
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).insert(body, Arc::clone(&calls));
        calls
    }

    /// The graph's node for what a name means. @param meaning: what it means; @param ctx: the resolver's view.
    fn node(&self, meaning: Meaning, ctx: &Ctx) -> Option<NodeRef> {
        let (number, byte) = match meaning {
            Meaning::Def(id) if !self.index.is_std(id) => self.index.written_at(id)?,
            Meaning::Inner(number, byte) => (number, byte),
            _ => return None,
        };
        let path = self.index.file(number);
        let file = self.files.get(path)?;
        let line = file.line_of(byte);
        let mut found = ctx.get_nodes_in_file_named(path, file.written_at(byte));
        found.retain(|n| n.start_line <= line && line <= n.end_line && !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Export | NodeKind::Module));
        found.into_iter().max_by_key(|n| n.start_line)
    }
}
