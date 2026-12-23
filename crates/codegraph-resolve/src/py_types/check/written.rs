//! What an annotation means.

use super::lookup::{Look, Place};
use super::{at, Ask, Checker, BUILTINS, TYPING};
use crate::py_types::names::{bind_of, class_of_method, last_name, Bind};
use crate::py_types::ty::{class_of, instance, instance_of, no_args, substitute, union, Ty};
use crate::source_files::At;
use codegraph_extract::pyast::{Ast, P};
use codegraph_extract::tsast::{Field, Id};
use std::rc::Rc;

/// How many names of one class are followed: `A = B`, `B = list`.
const ALIASES: usize = 8;

/// What a name in an annotation stands for.
enum Form {
    Class(At),
    /// A type under another name: where it is written, and the variables that `[…]` after the name gives values to, when the name lists them.
    Alias(At, Option<Vec<At>>),
    Var(At),
    Place(Place),
    Ready(Ty),
}

/// The parts between the brackets of `X[…]`. @param ast: the tree; @param node: the whole.
pub(super) fn bracketed(ast: &Ast, node: Id) -> Vec<Id> {
    let list = if ast.kind(node) == P::GenericType { ast.child_of(node, P::TypeParameters) } else { None };
    let parts: Vec<Id> = match list {
        Some(list) => ast.children(list).collect(),
        None => ast.children(node).skip(1).collect(),
    };
    match parts[..] {
        [only] if ast.kind(only) == P::Tuple => ast.children(only).collect(),
        _ => parts,
    }
}

/// An annotation without the node that only says it is one. @param ast: the tree; @param node: the annotation.
pub(super) fn bare_type(ast: &Ast, mut node: Id) -> Id {
    while matches!(ast.kind(node), P::Type | P::Paren) {
        let Some(inner) = ast.children(node).next() else { break };
        node = inner;
    }
    node
}

/// The text of a constant as `Literal` compares it: strings with one kind of quote. @param text: the constant as written.
pub(super) fn constant(text: &str) -> Rc<str> {
    let start = text.find(['"', '\'']).unwrap_or(text.len());
    let (prefix, rest) = text.split_at(start);
    if rest.is_empty() {
        return text.into();
    }
    let width = if rest.starts_with("\"\"\"") || rest.starts_with("'''") { 3 } else { 1 };
    let inner = rest.len().checked_sub(width).and_then(|end| rest.get(width..end)).unwrap_or("");
    let is_bytes = prefix.contains(['b', 'B']);
    format!("{}\"{inner}\"", if is_bytes { "b" } else { "" }).into()
}

impl Checker<'_> {
    /// The type an annotation writes. @param place: the annotation.
    pub fn written(&self, place: At) -> Ty {
        self.answer(Ask::Written(place))
    }

    /// See `written`. @param place: the annotation.
    pub(super) fn type_written(&self, place: At) -> Ty {
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let node = bare_type(ast, place.node);
        // @param node: a node of the same file.
        let here = |node: Id| at(place.file, node);
        match ast.kind(node) {
            P::NoneValue => Ty::None,
            P::Identifier | P::Attribute | P::MemberType | P::DottedName => self.formed(self.form_of(here(node)), place, None),
            P::GenericType | P::Subscript => {
                let Some(holder) = ast.children(node).next() else { return Ty::Unknown };
                let parts: Vec<At> = bracketed(ast, node).into_iter().map(here).collect();
                self.formed(self.form_of(here(holder)), place, Some(&parts))
            }
            P::Binary | P::UnionType => union(ast.children(node).filter(|c| ast.kind(*c) != P::WordBar).map(|c| self.written(here(c))).collect::<Vec<_>>()),
            P::List | P::Tuple => Ty::Tuple(ast.children(node).map(|c| self.written(here(c))).collect()),
            P::Str | P::True | P::False | P::Integer | P::Ellipsis => Ty::Unknown,
            P::SplatType | P::ListSplat => Ty::Unknown,
            _ => instance_of(&self.expr(here(node))),
        }
    }

    /// What a name, or `a.b`, in an annotation stands for. Of several, as after `try: from a import X`, the first that is a class says most. @param place: the name.
    fn form_of(&self, place: At) -> Form {
        let Some(data) = self.file(place.file) else { return Form::Ready(Ty::Unknown) };
        let ast = &data.ast;
        let node = bare_type(ast, place.node);
        let look = match ast.kind(node) {
            P::Identifier => self.named(at(place.file, node)),
            P::Attribute | P::MemberType => {
                let parts: Vec<Id> = ast.children(node).collect();
                let [object, .., name] = parts[..] else { return Form::Ready(Ty::Unknown) };
                let name = ast.text(name);
                match self.form_of(at(place.file, object)) {
                    Form::Place(Place::Module(module)) => self.module_member(module, name),
                    Form::Place(Place::Package(package, from)) => self.package_member(&package, from, name),
                    Form::Class(class) => match self.file(class.file).and_then(|file| file.bindings(class.node, name).last()) {
                        Some(ident) => Look::Found(vec![Place::Bound(at(class.file, ident))]),
                        None => Look::Unknown,
                    },
                    Form::Ready(Ty::Outside) => Look::Outside,
                    _ => Look::Unknown,
                }
            }
            _ => return Form::Ready(instance_of(&self.expr(at(place.file, node)))),
        };
        match look {
            Look::Outside => Form::Ready(Ty::Outside),
            Look::Unknown | Look::Missing => Form::Ready(Ty::Unknown),
            Look::Found(places) => {
                let mut forms: Vec<Form> = places.into_iter().map(|p| self.form_at(p)).collect();
                let class = forms.iter().position(|f| matches!(f, Form::Class(_))).unwrap_or(0);
                forms.swap_remove(class)
            }
        }
    }

    /// What a binding stands for in an annotation. @param place: the binding.
    fn form_at(&self, place: Place) -> Form {
        let Place::Bound(bound) = place else { return Form::Place(place) };
        let Some(data) = self.file(bound.file) else { return Form::Ready(Ty::Unknown) };
        let ast = &data.ast;
        match bind_of(ast, bound.node) {
            Bind::Class(node) => Form::Class(at(bound.file, node)),
            Bind::TypeParameter(_) => Form::Var(bound),
            Bind::Alias(node) => match ast.child(node, Field::Right) {
                Some(right) => {
                    let left = ast.child(node, Field::Left).unwrap_or(node);
                    let listed = (left..ast.after(left)).filter(|id| ast.kind(*id) == P::Identifier && *id != bound.node && matches!(bind_of(ast, *id), Bind::Alias(_)));
                    Form::Alias(at(bound.file, right), Some(listed.map(|id| at(bound.file, id)).collect()))
                }
                None => Form::Ready(Ty::Unknown),
            },
            Bind::Assignment(node) => match ast.child(node, Field::Right) {
                Some(value) if ast.kind(value) == P::Call => match last_name(ast, value) {
                    "TypeVar" | "ParamSpec" | "TypeVarTuple" => Form::Var(bound),
                    "NewType" => {
                        let base = ast.child(value, Field::Arguments).and_then(|a| ast.children(a).nth(1));
                        base.map_or(Form::Ready(Ty::Unknown), |base| Form::Alias(at(bound.file, base), None))
                    }
                    _ => Form::Ready(instance_of(&self.expr(at(bound.file, value)))),
                },
                Some(value) => Form::Alias(at(bound.file, value), None),
                None => Form::Ready(Ty::Unknown),
            },
            _ => Form::Ready(Ty::Unknown),
        }
    }

    /// The type of a name in an annotation with what stands in brackets after it. @param form: what the name stands for; @param place: the annotation; @param parts: what is in the brackets.
    fn formed(&self, form: Form, place: At, parts: Option<&[At]>) -> Ty {
        match if parts.is_some() { self.unaliased(form) } else { form } {
            Form::Ready(ty) => ty,
            Form::Var(var) => Ty::Var(var),
            Form::Place(_) => Ty::Unknown,
            Form::Alias(value, listed) => {
                let ty = self.written(value);
                let vars = listed.unwrap_or_else(|| if parts.is_some() { self.variables_in(&ty) } else { Vec::new() });
                // @param i: which of the variables.
                let given = |i: usize| parts.and_then(|p| p.get(i)).map_or(Ty::Unknown, |p| self.written(*p));
                let env: Vec<(At, Ty)> = vars.into_iter().enumerate().map(|(i, var)| (var, given(i))).collect();
                substitute(&ty, &env)
            }
            Form::Class(class) => self.of_class(class, place, parts),
        }
    }

    /// What `List = list` stands for where brackets follow it: the class itself. @param form: what the name stands for.
    fn unaliased(&self, mut form: Form) -> Form {
        for _ in 0..ALIASES {
            let Form::Alias(value, None) = &form else { break };
            let value = *value;
            if !self.file(value.file).is_some_and(|f| matches!(f.ast.kind(bare_type(&f.ast, value.node)), P::Identifier | P::Attribute)) {
                break;
            }
            form = self.form_of(value);
        }
        form
    }

    /// The type variables that a type names, in order. @param ty: the type.
    pub(super) fn variables_in(&self, ty: &Ty) -> Vec<At> {
        let mut out: Vec<At> = Vec::new();
        collect_variables(ty, &mut out);
        out.retain(|var| !matches!(self.kind(*var), P::Class));
        out
    }

    /// An instance of a class as an annotation writes it. @param class: the class; @param place: the annotation; @param parts: what is in the brackets.
    fn of_class(&self, class: At, place: At, parts: Option<&[At]>) -> Ty {
        let given = parts.unwrap_or(&[]);
        // @param i: which part.
        let part = |i: usize| given.get(i).map_or(Ty::Unknown, |p| self.written(*p));
        let special = self.lib_name(class).filter(|_| class.file == TYPING || class.file == BUILTINS);
        match special.as_deref() {
            Some("Any" | "Unpack" | "Concatenate" | "LiteralString") => return Ty::Unknown,
            Some("NoReturn" | "Never") => return Ty::Never,
            Some("Union") => return union(given.iter().map(|p| self.written(*p)).collect::<Vec<_>>()),
            Some("Optional") => return union([part(0), Ty::None]),
            Some("Annotated" | "ClassVar" | "Final" | "Required" | "NotRequired" | "ReadOnly" | "InitVar") => return part(0),
            Some("TypeGuard" | "TypeIs") => return self.builtin("bool", []),
            Some("Literal") => return self.literals(given),
            Some("Self") => return self.class_around(place).map_or(Ty::Unknown, Ty::Var),
            Some("type") => return class_of(&part(0)),
            Some("Callable") => {
                return Ty::Calls(given.first().and_then(|p| self.parameters_written(*p)), Rc::new(part(1)));
            }
            Some("tuple") => {
                // @param p: a part in the brackets.
                let is_ellipsis = |p: &At| self.file(p.file).is_some_and(|f| f.ast.kind(bare_type(&f.ast, p.node)) == P::Ellipsis);
                return match given {
                    [] => instance(class, [Ty::Unknown]),
                    [_, last] if is_ellipsis(last) => instance(class, [part(0)]),
                    _ => Ty::Tuple(given.iter().map(|p| self.written(*p)).collect()),
                };
            }
            _ => {}
        }
        match parts {
            Some(parts) => instance(class, parts.iter().map(|p| self.written(*p)).collect::<Vec<_>>()),
            None => Ty::Inst(class, no_args()),
        }
    }

    /// The types of the parameters that the first part of `Callable[…, …]` lists: `[int, str]`, or the ones that `Concatenate[int, P]` names. @param place: that part.
    fn parameters_written(&self, place: At) -> Option<Rc<[Ty]>> {
        let data = self.file(place.file)?;
        let ast = &data.ast;
        let node = bare_type(ast, place.node);
        if ast.kind(node) == P::List {
            return if let Ty::Tuple(types) = self.written(place) { Some(types) } else { None };
        }
        let is_joined = matches!(ast.kind(node), P::GenericType | P::Subscript) && last_name(ast, ast.children(node).next()?) == "Concatenate";
        let mut parts = if is_joined { bracketed(ast, node) } else { return None };
        parts.pop();
        Some(parts.into_iter().map(|p| self.written(at(place.file, p))).collect())
    }

    /// The type of `Literal[…]`. @param parts: the constants.
    fn literals(&self, parts: &[At]) -> Ty {
        union(parts.iter().map(|p| {
            let Some(file) = self.file(p.file) else { return Ty::Unknown };
            let node = bare_type(&file.ast, p.node);
            match file.ast.kind(node) {
                P::NoneValue => Ty::None,
                P::Str | P::Integer | P::True | P::False | P::Unary => Ty::Lit(constant(file.ast.text(node))),
                _ => self.expr(at(p.file, node)),
            }
        }).collect::<Vec<_>>())
    }

    /// The class whose body a node stands in, or whose method. @param place: the node.
    pub(super) fn class_around(&self, place: At) -> Option<At> {
        let data = self.file(place.file)?;
        let ast = &data.ast;
        let mut inner = place.node;
        for outer in ast.ancestors(place.node) {
            match ast.kind(outer) {
                P::Class if ast.field_of(inner) == Field::Body => return Some(at(place.file, outer)),
                P::Function => {
                    if let Some(class) = class_of_method(ast, outer) {
                        return Some(at(place.file, class));
                    }
                }
                _ => {}
            }
            inner = outer;
        }
        None
    }

    /// The type variables of a class, as a tuple. @param class: the class.
    pub(super) fn variables_of(&self, class: At) -> Ty {
        let Some(data) = self.file(class.file) else { return Ty::Tuple(no_args()) };
        let ast = &data.ast;
        if let Some(list) = ast.child(class.node, Field::TypeParameters) {
            let bound = (list..ast.after(list)).filter(|id| ast.kind(*id) == P::Identifier && data.bindings(class.node, ast.text(*id)).any(|b| b == *id));
            return Ty::Tuple(bound.map(|id| Ty::Var(at(class.file, id))).collect());
        }
        let mut all: Vec<At> = Vec::new();
        for base in self.bases(class).into_iter().filter(|b| self.file(b.file).is_some_and(|f| matches!(f.ast.kind(b.node), P::Subscript | P::GenericType))) {
            let parts: Vec<At> = bracketed(ast, base.node).into_iter().map(|p| at(base.file, p)).collect();
            let named: Vec<At> = parts.iter().flat_map(|p| self.variables_in(&self.written(*p))).collect();
            if matches!(last_name(ast, ast.children(base.node).next().unwrap_or(base.node)), "Generic" | "Protocol") {
                all = named;
                break;
            }
            all.extend(named.into_iter().filter(|v| !all.contains(v)).collect::<Vec<_>>());
        }
        Ty::Tuple(all.into_iter().map(Ty::Var).collect())
    }

    /// The expressions a class names as its bases. @param class: the class.
    pub(super) fn bases(&self, class: At) -> Vec<At> {
        let Some(data) = self.file(class.file) else { return Vec::new() };
        let ast = &data.ast;
        let list = ast.child(class.node, Field::Superclasses);
        list.map_or_else(Vec::new, |list| ast.children(list).filter(|c| ast.kind(*c) != P::KeywordArgument).map(|c| at(class.file, c)).collect())
    }

    /// What a type variable may be at most: its bound, one of its constraints, or for `Self` the class. @param var: the variable.
    pub(super) fn bound_of(&self, var: At) -> Ty {
        let Some(data) = self.file(var.file) else { return Ty::Unknown };
        let ast = &data.ast;
        if ast.kind(var.node) == P::Class {
            let Ty::Tuple(own) = self.answer(Ask::Variables(var)) else { return Ty::Unknown };
            return Ty::Inst(var, own);
        }
        match bind_of(ast, var.node) {
            Bind::TypeParameter(_) => {
                let limits = ast.ancestors(var.node).take_while(|a| ast.kind(*a) != P::TypeParameters).find(|a| ast.kind(*a) == P::ConstrainedType);
                let limit = limits.and_then(|node| ast.children(node).nth(1));
                limit.map_or(Ty::Unknown, |limit| self.written(at(var.file, limit)))
            }
            Bind::Assignment(node) => {
                let Some(arguments) = ast.child(node, Field::Right).and_then(|call| ast.child(call, Field::Arguments)) else { return Ty::Unknown };
                let named = ast.children(arguments).find(|a| ast.kind(*a) == P::KeywordArgument && ast.child(*a, Field::Name).is_some_and(|n| ast.text(n) == "bound"));
                if let Some(limit) = named.and_then(|a| ast.child(a, Field::Value)) {
                    return self.written(at(var.file, limit));
                }
                let kinds: Vec<Ty> = ast.children(arguments).skip(1).filter(|a| ast.kind(*a) != P::KeywordArgument).map(|a| self.written(at(var.file, a))).collect();
                if kinds.is_empty() { Ty::Unknown } else { union(kinds) }
            }
            _ => Ty::Unknown,
        }
    }
}

/// Adds the type variables a type names. @param ty: the type; @param out: where to.
fn collect_variables(ty: &Ty, out: &mut Vec<At>) {
    match ty {
        Ty::Var(key) if !out.contains(key) => out.push(*key),
        Ty::Inst(_, types) | Ty::Class(_, types) | Ty::Tuple(types) | Ty::Union(types) => types.iter().for_each(|t| collect_variables(t, out)),
        Ty::Calls(given, ty) => {
            given.iter().flat_map(|types| types.iter()).for_each(|t| collect_variables(t, out));
            collect_variables(ty, out);
        }
        Ty::Meta(ty) | Ty::Super(_, ty) => collect_variables(ty, out),
        _ => {}
    }
}
