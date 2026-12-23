//! What a test tells about a value: `isinstance`, `is None`, truth, `==`, functions that say so themselves, and the patterns of `match`.

use super::inference::Fit;
use super::members::Hit;
use super::{at, Checker};
use crate::py_types::names::{last_name, PyFile};
use crate::py_types::ty::{class_of, instance_of, is_unknown, members, union, Ty};
use crate::source_files::{At, FileId};
use codegraph_extract::pyast::{contains, Ast, P};
use codegraph_extract::tsast::{Field, Id};

impl Checker<'_> {
    /// What a value is after a test came out one way. @param file: the file; @param data: its tree; @param ty: what it is before; @param test: the test, no `and`, `or` or `not`; @param truth: how it came out; @param is_key: whether an expression is the value.
    pub(super) fn told_apart(&self, file: FileId, data: &PyFile, ty: Ty, test: Id, truth: bool, is_key: &dyn Fn(Id) -> bool) -> Ty {
        let ast = &data.ast;
        if is_key(test) {
            return self.by_truth(&ty, truth);
        }
        match ast.kind(test) {
            P::Call => self.after_call(file, ast, ty, test, truth, is_key),
            P::Comparison => self.after_comparison(file, ast, ty, test, truth, is_key),
            _ => ty,
        }
    }

    /// See `told_apart`, for a call. @param file: the file; @param ast: its tree; @param ty: what the value is before; @param test: the call; @param truth: how it came out; @param is_key: whether an expression is the value.
    fn after_call(&self, file: FileId, ast: &Ast, ty: Ty, test: Id, truth: bool, is_key: &dyn Fn(Id) -> bool) -> Ty {
        let Some(list) = ast.child(test, Field::Arguments) else { return ty };
        let args: Vec<Id> = ast.children(list).collect();
        let Some(first) = args.first().filter(|a| is_key(**a)) else { return ty };
        let _ = first;
        let name = ast.child(test, Field::Function).map_or("", |f| if ast.kind(f) == P::Identifier { ast.text(f) } else { "" });
        match (name, args.get(1)) {
            ("isinstance", Some(classes)) => self.narrowed(&ty, &self.classes_in(&self.expr(at(file, *classes))), truth),
            ("issubclass", Some(classes)) => {
                let classes = self.classes_in(&self.expr(at(file, *classes)));
                class_of(&self.narrowed(&instance_of(&ty), &classes, truth))
            }
            ("callable", None) => union(members(&ty).iter().filter(|t| {
                let is_called = match t {
                    Ty::Fun(_) | Ty::Calls(..) | Ty::Class(..) | Ty::Meta(_) => Some(true),
                    Ty::None | Ty::Lit(_) | Ty::Tuple(_) | Ty::Module(_) => Some(false),
                    Ty::Inst(..) => match &self.hits(t, "__call__")[..] {
                        [Hit::Own(_)] => Some(true),
                        [Hit::Unknown] => None,
                        _ => Some(false),
                    },
                    _ => None,
                };
                is_called.is_none_or(|is_called| is_called == truth)
            }).cloned().collect::<Vec<_>>()),
            _ => self.after_guard(file, ast, ty, test, truth),
        }
    }

    /// See `told_apart`, for a function that is declared to tell a type: `-> TypeGuard[X]`. @param file: the file; @param ast: its tree; @param ty: what the value is before; @param test: the call; @param truth: how it came out.
    fn after_guard(&self, file: FileId, ast: &Ast, ty: Ty, test: Id, truth: bool) -> Ty {
        let Some(callee) = ast.child(test, Field::Function) else { return ty };
        let Ty::Fun(fun) = self.expr(at(file, callee)) else { return ty };
        let Some(def) = fun.defs.first() else { return ty };
        let Some(data) = self.file(def.file) else { return ty };
        let Some(annotation) = data.ast.child(def.node, Field::ReturnType) else { return ty };
        let node = super::written::bare_type(&data.ast, annotation);
        let Some(holder) = data.ast.children(node).next().filter(|_| matches!(data.ast.kind(node), P::GenericType | P::Subscript)) else { return ty };
        let name = last_name(&data.ast, holder);
        if !matches!(name, "TypeGuard" | "TypeIs") {
            return ty;
        }
        let Some(told) = super::written::bracketed(&data.ast, node).first().map(|p| self.written(at(def.file, *p))) else { return ty };
        match (name, truth) {
            ("TypeIs", _) => self.narrowed(&ty, &told, truth),
            (_, true) => told,
            _ => ty,
        }
    }

    /// The instances that the second argument of `isinstance` allows. @param ty: that argument's type.
    fn classes_in(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Tuple(types) | Ty::Union(types) => union(types.iter().map(|t| self.classes_in(t)).collect::<Vec<_>>()),
            Ty::Class(class, args) => Ty::Inst(*class, args.iter().map(|_| Ty::Unknown).collect()),
            Ty::Inst(..) => self.classes_in(&self.iterated(ty, false)),
            Ty::Outside => Ty::Outside,
            ty => instance_of(ty),
        }
    }

    /// The part of a type that is an instance of some classes, or that is not. Where the class of the value says less than the test, the test is right. @param ty: the type; @param classes: instances of the classes; @param truth: which.
    pub(super) fn narrowed(&self, ty: &Ty, classes: &Ty, truth: bool) -> Ty {
        let mut out: Vec<Ty> = Vec::new();
        let mut open = false;
        for one in members(ty) {
            if is_unknown(one) || matches!(one, Ty::Outside) {
                open |= truth;
                if !truth {
                    out.push(one.clone());
                }
                continue;
            }
            let fits: Vec<Fit> = members(classes).iter().map(|class| self.is_instance(one, class)).collect();
            let fit = fits.iter().copied().max().unwrap_or(Fit::No);
            match (fit, truth) {
                (Fit::Yes, true) | (Fit::No, false) | (Fit::Maybe, false) => out.push(one.clone()),
                (Fit::Yes, false) => {}
                (_, true) => {
                    let closer = members(classes).iter().filter(|class| !matches!(class, Ty::Unknown | Ty::Outside) && self.is_instance(class, one) == Fit::Yes);
                    let before = out.len();
                    out.extend(closer.cloned());
                    if out.len() == before && fit == Fit::Maybe {
                        out.push(if matches!(one, Ty::Var(_)) { classes.clone() } else { one.clone() });
                    }
                }
            }
        }
        if truth && (open || out.is_empty()) {
            out.extend(members(classes).iter().cloned());
        }
        union(out)
    }

    /// Whether every value of a type is an instance of a class. @param ty: the type; @param class: an instance of the class.
    fn is_instance(&self, ty: &Ty, class: &Ty) -> Fit {
        match (ty, class) {
            (_, Ty::Unknown | Ty::Outside) => Fit::Maybe,
            (Ty::None, Ty::None) => Fit::Yes,
            (Ty::None, _) | (_, Ty::None) => Fit::No,
            (Ty::Inst(..) | Ty::Lit(_) | Ty::Tuple(_) | Ty::Var(_), Ty::Inst(base, _)) if self.as_base(ty, *base).is_some() => Fit::Yes,
            (_, Ty::Inst(..)) => self.fits(class, ty),
            _ => Fit::Maybe,
        }
    }

    /// See `told_apart`, for `is`, `==` and `in`. @param file: the file; @param ast: its tree; @param ty: what the value is before; @param test: the comparison; @param truth: how it came out; @param is_key: whether an expression is the value.
    fn after_comparison(&self, file: FileId, ast: &Ast, ty: Ty, test: Id, truth: bool, is_key: &dyn Fn(Id) -> bool) -> Ty {
        let parts: Vec<Id> = ast.children(test).collect();
        let [left, operator, right] = parts[..] else { return ty };
        let (is_same, by_value) = match ast.kind(operator) {
            P::WordIs => (truth, false),
            P::WordIsNot => (!truth, false),
            P::WordEquals => (truth, true),
            P::WordDiffers => (!truth, true),
            P::WordIn if truth && is_key(left) => {
                let one = self.iterated(&self.expr(at(file, right)), false);
                let is_told = !super::narrowing::has_unknown(&one) && members(&ty).iter().any(|t| matches!(t, Ty::None));
                return if is_told && !members(&one).contains(&Ty::None) { without_none(&ty) } else { ty };
            }
            _ => return ty,
        };
        let asked = Checker::bare(ast, left);
        let is_type = ast.kind(asked) == P::Call && ast.child(asked, Field::Function).is_some_and(|f| ast.text(f) == "type");
        if is_type && is_same && ast.child(asked, Field::Arguments).and_then(|a| ast.children(a).next()).is_some_and(is_key) {
            return self.narrowed(&ty, &self.classes_in(&self.expr(at(file, right))), true);
        }
        let other = if is_key(left) { right } else if is_key(right) { left } else { return ty };
        match self.expr(at(file, other)) {
            Ty::None => union(members(&ty).iter().filter(|t| (**t == Ty::None) == is_same || matches!(t, Ty::Unknown | Ty::Outside) && !is_same).cloned().chain((is_same && has_unknown(&ty)).then_some(Ty::None)).collect::<Vec<_>>()),
            lit @ Ty::Lit(_) if is_same => {
                let same: Vec<Ty> = members(&ty).iter().filter(|t| **t == lit || !matches!(t, Ty::Lit(_) | Ty::None)).cloned().collect();
                union(same)
            }
            lit @ Ty::Lit(_) => union(members(&ty).iter().filter(|t| **t != lit).cloned()),
            other if is_same && !by_value && !has_unknown(&other) => {
                let same = members(&ty).contains(&other);
                if same { other } else { ty }
            }
            other if is_same && !matches!(other, Ty::Unknown | Ty::Outside) && !members(&other).contains(&Ty::None) => without_none(&ty),
            _ => ty,
        }
    }

    /// What the subject of a `match` is in a clause. @param file: the file; @param data: its tree; @param before: what it is before; @param pattern: the clause's pattern.
    pub(super) fn matched(&self, file: FileId, data: &PyFile, before: Ty, pattern: Id) -> Ty {
        let ast = &data.ast;
        let inner = ast.children(pattern).next();
        match (ast.kind(pattern), inner) {
            (P::CasePattern | P::AsPattern, Some(inner)) => self.matched(file, data, before, inner),
            (P::UnionPattern, _) => union(ast.children(pattern).map(|p| self.matched(file, data, before.clone(), p)).collect::<Vec<_>>()),
            (P::ClassPattern, Some(name)) => {
                let class = self.dotted_value(file, data, name);
                self.narrowed(&before, &self.classes_in(&class), true)
            }
            (P::NoneValue, _) => Ty::None,
            _ => before,
        }
    }

    /// The value of `a.b` in a pattern. @param file: the file; @param data: its tree; @param node: the dotted name.
    fn dotted_value(&self, file: FileId, data: &PyFile, node: Id) -> Ty {
        let ast = &data.ast;
        let mut parts = ast.children(node);
        let Some(first) = parts.next() else { return Ty::Unknown };
        let start = self.type_of_look(&self.named(at(file, first)));
        parts.fold(start, |ty, part| self.member(&ty, ast.text(part)))
    }

    /// What a pattern gives a name in it. @param place: the name; @param data: its file; @param pattern: the clause's pattern.
    pub(super) fn captured(&self, place: At, data: &PyFile, pattern: Id) -> Ty {
        let ast = &data.ast;
        let subject = ast.ancestors(pattern).find(|a| ast.kind(*a) == P::Match).and_then(|m| ast.child(m, Field::Subject));
        let ty = subject.map_or(Ty::Unknown, |s| self.expr(at(place.file, s)));
        self.captured_in(place, data, pattern, ty)
    }

    /// See `captured`. @param place: the name; @param data: its file; @param pattern: a pattern around it; @param ty: what is matched against that.
    fn captured_in(&self, place: At, data: &PyFile, pattern: Id, ty: Ty) -> Ty {
        let ast = &data.ast;
        let inner = ast.children(pattern).find(|c| contains(ast, *c, place.node));
        match (ast.kind(pattern), inner) {
            (P::CasePattern, Some(inner)) => self.captured_in(place, data, inner, ty),
            (P::AsPattern, Some(inner)) if inner == place.node => ast.children(pattern).next().map_or(ty.clone(), |p| self.matched(place.file, data, ty, p)),
            (P::AsPattern, Some(inner)) => self.captured_in(place, data, inner, ty),
            (P::DottedName, Some(_)) => ty,
            (P::ClassPattern, Some(inner)) => {
                let object = self.matched(place.file, data, ty, pattern);
                let keyword = ast.children(inner).next().filter(|k| ast.kind(*k) == P::KeywordPattern);
                match keyword.map(|k| ast.children(k).collect::<Vec<_>>()).as_deref() {
                    Some([name, value, ..]) if contains(ast, *value, place.node) => self.captured_in(place, data, *value, self.member(&object, ast.text(*name))),
                    _ => Ty::Unknown,
                }
            }
            _ => Ty::Unknown,
        }
    }
}

/// Whether one of the kinds of value a type may be is not known. @param ty: the type.
pub(super) fn has_unknown(ty: &Ty) -> bool {
    members(ty).iter().any(|t| matches!(t, Ty::Unknown | Ty::Outside))
}

/// A type without `None`. @param ty: the type.
fn without_none(ty: &Ty) -> Ty {
    union(members(ty).iter().filter(|t| **t != Ty::None).cloned())
}
