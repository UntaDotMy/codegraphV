//! Arrays, tuples, promises and whatever a loop goes over.

use super::{Checker, Look, LIB};
use crate::ts_types::names::{At, Space};
use crate::ts_types::ty::{union, Ty};
use std::rc::Rc;

impl Checker<'_> {
    /// One of JavaScript's own generic types. @param name: its name; @param args: its type arguments.
    pub(super) fn lib_type(&self, name: &str, args: Vec<Ty>) -> Ty {
        let Some(lib) = self.file(LIB) else { return Ty::Unknown };
        match lib.lookup(name, 0, Space::Type).first() {
            Some(ident) => Ty::Named(self.canonical(At { file: LIB, node: lib.ast.parent(*ident) }), args.into()),
            None => Ty::Unknown,
        }
    }

    /// An array type. @param element: what it holds.
    pub fn array(&self, element: Ty) -> Ty {
        self.lib_type("Array", vec![element])
    }

    /// Whether a type is one of JavaScript's own of some name. @param ty: the type; @param names: the names.
    pub(super) fn lib_named(&self, ty: &Ty, names: &[&str]) -> bool {
        let Ty::Named(decl, _) = ty else { return false };
        decl.file == LIB && self.name_node(*decl).and_then(|n| self.file(LIB).map(|f| names.contains(&f.ast.text(n.node)))).unwrap_or(false)
    }

    /// What going over a value gives. @param ty: the value's type.
    pub(super) fn element(&self, ty: &Ty) -> Ty {
        self.opened(ty, Ty::Unknown, |ty| {
            match ty {
                Ty::Tuple(types) => union(types.iter().cloned()),
                Ty::Str | Ty::Lit(_) => Ty::Str,
                Ty::Union(types) => union(types.iter().map(|t| self.element(t))),
                Ty::Param(key) => self.unfold(*key, Ty::Unknown, || self.element(&self.constraint(*key))),
                Ty::Outside => Ty::Outside,
                Ty::Named(decl, args) if decl.file == LIB => {
                    if self.lib_named(ty, &["Map", "ReadonlyMap"]) {
                        return Ty::Tuple(Rc::clone(args));
                    }
                    args.first().cloned().unwrap_or(Ty::Unknown)
                }
                Ty::Named(decl, args) => self.unfold(*decl, Ty::Unknown, || {
                    for name in ["[Symbol.iterator]", "[Symbol.asyncIterator]"] {
                        if let Look::Found(places) = self.member(ty, name) {
                            let made = union(self.signatures(&self.type_of_places(&places)).iter().map(|s| self.returned(s)));
                            return self.element(&made);
                        }
                    }
                    let env = self.instance_env(*decl, args, None);
                    self.bases(*decl, &env).iter().map(|b| self.element(b)).find(|t| *t != Ty::Unknown).unwrap_or(Ty::Unknown)
                }),
                _ => Ty::Unknown,
            }
        })
    }

    /// What `yield*` over a value gives: what its iterator returns in the end. @param ty: the value's type.
    pub(super) fn at_the_end(&self, ty: &Ty) -> Ty {
        const RESULT: &str = "IteratorResult";
        self.opened(ty, Ty::Unknown, |ty| {
            match ty {
                Ty::Outside => Ty::Outside,
                Ty::Union(types) => union(types.iter().map(|t| self.at_the_end(t))),
                Ty::Param(key) => self.unfold(*key, Ty::Unknown, || self.at_the_end(&self.constraint(*key))),
                Ty::Named(decl, args) if decl.file == LIB => {
                    let names = ["Generator", "AsyncGenerator", "Iterator", "AsyncIterator", "IterableIterator", "AsyncIterableIterator"];
                    if self.lib_named(ty, &names) { args.get(1).cloned().unwrap_or(Ty::Unknown) } else { Ty::Unknown }
                }
                _ => {
                    // @param of: the type; @param name: the method that makes the iterator.
                    let made = |of: &Ty, name: &str| match self.member(of, name) {
                        Look::Found(places) => union(self.signatures(&self.type_of_places(&places)).iter().map(|s| self.returned(s))),
                        _ => Ty::Unknown,
                    };
                    let iterators = ["[Symbol.iterator]", "[Symbol.asyncIterator]"].map(|name| self.force(&made(ty, name)));
                    let Some(iterator) = iterators.into_iter().find(|t| *t != Ty::Unknown) else { return Ty::Unknown };
                    if matches!(&iterator, Ty::Named(decl, _) if decl.file == LIB) {
                        return self.at_the_end(&iterator);
                    }
                    match self.awaited(&made(&iterator, "next")) {
                        Ty::Named(decl, args) if self.lib_named(&Ty::Named(decl, Rc::clone(&args)), &[RESULT]) => args.get(1).cloned().unwrap_or(Ty::Unknown),
                        _ => Ty::Unknown,
                    }
                }
            }
        })
    }

    /// What `await` gives. @param ty: the awaited value's type.
    pub(super) fn awaited(&self, ty: &Ty) -> Ty {
        self.opened(ty, Ty::Unknown, |ty| {
            match ty {
                Ty::Union(types) => union(types.iter().map(|t| self.awaited(t))),
                ty if self.lib_named(ty, &["Promise", "PromiseLike"]) => match ty {
                    Ty::Named(_, args) => args.first().map_or(Ty::Unknown, |t| self.awaited(t)),
                    _ => Ty::Unknown,
                },
                Ty::Named(decl, args) => self.unfold(*decl, Ty::Unknown, || {
                    let env = self.instance_env(*decl, args, None);
                    let promised = self.bases(*decl, &env).into_iter().find(|b| self.lib_named(b, &["Promise", "PromiseLike"]));
                    promised.map_or_else(|| ty.clone(), |b| self.awaited(&b))
                }),
                ty => ty.clone(),
            }
        })
    }
}
