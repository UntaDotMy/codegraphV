//! What the place of an expression expects of it: the types that the parameters of a callback get.

use super::syntax::{member_name, place_in};
use super::{is_javascript, Ask, Checker};
use crate::ts_types::names::{is_function, name_text, At};
use crate::ts_types::ty::{no_env, union, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K};

impl Checker<'_> {
    /// The type the code around an expression expects it to have, `Unknown` when nothing says. @param at: the expression.
    pub fn expected(&self, at: At) -> Ty {
        self.answer(Ask::Context(at))
    }

    /// See `expected`. @param at: the expression.
    pub(super) fn expected_here(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        let parent = ast.parent(at.node);
        match ast.kind(parent) {
            K::Arguments => {
                let call = here(ast.parent(parent));
                let Some(index) = ast.children(parent).position(|a| a == at.node) else { return Ty::Unknown };
                let sigs = if ast.kind(call.node) == K::New {
                    match ast.child(call.node, Field::Constructor).map(|c| self.force(&self.type_of(here(c)))) {
                        Some(Ty::Statics(decl)) => self.class_constructors(decl, 0),
                        Some(other) => self.constructors(&other),
                        None => Vec::new(),
                    }
                } else {
                    match ast.child(call.node, Field::Function) {
                        Some(callee) if ast.kind(callee) == K::Super => match self.class_around(call).and_then(|c| self.base_class(c)) {
                            Some(Ty::Statics(base)) => self.class_constructors(base, 0),
                            _ => Vec::new(),
                        },
                        Some(callee) => self.signatures(&self.type_of(here(callee))),
                        None => Vec::new(),
                    }
                };
                match self.chosen_for(call, &sigs, index) {
                    Some(sig) => self.param_type(&sig, index),
                    None => Ty::Unknown,
                }
            }
            K::VariableDeclarator => ast.child(parent, Field::Type).map_or(Ty::Unknown, |t| self.eval(here(t), &no_env())),
            K::Field | K::RequiredParameter | K::OptionalParameter if ast.child(parent, Field::Type).is_some() => ast.child(parent, Field::Type).map_or(Ty::Unknown, |t| self.eval(here(t), &no_env())),
            K::Pair => {
                let object = self.force(&self.expected(here(ast.parent(parent))));
                ast.child(parent, Field::Key).map_or(Ty::Unknown, |key| self.expected_member(&object, name_text(ast, key)))
            }
            K::Object if ast.kind(at.node) == K::MethodDefinition => {
                let object = self.force(&self.expected(here(parent)));
                member_name(ast, at.node).map_or(Ty::Unknown, |name| self.expected_member(&object, name))
            }
            K::Array => {
                let array = self.force(&self.expected(here(parent)));
                let index = place_in(ast, parent, at.node);
                match &array {
                    Ty::Tuple(types) => types.get(index).cloned().unwrap_or(Ty::Unknown),
                    other => self.element(other),
                }
            }
            K::ReturnStatement => match ast.ancestors(parent).find(|a| is_function(ast.kind(*a))) {
                Some(function) => self.expected_return(here(function)),
                None => Ty::Unknown,
            },
            K::ArrowFunction if ast.field_of(at.node) == Field::Body => self.expected_return(here(parent)),
            K::Assignment if ast.field_of(at.node) == Field::Right => match ast.child(parent, Field::Left) {
                Some(left) if ast.kind(left) == K::Member && is_javascript(&file.path) => Ty::Unknown,
                Some(left) => self.type_of(here(left)),
                None => Ty::Unknown,
            },
            K::Paren | K::NonNull | K::Await | K::Spread => self.expected(here(parent)),
            K::Ternary if ast.field_of(at.node) != Field::Condition => self.expected(here(parent)),
            K::Binary => {
                let operator = ast.child(parent, Field::Operator).map_or("", |o| ast.text(o));
                if !matches!(operator, "||" | "??" | "&&") {
                    return Ty::Unknown;
                }
                let outer = self.expected(here(parent));
                if outer == Ty::Unknown && operator != "&&" && ast.field_of(at.node) == Field::Right {
                    return ast.child(parent, Field::Left).map_or(Ty::Unknown, |left| self.type_of(here(left)));
                }
                outer
            }
            K::As | K::Satisfies | K::TypeAssertion => self.written_type(here(parent)).map_or(Ty::Unknown, |t| self.eval(t, &no_env())),
            _ => Ty::Unknown,
        }
    }

    /// The signature that gives one argument its expected type. @param call: the call; @param sigs: its signatures; @param index: the argument.
    fn chosen_for(&self, call: At, sigs: &[Sig], index: usize) -> Option<Sig> {
        if sigs.len() == 1 {
            let args = self.arguments(call);
            let written = self.type_args(call, &no_env());
            return Some(self.applied(call, &sigs[0], &args, &written, Some(index)));
        }
        self.chosen(call, sigs, Some(index))
    }

    /// The type an object is expected to have under a name. @param object: what is expected of the object; @param name: the name.
    fn expected_member(&self, object: &Ty, name: &str) -> Ty {
        match object {
            Ty::Union(types) => union(types.iter().map(|t| self.opened(t, Ty::Unknown, |t| self.expected_member(t, name))).filter(|t| *t != Ty::Unknown)),
            Ty::Unknown => Ty::Unknown,
            Ty::Param(key) => self.unfold(*key, Ty::Unknown, || self.expected_member(&self.force(&self.constraint(*key)), name)),
            other => self.member_type(other, name),
        }
    }

    /// The signature a function is expected to have; none if it may be one of several that take different things. @param function: the function.
    pub(super) fn expected_signature(&self, function: At) -> Option<Sig> {
        let Ty::Union(types) = self.force(&self.expected(function)) else { return self.signatures(&self.expected(function)).into_iter().next() };
        let mut sigs = types.iter().filter_map(|t| self.signatures(t).into_iter().next());
        let first = sigs.next()?;
        // @param sig: a signature.
        let takes = |sig: &Sig| (0..self.params(sig).len()).map(|i| self.param_type(sig, i)).collect::<Vec<_>>();
        let wanted = takes(&first);
        // @param a: a type; @param b: another.
        let is_same = |a: &Ty, b: &Ty| a == b || matches!(a, Ty::Unknown) || matches!(b, Ty::Unknown);
        sigs.all(|sig| takes(&sig).iter().zip(&wanted).all(|(a, b)| is_same(a, b))).then_some(first)
    }

    /// The type a function is expected to return. @param at: the function.
    fn expected_return(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let ty = match ast.child(at.node, Field::ReturnType) {
            Some(written) => self.eval(At { file: at.file, node: written }, &no_env()),
            None => match self.expected_signature(at) {
                Some(sig) => self.returned(&sig),
                None => return Ty::Unknown,
            },
        };
        if ast.has(at.node, K::WordAsync) { self.awaited(&ty) } else { ty }
    }

    /// The type node of `x as T`, `x satisfies T` or `<T>x`. @param at: the expression.
    pub(super) fn written_type(&self, at: At) -> Option<At> {
        let file = self.file(at.file)?;
        let ast = &file.ast;
        let node = match ast.kind(at.node) {
            K::TypeAssertion => ast.children(ast.child_of(at.node, K::TypeArguments)?).next()?,
            _ => ast.children(at.node).nth(1)?,
        };
        Some(At { file: at.file, node })
    }
}
