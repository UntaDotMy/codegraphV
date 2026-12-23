//! What a TypeScript or JavaScript call reaches, read from the declarations it depends on, wherever they are, and followed as TypeScript does (`docs/design/typescript-types.md`).
//! The strategies that go by names see one line at a time. This answers only what it can work out.

pub mod check;
pub mod names;
pub mod ty;

use crate::ctx::Ctx;
use crate::types::{AlsoTarget, NodeRef, ResolvedBy, ResolvedRef, UnresolvedRef};
use check::{grammar_of, Checker, Look, Place};
use codegraph_extract::shape;
use codegraph_extract::tsast::{Ast, Field, Id, K, NIL};
use codegraph_types::{EdgeKind, Language, NodeKind};
use std::collections::HashSet;
use names::{declaration_of, is_class, is_function, At, Decl};
use ty::Ty;

/// What the types say about a call.
#[derive(Debug)]
pub enum Answer {
    /// The declarations it reaches: functions, methods or classes of the project.
    Declared(Vec<NodeRef>),
    /// What it calls is declared in the project but holds a value: a property, a variable, a parameter.
    Held(Vec<NodeRef>),
    /// It reaches nothing the project declares.
    Outside,
    Unknown,
}

/// How many declarations one call may be linked to: a call on a union reaches one in each of its members.
const TARGET_LIMIT: usize = 8;

/// Settle a call by its types, or leave it to the other strategies. @param r: the reference; @param ctx: the resolver's view.
/// @param is_framework: whether a framework may give the call a meaning of its own; @param others: what the other strategies say.
pub fn settle(r: &UnresolvedRef, ctx: &Ctx, is_framework: impl FnOnce() -> bool, others: impl FnOnce() -> Option<ResolvedRef>) -> Option<ResolvedRef> {
    if !is_read(r) {
        return others();
    }
    let answer = ctx.with_view(false, false, || answer(r, ctx));
    if matches!(answer, Answer::Unknown) {
        return others();
    }
    let is_open = matches!(answer, Answer::Held(_)) || is_framework();
    let other = if is_open { others() } else { None };
    if other.as_ref().is_some_and(|o| o.resolved_by == ResolvedBy::Framework) {
        return other;
    }
    match answer {
        Answer::Declared(nodes) => {
            let first = nodes.first()?;
            let by = match r.reference_name.contains('.') {
                true => ResolvedBy::InstanceMethod,
                false if first.file_path == r.file_path => ResolvedBy::ExactMatch,
                false => ResolvedBy::Import,
            };
            let mut found = ResolvedRef::new(r, first.id.clone(), 0.95, by);
            if nodes.len() > 1 {
                found.also_targets = Some(nodes[1..].iter().take(TARGET_LIMIT - 1).map(|n| AlsoTarget { target_node_id: n.id.clone(), metadata: None }).collect());
            }
            Some(found)
        }
        Answer::Held(nodes) => other.filter(|o| nodes.iter().any(|n| n.id == o.target_node_id) || o.confidence >= 0.85),
        Answer::Outside => None,
        Answer::Unknown => other,
    }
}

/// The languages whose calls are settled by types.
pub const LANGUAGES: [Language; 4] = [Language::TypeScript, Language::Tsx, Language::JavaScript, Language::Jsx];

/// The declarations of the project's scripts, read as often as asked and parsed once.
pub struct Declarations<'a>(Checker<'a>);

impl<'a> Declarations<'a> {
    /// @param ctx: the resolver's view.
    pub fn new(ctx: &'a Ctx) -> Declarations<'a> {
        Declarations(Checker::new(ctx))
    }

    /// Add to `found` the names a file declares by one of `names`; whether it is a script and could be read. @param path: the file; @param names: hashes of names; @param found: where to.
    pub fn dependents(&self, path: &str, names: &HashSet<u64>, found: &mut HashSet<u64>) -> bool {
        let file = grammar_of(path).and_then(|_| self.0.file(self.0.file_id(path)));
        found.extend(file.iter().flat_map(|file| shape::dependents(&file.ast, names)));
        file.is_some()
    }

    /// The lines of the statements at the top of a script that name one of `names`, or nothing if it could not be read. @param path: the file; @param names: hashes of names.
    pub fn statements_naming(&self, path: &str, names: &HashSet<u64>) -> Option<Vec<(u32, u32)>> {
        let file = grammar_of(path).and_then(|_| self.0.file(self.0.file_id(path)))?;
        Some(shape::statements_naming(&file.ast, names))
    }
}

/// Whether a reference is one the types can settle: a call or a construction in a file of a language they are read from. @param r: the reference.
fn is_read(r: &UnresolvedRef) -> bool {
    LANGUAGES.contains(&r.language)
        && (r.is_kind(EdgeKind::Calls) || r.is_kind(EdgeKind::Instantiates))
        && grammar_of(&r.file_path).is_some()
}

/// What the types say about a call; nothing in a file that could not be read whole, as one with Flow's types, whose names may be other ones than its tree shows. @param r: the reference; @param ctx: the resolver's view.
pub fn answer(r: &UnresolvedRef, ctx: &Ctx) -> Answer {
    let checker = Checker::new(ctx);
    let id = checker.file_id(&r.file_path);
    let Some(file) = checker.file(id).filter(|file| file.ast.is_whole) else { return Answer::Unknown };
    let Some(call) = call_of(&file.ast, r) else { return Answer::Unknown };
    checker.ask(|| reached(&checker, At { file: id, node: call }))
}

/// Whether a call is of a method on an expression that no name stands for: `().method`, written where the method's name is. @param name: the reference's name.
pub fn is_unnamed(name: &str) -> bool {
    name.starts_with("().")
}

/// The call or `new` expression a reference was written as. @param ast: the file's tree; @param r: the reference.
fn call_of(ast: &Ast, r: &UnresolvedRef) -> Option<Id> {
    let byte = ast.byte_at(r.line, r.column)?;
    if is_unnamed(&r.reference_name) {
        let mut node = ast.starting_at(byte).into_iter().next()?;
        while ast.kind(node) != K::Call {
            node = ast.parent(node);
            if node == NIL {
                return None;
            }
        }
        return callee_name(ast, node).is_some_and(|name| r.reference_name.ends_with(name)).then_some(node);
    }
    let wanted = if r.is_kind(EdgeKind::Instantiates) { K::New } else { K::Call };
    let tail = r.reference_name.rsplit('.').next()?;
    let found: Vec<Id> = ast.starting_at(byte).into_iter().filter(|n| ast.kind(*n) == wanted && callee_name(ast, *n) == Some(tail)).collect();
    if found.len() < 2 {
        return found.first().copied();
    }
    let before = r.reference_name.matches("()").count();
    found.into_iter().rev().nth(ast_calls_before(ast, byte, before, tail))
}

/// How many of the calls that start at a byte and end in `tail` come before the one with `before` calls in front of it.
/// @param ast: the tree; @param byte: where they start; @param before: how many calls are in front; @param tail: the name they call.
fn ast_calls_before(ast: &Ast, byte: usize, before: usize, tail: &str) -> usize {
    let calls: Vec<Id> = ast.starting_at(byte).into_iter().filter(|n| matches!(ast.kind(*n), K::Call | K::New)).collect();
    calls.iter().rev().take(before).filter(|n| ast.kind(**n) == K::Call && callee_name(ast, **n) == Some(tail)).count()
}

/// The last name of what a call calls. @param ast: the tree; @param call: the call.
pub fn callee_name(ast: &Ast, call: Id) -> Option<&str> {
    let callee = bare(ast, ast.child(call, Field::Function).or_else(|| ast.child(call, Field::Constructor))?);
    match ast.kind(callee) {
        K::Member => Some(ast.text(ast.child(callee, Field::Property)?)),
        K::Subscript => ast.child(callee, Field::Index).map(|i| names::name_text(ast, i)),
        _ => Some(ast.text(callee)),
    }
}

/// An expression without the parentheses and `!` around it. @param ast: the tree; @param node: the expression.
pub fn bare(ast: &Ast, mut node: Id) -> Id {
    while matches!(ast.kind(node), K::Paren | K::NonNull) {
        let Some(inner) = ast.children(node).next() else { break };
        node = inner;
    }
    node
}

/// What a call or `new` leads to in the source. @param checker: the checker; @param call: the expression.
pub fn callee(checker: &Checker, call: At) -> Look {
    let Some(file) = checker.file(call.file) else { return Look::Unknown };
    let ast = &file.ast;
    let Some(callee) = ast.child(call.node, Field::Function).or_else(|| ast.child(call.node, Field::Constructor)) else { return Look::Unknown };
    let callee = bare(ast, callee);
    let look = checker.held_by(At { file: call.file, node: callee });
    let is_lib = matches!(&look, Look::Found(places) if places.iter().all(|p| matches!(p, Place::Member(at, _) if at.file == check::LIB)));
    let look = match ast.child(callee, Field::Object) {
        Some(object) if is_lib && ast.child(callee, Field::Property).is_some_and(|p| matches!(ast.text(p), "call" | "apply")) => checker.held_by(At { file: call.file, node: bare(ast, object) }),
        _ => look,
    };
    match look {
        Look::Found(places) => Look::Found(followed(checker, &places, 0)),
        other => other,
    }
}

/// What a call or `new` reaches. @param checker: the checker; @param call: the expression.
pub fn reached(checker: &Checker, call: At) -> Answer {
    let makes = checker.kind(call) == K::New;
    match callee(checker, call) {
        Look::Outside => Answer::Outside,
        Look::Unknown | Look::Missing => Answer::Unknown,
        Look::Found(places) => declared(checker, &places, makes),
    }
}

/// The graph's nodes for the declarations a call reaches. @param checker: the checker; @param places: the declarations; @param makes: whether it is `new`.
fn declared(checker: &Checker, places: &[Place], makes: bool) -> Answer {
    let mut nodes: Vec<(NodeRef, bool)> = Vec::new();
    let mut held: Vec<NodeRef> = Vec::new();
    let mut inside = false;
    for place in places {
        let Some((at, runs)) = named_at(checker, place, makes) else { continue };
        if at.file == check::LIB {
            continue;
        }
        inside = true;
        let Some(node) = node_at(checker, at) else { continue };
        if !runs {
            if !held.iter().any(|n| n.id == node.id) {
                held.push(node);
            }
            continue;
        }
        let is_signature = checker.file(at.file).is_some_and(|file| matches!(file.ast.kind(file.ast.parent(at.node)), K::FunctionSignature | K::MethodSignature | K::AbstractMethod));
        match nodes.iter_mut().find(|(n, is_other)| n.id == node.id || (is_signature || *is_other) && n.qualified_name == node.qualified_name && n.file_path == node.file_path) {
            None => nodes.push((node, is_signature)),
            Some(same) if same.1 && !is_signature => *same = (node, false),
            Some(_) => {}
        }
    }
    if !nodes.is_empty() {
        return Answer::Declared(nodes.into_iter().map(|(node, _)| node).collect());
    }
    if !held.is_empty() {
        return Answer::Held(held);
    }
    if places.iter().any(|p| matches!(p, Place::Module(_) | Place::Expr(_))) {
        return Answer::Unknown;
    }
    if inside {
        Answer::Held(Vec::new())
    } else {
        Answer::Outside
    }
}

/// Declarations that only hand on another one, with that one in their place: `{ run }`, `{ go: run }`, `const go = run`. @param checker: the checker; @param places: the declarations; @param hops: how many were passed.
fn followed(checker: &Checker, places: &[Place], hops: usize) -> Vec<Place> {
    let mut out: Vec<Place> = Vec::new();
    for place in places {
        let next = if hops < 8 { handed_on(checker, place) } else { None };
        let found = match next {
            Some(Look::Found(next)) => followed(checker, &next, hops + 1),
            _ => vec![place.clone()],
        };
        out.extend(found.into_iter().filter(|p| !out.contains(p)).collect::<Vec<_>>());
    }
    out
}

/// What the name or `object.name` leads to that a declaration hands on as its own. @param checker: the checker; @param place: the declaration.
fn handed_on(checker: &Checker, place: &Place) -> Option<Look> {
    let (Place::Member(at, _) | Place::Name(at)) = place else { return None };
    let file = checker.file(at.file).filter(|_| at.file != check::LIB)?;
    let ast = &file.ast;
    let node = match (place, ast.kind(at.node)) {
        (Place::Member(..), K::ShorthandProperty) => at.node,
        (Place::Member(..), K::Pair) => ast.child(at.node, Field::Value)?,
        (Place::Name(_), _) => match declaration_of(ast, at.node) {
            Decl::Variable(node) if ast.text(ast.parent(node)).starts_with("const") => ast.child(node, Field::Value)?,
            Decl::Pattern(_) => return checker.taken_out(*at),
            _ => return None,
        },
        _ => return None,
    };
    let node = bare(ast, node);
    let is_module = ast.kind(node) == K::Call && matches!(place, Place::Name(_)) && file.required(at.node).is_some();
    (is_module || matches!(ast.kind(node), K::Identifier | K::ShorthandProperty | K::Member)).then(|| checker.held_by(At { file: at.file, node }))
}

/// The node that names a declaration, and whether calling it runs code written there. @param checker: the checker; @param place: the declaration; @param makes: whether the call is `new`.
pub fn named_at(checker: &Checker, place: &Place, makes: bool) -> Option<(At, bool)> {
    match place {
        Place::Member(at, _) => {
            let file = checker.file(at.file)?;
            let ast = &file.ast;
            let value = ast.child(at.node, Field::Value).or_else(|| ast.child(at.node, Field::Right));
            let runs = is_function(ast.kind(at.node)) || value.is_some_and(|v| is_code(ast, v));
            let named = ast.child(at.node, Field::Left).unwrap_or(at.node);
            let name = [Field::Name, Field::Key, Field::Property].into_iter().find_map(|f| ast.child(named, f)).unwrap_or(named);
            Some((At { file: at.file, node: name }, runs))
        }
        Place::Name(at) => {
            let file = checker.file(at.file)?;
            let ast = &file.ast;
            let runs = match declaration_of(ast, at.node) {
                Decl::Function(_) | Decl::Class(_) => true,
                Decl::Variable(node) => ast.child(node, Field::Value).is_some_and(|v| is_code(ast, v)),
                Decl::Interface(_) | Decl::Alias(_) if makes => return None,
                _ => false,
            };
            Some((*at, runs))
        }
        Place::Expr(at) => {
            let file = checker.file(at.file)?;
            let ast = &file.ast;
            let assignment = ast.parent(at.node);
            let property = ast.child(assignment, Field::Left).filter(|l| ast.kind(assignment) == K::Assignment && ast.kind(*l) == K::Member).and_then(|l| ast.child(l, Field::Property));
            Some((At { file: at.file, node: property.unwrap_or(at.node) }, is_code(ast, at.node)))
        }
        Place::Module(_) => None,
    }
}

/// Whether an expression is a function or a class written out. @param ast: the tree; @param node: the expression.
fn is_code(ast: &Ast, mut node: Id) -> bool {
    while matches!(ast.kind(node), K::Paren | K::As | K::Satisfies) {
        let Some(inner) = ast.children(node).next() else { break };
        node = inner;
    }
    is_function(ast.kind(node)) || is_class(ast.kind(node))
}

/// The graph's node for a name that is declared at a place. @param checker: the checker; @param at: the node of the name.
fn node_at(checker: &Checker, at: At) -> Option<NodeRef> {
    let file = checker.file(at.file)?;
    let is_unnamed_default = file.ast.kind(file.ast.parent(at.node)) == K::ExportStatement && is_code(&file.ast, at.node);
    let name = if is_unnamed_default { "default" } else { names::name_text(&file.ast, at.node) };
    let byte = file.ast.range(at.node).0;
    let line = file.ast.line_of(byte);
    let mut found = checker.ctx.get_nodes_in_file_named(&file.path, name);
    found.retain(|n| n.start_line <= line && line <= n.end_line && !matches!(n.kind, NodeKind::File | NodeKind::Import | NodeKind::Export | NodeKind::Module));
    let first = found.iter().map(|n| n.start_line).max()?;
    if found.iter().filter(|n| n.start_line == first).count() > 1 {
        // @param n: a node of the graph.
        let spans = |n: &NodeRef| Some((file.ast.byte_at(n.start_line, n.start_column)?, file.ast.byte_at(n.end_line, n.end_column)?));
        let around = found.iter().filter_map(|n| spans(n).filter(|(from, to)| *from <= byte && byte < *to).map(|(from, to)| (from, std::cmp::Reverse(to), n)));
        if let Some((.., node)) = around.max_by_key(|(from, to, _)| (*from, *to)) {
            return Some(NodeRef::clone(node));
        }
    }
    found.into_iter().max_by_key(|n| n.start_line)
}

/// The type of an expression as text, for looking into what the checker sees. @param checker: the checker; @param ty: the type.
pub fn show(checker: &Checker, ty: &Ty) -> String {
    // @param at: a declaration.
    let name = |at: &At| checker.name_node(*at).and_then(|n| checker.file(n.file).map(|f| f.ast.text(n.node).to_string())).unwrap_or_else(|| format!("#{}", at.node));
    // @param types: types; @param by: what stands between them.
    let all = |types: &[Ty], by: &str| types.iter().map(|t| show(checker, t)).collect::<Vec<_>>().join(by);
    // @param at: a declaration.
    let line = |at: &At| checker.file(at.file).map_or(0, |f| f.ast.line_of(f.ast.range(at.node).0));
    match ty {
        Ty::Named(decl, args) if args.is_empty() => name(decl),
        Ty::Named(decl, args) => format!("{}<{}>", name(decl), all(args, ", ")),
        Ty::Statics(decl) => format!("typeof {}", name(decl)),
        Ty::Union(types) => format!("({})", all(types, " | ")),
        Ty::Inter(types) => format!("({})", all(types, " & ")),
        Ty::Tuple(types) => format!("[{}]", all(types, ", ")),
        Ty::Fun(sigs) => format!("fn@{}x{}", sigs.first().map_or(0, |s| line(&s.at)), sigs.len()),
        Ty::Param(key) => format!("param {}", checker.file(key.file).map_or(String::new(), |f| f.ast.text(key.node).chars().take(30).collect())),
        Ty::Object(at, _) => format!("object@{}", line(at)),
        Ty::Mapped(at, _) => format!("mapped@{}", line(at)),
        Ty::Later(at, _) => format!("later@{}", line(at)),
        Ty::Space(at) | Ty::Enum(at) => format!("{}", name(at)),
        Ty::Module(id) => format!("module {}", checker.path(*id)),
        other => format!("{other:?}"),
    }
}
