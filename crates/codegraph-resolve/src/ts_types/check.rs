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
use crate::questions::{Asked, Effort, Questions};
use crate::source_files::Files;
use crate::ts_types::names::{At, FileId, Made, SourceFile, Space};
use crate::ts_types::ty::{Env, Ty};
use codegraph_extract::tsast::Id;
use codegraph_types::Language;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
pub use syntax::member_name;

/// The file that describes JavaScript's own types.
pub const LIB: FileId = 0;
const LIB_SOURCE: &str = include_str!("lib.d.ts");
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

/// What a question is about, to notice when it comes back to itself.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ask {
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

impl Asked for Ask {
    fn stands_alone(self) -> bool {
        !matches!(self, Ask::Alias(_) | Ask::Unfold(_))
    }
}

/// Files, each with the hashes of the names it declares.
type Scripts = Vec<(FileId, HashSet<u64>)>;

/// The files that declare a name for all others.
type Globals = HashMap<(Box<str>, Space), Rc<[FileId]>>;

/// The file that a module's name leads to from a file: outside the project, or not to be found, it is none.
type Modules = HashMap<(FileId, Box<str>), Option<Option<FileId>>>;

/// What is kept between questions.
#[derive(Default)]
pub struct State {
    files: Files<SourceFile>,
    modules: RefCell<Modules>,
    /// The files that declare names for all others, and which of them declare a name.
    scripts: RefCell<Option<Rc<Scripts>>>,
    /// Where a variable is given something, by its declaration.
    writes: RefCell<HashMap<At, Rc<[Id]>>>,
    globals: RefCell<Globals>,
    questions: Questions<Ask, Ty>,
    /// What assignments give each class and constructor function of JavaScript.
    made: RefCell<HashMap<At, Rc<Made>>>,
    /// The type parameters that the text of a type names.
    mentioned: RefCell<HashMap<At, Rc<[At]>>>,
}

/// The checker for one question.
pub struct Checker<'c> {
    pub ctx: &'c Ctx,
    pub state: Rc<State>,
}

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
        if state.files.is_empty() {
            static LIB: OnceLock<Option<Arc<SourceFile>>> = OnceLock::new();
            let lib = LIB.get_or_init(|| SourceFile::read("lib.d.ts", "typescript", LIB_SOURCE).map(Arc::new)).clone();
            state.files.add_own(lib);
        }
        state.questions.begin();
        Checker { ctx, state }
    }

    /// Asks about code of any depth. @param work: the asking.
    pub fn ask<R>(&self, work: impl Fn() -> R) -> R {
        self.state.questions.ask(work, |ask| self.answer(ask))
    }

    /// The place of a file in the table. @param path: the file.
    pub fn file_id(&self, path: &str) -> FileId {
        self.state.files.id(path)
    }

    /// The path of a file. @param id: the file.
    pub fn path(&self, id: FileId) -> String {
        self.state.files.path(id)
    }

    /// A file's tree and names, none when it cannot be read. @param id: the file.
    pub fn file(&self, id: FileId) -> Option<Arc<SourceFile>> {
        self.state.files.get(id, |path| {
            let grammar = grammar_of(path)?;
            self.ctx.parsed().scripts.get(path, || SourceFile::read(path, grammar, &self.ctx.read_file(path)?))
        })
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
        self.state.questions.effort()
    }

    /// Drop every answer that is kept, so the next question is worked out from the start.
    pub fn forget(&self) {
        self.state.questions.forget();
    }

    /// One step of work; false when the question being answered may take no more.
    fn spend(&self) -> bool {
        self.state.questions.spend()
    }

    /// Looks into a type that may contain itself. @param key: where the type is written; @param none: what one that never ends gives; @param work: the look.
    fn unfold<R>(&self, key: At, none: R, work: impl FnOnce() -> R) -> R {
        self.state.questions.unfold(Ask::Unfold(key), none, work)
    }

    /// Looks into what a type stands for. @param ty: the type; @param none: what one that never ends gives; @param work: the look.
    fn opened<R>(&self, ty: &Ty, none: R, work: impl FnOnce(&Ty) -> R) -> R {
        match ty {
            Ty::Later(at, _) => self.unfold(*at, none, || work(&self.force(ty))),
            _ => work(ty),
        }
    }

    /// The answer to a question. @param ask: the question.
    fn answer(&self, ask: Ask) -> Ty {
        self.state.questions.answer(ask, Ty::Unknown, || match ask {
            Ask::Expr(at) => self.type_of_expr(at),
            Ask::Decl(ident) => self.type_declared(ident),
            Ask::Return(at) => self.inferred_return(at),
            Ask::Context(at) => self.expected_here(at),
            Ask::Base(at) => self.type_of(at),
            Ask::Parameter(at) => self.parameter_here(at),
            Ask::Alias(_) | Ask::Unfold(_) => Ty::Unknown,
        })
    }
}

/// The names of the global object.
const GLOBAL_OBJECTS: [&str; 4] = ["globalThis", "global", "window", "self"];
