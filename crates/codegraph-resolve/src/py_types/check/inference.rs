//! Whether a value fits a type, and what it makes of the type's variables.

use super::members::Hit;
use super::{Ask, Checker};
use crate::py_types::names::{bind_of, Bind};
use crate::py_types::ty::{instance_of, members, substitute, union, value_of, Env, Ty};
use crate::source_files::At;
use codegraph_extract::pyast::P;
use codegraph_extract::tsast::Id;

/// Whether a value fits a type.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Fit {
    No,
    Maybe,
    Yes,
}

impl Checker<'_> {
    /// Whether a value of one type may stand where another is asked for. @param want: the type asked for; @param ty: the value's.
    pub(super) fn fits(&self, want: &Ty, ty: &Ty) -> Fit {
        if !self.spend() {
            return Fit::Maybe;
        }
        match (want, ty) {
            (Ty::Unknown, _) | (_, Ty::Never) => Fit::Yes,
            (Ty::Var(key), _) if self.kind(*key) != P::Class => match self.bound_of(*key) {
                Ty::Unknown => Fit::Yes,
                limit => self.fits(&limit, ty),
            },
            (Ty::Var(_), _) => Fit::Maybe,
            (_, Ty::Unknown | Ty::Outside) | (Ty::Outside, _) => Fit::Maybe,
            (_, Ty::Union(types)) => {
                let all: Vec<Fit> = types.iter().map(|t| self.fits(want, t)).collect();
                match (all.iter().min(), all.iter().max()) {
                    (Some(low), Some(high)) if low == high => *low,
                    _ => Fit::Maybe,
                }
            }
            (Ty::Union(types), _) => types.iter().map(|t| self.fits(t, ty)).max().unwrap_or(Fit::No),
            (Ty::None, Ty::None) => Fit::Yes,
            (Ty::Lit(a), Ty::Lit(b)) if a == b => Fit::Yes,
            (Ty::Lit(_), _) => Fit::No,
            (Ty::Calls(..), Ty::Fun(_) | Ty::Calls(..) | Ty::Class(..) | Ty::Meta(_)) => Fit::Yes,
            (Ty::Calls(..), Ty::None | Ty::Lit(_) | Ty::Tuple(_) | Ty::Module(_)) => Fit::No,
            (Ty::Calls(..), _) => match &self.hits(ty, "__call__")[..] {
                [Hit::Own(_)] => Fit::Yes,
                [Hit::Unknown] => Fit::Maybe,
                _ => Fit::No,
            },
            (Ty::Tuple(want), Ty::Tuple(types)) if want.len() == types.len() => want.iter().zip(types.iter()).map(|(a, b)| self.fits(a, b)).min().unwrap_or(Fit::Yes),
            (Ty::Tuple(_), Ty::Tuple(_)) => Fit::No,
            (Ty::Class(want, _), Ty::Class(..) | Ty::Meta(_)) => self.fits_class(*want, &[], &instance_of(ty)),
            (Ty::Meta(want), Ty::Class(..) | Ty::Meta(_)) => self.fits(want, &instance_of(ty)),
            (Ty::Class(..) | Ty::Meta(_), _) => Fit::No,
            (Ty::Inst(class, args), _) => self.fits_class(*class, args, ty),
            _ => Fit::Maybe,
        }
    }

    /// Whether a value is an instance of a class or matches it as a protocol. @param class: the class; @param args: its type arguments; @param ty: the value's type.
    fn fits_class(&self, class: At, args: &[Ty], ty: &Ty) -> Fit {
        let name = self.lib_name(class);
        if name.as_deref() == Some("object") {
            return Fit::Yes;
        }
        if let Some(own) = self.as_base(ty, class) {
            return args.iter().zip(own.iter()).map(|(a, b)| self.fits(a, b)).min().unwrap_or(Fit::Yes);
        }
        match (name.as_deref(), ty) {
            (Some("type"), Ty::Class(..) | Ty::Meta(_)) => return Fit::Yes,
            (Some("float" | "complex"), Ty::Lit(_) | Ty::Inst(..)) if self.lib(super::BUILTINS, "int").is_some_and(|int| self.as_base(ty, int).is_some()) => return Fit::Yes,
            (Some("Iterable" | "Container" | "Collection"), Ty::Class(own, _)) if self.is_enum(*own) => return Fit::Yes,
            (_, Ty::None) => return Fit::No,
            _ => {}
        }
        if self.is_protocol(class) {
            let asked = self.protocol_members(class);
            let has_all = !asked.is_empty() && asked.iter().all(|name| self.hits(ty, name).iter().all(|hit| matches!(hit, Hit::Own(_))));
            if has_all {
                return Fit::Yes;
            }
        }
        if self.is_cut(ty) { Fit::Maybe } else { Fit::No }
    }

    /// The names of a protocol's own members. @param class: the protocol.
    fn protocol_members(&self, class: At) -> Vec<Box<str>> {
        let Some(data) = self.file(class.file) else { return Vec::new() };
        // @param id: a binding.
        let is_member = |id: Id| matches!(bind_of(&data.ast, id), Bind::Function(_) | Bind::Assignment(_));
        let mut names: Vec<Box<str>> = data.names_in(class.node).into_iter().filter(|n| data.bindings(class.node, n).any(is_member)).map(Into::into).collect();
        names.sort_unstable();
        names
    }

    /// Notes what a value makes of the type variables of the type it is given for. What the parts without a variable take is not the variable's. @param want: the type; @param ty: the value's; @param found: the values of the variables.
    pub(super) fn infer(&self, want: &Ty, ty: &Ty, found: &mut Env) {
        if !crate::py_types::ty::is_open(want) || matches!(ty, Ty::Unknown | Ty::Never) || !self.spend() {
            return;
        }
        match (want, ty) {
            (Ty::Var(key), _) => {
                let ty = self.widened(ty);
                match found.iter_mut().find(|(k, _)| k == key) {
                    Some((_, known)) => *known = union([known.clone(), ty]),
                    None => found.push((*key, ty)),
                }
            }
            (Ty::Union(types), _) => {
                let (open, plain): (Vec<&Ty>, Vec<&Ty>) = types.iter().partition(|t| crate::py_types::ty::is_open(t));
                let rest: Vec<Ty> = members(ty).iter().filter(|t| !plain.iter().any(|p| self.fits(p, t) == Fit::Yes)).cloned().collect();
                for part in rest {
                    let is_shaped = open.iter().filter(|t| !matches!(t, Ty::Var(_))).any(|t| {
                        let before = found.len();
                        self.infer(t, &part, found);
                        found.len() > before || self.fits(t, &part) == Fit::Yes
                    });
                    if let Some(var) = open.iter().find(|t| matches!(t, Ty::Var(_))).filter(|_| !is_shaped) {
                        self.infer(var, &part, found);
                    }
                }
            }
            (_, Ty::Union(types)) => types.iter().for_each(|t| self.infer(want, t, found)),
            (Ty::Inst(class, args), _) => self.infer_class(*class, args, ty, found),
            (Ty::Class(class, args), Ty::Class(..) | Ty::Meta(_)) => self.infer_class(*class, args, &instance_of(ty), found),
            (Ty::Meta(inner), Ty::Class(..) | Ty::Meta(_)) => self.infer(inner, &instance_of(ty), found),
            (Ty::Tuple(want), Ty::Tuple(types)) => want.iter().zip(types.iter()).for_each(|(a, b)| self.infer(a, b, found)),
            (Ty::Calls(given, result), _) => self.infer_call(given.as_deref(), result, ty, found),
            _ => {}
        }
    }

    /// See `infer`, for an instance of a class or a protocol. Of a class that only looks like the protocol the methods say what the variables are. @param class: the class; @param args: its type arguments; @param ty: the value's type; @param found: the values.
    fn infer_class(&self, class: At, args: &[Ty], ty: &Ty, found: &mut Env) {
        if let Some(own) = self.as_base(ty, class) {
            args.iter().zip(own.iter()).for_each(|(a, b)| self.infer(a, b, found));
            return;
        }
        if !matches!(ty, Ty::Inst(..) | Ty::Class(..) | Ty::Var(_)) || !self.is_protocol(class) {
            return;
        }
        let env = self.env_of(class, args);
        for name in self.protocol_members(class) {
            let (wanted, own) = (self.hits(&Ty::Inst(class, args.into()), &name), self.hits(ty, &name));
            let ([Hit::Own(wanted), ..], [Hit::Own(own), ..]) = (&wanted[..], &own[..]) else { continue };
            let Some(Ty::Fun(asked)) = Some(self.together(&wanted.places)) else { continue };
            let Some(def) = asked.defs.first() else { continue };
            let result = substitute(&self.answer(Ask::Returned(*def)), &env);
            let given = self.called(&self.taken(own), &super::calls::Args { is_open: true, ..Default::default() });
            self.infer(&result, &given, found);
        }
    }

    /// See `infer`, for something that is called. @param given: the parameters' types, where they are known; @param result: what a call gives; @param ty: the value's type; @param found: the values.
    fn infer_call(&self, given: Option<&[Ty]>, result: &Ty, ty: &Ty, found: &mut Env) {
        if let (Some(given), Ty::Calls(Some(types), _)) = (given, ty) {
            given.iter().zip(types.iter()).for_each(|(a, b)| self.infer(a, b, found));
        }
        let args = match given {
            Some(given) => super::calls::Args { is_open: true, ..super::calls::Args::ready(given.iter().map(|t| substitute(t, found)).map(|t| if crate::py_types::ty::is_open(&t) { Ty::Unknown } else { t })) },
            None => super::calls::Args { is_open: true, ..Default::default() },
        };
        if let (Some(given), Ty::Fun(fun)) = (given, ty) {
            self.infer_from_parameters(given, fun, found);
        }
        self.infer(result, &self.called(ty, &args), found);
    }

    /// What a function's own annotations make of the variables among the parameters asked for. @param given: the parameters' types; @param fun: the function; @param found: the values.
    fn infer_from_parameters(&self, given: &[Ty], fun: &crate::py_types::ty::Fun, found: &mut Env) {
        let Some(def) = fun.defs.first() else { return };
        let Some(data) = self.file(def.file) else { return };
        let ast = &data.ast;
        let own = crate::py_types::names::parameters(ast, def.node).skip(usize::from(fun.bound.is_some()));
        for (want, parameter) in given.iter().zip(own) {
            let Ty::Var(key) = want else { continue };
            if value_of(found, *key).is_some() {
                continue;
            }
            if let Some(annotation) = ast.child(parameter, codegraph_extract::tsast::Field::Type) {
                let ty = substitute(&self.written(super::at(def.file, annotation)), &fun.env);
                if ty != Ty::Unknown {
                    found.push((*key, ty));
                }
            }
        }
    }
}
