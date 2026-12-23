//! The type of a TypeScript or JavaScript expression, worked out when a call asks for it: what TypeScript itself does for the part that decides which declaration a call reaches (`docs/design/typescript-types.md`).
//! What it cannot tell is [`Ty::Unknown`], never a guess.

mod calls;
mod expected;
mod expressions;
mod inference;
mod lists;
mod lookup;
mod members;
mod narrowing;
mod parameters;
mod syntax;
mod values;
mod written;

use crate::ambient_modules::is_declared_module;
use crate::ctx::Ctx;
use crate::import_resolver::is_repository_module;
use crate::ts_types::names::{At, FileId, Made, SourceFile, Space};
use crate::ts_types::ty::{Env, Ty};
use codegraph_extract::tsast::Id;
use codegraph_types::Language;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
pub use syntax::member_name;

/// The file that describes JavaScript's own types.
pub const LIB: FileId = 0;
const LIB_SOURCE: &str = include_str!("lib.d.ts");
/// How many steps one question may take.
const FUEL: u32 = 100_000;
/// How many answers are kept before they are all dropped.
const KEPT_ANSWERS: usize = 400_000;

/// Where a declaration is.
#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// A member of a class, an interface or an object, and the type parameters around it.
    Member(At, Env),
    /// The identifier a declaration gives its name to.
    Name(At),
    /// An expression without a name: `export default …`.
    Expr(At),
    Module(FileId),
}

/// What a name leads to.
#[derive(Clone, Debug)]
pub enum Look {
    Found(Vec<Place>),
    /// The type is known and has no such member.
    Missing,
    /// It is declared outside the project.
    Outside,
    Unknown,
}

/// A yes or no that may not be known.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fits {
    Yes,
    No,
    Maybe,
}

struct FileSlot {
    path: String,
    data: Option<Arc<SourceFile>>,
    /// When it was last read.
    used: u64,
}

/// What a question is about, to notice when it comes back to itself.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Ask {
    Expr(At),
    Decl(At),
    Return(At),
    Alias(At),
    Context(At),
    Base(At),
    Parameter(At),
    /// What a type that may contain itself stands for: a written type, a type parameter's bound, or what a class is built on.
    Unfold(At),
}

/// How often a type is looked into inside itself before it counts as one that never ends.
const UNFOLDED: usize = 3;

/// The most questions that may be open at once. One that needs more waits until the question at that depth has been answered on its own.
const DEEPEST: usize = 160;
/// How many questions may be answered on their own first.
const FIRST: usize = 2_000;

/// Which open questions an answer ran into, by their depth.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Met([u64; 3]);

impl Met {
    /// @param depth: the question's depth.
    fn one(depth: usize) -> Met {
        let mut out = Met::default();
        out.0[depth / 64] = 1 << (depth % 64);
        out
    }

    /// @param other: more of them.
    fn with(self, other: Met) -> Met {
        Met(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    /// Only the ones less deep. @param depth: the depth.
    fn below(self, depth: usize) -> Met {
        Met(std::array::from_fn(|i| match depth.saturating_sub(i * 64) {
            0 => 0,
            bits if bits >= 64 => self.0[i],
            bits => self.0[i] & ((1 << bits) - 1),
        }))
    }

    /// The deepest one.
    fn deepest(self) -> Option<usize> {
        (0..3).rev().find(|i| self.0[*i] != 0).map(|i| i * 64 + 63 - self.0[i].leading_zeros() as usize)
    }
}

/// A question that is being answered.
struct Open {
    ask: Ask,
    /// The answers that hold only while this question is open.
    passing: Vec<Ask>,
}

/// Files, each with the hashes of the names it declares.
type Scripts = Vec<(FileId, HashSet<u64>)>;

/// What the last call took: the steps of all its questions, the most of one question, and the most open at once.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Effort {
    pub hardest: u32,
    pub deepest: usize,
    pub steps: u32,
}

/// The files that declare a name for all others.
type Globals = HashMap<(Box<str>, Space), Rc<[FileId]>>;

/// The file that a module's name leads to from a file: outside the project, or not to be found, it is none.
type Modules = HashMap<(FileId, Box<str>), Option<Option<FileId>>>;

/// What is kept between questions.
#[derive(Default)]
pub struct State {
    files: RefCell<Vec<FileSlot>>,
    by_path: RefCell<HashMap<String, FileId>>,
    weight: Cell<usize>,
    clock: Cell<u64>,
    modules: RefCell<Modules>,
    /// The files that declare names for all others, and which of them declare a name.
    scripts: RefCell<Option<Rc<Scripts>>>,
    /// Where a variable is given something, by its declaration.
    writes: RefCell<HashMap<At, Rc<[Id]>>>,
    globals: RefCell<Globals>,
    types: RefCell<HashMap<Ask, Ty>>,
    open: RefCell<Vec<Open>>,
    /// The answers that ran into a question still open, and which.
    passing: RefCell<HashMap<Ask, (Ty, Met)>>,
    /// The open questions that the current answer ran into so far.
    met: Cell<Met>,
    /// The steps the question being answered may still take on its own.
    fuel: Cell<u32>,
    /// What assignments give each class and constructor function of JavaScript.
    made: RefCell<HashMap<At, Rc<Made>>>,
    /// The type parameters that the text of a type names.
    mentioned: RefCell<HashMap<At, Rc<[At]>>>,
    /// The question that has to be answered before the one asked, because it lies too deep in it.
    wanted: Cell<Option<Ask>>,
    effort: Cell<Effort>,
}

/// The checker for one question.
pub struct Checker<'c> {
    pub ctx: &'c Ctx,
    pub state: Rc<State>,
}

/// The most memory the parsed files may take, in bytes.
const FILES_LIMIT: usize = 96 << 20;

/// Whether a file is JavaScript. @param path: the file.
pub fn is_javascript(path: &str) -> bool {
    grammar_of(path) == Some("javascript")
}

/// The grammar a file is read with. @param path: the file.
pub fn grammar_of(path: &str) -> Option<&'static str> {
    let lower = path.to_ascii_lowercase();
    match lower.rsplit('.').next()? {
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "js" | "mjs" | "cjs" | "jsx" => Some("javascript"),
        _ => None,
    }
}

/// Whether the table that extraction made of a file is the one the checker would read. @param path: the file; @param language: what it was indexed as.
pub fn reads_as(path: &str, language: Language) -> bool {
    grammar_of(path).is_some_and(|grammar| match language {
        Language::Jsx => grammar == "javascript",
        _ => grammar == language.as_str(),
    })
}

impl<'c> Checker<'c> {
    /// @param ctx: the resolver's view of the project.
    pub fn new(ctx: &'c Ctx) -> Checker<'c> {
        let state = ctx.memo::<State>();
        if state.files.borrow().is_empty() {
            static LIB: OnceLock<Option<Arc<SourceFile>>> = OnceLock::new();
            let lib = LIB.get_or_init(|| SourceFile::read("lib.d.ts", "typescript", LIB_SOURCE).map(Arc::new)).clone();
            state.files.borrow_mut().push(FileSlot { path: String::new(), data: lib, used: u64::MAX });
        }
        state.effort.set(Effort::default());
        if state.types.borrow().len() > KEPT_ANSWERS {
            state.types.borrow_mut().clear();
        }
        let checker = Checker { ctx, state };
        checker.start();
        checker
    }

    /// Forgets what was under way.
    fn start(&self) {
        self.state.fuel.set(FUEL);
        self.state.met.set(Met::default());
        self.state.wanted.set(None);
        self.state.open.borrow_mut().clear();
        self.state.passing.borrow_mut().clear();
    }

    /// Asks about code of any depth. @param work: the asking, done again after each question that lay too deep in it has been answered.
    pub fn ask<R>(&self, work: impl Fn() -> R) -> R {
        let mut first: Vec<Ask> = Vec::new();
        for _ in 0..FIRST {
            self.start();
            let out = match first.last() {
                Some(ask) => {
                    self.answer(*ask);
                    None
                }
                None => Some(work()),
            };
            match (self.state.wanted.take(), out) {
                (Some(ask), _) if first.contains(&ask) => break,
                (Some(ask), _) => first.push(ask),
                (None, Some(out)) => return out,
                (None, None) => {
                    first.pop();
                }
            }
        }
        self.start();
        work()
    }


    /// The place of a file in the table. @param path: the file.
    pub fn file_id(&self, path: &str) -> FileId {
        if let Some(id) = self.state.by_path.borrow().get(path) {
            return *id;
        }
        let mut files = self.state.files.borrow_mut();
        files.push(FileSlot { path: path.to_string(), data: None, used: 0 });
        let id = files.len() as FileId - 1;
        self.state.by_path.borrow_mut().insert(path.to_string(), id);
        id
    }

    /// The path of a file. @param id: the file.
    pub fn path(&self, id: FileId) -> String {
        self.state.files.borrow()[id as usize].path.clone()
    }

    /// A file's tree and names, none when it cannot be read. @param id: the file.
    pub fn file(&self, id: FileId) -> Option<Arc<SourceFile>> {
        let now = self.state.clock.get() + 1;
        self.state.clock.set(now);
        let path = {
            let mut files = self.state.files.borrow_mut();
            let slot = files.get_mut(id as usize)?;
            if let Some(data) = &slot.data {
                slot.used = slot.used.max(now);
                return Some(Arc::clone(data));
            }
            slot.path.clone()
        };
        let grammar = grammar_of(&path)?;
        let data = self.ctx.parsed().get(&path, || SourceFile::read(&path, grammar, &self.ctx.read_file(&path)?))?;
        self.state.weight.set(self.state.weight.get() + data.ast.weight());
        let mut files = self.state.files.borrow_mut();
        files[id as usize].data = Some(Arc::clone(&data));
        files[id as usize].used = now;
        while self.state.weight.get() > FILES_LIMIT {
            let oldest = files.iter_mut().filter(|f| f.data.is_some() && f.used < now).min_by_key(|f| f.used);
            let Some(slot) = oldest else { break };
            if let Some(gone) = slot.data.take() {
                self.state.weight.set(self.state.weight.get().saturating_sub(gone.ast.weight()));
            }
        }
        Some(data)
    }

    /// The file a module name written in `from` means: `Some(None)` when it is outside the project, none when unknown.
    /// @param from: the file; @param module: the name.
    fn module(&self, from: FileId, module: &str) -> Option<Option<FileId>> {
        let key = (from, Box::<str>::from(module));
        if let Some(known) = self.state.modules.borrow().get(&key) {
            return *known;
        }
        let path = self.path(from);
        let language = if is_javascript(&path) { Language::JavaScript } else { Language::TypeScript };
        let file = self.ctx.resolve_module_file(module, &path, language);
        let is_declared = !module.starts_with(['.', '/']) && is_declared_module(module, &path, self.ctx) && !is_repository_module(module, file.as_deref(), &path, self.ctx);
        let answer = match file {
            _ if is_declared => None,
            Some(file) if grammar_of(&file).is_some() => Some(Some(self.file_id(&file))),
            Some(_) => None,
            None if module.starts_with("node:") || (!module.starts_with(['.', '/', '#', '~', '@']) && self.ctx.is_out_of_repo_import(module, &path, language)) => Some(None),
            None if module.starts_with('@') && self.ctx.is_out_of_repo_import(module, &path, language) => Some(None),
            None => None,
        };
        self.state.modules.borrow_mut().insert(key, answer);
        answer
    }


    /// The work done since this checker was made.
    pub fn effort(&self) -> Effort {
        self.state.effort.get()
    }

    /// Drop every answer that is kept, so the next question is worked out from the start.
    pub fn forget(&self) {
        self.state.types.borrow_mut().clear();
    }

    /// One step of work; false when the question being answered may take no more. A question inside it takes one step of it, answered before or not, so what is kept changes no answer.
    fn spend(&self) -> bool {
        let left = self.state.fuel.get();
        let mut effort = self.state.effort.get();
        effort.steps += 1;
        effort.hardest = effort.hardest.max(FUEL - left + 1);
        self.state.effort.set(effort);
        self.state.fuel.set(left.saturating_sub(1));
        if codegraph_extract::exhausted() {
            self.want(None);
        }
        left > 0 && self.state.wanted.get().is_none()
    }

    /// Notes the innermost question as one to be answered on its own first. @param ask: one that could not be opened.
    fn want(&self, ask: Option<Ask>) {
        let open = self.state.open.borrow();
        let inner = ask.into_iter().chain(open.iter().rev().map(|o| o.ask));
        self.state.wanted.set(inner.into_iter().find(|a| !matches!(a, Ask::Alias(_) | Ask::Unfold(_))));
    }

    /// Opens a question, or has it answered on its own first when too many are open. @param ask: the question.
    fn enter(&self, ask: Ask) -> Option<usize> {
        if self.state.open.borrow().len() >= DEEPEST {
            self.want(Some(ask));
            return None;
        }
        let mut open = self.state.open.borrow_mut();
        open.push(Open { ask, passing: Vec::new() });
        let mut effort = self.state.effort.get();
        effort.deepest = effort.deepest.max(open.len());
        self.state.effort.set(effort);
        Some(open.len() - 1)
    }

    /// Looks into a type that may contain itself. @param key: where the type is written; @param none: what one that never ends gives; @param work: the look.
    fn unfold<R>(&self, key: At, none: R, work: impl FnOnce() -> R) -> R {
        let ask = Ask::Unfold(key);
        let (count, inside) = self.state.open.borrow().iter().enumerate().filter(|(_, o)| o.ask == ask).fold((0, Met::default()), |(count, met), (at, _)| (count + 1, met.with(Met::one(at))));
        if count >= UNFOLDED {
            self.state.met.set(self.state.met.get().with(inside));
            return none;
        }
        let Some(at) = self.enter(ask) else { return none };
        let before = self.state.met.take();
        let out = work();
        self.state.met.set(before.with(self.state.met.get().below(at)));
        self.close(at);
        out
    }

    /// Looks into what a type stands for. @param ty: the type; @param none: what one that never ends gives; @param work: the look.
    fn opened<R>(&self, ty: &Ty, none: R, work: impl FnOnce(&Ty) -> R) -> R {
        match ty {
            Ty::Later(at, _) => self.unfold(*at, none, || work(&self.force(ty))),
            _ => work(ty),
        }
    }

    /// The answer to a question; one that ran into a question still open is kept only as long as that is. @param ask: the question.
    fn answer(&self, ask: Ask) -> Ty {
        if !self.spend() {
            return Ty::Unknown;
        }
        if let Some(known) = self.state.types.borrow().get(&ask) {
            return known.clone();
        }
        if let Some((known, met)) = self.state.passing.borrow().get(&ask) {
            self.state.met.set(self.state.met.get().with(*met));
            return known.clone();
        }
        let met_again = self.state.open.borrow().iter().position(|o| o.ask == ask);
        if let Some(at) = met_again {
            self.state.met.set(self.state.met.get().with(Met::one(at)));
            return Ty::Unknown;
        }
        let Some(at) = self.enter(ask) else { return Ty::Unknown };
        let before = self.state.met.take();
        let left = self.state.fuel.replace(FUEL);
        let ty = match ask {
            Ask::Expr(at) => self.type_of_expr(at),
            Ask::Decl(ident) => self.type_declared(ident),
            Ask::Return(at) => self.inferred_return(at),
            Ask::Context(at) => self.expected_here(at),
            Ask::Base(at) => self.type_of(at),
            Ask::Parameter(at) => self.parameter_here(at),
            Ask::Alias(_) | Ask::Unfold(_) => Ty::Unknown,
        };
        self.state.fuel.set(left);
        let met = self.state.met.get().below(at);
        self.state.met.set(before.with(met));
        self.close(at);
        if self.state.wanted.get().is_some() {
            return ty;
        }
        if let Some(deepest) = met.deepest() {
            self.state.open.borrow_mut()[deepest].passing.push(ask);
            self.state.passing.borrow_mut().insert(ask, (ty.clone(), met));
        } else {
            self.state.types.borrow_mut().insert(ask, ty.clone());
        }
        ty
    }

    /// Closes the questions from a depth on, with the answers that held only for them. @param from: the depth.
    fn close(&self, from: usize) {
        for closed in self.state.open.borrow_mut().drain(from..) {
            for ask in closed.passing {
                self.state.passing.borrow_mut().remove(&ask);
            }
        }
    }
}

/// The names of the global object.
const GLOBAL_OBJECTS: [&str; 4] = ["globalThis", "global", "window", "self"];
