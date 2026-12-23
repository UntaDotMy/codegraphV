//! Type parameters: who declares them, what is put in their place, and what they are bound by.

use super::Checker;
use crate::ts_types::names::{is_class, At};
use crate::ts_types::ty::{intersection, named, no_env, union, value_of, Env, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K};
use std::rc::Rc;

impl Checker<'_> {
    /// Whether a type parameter's owner is around a node. @param key: the parameter (or a class, for `this`); @param node: the node.
    pub(super) fn owns(&self, key: At, node: At) -> bool {
        if key.file != node.file {
            return false;
        }
        let Some(file) = self.file(key.file) else { return false };
        let ast = &file.ast;
        let owner = match ast.kind(key.node) {
            K::TypeParameter => ast.parent(ast.parent(key.node)),
            K::TypeIdentifier | K::Identifier => ast.ancestors(key.node).find(|a| matches!(ast.kind(*a), K::ConditionalType | K::ObjectType)).unwrap_or(0),
            _ => key.node,
        };
        let (from, to) = ast.range(owner);
        let (start, end) = ast.range(node.node);
        from <= start && end <= to
    }

    /// The values around a node after `new` gives some to what `old` left open.
    /// @param node: the node; @param old: the values so far; @param new: the values to put in.
    fn compose(&self, node: At, old: &Env, new: &Env) -> Env {
        if new.is_empty() {
            return Rc::clone(old);
        }
        let mut out: Vec<(At, Ty)> = old.iter().map(|(k, v)| (*k, self.subst(v, new))).collect();
        for (key, value) in new.iter() {
            if !old.iter().any(|(k, _)| k == key) && self.owns(*key, node) {
                out.push((*key, value.clone()));
            }
        }
        out.into()
    }

    /// A type with values for its type parameters. @param ty: the type; @param env: the values.
    pub fn subst(&self, ty: &Ty, env: &Env) -> Ty {
        if env.is_empty() {
            return ty.clone();
        }
        // @param types: types.
        let all = |types: &[Ty]| types.iter().map(|t| self.subst(t, env)).collect::<Vec<_>>();
        match ty {
            Ty::Param(key) => value_of(env, *key).cloned().unwrap_or_else(|| ty.clone()),
            Ty::Named(decl, args) if !args.is_empty() => named(*decl, all(args)),
            Ty::Union(types) => union(all(types)),
            Ty::Inter(types) => intersection(all(types)),
            Ty::Tuple(types) => Ty::Tuple(all(types).into()),
            Ty::Fun(sigs) => Ty::Fun(sigs.iter().map(|s| Sig { at: s.at, env: self.compose(s.at, &s.env, env) }).collect()),
            Ty::Object(at, old) => Ty::Object(*at, self.compose(*at, old, env)),
            Ty::Mapped(at, old) => Ty::Mapped(*at, self.compose(*at, old, env)),
            Ty::Later(at, old) => Ty::Later(*at, self.compose(*at, old, env)),
            _ => ty.clone(),
        }
    }

    /// What a type parameter must be, `Unknown` without a constraint. @param key: the parameter, or a class or interface for its `this`.
    pub(super) fn constraint(&self, key: At) -> Ty {
        let Some(file) = self.file(key.file) else { return Ty::Unknown };
        let ast = &file.ast;
        match ast.kind(key.node) {
            K::TypeParameter => match ast.child_of(key.node, K::Constraint).and_then(|c| ast.children(c).next()) {
                Some(bound) => self.eval(At { file: key.file, node: bound }, &no_env()),
                None => Ty::Unknown,
            },
            kind if is_class(kind) || kind == K::InterfaceDeclaration => Ty::Named(key, self.own_params(key).into_iter().map(Ty::Param).collect()),
            K::TypeIdentifier if ast.kind(ast.parent(key.node)) == K::MappedTypeClause => match ast.child(ast.parent(key.node), Field::Type) {
                Some(keys) => self.eval(At { file: key.file, node: keys }, &no_env()),
                None => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// The type parameters a declaration has. @param decl: the class, interface, alias or function.
    pub(super) fn own_params(&self, decl: At) -> Vec<At> {
        let Some(file) = self.file(decl.file) else { return Vec::new() };
        let ast = &file.ast;
        let list = ast.child(decl.node, Field::TypeParameters).or_else(|| ast.child_of(decl.node, K::TypeParameters));
        list.map_or_else(Vec::new, |list| ast.children(list).filter(|c| ast.kind(*c) == K::TypeParameter).map(|node| At { file: decl.file, node }).collect())
    }

    /// The values a declaration's type parameters get. @param decl: the declaration; @param args: the arguments written.
    pub(super) fn bind(&self, decl: At, args: &[Ty]) -> Env {
        let mut env: Vec<(At, Ty)> = Vec::new();
        for (i, key) in self.own_params(decl).into_iter().enumerate() {
            let value = match args.get(i) {
                Some(given) => given.clone(),
                None => match self.default_of(key) {
                    Some(default) => self.eval(default, &env.clone().into()),
                    None => Ty::Unknown,
                },
            };
            env.push((key, value));
        }
        env.into()
    }

    /// The type a parameter gets when none is given. @param key: the type parameter.
    pub(super) fn default_of(&self, key: At) -> Option<At> {
        let file = self.file(key.file)?;
        let default = file.ast.child_of(key.node, K::DefaultType)?;
        Some(At { file: key.file, node: file.ast.children(default).next()? })
    }

    /// A type that is ready to be looked into. @param ty: the type.
    pub fn force(&self, ty: &Ty) -> Ty {
        let mut ty = ty.clone();
        for _ in 0..12 {
            match &ty {
                Ty::Later(at, env) => {
                    let next = self.eval(*at, env);
                    if next == ty {
                        return self.widest(*at, env);
                    }
                    ty = next;
                }
                _ => return ty,
            }
        }
        Ty::Unknown
    }

    /// What a type that stays open can at most be: either branch of a conditional type. @param at: its node; @param env: the values.
    fn widest(&self, at: At, env: &Env) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a type, if one is written.
        let eval = |node: Option<Id>| node.map_or(Ty::Unknown, |node| self.eval(At { file: at.file, node }, env));
        match ast.kind(at.node) {
            K::ConditionalType => union([eval(ast.child(at.node, Field::Consequence)), eval(ast.child(at.node, Field::Alternative))]),
            K::LookupType => {
                let mut parts = ast.children(at.node);
                let object = eval(parts.next());
                let object = if let Ty::Param(key) = object { self.constraint(key) } else { object };
                match eval(parts.next()) {
                    Ty::Lit(name) => self.member_type(&object, &name),
                    Ty::Param(key) => match self.constraint(key) {
                        Ty::Lit(name) => self.member_type(&object, &name),
                        Ty::Union(names) => union(names.iter().map(|n| if let Ty::Lit(name) = n { self.member_type(&object, name) } else { Ty::Unknown })),
                        _ => Ty::Unknown,
                    },
                    _ => Ty::Unknown,
                }
            }
            _ => Ty::Unknown,
        }
    }
}
