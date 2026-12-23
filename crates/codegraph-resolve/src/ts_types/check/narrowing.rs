//! What the checks before a place say about a value: `typeof`, `instanceof`, `in`, comparisons, type guards.

use super::syntax::always_leaves;
use super::{Checker, Fits, Look};
use crate::ts_types::names::{is_function, name_text, At, FileId};
use crate::ts_types::ty::{intersection, union, Ty};
use codegraph_extract::tsast::{Ast, Field, Id, K};

impl Checker<'_> {
    /// The type a name or a property path has where it is read, after the checks around it. @param at: where it is read; @param ty: its declared type.
    pub(super) fn narrowed(&self, at: At, ty: Ty) -> Ty {
        let Some(file) = self.file(at.file) else { return ty };
        let ast = &file.ast;
        let text = ast.text(at.node);
        if text.len() > 80 {
            return ty;
        }
        let mut ty = ty;
        let mut checks: Vec<(Id, bool)> = Vec::new();
        let mut cases: Vec<Id> = Vec::new();
        let mut below = at.node;
        for node in ast.ancestors(at.node) {
            if matches!(ast.kind(node), K::SwitchCase | K::SwitchDefault) && ast.field_of(below) == Field::Body {
                cases.push(node);
            }
            match ast.kind(node) {
                K::IfStatement => match ast.field_of(below) {
                    Field::Consequence => checks.extend(ast.child(node, Field::Condition).map(|c| (c, true))),
                    Field::Alternative => checks.extend(ast.child(node, Field::Condition).map(|c| (c, false))),
                    _ => {}
                },
                K::Ternary => match ast.field_of(below) {
                    Field::Consequence => checks.extend(ast.child(node, Field::Condition).map(|c| (c, true))),
                    Field::Alternative => checks.extend(ast.child(node, Field::Condition).map(|c| (c, false))),
                    _ => {}
                },
                K::Binary if ast.field_of(below) == Field::Right => {
                    let sense = match ast.child(node, Field::Operator).map_or("", |o| ast.text(o)) {
                        "&&" => Some(true),
                        "||" => Some(false),
                        _ => None,
                    };
                    if let (Some(sense), Some(left)) = (sense, ast.child(node, Field::Left)) {
                        checks.push((left, sense));
                    }
                }
                K::StatementBlock | K::Program | K::SwitchCase | K::SwitchDefault => {
                    for earlier in ast.children(node).take_while(|s| *s != below) {
                        match ast.kind(earlier) {
                            K::IfStatement if ast.child(earlier, Field::Alternative).is_none() => {
                                let leaves = ast.child(earlier, Field::Consequence).is_some_and(|c| always_leaves(ast, c));
                                if let (true, Some(condition)) = (leaves, ast.child(earlier, Field::Condition)) {
                                    checks.push((condition, false));
                                }
                            }
                            K::ExpressionStatement => checks.extend(ast.child_of(earlier, K::Call).map(|call| (call, true))),
                            _ => {}
                        }
                    }
                }
                kind if is_function(kind) && kind != K::ArrowFunction => {
                    break;
                }
                _ => {}
            }
            below = node;
            if checks.len() > 40 {
                break;
            }
        }
        for case in cases.into_iter().rev() {
            ty = self.by_case(At { file: at.file, node: case }, text, ty);
        }
        for (condition, sense) in checks.into_iter().rev() {
            if ast.range(condition).0 <= ast.range(at.node).0 && ast.text(condition).contains(text) {
                ty = self.narrow(At { file: at.file, node: condition }, text, sense, ty, 0);
            }
        }
        ty
    }

    /// A type inside one part of a `switch`, which the parts before it that do not leave run into. @param case: the part; @param text: the name or path as written; @param ty: the type before.
    fn by_case(&self, case: At, text: &str, ty: Ty) -> Ty {
        let Some(file) = self.file(case.file) else { return ty };
        let ast = &file.ast;
        let body = ast.parent(case.node);
        let Some(mut subject) = ast.child(ast.parent(body), Field::Value) else { return ty };
        while ast.kind(subject) == K::Paren {
            let Some(inner) = ast.children(subject).next() else { return ty };
            subject = inner;
        }
        let is_true = ast.kind(subject) == K::True;
        if !is_true && !ast.text(subject).contains(text) {
            return ty;
        }
        let all: Vec<Id> = ast.children(body).filter(|c| matches!(ast.kind(*c), K::SwitchCase | K::SwitchDefault)).collect();
        let Some(last) = all.iter().position(|c| *c == case.node) else { return ty };
        // @param part: a part of the `switch`.
        let runs_on = |part: &Id| !ast.children(*part).last().is_some_and(|l| ast.field_of(l) == Field::Body && always_leaves(ast, l));
        let first = last - all[..last].iter().rev().take_while(|part| runs_on(part)).count();
        // @param part: a part of the `switch`. @param sense: whether it is the one taken. @param ty: the type before.
        let after = |part: Id, sense: bool, ty: Ty| match ast.child(part, Field::Value) {
            Some(value) if is_true => self.narrow(At { file: case.file, node: value }, text, sense, ty, 0),
            Some(value) => self.compared(case.file, ast, subject, value, text, sense, &ty).unwrap_or(ty),
            None => ty,
        };
        let taken = &all[first..=last];
        if taken.iter().any(|part| ast.kind(*part) == K::SwitchDefault) {
            return all.iter().filter(|part| !taken.contains(part)).fold(ty, |ty, part| after(*part, false, ty));
        }
        union(taken.iter().map(|part| after(*part, true, ty.clone())))
    }

    /// A type after one check. @param check: the condition; @param text: the name or path as written; @param sense: whether the condition held; @param ty: the type before; @param hops: how deep this is.
    fn narrow(&self, check: At, text: &str, sense: bool, ty: Ty, hops: usize) -> Ty {
        let Some(file) = self.file(check.file) else { return ty };
        let ast = &file.ast;
        if hops > 12 {
            return ty;
        }
        // @param node: a node of the same file.
        let here = |node: Id| At { file: check.file, node };
        match ast.kind(check.node) {
            K::Paren => ast.children(check.node).next().map_or(ty.clone(), |inner| self.narrow(here(inner), text, sense, ty, hops + 1)),
            K::Unary if ast.child(check.node, Field::Operator).is_some_and(|o| ast.text(o) == "!") => {
                ast.child(check.node, Field::Argument).map_or(ty.clone(), |inner| self.narrow(here(inner), text, !sense, ty, hops + 1))
            }
            K::Binary => {
                let (Some(left), Some(right)) = (ast.child(check.node, Field::Left), ast.child(check.node, Field::Right)) else { return ty };
                let operator = ast.child(check.node, Field::Operator).map_or("", |o| ast.text(o));
                match operator {
                    "&&" if sense => self.narrow(here(right), text, true, self.narrow(here(left), text, true, ty, hops + 1), hops + 1),
                    "||" if !sense => self.narrow(here(right), text, false, self.narrow(here(left), text, false, ty, hops + 1), hops + 1),
                    "||" => {
                        let (a, b) = (self.narrow(here(left), text, true, ty.clone(), hops + 1), self.narrow(here(right), text, true, ty.clone(), hops + 1));
                        if a == ty || b == ty { ty } else { union([a, b]) }
                    }
                    "instanceof" if ast.text(left) == text => {
                        let class = self.constructed(&self.type_of(here(right)), &[]);
                        self.kept_instances(ty, &class, sense)
                    }
                    "in" if ast.text(right) == text => {
                        let Ty::Union(types) = &ty else { return ty };
                        let name = name_text(ast, left);
                        union(types.iter().filter(|t| matches!(self.member(t, name), Look::Found(_)) == sense).cloned())
                    }
                    "===" | "==" | "!==" | "!=" => {
                        let sense = sense == operator.starts_with('=');
                        self.compared(check.file, ast, left, right, text, sense, &ty).or_else(|| self.compared(check.file, ast, right, left, text, sense, &ty)).unwrap_or(ty)
                    }
                    _ => ty,
                }
            }
            K::Call => {
                let Some(callee) = ast.child(check.node, Field::Function) else { return ty };
                let args = self.arguments(check);
                let Some(index) = args.iter().position(|a| ast.text(a.node) == text) else {
                    if ast.kind(callee) == K::Member && ast.child(callee, Field::Object).is_some_and(|o| ast.text(o) == text) {
                        if let Some(said) = self.predicate(check, callee, None) {
                            return self.kept(ty, &said, sense);
                        }
                    }
                    return ty;
                };
                if ast.text(callee) == "Array.isArray" {
                    if let Ty::Union(types) = &ty {
                        // @param t: a type.
                        let list = |t: &Ty| matches!(t, Ty::Tuple(_)) || self.lib_named(t, &["Array", "ReadonlyArray"]);
                        return union(types.iter().filter(|t| list(t) == sense).cloned());
                    }
                    return ty;
                }
                match self.predicate(check, callee, Some(index)) {
                    Some(said) => self.kept(ty, &said, sense),
                    None => ty,
                }
            }
            _ => ty,
        }
    }

    /// What a function says about its argument: `x is T`, `asserts x is T`. @param call: the call; @param callee: the function's node; @param index: the argument, none for `this is T`.
    fn predicate(&self, call: At, callee: Id, index: Option<usize>) -> Option<Ty> {
        let sigs = self.signatures(&self.type_of(At { file: call.file, node: callee }));
        let sig = self.chosen(call, &sigs, None)?;
        let file = self.file(sig.at.file)?;
        let ast = &file.ast;
        let mut said = ast.child(sig.at.node, Field::ReturnType)?;
        while ast.kind(said) != K::TypePredicate {
            said = ast.children(said).find(|c| matches!(ast.kind(*c), K::TypePredicate | K::Asserts | K::TypePredicateAnnotation | K::AssertsAnnotation))?;
        }
        let name = ast.child(said, Field::Name)?;
        let about = match index {
            None => ast.kind(name) == K::This,
            Some(index) => self.params(&sig).get(index).and_then(|p| ast.child(p.node, Field::Pattern)).is_some_and(|p| ast.text(p) == ast.text(name)),
        };
        if !about {
            return None;
        }
        Some(self.eval(At { file: sig.at.file, node: ast.child(said, Field::Type)? }, &sig.env))
    }

    /// What is left of a type after `instanceof`, which goes by what a class says it is, not by what it looks like. @param ty: the type; @param class: the class; @param sense: whether the check held.
    fn kept_instances(&self, ty: Ty, class: &Ty, sense: bool) -> Ty {
        if let (Ty::Union(types), Ty::Named(..)) = (&ty, class) {
            let left: Vec<Ty> = types.iter().filter(|t| self.is_a(t, class) == sense).cloned().collect();
            if types.iter().any(|t| self.is_a(t, class)) && !left.is_empty() {
                return union(left);
            }
        }
        self.kept(ty, class, sense)
    }

    /// What is left of a type after a check for another. @param ty: the type; @param checked: the type checked for; @param sense: whether the check held.
    fn kept(&self, ty: Ty, checked: &Ty, sense: bool) -> Ty {
        if matches!(checked, Ty::Unknown) {
            return ty;
        }
        match (&ty, sense) {
            (Ty::Union(types), _) => {
                let left: Vec<Ty> = types.iter().filter(|t| (self.is_a(t, checked) || self.fits(t, checked) == Fits::Yes) == sense).cloned().collect();
                if left.is_empty() { if sense { checked.clone() } else { ty } } else { union(left) }
            }
            (_, false) => ty,
            (_, true) => {
                if self.is_a(&ty, checked) || self.fits(&ty, checked) == Fits::Yes {
                    ty
                } else if self.is_a(checked, &ty) || matches!(ty, Ty::Unknown | Ty::Outside | Ty::Nullish) || self.fits(checked, &ty) == Fits::Yes {
                    checked.clone()
                } else {
                    intersection([ty, checked.clone()])
                }
            }
        }
    }

    /// A type after `left === right`, when `left` is about the name. @param file: the file; @param ast: its tree; @param left: one side; @param right: the other; @param text: the name as written; @param sense: whether they are equal; @param ty: the type before.
    #[allow(clippy::too_many_arguments)]
    fn compared(&self, file: FileId, ast: &Ast, left: Id, right: Id, text: &str, sense: bool, ty: &Ty) -> Option<Ty> {
        let Ty::Union(types) = ty else { return None };
        if ast.kind(left) == K::Unary && ast.child(left, Field::Argument).is_some_and(|a| ast.text(a) == text) {
            let wanted = name_text(ast, right);
            // @param t: a type.
            let is = |t: &Ty| match wanted {
                "string" => matches!(t, Ty::Str | Ty::Lit(_)),
                "number" => matches!(t, Ty::Num),
                "boolean" => matches!(t, Ty::Bool),
                "function" => matches!(t, Ty::Fun(_) | Ty::Statics(_)) || !self.signatures(t).is_empty(),
                "object" => matches!(t, Ty::Object(..) | Ty::Named(..) | Ty::Tuple(_) | Ty::Mapped(..)) && self.signatures(t).is_empty(),
                _ => false,
            };
            let left: Vec<Ty> = types.iter().filter(|t| matches!(t, Ty::Unknown | Ty::Outside) || is(&self.force(t)) == sense).cloned().collect();
            return (!left.is_empty()).then(|| union(left));
        }
        if ast.kind(left) == K::Member && ast.child(left, Field::Object).is_some_and(|o| ast.text(o) == text) {
            let name = ast.text(ast.child(left, Field::Property)?);
            let value = self.type_of(At { file, node: right });
            if !matches!(value, Ty::Lit(_)) {
                return None;
            }
            let left: Vec<Ty> = types
                .iter()
                .filter(|t| match self.member_type(&self.force(t), name) {
                    Ty::Lit(own) => (Ty::Lit(own) == value) == sense,
                    Ty::Union(own) => !sense || own.contains(&value) || own.contains(&Ty::Str),
                    _ => true,
                })
                .cloned()
                .collect();
            return (!left.is_empty()).then(|| union(left));
        }
        None
    }
}
