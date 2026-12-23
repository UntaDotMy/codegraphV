//! Reads what Python expressions are from annotations, assignments and return statements, on demand.
//! Whatever cannot be worked out is `Unknown`: a wrong answer would be worse than none.

mod calls;
mod expressions;
mod flow;
mod inference;
mod lookup;
mod members;
mod narrowing;
mod parameters;
mod written;

pub use super::names::at;
pub use lookup::{Look, Place};

use super::names::{bind_of, Bind, PyFile};
use super::ty::Ty;
use crate::ctx::Ctx;
use crate::questions::{Asked, Effort, Questions};
use crate::source_files::{At, FileId, Files};
use codegraph_extract::pyast::P;
use codegraph_extract::tsast::Id;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

/// A variable, or a member of what it holds, in the scope that binds it or a function that reads it: what `flow` follows.
pub(super) struct Key {
    file: FileId,
    scope: Id,
    /// The scope that binds the name: `scope`, or one around that function.
    owner: Id,
    /// `x`, or `x.y.z`.
    path: Box<str>,
    /// Where it may change or be told apart, in order.
    spots: Rc<[Id]>,
}

/// A question whose answer is kept.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ask {
    Expr(At),
    /// What a binding gives: the identifier or the attribute that is bound.
    Bound(At),
    /// What a name of a module or a class, or the member of an object, is for those who take it from there: its first binding.
    Symbol(At),
    /// What a key holds after a statement.
    After(u32, Id),
    /// What a key holds where a loop's body starts.
    Loop(u32, Id),
    /// The type an annotation writes.
    Written(At),
    /// What a function's calls give.
    Returned(At),
    /// A function or a class with its decorators around it.
    Decorated(At),
    Parameter(At),
    /// The classes a class takes its members from, itself first.
    Order(At),
    /// The type variables of a class.
    Variables(At),
}

impl Asked for Ask {
    fn stands_alone(self) -> bool {
        true
    }
}

/// The parts of Python's own library, and of pytest, that hand on types of the project, by module.
const LIB: [(&str, &str); 14] = [
    ("builtins", include_str!("lib/builtins.pyi")),
    ("typing", include_str!("lib/typing.pyi")),
    ("functools", include_str!("lib/functools.pyi")),
    ("contextlib", include_str!("lib/contextlib.pyi")),
    ("collections", include_str!("lib/collections.pyi")),
    ("itertools", include_str!("lib/itertools.pyi")),
    ("copy", include_str!("lib/copy.pyi")),
    ("enum", include_str!("lib/enum.pyi")),
    ("dataclasses", include_str!("lib/dataclasses.pyi")),
    ("weakref", include_str!("lib/weakref.pyi")),
    ("asyncio", include_str!("lib/asyncio.pyi")),
    ("contextvars", include_str!("lib/contextvars.pyi")),
    ("unittest", include_str!("lib/unittest.pyi")),
    ("pytest", include_str!("lib/pytest.pyi")),
];

/// The built-in names' file.
pub(super) const BUILTINS: FileId = 0;
/// The file of `typing`.
pub(super) const TYPING: FileId = 1;

/// Whether a file is a part of Python's own library. @param file: the file.
pub fn is_lib(file: FileId) -> bool {
    (file as usize) < LIB.len()
}

/// The library's file for a module's name. @param module: the name.
fn lib_module(module: &str) -> Option<FileId> {
    let name = match module {
        "typing_extensions" | "collections.abc" | "abc" => "typing",
        "asyncio.tasks" | "asyncio.futures" => "asyncio",
        "unittest.case" => "unittest",
        name => name,
    };
    LIB.iter().position(|(n, _)| *n == name).map(|i| i as FileId)
}

/// What a module's name leads to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Target {
    File(FileId),
    /// A folder without an `__init__.py`.
    Folder,
    Outside,
    Unknown,
}

/// A name asked about at a node of a file.
type NameAt = (FileId, Id, Box<str>);

/// What is kept between questions.
#[derive(Default)]
pub struct State {
    files: Files<PyFile>,
    questions: Questions<Ask, Ty>,
    modules: RefCell<HashMap<(FileId, Box<str>), Target>>,
    layout: RefCell<Option<Rc<lookup::Layout>>>,
    keys: RefCell<Vec<Rc<Key>>>,
    key_ids: RefCell<HashMap<NameAt, Option<u32>>>,
}

/// The checker for one question.
pub struct Checker<'c> {
    pub ctx: &'c Ctx,
    pub state: Rc<State>,
}

/// Both types together. @param before: one; @param now: the other.
fn joined(before: &Ty, now: &Ty) -> Ty {
    super::ty::union([before.clone(), now.clone()])
}

/// Whether a file is one the reader takes. @param path: the file.
pub fn is_python(path: &str) -> bool {
    path.rsplit('.').next().is_some_and(|end| end.eq_ignore_ascii_case("py") || end.eq_ignore_ascii_case("pyi"))
}

impl<'c> Checker<'c> {
    /// @param ctx: the resolver's view of the project.
    pub fn new(ctx: &'c Ctx) -> Checker<'c> {
        let state = ctx.memo::<State>();
        if state.files.is_empty() {
            static READ: OnceLock<Vec<Option<Arc<PyFile>>>> = OnceLock::new();
            for file in READ.get_or_init(|| LIB.iter().map(|(name, source)| PyFile::read(name, source).map(Arc::new)).collect()) {
                state.files.add_own(file.clone());
            }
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
    pub fn file(&self, id: FileId) -> Option<Arc<PyFile>> {
        self.state.files.get(id, |path| {
            let read = || PyFile::read(path, &self.ctx.read_file(path)?);
            is_python(path).then(|| self.ctx.parsed().python.get(path, read))?
        })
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

    /// The kind of a node. @param place: the node.
    pub fn kind(&self, place: At) -> P {
        self.file(place.file).map_or(P::Other, |file| file.ast.kind(place.node))
    }

    /// The answer to a question. @param ask: the question.
    fn answer(&self, ask: Ask) -> Ty {
        let questions = &self.state.questions;
        match ask {
            Ask::Loop(key, node) => questions.settle(ask, Ty::Never, Ty::Unknown, joined, || self.loop_state(key, node)),
            Ask::Returned(place) => questions.settle(ask, Ty::Never, Ty::Unknown, joined, || self.returned_by(place)),
            Ask::Symbol(place) => questions.settle(ask, Ty::Never, Ty::Unknown, joined, || self.symbol_type(place)),
            Ask::Expr(place) => questions.settle(ask, Ty::Never, Ty::Unknown, joined, || self.type_of_expr(place)),
            Ask::Bound(place) => questions.settle(ask, Ty::Never, Ty::Unknown, joined, || self.bound_type(place)),
            Ask::After(key, node) => questions.settle(ask, Ty::Never, Ty::Unknown, joined, || self.state_after(key, node)),
            _ => questions.answer(ask, Ty::Unknown, || match ask {
                Ask::Written(place) => self.type_written(place),
                Ask::Decorated(place) => self.decorated(place),
                Ask::Parameter(place) => self.parameter_type(place),
                Ask::Order(class) => self.order_of(class),
                Ask::Variables(class) => self.variables_of(class),
                _ => Ty::Unknown,
            }),
        }
    }

    /// The type of an expression. @param place: the expression.
    pub fn expr(&self, place: At) -> Ty {
        self.answer(Ask::Expr(place))
    }

    /// The class or the function that a name of the library declares. @param file: the library's file; @param name: the name.
    fn lib(&self, file: FileId, name: &str) -> Option<At> {
        let data = self.file(file)?;
        let ident = data.bindings(0, name).last()?;
        match bind_of(&data.ast, ident) {
            Bind::Class(node) | Bind::Function(node) => Some(at(file, node)),
            _ => None,
        }
    }

    /// An instance of a class of the library. @param file: the library's file; @param name: the class; @param args: its type arguments.
    fn lib_instance(&self, file: FileId, name: &str, args: impl IntoIterator<Item = Ty>) -> Ty {
        self.lib(file, name).map_or(Ty::Outside, |class| super::ty::instance(class, args))
    }

    /// An instance of a built-in class. @param name: the class; @param args: its type arguments.
    fn builtin(&self, name: &str, args: impl IntoIterator<Item = Ty>) -> Ty {
        self.lib_instance(BUILTINS, name, args)
    }

    /// The name of a class or a function of the library; none for one of the project. @param place: its definition.
    fn lib_name(&self, place: At) -> Option<Box<str>> {
        if !is_lib(place.file) {
            return None;
        }
        self.name_of(place)
    }

    /// The name of a class or a function. @param place: its definition.
    pub fn name_of(&self, place: At) -> Option<Box<str>> {
        let file = self.file(place.file)?;
        let name = file.ast.child(place.node, codegraph_extract::tsast::Field::Name)?;
        Some(file.ast.text(name).into())
    }
}
