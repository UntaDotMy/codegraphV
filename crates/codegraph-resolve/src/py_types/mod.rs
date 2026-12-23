//! What a Python call reaches, read from the annotations, the assignments and the return statements it depends on, wherever they are (`docs/design/python-types.md`).
//! The strategies that go by names see one line at a time. This answers only what it can work out.

pub mod check;
pub mod names;
pub mod ty;

use crate::ctx::Ctx;
use crate::source_files::At;
use crate::type_answers::{is_unnamed, Answer};
use crate::types::{NodeRef, UnresolvedRef};
use check::{is_lib, is_python, Checker, Look, Place};
use codegraph_extract::pyast::{Ast, P};
use codegraph_extract::pyshape;
use codegraph_extract::tsast::{Field, Id};
use codegraph_types::{EdgeKind, Language, NodeKind};
use names::{bind_of, last_name, Bind};
use std::collections::HashSet;
use ty::{members, Ty};

/// The declarations of the project's Python files, read as often as asked and parsed once.
pub struct Declarations<'a>(Checker<'a>);

impl<'a> Declarations<'a> {
    /// @param ctx: the resolver's view.
    pub fn new(ctx: &'a Ctx) -> Declarations<'a> {
        Declarations(Checker::new(ctx))
    }

    /// Add to `found` the names a file declares by one of `names`; whether it is a Python file and could be read. @param path: the file; @param names: hashes of names; @param found: where to.
    pub fn dependents(&self, path: &str, names: &HashSet<u64>, found: &mut HashSet<u64>) -> bool {
        let file = is_python(path).then(|| self.0.file(self.0.file_id(path))).flatten();
        found.extend(file.iter().flat_map(|file| pyshape::dependents(&file.ast, names)));
        file.is_some()
    }

    /// The lines of the statements at the top of a Python file that name one of `names`, or nothing if it could not be read. @param path: the file; @param names: hashes of names.
    pub fn statements_naming(&self, path: &str, names: &HashSet<u64>) -> Option<Vec<(u32, u32)>> {
        let file = is_python(path).then(|| self.0.file(self.0.file_id(path))).flatten()?;
        Some(pyshape::statements_naming(&file.ast, names))
    }
}

/// Whether a reference is one the types can settle: a call in a Python file. @param r: the reference.
pub fn is_read(r: &UnresolvedRef) -> bool {
    r.language == Language::Python && (r.is_kind(EdgeKind::Calls) || r.is_kind(EdgeKind::Instantiates)) && is_python(&r.file_path)
}

/// What the types say about a call; nothing in a file that could not be read whole. @param r: the reference; @param ctx: the resolver's view.
pub fn answer(r: &UnresolvedRef, ctx: &Ctx) -> Answer {
    let checker = Checker::new(ctx);
    let id = checker.file_id(&r.file_path);
    let Some(file) = checker.file(id).filter(|file| file.ast.is_whole) else { return Answer::Unknown };
    let Some(call) = call_of(&file.ast, r) else { return Answer::Unknown };
    checker.ask(|| reached(&checker, check::at(id, call)))
}

/// The call a reference was written as. Of two calls of one name, as in `a.b().b()`, it is the one with as many calls before it as the name has. @param ast: the file's tree; @param r: the reference.
fn call_of(ast: &Ast, r: &UnresolvedRef) -> Option<Id> {
    let byte = ast.byte_at(r.line, r.column)?;
    let tail = r.reference_name.rsplit('.').next()?;
    if is_unnamed(&r.reference_name) {
        let node = ast.starting_at(byte).into_iter().next()?;
        return ast.ancestors(node).find(|a| ast.kind(*a) == P::Call).filter(|call| callee_name(ast, *call) == Some(tail));
    }
    let calls: Vec<Id> = ast.starting_at(byte).into_iter().filter(|n| ast.kind(*n) == P::Call).collect();
    let named: Vec<Id> = calls.iter().copied().filter(|n| callee_name(ast, *n) == Some(tail)).collect();
    if named.len() < 2 {
        let is_code = r.reference_name.ends_with(')');
        return named.first().copied().or_else(|| calls.into_iter().find(|n| is_code && callee_name(ast, *n).is_none()));
    }
    let before = r.reference_name.matches("()").count();
    let place = calls.iter().rev().take(before).filter(|n| callee_name(ast, **n) == Some(tail)).count();
    named.into_iter().rev().nth(place)
}

/// The last name of what a call calls; none when it calls what an expression gives. @param ast: the tree; @param call: the call.
pub fn callee_name(ast: &Ast, call: Id) -> Option<&str> {
    let callee = ast.child(call, Field::Function)?;
    matches!(ast.kind(callee), P::Identifier | P::Attribute).then(|| last_name(ast, callee))
}

/// What a call reaches. Where one of the things it may be is not the project's, only a sure answer of the other strategies counts. @param checker: the checker; @param call: the call.
pub fn reached(checker: &Checker, call: At) -> Answer {
    let Some(file) = checker.file(call.file) else { return Answer::Unknown };
    let Some(callee) = file.ast.child(call.node, Field::Function) else { return Answer::Unknown };
    let is_named = matches!(file.ast.kind(callee), P::Identifier | P::Attribute);
    let callee = check::at(call.file, callee);
    let mut found = Found::default();
    for look in if is_named { checker.looks(callee) } else { Vec::new() } {
        match look {
            Look::Outside => found.is_outside = true,
            Look::Unknown | Look::Missing => found.is_unknown = true,
            Look::Found(places) => places.iter().for_each(|place| found.place(checker, place)),
        }
    }
    if found.is_value {
        checker.overrides(callee).into_iter().for_each(|place| found.code(checker, place));
    }
    if found.is_value || !is_named {
        let ty = checker.expr(callee);
        members(&ty).iter().for_each(|ty| found.value(checker, ty));
        found.is_unknown |= !is_named && members(&ty).contains(&Ty::Unknown);
    }
    match found {
        Found { nodes, .. } if !nodes.is_empty() => Answer::Declared(nodes),
        Found { is_unknown: true, is_outside: true, is_inside: false, .. } => Answer::Held(Vec::new()),
        Found { is_unknown: true, held, .. } if held.is_empty() => Answer::Unknown,
        Found { held, is_value: true, .. } => Answer::Held(held),
        Found { is_outside: true, is_inside: false, .. } => Answer::Outside,
        Found { held, .. } => Answer::Held(held),
    }
}

/// What the parts of a call's answer come to.
#[derive(Default)]
struct Found {
    /// The functions and classes it reaches.
    nodes: Vec<NodeRef>,
    /// The variables and members that hold what it calls.
    held: Vec<NodeRef>,
    /// Some of it is a variable or a member of the project.
    is_value: bool,
    is_inside: bool,
    is_outside: bool,
    is_unknown: bool,
}

impl Found {
    /// Adds what a name or a member leads to. @param checker: the checker; @param place: where it leads.
    fn place(&mut self, checker: &Checker, place: &Place) {
        let Place::Bound(at) = place else {
            self.is_unknown = true;
            return;
        };
        if is_lib(at.file) {
            self.is_outside = true;
            return;
        }
        self.is_inside = true;
        let Some(file) = checker.file(at.file) else { return };
        if matches!(bind_of(&file.ast, at.node), Bind::Function(_) | Bind::Class(_)) {
            self.code(checker, *at);
            return;
        }
        self.is_value = true;
        if let Some(node) = node_at(checker, *at).filter(|node| !self.held.iter().any(|n| n.id == node.id)) {
            self.held.push(node);
        }
    }

    /// Adds the functions and classes that a value stands for. @param checker: the checker; @param ty: the value's type.
    fn value(&mut self, checker: &Checker, ty: &Ty) {
        match ty {
            Ty::Fun(fun) => fun.defs.iter().for_each(|def| self.definition(checker, *def)),
            Ty::Class(class, _) => self.definition(checker, *class),
            Ty::Meta(inner) => {
                if let Ty::Var(key) = &**inner {
                    if checker.kind(*key) == P::Class {
                        self.definition(checker, *key);
                    }
                }
            }
            Ty::Inst(class, _) if !is_lib(class.file) => {
                for place in checker.own_methods(ty, "__call__") {
                    self.code(checker, place);
                }
            }
            _ => {}
        }
    }

    /// Adds a function or a class by its definition. @param checker: the checker; @param def: the definition.
    fn definition(&mut self, checker: &Checker, def: At) {
        if is_lib(def.file) {
            return;
        }
        if let Some(name) = checker.file(def.file).and_then(|file| file.ast.child(def.node, Field::Name)) {
            self.code(checker, check::at(def.file, name));
        }
    }

    /// Adds the node of a function or a class; that of the code, where it is one of the forms before it. @param checker: the checker; @param name: its name.
    fn code(&mut self, checker: &Checker, name: At) {
        let place = checker.written_out(name);
        if let Some(node) = node_at(checker, place).filter(|node| !self.nodes.iter().any(|n| n.id == node.id)) {
            self.nodes.push(node);
        }
    }
}

/// The graph's node for a name that is bound at a place. @param checker: the checker; @param at: the identifier, or the attribute that is given a value.
fn node_at(checker: &Checker, at: At) -> Option<NodeRef> {
    let file = checker.file(at.file)?;
    let ast = &file.ast;
    let name = if ast.kind(at.node) == P::Attribute { ast.child(at.node, Field::Attribute)? } else { at.node };
    let line = ast.line_of(ast.range(name).0);
    let mut found = checker.ctx.get_nodes_in_file_named(&file.path, ast.text(name));
    found.retain(|n| n.start_line <= line && line <= n.end_line && !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Export | NodeKind::Module));
    found.into_iter().max_by_key(|n| n.start_line)
}

/// The type of an expression as text, for looking into what the checker sees. @param checker: the checker; @param ty: the type.
pub fn show(checker: &Checker, ty: &Ty) -> String {
    // @param at: a definition.
    let name = |at: &At| checker.name_of(*at).map_or_else(|| format!("#{}", at.node), String::from);
    // @param types: types; @param by: what stands between them.
    let all = |types: &[Ty], by: &str| types.iter().map(|t| show(checker, t)).collect::<Vec<_>>().join(by);
    // @param class: a class; @param args: its type arguments.
    let applied = |class: &At, args: &[Ty]| if args.is_empty() { name(class) } else { format!("{}[{}]", name(class), all(args, ", ")) };
    match ty {
        Ty::Inst(class, args) => applied(class, args),
        Ty::Class(class, args) => format!("type[{}]", applied(class, args)),
        Ty::Meta(ty) => format!("type[{}]", show(checker, ty)),
        Ty::Tuple(types) => format!("({})", all(types, ", ")),
        Ty::Union(types) => all(types, " | "),
        Ty::Fun(fun) => format!("def {}x{}", fun.defs.first().map_or_else(String::new, name), fun.defs.len()),
        Ty::Calls(_, ty) => format!("(...) -> {}", show(checker, ty)),
        Ty::Module(file) => format!("module {}", checker.path(*file)),
        Ty::Package(package, _) => format!("package {package}"),
        Ty::Super(class, ty) => format!("super({}, {})", name(class), show(checker, ty)),
        Ty::Var(key) if checker.kind(*key) == P::Class => format!("Self@{}", name(key)),
        Ty::Var(key) => checker.file(key.file).map_or_else(String::new, |file| file.ast.text(key.node).to_string()),
        Ty::Lit(text) => text.to_string(),
        other => format!("{other:?}"),
    }
}
