//! What a TypeScript expression can be, and what happens to it when type parameters get a value.

use super::names::{At, FileId};
use std::rc::Rc;

/// The values of type parameters: each parameter's declaration, and what stands for it. A class's or an
/// interface's own node stands for its `this` type.
pub type Env = Rc<[(At, Ty)]>;

/// One signature: the function, method or signature node, and the type parameters around it.
#[derive(Clone, PartialEq, Debug)]
pub struct Sig {
    pub at: At,
    pub env: Env,
}

/// A type. `null`, `undefined` and `void` are one, and a union leaves them out: what a call reaches does not depend on them.
#[derive(Clone, PartialEq, Debug)]
pub enum Ty {
    /// `any`, `unknown`, or something that could not be worked out.
    Unknown,
    /// Declared outside the project: nothing in it is a declaration of the project.
    Outside,
    Nullish,
    Str,
    Num,
    Bool,
    BigInt,
    Symbol,
    /// A string literal's type.
    Lit(Rc<str>),
    /// An instance of a class or an interface, and its type arguments.
    Named(At, Rc<[Ty]>),
    /// A class as a value.
    Statics(At),
    Fun(Rc<[Sig]>),
    /// An object literal, or an object type.
    Object(At, Env),
    /// `{ [K in …]: … }`
    Mapped(At, Env),
    Enum(At),
    Space(At),
    Module(FileId),
    Union(Rc<[Ty]>),
    Inter(Rc<[Ty]>),
    Tuple(Rc<[Ty]>),
    /// A type parameter without a value.
    Param(At),
    /// A type node that waits for the value of a type parameter, or for its turn in a recursive type.
    Later(At, Env),
}

/// A union has at most this many members; a larger one is not told apart.
const UNION_LIMIT: usize = 80;

/// No type parameters.
pub fn no_env() -> Env {
    Rc::from([])
}

/// The value of a type parameter. @param env: the values; @param key: the parameter's declaration.
pub fn value_of(env: &Env, key: At) -> Option<&Ty> {
    env.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

/// The union of some types, without repeats and without `null`. @param types: its members.
pub fn union(types: impl IntoIterator<Item = Ty>) -> Ty {
    let mut out: Vec<Ty> = Vec::new();
    let mut nullish = false;
    // @param ty: a member.
    let mut add = |ty: Ty| {
        if ty == Ty::Nullish {
            nullish = true;
        } else if !out.contains(&ty) && !(matches!(ty, Ty::Lit(_)) && out.contains(&Ty::Str)) {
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
        0 if nullish => Ty::Nullish,
        0 => Ty::Unknown,
        1 => out.remove(0),
        n if n > UNION_LIMIT && out.iter().all(|t| matches!(t, Ty::Lit(_) | Ty::Str)) => Ty::Str,
        n if n > UNION_LIMIT => Ty::Unknown,
        _ => Ty::Union(out.into()),
    }
}

/// The intersection of some types. @param types: its members.
pub fn intersection(types: impl IntoIterator<Item = Ty>) -> Ty {
    let mut out: Vec<Ty> = Vec::new();
    for ty in types {
        match ty {
            Ty::Inter(members) => out.extend(members.iter().filter(|m| !out.contains(m)).cloned().collect::<Vec<_>>()),
            ty if !out.contains(&ty) => out.push(ty),
            _ => {}
        }
    }
    match out.len() {
        0 => Ty::Unknown,
        1 => out.remove(0),
        _ => Ty::Inter(out.into()),
    }
}

/// How deep type arguments may nest before the rest is left out.
const DEPTH_LIMIT: usize = 7;

/// How deep a type's arguments nest, counted up to `left`. @param ty: the type; @param left: where to stop.
fn depth(ty: &Ty, left: usize) -> usize {
    if left == 0 {
        return 0;
    }
    // @param types: types.
    let of = |types: &[Ty]| types.iter().map(|t| depth(t, left - 1)).max().unwrap_or(0) + 1;
    match ty {
        Ty::Named(_, args) => of(args),
        Ty::Union(types) | Ty::Inter(types) | Ty::Tuple(types) => of(types),
        Ty::Object(_, env) | Ty::Mapped(_, env) | Ty::Later(_, env) => env.iter().map(|(_, t)| depth(t, left - 1)).max().unwrap_or(0) + 1,
        Ty::Fun(sigs) => sigs.iter().flat_map(|s| s.env.iter()).map(|(_, t)| depth(t, left - 1)).max().unwrap_or(0) + 1,
        _ => 0,
    }
}

/// An instance type whose arguments do not nest without end. @param decl: the class or interface; @param args: its arguments.
pub fn named(decl: At, args: Vec<Ty>) -> Ty {
    let args: Vec<Ty> = args.into_iter().map(|a| if depth(&a, DEPTH_LIMIT + 1) > DEPTH_LIMIT { Ty::Unknown } else { a }).collect();
    Ty::Named(decl, args.into())
}

/// Whether a type still names a type parameter without a value. @param ty: the type.
pub fn is_open(ty: &Ty) -> bool {
    match ty {
        Ty::Param(_) => true,
        Ty::Named(_, types) | Ty::Union(types) | Ty::Inter(types) | Ty::Tuple(types) => types.iter().any(is_open),
        _ => false,
    }
}
