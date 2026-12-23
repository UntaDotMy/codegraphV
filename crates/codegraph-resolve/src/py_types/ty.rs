//! What a Python expression can be, and what happens to it when type variables get a value.

use crate::source_files::{At, FileId};
use std::rc::Rc;

/// The values of type variables: each variable's declaration, and what stands for it. A class's own node stands for its `Self`.
pub type Env = Vec<(At, Ty)>;

/// What a function is given before it is called.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum How {
    /// The object it is taken from, if it is taken from one.
    Method,
    /// The class it is taken from: `@classmethod`.
    Class,
    /// Nothing: `@staticmethod`.
    Static,
}

/// A function as a value: its definitions (several when it is overloaded), and what it is bound to.
#[derive(Clone, PartialEq, Debug)]
pub struct Fun {
    pub defs: Rc<[At]>,
    pub env: Rc<[(At, Ty)]>,
    pub how: How,
    pub bound: Option<Ty>,
}

/// A type.
#[derive(Clone, PartialEq, Debug)]
pub enum Ty {
    /// `Any`, or something that could not be worked out.
    Unknown,
    /// Declared outside the project: nothing in it is a declaration of the project.
    Outside,
    /// No value at all: what a call that never returns gives, and a name nothing is bound to yet.
    Never,
    None,
    /// A string or a number written out.
    Lit(Rc<str>),
    /// An instance of a class, and its type arguments.
    Inst(At, Rc<[Ty]>),
    /// A class as a value.
    Class(At, Rc<[Ty]>),
    /// `type[X]` for an `X` that is no class yet.
    Meta(Rc<Ty>),
    Tuple(Rc<[Ty]>),
    Fun(Rc<Fun>),
    /// `Callable[…, R]`: its parameters, where they are known, and what it gives.
    Calls(Option<Rc<[Ty]>>, Rc<Ty>),
    Module(FileId),
    /// A package without a file of its own: its dotted name, and the file it was imported in.
    Package(Rc<str>, FileId),
    /// `super()`: the class it stands in and the object.
    Super(At, Rc<Ty>),
    Union(Rc<[Ty]>),
    /// A type variable without a value, or the `Self` of a class.
    Var(At),
}

/// A union has at most this many members; a larger one is not told apart.
const UNION_LIMIT: usize = 64;

/// How deep type arguments may nest before the rest is left out.
const DEPTH_LIMIT: usize = 7;

/// No type arguments.
pub fn no_args() -> Rc<[Ty]> {
    Rc::from([])
}

/// The union of some types, without repeats. @param types: its members.
pub fn union(types: impl IntoIterator<Item = Ty>) -> Ty {
    let mut out: Vec<Ty> = Vec::new();
    // @param ty: a member.
    let mut add = |ty: Ty| {
        if ty != Ty::Never && !out.contains(&ty) {
            out.push(ty);
        }
    };
    for ty in types {
        match ty {
            Ty::Union(members) => members.iter().cloned().for_each(&mut add),
            ty => add(ty),
        }
    }
    match out.len() {
        0 => Ty::Never,
        1 => out.remove(0),
        n if n > UNION_LIMIT => Ty::Unknown,
        _ => Ty::Union(out.into()),
    }
}

/// The members of a union, or the type itself. @param ty: the type.
pub fn members(ty: &Ty) -> &[Ty] {
    match ty {
        Ty::Union(members) => members,
        ty => std::slice::from_ref(ty),
    }
}

/// Whether a type was worked out in none of its parts. @param ty: the type.
pub fn is_unknown(ty: &Ty) -> bool {
    matches!(ty, Ty::Unknown)
}

/// Whether some part of a type is not known. @param ty: the type.
pub fn is_partly_unknown(ty: &Ty) -> bool {
    match ty {
        Ty::Unknown => true,
        Ty::Inst(_, types) | Ty::Class(_, types) | Ty::Tuple(types) | Ty::Union(types) => types.iter().any(is_partly_unknown),
        Ty::Calls(_, ty) => is_partly_unknown(ty),
        Ty::Meta(ty) => is_partly_unknown(ty),
        _ => false,
    }
}

/// Whether a type names a type variable. @param ty: the type.
pub fn is_open(ty: &Ty) -> bool {
    match ty {
        Ty::Var(_) => true,
        Ty::Inst(_, types) | Ty::Class(_, types) | Ty::Tuple(types) | Ty::Union(types) => types.iter().any(is_open),
        Ty::Calls(given, ty) => is_open(ty) || given.iter().any(|types| types.iter().any(is_open)),
        Ty::Meta(ty) | Ty::Super(_, ty) => is_open(ty),
        Ty::Fun(_) => true,
        _ => false,
    }
}

/// How deep a type's arguments nest, counted up to `left`. @param ty: the type; @param left: where to stop.
fn depth(ty: &Ty, left: usize) -> usize {
    if left == 0 {
        return 0;
    }
    // @param types: types.
    let of = |types: &[Ty]| types.iter().map(|t| depth(t, left - 1)).max().unwrap_or(0) + 1;
    match ty {
        Ty::Inst(_, args) | Ty::Class(_, args) => of(args),
        Ty::Union(types) | Ty::Tuple(types) => of(types),
        Ty::Calls(given, ty) => of(given.as_deref().unwrap_or(&[])).max(depth(ty, left - 1) + 1),
        Ty::Meta(ty) | Ty::Super(_, ty) => depth(ty, left - 1) + 1,
        Ty::Fun(fun) => fun.env.iter().map(|(_, t)| t).chain(&fun.bound).map(|t| depth(t, left - 1)).max().unwrap_or(0) + 1,
        _ => 0,
    }
}

/// A type whose arguments do not nest without end. @param ty: the type.
pub fn shallow(ty: Ty) -> Ty {
    if depth(&ty, DEPTH_LIMIT + 1) > DEPTH_LIMIT { Ty::Unknown } else { ty }
}

/// An instance of a class. @param class: the class; @param args: its type arguments.
pub fn instance(class: At, args: impl IntoIterator<Item = Ty>) -> Ty {
    Ty::Inst(class, args.into_iter().map(shallow).collect())
}

/// The value of a type variable. @param env: the values; @param key: the variable's declaration.
pub fn value_of(env: &[(At, Ty)], key: At) -> Option<&Ty> {
    env.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// A type with the values of its variables in their place. @param ty: the type; @param env: the values.
pub fn substitute(ty: &Ty, env: &[(At, Ty)]) -> Ty {
    if env.is_empty() || !is_open(ty) {
        return ty.clone();
    }
    // @param types: types.
    let all = |types: &[Ty]| types.iter().map(|t| substitute(t, env)).map(shallow).collect::<Rc<[Ty]>>();
    match ty {
        Ty::Var(key) => value_of(env, *key).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Inst(class, args) => Ty::Inst(*class, all(args)),
        Ty::Class(class, args) => Ty::Class(*class, all(args)),
        Ty::Tuple(types) => Ty::Tuple(all(types)),
        Ty::Union(types) => union(types.iter().map(|t| substitute(t, env))),
        Ty::Calls(given, ty) => Ty::Calls(given.as_deref().map(all), Rc::new(shallow(substitute(ty, env)))),
        Ty::Meta(ty) => class_of(&substitute(ty, env)),
        Ty::Super(class, ty) => Ty::Super(*class, Rc::new(substitute(ty, env))),
        Ty::Fun(fun) => {
            let mut inner: Env = fun.env.iter().map(|(key, ty)| (*key, shallow(substitute(ty, env)))).collect();
            inner.extend(env.iter().filter(|(key, _)| value_of(&fun.env, *key).is_none()).cloned());
            Ty::Fun(Rc::new(Fun { defs: Rc::clone(&fun.defs), env: inner.into(), how: fun.how, bound: fun.bound.as_ref().map(|t| substitute(t, env)) }))
        }
        ty => ty.clone(),
    }
}

/// The class of an instance: `type[X]`. @param ty: the instance's type.
pub fn class_of(ty: &Ty) -> Ty {
    match ty {
        Ty::Inst(class, args) => Ty::Class(*class, Rc::clone(args)),
        Ty::Union(types) => union(types.iter().map(class_of)),
        Ty::Unknown | Ty::Outside | Ty::Never => ty.clone(),
        ty => Ty::Meta(Rc::new(ty.clone())),
    }
}

/// An instance of what a class value stands for. @param ty: the class as a value.
pub fn instance_of(ty: &Ty) -> Ty {
    match ty {
        Ty::Class(class, args) => Ty::Inst(*class, Rc::clone(args)),
        Ty::Meta(ty) => Ty::clone(ty),
        Ty::Union(types) => union(types.iter().map(instance_of)),
        Ty::Outside => Ty::Outside,
        Ty::Never => Ty::Never,
        _ => Ty::Unknown,
    }
}
