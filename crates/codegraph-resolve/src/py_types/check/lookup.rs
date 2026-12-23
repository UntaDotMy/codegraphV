//! Where a name leads: to its bindings in a scope, through imports to another file, or out of the project.

use super::{at, is_lib, lib_module, Checker, Target, BUILTINS};
use crate::import_resolver::{python_stdlib_module, resolve_python_module};
use crate::py_types::names::{bind_of, decorators, last_name, Bind, PyFile};
use crate::source_files::{At, FileId};
use codegraph_extract::pyast::{contains, Ast, P};
use codegraph_extract::tsast::{Field, Id};
use codegraph_types::Language;
use std::collections::HashSet;
use std::rc::Rc;

/// A name in the scope that binds it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Symbol {
    pub file: FileId,
    pub scope: Id,
    pub name: Rc<str>,
}

/// What a name or a member leads to.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Place {
    /// What binds it: the identifier, or the attribute that is given a value.
    Bound(At),
    Module(FileId),
    /// A folder without an `__init__.py`: its dotted name, and the file that imports it.
    Package(Rc<str>, FileId),
}

/// The outcome of following a name or a member.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Look {
    Found(Vec<Place>),
    /// There is no such name in what was looked into.
    Missing,
    /// It is declared outside the project.
    Outside,
    Unknown,
}

/// Where a name is used.
#[derive(Clone, Copy, Debug)]
pub enum Use {
    /// By the scope's own code, at a node.
    Here(Id),
    /// By a function inside the scope, which runs later.
    Later(Id),
    /// From outside the scope, once its code has run.
    Elsewhere,
}

/// How many imports a name is followed through.
const HOPS: usize = 24;

/// The names Python has built in that `builtins.pyi` leaves out.
const OTHER_BUILTINS: [&str; 41] = [
    "abs", "aiter", "anext", "ascii", "bin", "breakpoint", "chr", "compile", "copyright", "credits", "delattr", "dir", "divmod", "eval", "exec", "exit", "format", "globals", "hash", "help", "hex", "id", "input",
    "license", "locals", "memoryview", "oct", "ord", "pow", "quit", "repr", "round", "setattr", "vars", "__import__", "__file__", "__name__", "__doc__", "__path__", "__spec__", "__debug__",
];

/// Whether a name is one that Python has built in and `builtins.pyi` leaves out: the rest of the functions, and the exceptions. @param name: the name.
fn is_other_builtin(name: &str) -> bool {
    OTHER_BUILTINS.contains(&name) || name.starts_with(|c: char| c.is_ascii_uppercase()) && (name.ends_with("Error") || name.ends_with("Warning") || name.ends_with("Exit") || matches!(name, "KeyboardInterrupt" | "StopIteration" | "StopAsyncIteration" | "NotImplemented"))
}

/// The module an import statement names. @param ast: the tree; @param statement: a `from … import`.
fn module_named(ast: &Ast, statement: Id) -> &str {
    ast.child(statement, Field::ModuleName).map_or("__future__", |m| ast.text(m))
}

/// The dotted name in a dotted or an aliased one, without blanks. @param ast: the tree; @param node: the name of an import.
fn dotted(ast: &Ast, node: Id) -> String {
    let name = if ast.kind(node) == P::AliasedImport { ast.child(node, Field::Name).unwrap_or(node) } else { node };
    ast.text(name).split_whitespace().collect()
}

impl Checker<'_> {
    /// The file a module's name means. @param from: the file that imports it; @param module: the name.
    pub(super) fn module(&self, from: FileId, module: &str) -> Target {
        let key: (FileId, Box<str>) = (from, module.into());
        if let Some(known) = self.state.modules.borrow().get(&key) {
            return known.clone();
        }
        let answer = self.find_module(from, module);
        self.state.modules.borrow_mut().insert(key, answer.clone());
        answer
    }

    /// Looks for the file a module's name means. A folder without `__init__.py` gives way to a module of that name anywhere on the path; a name whose first part nothing in the project has is from outside. @param from: the file that imports it; @param module: the name.
    fn find_module(&self, from: FileId, module: &str) -> Target {
        if is_lib(from) {
            return lib_module(module).map_or(Target::Outside, Target::File);
        }
        let path = self.path(from);
        if let Some(file) = resolve_python_module(module, &path, self.ctx) {
            return Target::File(self.file_id(&file));
        }
        if python_stdlib_module(module) || self.ctx.is_out_of_repo_import(module, &path, Language::Python) {
            return lib_module(module).map_or(Target::Outside, Target::File);
        }
        let layout = self.layout();
        if layout.has_folder(module, &path) {
            return Target::Folder;
        }
        let first = module.split('.').next().unwrap_or("");
        match first.is_empty() || layout.names.contains(first) {
            false if module == "typing_extensions" || !layout.renames => lib_module(module).map_or(Target::Outside, Target::File),
            _ => Target::Unknown,
        }
    }

    /// The folders and the names of the project's Python files.
    fn layout(&self) -> Rc<Layout> {
        if let Some(known) = &*self.state.layout.borrow() {
            return Rc::clone(known);
        }
        let mut out = Layout::default();
        for file in self.ctx.known_files().iter().flat_map(|files| files.iter()) {
            let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
            if !out.folders.contains(folder) {
                out.names.extend(folder.split('/').map(Into::into));
                out.folders.insert(folder.into());
                let mut inner = folder;
                while let Some((above, _)) = inner.rsplit_once('/').filter(|(above, _)| !out.folders.contains(*above)) {
                    out.folders.insert(above.into());
                    inner = above;
                }
            }
            out.names.insert(name.split('.').next().unwrap_or(name).into());
        }
        // @param file: a build file; @param word: what it says where a package's folder has another name.
        let says = |file: &str, word: &str| self.ctx.read_file(file).is_some_and(|text| text.contains(word));
        out.renames = self.ctx.file_exists("__init__.py") || says("setup.py", "package_dir") || says("setup.cfg", "package_dir") || says("pyproject.toml", "package-dir") || self.ctx.known_files().is_none();
        let out = Rc::new(out);
        *self.state.layout.borrow_mut() = Some(Rc::clone(&out));
        out
    }

    /// What a module's name leads to as a value. @param from: the file that imports it; @param module: the name.
    fn module_place(&self, from: FileId, module: &str) -> Look {
        match self.module(from, module) {
            Target::File(file) => Look::Found(vec![Place::Module(file)]),
            Target::Folder => Look::Found(vec![Place::Package(module.into(), from)]),
            Target::Outside => Look::Outside,
            Target::Unknown => Look::Unknown,
        }
    }

    /// The scope a name is looked up in where it is used; none when the file does not bind it there. In a class's body a name that is not bound yet is the one around the class. @param data: the file; @param node: the identifier.
    pub(super) fn scope_named(&self, data: &PyFile, node: Id) -> Option<Id> {
        let ast = &data.ast;
        let name = ast.text(node);
        let mut from = node;
        loop {
            let scope = data.scope_of(name, from)?;
            let is_later = ast.kind(scope) == P::Class && !data.bindings(scope, name).any(|id| id < node && !is_overwritten_after(ast, id, node) || matches!(bind_of(ast, id), Bind::TypeParameter(_)));
            if !is_later {
                return Some(scope);
            }
            from = scope;
        }
    }

    /// Where a name leads from where it is used. @param place: the identifier.
    pub(super) fn named(&self, place: At) -> Look {
        let Some(data) = self.file(place.file) else { return Look::Unknown };
        let name = data.ast.text(place.node);
        match self.scope_named(&data, place.node) {
            Some(scope) => {
                let is_same_code = super::flow::outermost_function(&data.ast, place.node, scope).is_none();
                self.follow(&Symbol { file: place.file, scope, name: name.into() }, if is_same_code { Use::Here(place.node) } else { Use::Later(place.node) }, 0)
            }
            None => self.unbound(place.file, name, 0),
        }
    }

    /// Where a name leads that no scope of the file binds: through `import *`, or to what is built in. @param file: the file; @param name: the name; @param hops: how many imports were passed.
    pub(super) fn unbound(&self, file: FileId, name: &str, hops: usize) -> Look {
        let is_known = self.file(BUILTINS).is_some_and(|lib| lib.bindings(0, name).next().is_some());
        match self.starred(file, name, hops) {
            Look::Missing => {}
            Look::Outside if is_known => {}
            look => return look,
        }
        match is_known {
            true if file != BUILTINS => self.follow(&Symbol { file: BUILTINS, scope: 0, name: name.into() }, Use::Elsewhere, hops + 1),
            _ if is_other_builtin(name) => Look::Outside,
            _ => Look::Unknown,
        }
    }

    /// Where a name leads through the `import *` of a file; a module that lies in such a package is no name of it. The library's files are written down in part, so a name they lack may be a built-in one. @param file: the file; @param name: the name; @param hops: how many imports were passed.
    fn starred(&self, file: FileId, name: &str, hops: usize) -> Look {
        let Some(data) = self.file(file).filter(|_| hops < HOPS) else { return Look::Missing };
        let mut rest = Look::Missing;
        for star in data.stars.iter().rev() {
            match self.module(file, module_named(&data.ast, *star)) {
                Target::File(module) => match self.bound_or_starred(module, name, hops + 1) {
                    Look::Missing => {}
                    Look::Outside if is_lib(module) => rest = if is_lib(file) { rest } else { Look::Outside },
                    look => return look,
                },
                Target::Outside if name.starts_with('_') => {}
                Target::Outside => rest = Look::Outside,
                Target::Folder | Target::Unknown => rest = Look::Unknown,
            }
        }
        rest
    }

    /// Where a name of a module leads for those who import it. @param module: the file; @param name: the name; @param hops: how many imports were passed.
    pub(super) fn exported(&self, module: FileId, name: &str, hops: usize) -> Look {
        match self.bound_or_starred(module, name, hops) {
            Look::Missing => self.submodule(module, name),
            look => look,
        }
    }

    /// Where a name leads that a module binds, itself or by `import *`. @param module: the file; @param name: the name; @param hops: how many imports were passed.
    fn bound_or_starred(&self, module: FileId, name: &str, hops: usize) -> Look {
        let Some(data) = self.file(module) else { return Look::Unknown };
        if data.bindings(0, name).next().is_some() {
            return self.follow(&Symbol { file: module, scope: 0, name: name.into() }, Use::Elsewhere, hops);
        }
        self.starred(module, name, hops)
    }

    /// A module inside a package. @param package: the package's file; @param name: the module's name.
    fn submodule(&self, package: FileId, name: &str) -> Look {
        if is_lib(package) || !self.path(package).ends_with("__init__.py") {
            return if is_lib(package) { Look::Outside } else { Look::Missing };
        }
        match self.module(package, &format!(".{name}")) {
            Target::File(file) => Look::Found(vec![Place::Module(file)]),
            Target::Folder => Look::Found(vec![Place::Package(format!(".{name}").into(), package)]),
            _ => Look::Missing,
        }
    }

    /// Where a member of a module leads. @param module: the module; @param name: the member.
    pub(super) fn module_member(&self, module: FileId, name: &str) -> Look {
        self.exported(module, name, 0)
    }

    /// Where a member of a folder of modules leads. A folder has nothing but modules in it, so any other name means another package. @param package: the folder's dotted name; @param from: the file that imports it; @param name: the member.
    pub(super) fn package_member(&self, package: &str, from: FileId, name: &str) -> Look {
        let dot = if package.ends_with('.') { "" } else { "." };
        match self.module_place(from, &format!("{package}{dot}{name}")) {
            Look::Unknown if !package.starts_with('.') && !self.layout().renames => Look::Outside,
            look => look,
        }
    }

    /// What binds a symbol, through imports. @param symbol: the symbol; @param user: where it is used; @param hops: how many imports were passed.
    pub(super) fn follow(&self, symbol: &Symbol, user: Use, hops: usize) -> Look {
        if hops > HOPS || !self.spend() {
            return Look::Unknown;
        }
        let Some(data) = self.file(symbol.file) else { return Look::Unknown };
        let (mut found, mut rest) = (Vec::new(), Look::Missing);
        for ident in reaching(&data, symbol.scope, &symbol.name, user) {
            let look = match bind_of(&data.ast, ident) {
                Bind::Import(name) => self.imported(symbol.file, &data, name),
                Bind::From(name) => self.taken_from(symbol.file, &data, name, hops + 1),
                _ => Look::Found(vec![Place::Bound(at(symbol.file, ident))]),
            };
            match look {
                Look::Found(places) => found.extend(places.into_iter().filter(|p| !found.contains(p)).collect::<Vec<_>>()),
                Look::Missing => rest = Look::Unknown,
                look => rest = look,
            }
        }
        if found.is_empty() { rest } else { Look::Found(found) }
    }

    /// The definition of a name at the top of a file that an import of the file from itself means. @param file: the file; @param data: its tree; @param import: the import's name; @param member: the name.
    fn other_binding(&self, file: FileId, data: &PyFile, import: Id, member: &str) -> Option<Id> {
        // @param id: a binding of the name.
        let is_other = |id: &Id| !matches!(bind_of(&data.ast, *id), Bind::Import(name) | Bind::From(name) if name == import);
        data.bindings(0, member).filter(is_other).last().filter(|_| !is_lib(file))
    }

    /// What `import a.b` or `import a.b as c` binds. @param file: the file; @param data: its tree; @param name: the dotted or aliased name.
    pub(super) fn imported(&self, file: FileId, data: &PyFile, name: Id) -> Look {
        let module = dotted(&data.ast, name);
        let is_whole = data.ast.kind(name) == P::AliasedImport;
        let first = module.split('.').next().unwrap_or("");
        self.module_place(file, if is_whole { &module } else { first })
    }

    /// What `from m import x` binds. A module may import from itself, as under `if __name__ == "__main__"`. @param file: the file; @param data: its tree; @param name: the dotted or aliased name; @param hops: how many imports were passed.
    pub(super) fn taken_from(&self, file: FileId, data: &PyFile, name: Id, hops: usize) -> Look {
        let ast = &data.ast;
        let module = module_named(ast, ast.parent(name));
        let member = dotted(ast, name);
        match self.module(file, module) {
            Target::File(target) if target == file => match (self.other_binding(file, data, name, &member), self.submodule(file, &member)) {
                (Some(own), _) => Look::Found(vec![Place::Bound(at(file, own))]),
                (None, Look::Missing) => Look::Unknown,
                (None, look) => look,
            },
            Target::File(target) => match self.exported(target, &member, hops) {
                Look::Missing => Look::Unknown,
                look => look,
            },
            Target::Folder => self.package_member(module, file, &member),
            Target::Outside => Look::Outside,
            Target::Unknown => Look::Unknown,
        }
    }
}

/// The names a project's modules may go by.
#[derive(Default)]
pub struct Layout {
    /// The folders that hold a Python file, and those above them.
    folders: HashSet<Box<str>>,
    /// The parts of the folders' paths, and the files' names without their ending.
    names: HashSet<Box<str>>,
    /// Whether a package may go by another name than its folder.
    renames: bool,
}

impl Layout {
    /// Whether a folder is what a module's name means: with dots before it the one at that place, otherwise any whose path ends so. @param module: the name; @param from: the path of the file that imports it.
    fn has_folder(&self, module: &str, from: &str) -> bool {
        let name = module.trim_start_matches('.');
        let inner = name.replace('.', "/");
        let levels = module.len() - name.len();
        if levels == 0 {
            return self.folders.iter().any(|f| f.strip_suffix(&*inner).is_some_and(|before| before.is_empty() || before.ends_with('/')));
        }
        let mut parts: Vec<&str> = from.split('/').collect();
        if parts.len() < levels {
            return false;
        }
        parts.truncate(parts.len() - levels);
        parts.extend(Some(&*inner).filter(|inner| !inner.is_empty()));
        self.folders.contains(&*parts.join("/"))
    }
}

/// Whether a definition only adds to an earlier one of its name: the setter of a property. @param ast: the tree; @param definition: the function.
pub(super) fn adds_to_earlier(ast: &Ast, definition: Id) -> bool {
    let name = ast.child(definition, Field::Name).map_or("", |n| ast.text(n));
    decorators(ast, definition).iter().any(|d| {
        ast.kind(*d) == P::Attribute && matches!(last_name(ast, *d), "setter" | "deleter" | "getter") && ast.child(*d, Field::Object).is_some_and(|o| last_name(ast, o) == name)
    })
}

/// Whether a function is one of the forms that `@overload` lists. @param ast: the tree; @param definition: the function.
pub(super) fn is_overload(ast: &Ast, definition: Id) -> bool {
    decorators(ast, definition).iter().any(|d| last_name(ast, *d) == "overload")
}

/// The bindings of a name that can still hold where it is used: the last one that always runs before, and those after it that may run.
/// @param data: the file; @param scope: the scope; @param name: the name; @param user: where it is used.
pub(super) fn reaching(data: &PyFile, scope: Id, name: &str, user: Use) -> Vec<Id> {
    let ast = &data.ast;
    let node = match user {
        Use::Here(node) | Use::Later(node) => Some(node),
        Use::Elsewhere => None,
    };
    let all: Vec<Id> = data
        .bindings(scope, name)
        .filter(|id| match bind_of(ast, *id) {
            Bind::Function(node) => !adds_to_earlier(ast, node),
            Bind::Deleted | Bind::Augmented(_) => false,
            _ => true,
        })
        .filter(|id| !node.is_some_and(|node| are_apart(ast, scope, *id, node)))
        .collect();
    let before: Vec<Id> = match user {
        Use::Here(user) => all.iter().copied().filter(|id| *id < user && !is_overwritten_after(ast, *id, user)).collect(),
        Use::Later(_) | Use::Elsewhere => all.clone(),
    };
    let mut out: Vec<Id> = Vec::new();
    for id in if before.is_empty() { all } else { before }.into_iter().rev() {
        let is_form = matches!(bind_of(ast, id), Bind::Function(node) if is_overload(ast, node));
        if is_form && !out.is_empty() {
            continue;
        }
        out.push(id);
        if always_runs(ast, scope, id, node) {
            break;
        }
    }
    out.reverse();
    out
}

/// Whether two nodes of a scope stand in branches of one `if` or `match` of which only one runs. What an `elif` tests has run where a later branch is taken. @param ast: the tree; @param scope: the scope; @param a: one node; @param b: the other.
fn are_apart(ast: &Ast, scope: Id, a: Id, b: Id) -> bool {
    // @param outer: a node around `a`.
    let in_scope = |outer: &Id| *outer != scope;
    let around = ast.ancestors(a).take_while(in_scope).find(|outer| contains(ast, *outer, b));
    let Some(choice) = around.filter(|outer| matches!(ast.kind(*outer), P::If | P::Match | P::Block)) else { return false };
    // @param block: what `outer` directly holds; @param node: the node in it.
    let is_branch = |block: Id, node: Id| match ast.kind(block) {
        P::Block | P::Else | P::Case => true,
        P::Elif => ast.children(block).last().is_some_and(|body| contains(ast, body, node)),
        _ => false,
    };
    let (one, other) = (block_of(ast, choice, a), block_of(ast, choice, b));
    let is_choice = ast.kind(choice) != P::Block || ast.kind(one) == P::Case && ast.kind(other) == P::Case;
    let runs_again = ast.ancestors(choice).take_while(in_scope).any(|outer| matches!(ast.kind(outer), P::For | P::While));
    is_choice && one != other && is_branch(one, a) && is_branch(other, b) && !runs_again
}

/// Whether a name is bound by the very statement that uses it, after the use: `x = x.y`. @param ast: the tree; @param id: the binding; @param user: the use.
pub(super) fn is_overwritten_after(ast: &Ast, id: Id, user: Id) -> bool {
    match bind_of(ast, id) {
        Bind::Assignment(node) | Bind::Augmented(node) => contains(ast, node, user),
        Bind::Function(node) | Bind::Class(node) => ast.child(node, Field::Body).is_some_and(|body| user < body) && contains(ast, node, user),
        _ => false,
    }
}

/// Whether a binding is made whenever its scope's code gets as far as the use. What a function binds with `global` is bound once it is called. @param ast: the tree; @param scope: the scope; @param id: the binding; @param user: the use.
fn always_runs(ast: &Ast, scope: Id, id: Id, user: Option<Id>) -> bool {
    for outer in ast.ancestors(id) {
        if outer == scope {
            return true;
        }
        let is_choice = match ast.kind(outer) {
            P::If | P::Elif | P::Else | P::For | P::While | P::Try | P::Except | P::ExceptGroup | P::Case | P::Match | P::Conditional | P::Boolean => true,
            P::Function => ast.child(outer, Field::Name) != Some(id),
            _ => false,
        };
        if is_choice && !user.is_some_and(|user| contains(ast, block_of(ast, outer, id), user)) {
            return false;
        }
    }
    true
}

/// The block of a compound statement that a node lies in. @param ast: the tree; @param outer: the statement; @param inner: the node.
fn block_of(ast: &Ast, outer: Id, inner: Id) -> Id {
    ast.children(outer).find(|child| contains(ast, *child, inner)).unwrap_or(outer)
}

