//! Type arguments, worked out from what a call is given.

use super::{Checker, Fits, Look, Place, LIB};
use crate::ts_types::names::{declaration_of, At, Decl, Space};
use crate::ts_types::ty::{is_open, named, no_env, union, value_of, Env, Sig, Ty};
use codegraph_extract::tsast::{Field, K};
use std::rc::Rc;

impl Checker<'_> {
    /// Find the values of type parameters by laying a type over the one it was declared as.
    /// @param wanted: the declared type; @param given: the type it met; @param found: the values so far; @param hops: how deep this is.
    pub(super) fn infer(&self, wanted: &Ty, given: &Ty, found: &mut Vec<(At, Ty)>, hops: usize) {
        if hops > 8 || !self.spend() || *given == Ty::Unknown || !self.is_wanting(wanted) {
            return;
        }
        match (wanted, given) {
            (Ty::Param(key), _) => found.push((*key, given.clone())),
            (_, Ty::Later(..)) => self.opened(given, (), |given| self.infer(wanted, given, found, hops + 1)),
            (Ty::Named(a, wants), Ty::Named(b, gives)) => {
                let pairs = if a == b {
                    Some((Rc::clone(wants), Rc::clone(gives)))
                } else if let Some(Ty::Named(_, gives)) = self.as_base(given, *a, 0) {
                    Some((Rc::clone(wants), gives))
                } else if let Some(Ty::Named(_, wants)) = self.as_base(wanted, *b, 0) {
                    Some((wants, Rc::clone(gives)))
                } else {
                    None
                };
                if let Some((wants, gives)) = pairs {
                    wants.iter().zip(gives.iter()).for_each(|(w, g)| self.infer(w, g, found, hops + 1));
                } else {
                    self.infer_members(wanted, given, found, hops);
                }
            }
            (Ty::Named(_, wants), Ty::Tuple(_)) if self.lib_named(wanted, &["Array", "ReadonlyArray", "Iterable", "ArrayLike"]) => {
                if let Some(want) = wants.first() {
                    self.infer(want, &self.element(given), found, hops + 1);
                }
            }
            (Ty::Union(wants), _) => {
                let gives: Vec<Ty> = if let Ty::Union(gives) = given { gives.to_vec() } else { vec![given.clone()] };
                let (bare, shaped): (Vec<&Ty>, Vec<&Ty>) = wants.iter().partition(|w| matches!(w, Ty::Param(_)));
                let mut left = Vec::new();
                for give in gives {
                    let before = found.len();
                    let taken = shaped.iter().any(|w| {
                        self.infer(w, &give, found, hops + 1);
                        found.len() > before || **w == give
                    });
                    if !taken {
                        left.push(give);
                    }
                }
                if let (Some(bare), false) = (bare.first(), left.is_empty()) {
                    self.infer(bare, &union(left), found, hops + 1);
                }
            }
            (Ty::Inter(wants), _) => wants.iter().for_each(|w| self.infer(w, given, found, hops + 1)),
            (Ty::Tuple(wants), Ty::Tuple(gives)) => wants.iter().zip(gives.iter()).for_each(|(w, g)| self.infer(w, g, found, hops + 1)),
            (Ty::Tuple(wants), _) => {
                let element = self.element(given);
                wants.iter().for_each(|w| self.infer(w, &element, found, hops + 1));
            }
            (Ty::Later(at, env), _) => self.unfold(*at, (), || self.infer_later(*at, env, given, found, hops)),
            (Ty::Mapped(at, env), _) => self.infer_mapped(*at, env, given, found, hops),
            _ => {
                let wants = self.signatures(wanted);
                let gives = self.signatures(given);
                if let (Some(want), Some(give)) = (wants.last(), gives.last()) {
                    let count = self.params(give).len().min(self.params(want).len().max(1));
                    for i in 0..count {
                        if self.is_typed(give, i) {
                            self.infer(&self.param_type(want, i), &self.param_type(give, i), found, hops + 1);
                        }
                    }
                    self.infer(&self.returned(want), &self.returned(give), found, hops + 1);
                } else {
                    let makes = self.constructors(wanted);
                    if let (Some(make), Ty::Statics(class)) = (makes.last(), given) {
                        let args = self.own_params(*class).iter().map(|_| Ty::Unknown).collect();
                        self.infer(&self.returned(make), &named(*class, args), found, hops + 1);
                    }
                }
                self.infer_members(wanted, given, found, hops);
            }
        }
    }

    /// Whether a function writes the type of a parameter. @param sig: the function; @param index: the parameter.
    fn is_typed(&self, sig: &Sig, index: usize) -> bool {
        self.params(sig).get(index).is_some_and(|p| self.file(p.file).is_some_and(|f| f.ast.child(p.node, Field::Type).is_some()))
    }

    /// Whether a type may name a type parameter without a value, so that an argument can say something about it. @param ty: the type.
    fn is_wanting(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Param(_) => true,
            Ty::Named(_, types) | Ty::Union(types) | Ty::Inter(types) | Ty::Tuple(types) => types.iter().any(|t| self.is_wanting(t)),
            Ty::Fun(sigs) => sigs.iter().any(|sig| self.mentions(sig.at, &sig.env)),
            Ty::Object(at, env) | Ty::Mapped(at, env) | Ty::Later(at, env) => self.mentions(*at, env),
            _ => false,
        }
    }

    /// Whether the text of a type names a type parameter that has no value there. @param at: the type's node; @param env: the values around it.
    fn mentions(&self, at: At, env: &Env) -> bool {
        self.mentioned(at).iter().any(|key| value_of(env, *key).map_or(true, |value| self.is_wanting(value)))
    }

    /// The type parameters that the text of a type names; the type itself where a value or a body decides, which its text does not show. @param at: the type's node.
    fn mentioned(&self, at: At) -> Rc<[At]> {
        if let Some(known) = self.state.mentioned.borrow().get(&at) {
            return Rc::clone(known);
        }
        let mut keys: Vec<At> = Vec::new();
        if let Some(file) = self.file(at.file) {
            let ast = &file.ast;
            for node in at.node..ast.after(at.node) {
                let here = At { file: at.file, node };
                let key = match ast.kind(node) {
                    K::TypeIdentifier if ast.kind(ast.parent(node)) == K::InferType => Some(here),
                    K::TypeIdentifier => self.parameter_named(here),
                    K::ThisType => match self.this_of(here, &no_env()) {
                        Ty::Param(key) => Some(key),
                        _ => None,
                    },
                    K::TypeQuery | K::Object | K::StatementBlock => Some(at),
                    _ => None,
                };
                if let Some(key) = key.filter(|key| !keys.contains(key)) {
                    keys.push(key);
                }
            }
        }
        let keys: Rc<[At]> = keys.into();
        self.state.mentioned.borrow_mut().insert(at, Rc::clone(&keys));
        keys
    }

    /// The type parameter a name in a type stands for. @param name: the name's node.
    fn parameter_named(&self, name: At) -> Option<At> {
        let Look::Found(places) = self.entity(name, Space::Type) else { return None };
        places.iter().find_map(|place| {
            let Place::Name(ident) = place else { return None };
            let file = self.file(ident.file)?;
            match declaration_of(&file.ast, ident.node) {
                Decl::TypeParameter(node) => Some(At { file: ident.file, node }),
                Decl::Untyped => Some(*ident),
                _ => None,
            }
        })
    }

    /// Infer from each member two object types share. @param wanted: the declared type; @param given: the type it met; @param found: the values so far; @param hops: how deep this is.
    fn infer_members(&self, wanted: &Ty, given: &Ty, found: &mut Vec<(At, Ty)>, hops: usize) {
        if hops > 5 || !matches!(given, Ty::Named(..) | Ty::Object(..) | Ty::Inter(_)) {
            return;
        }
        let members: Vec<Rc<str>> = match wanted {
            Ty::Object(at, _) => self.body_names(*at).unwrap_or_default(),
            Ty::Named(decl, args) if decl.file != LIB && args.iter().any(is_open) => self.names_of(wanted).unwrap_or_default(),
            _ => return,
        };
        for name in members.iter().take(40) {
            if let Look::Found(places) = self.member(given, name) {
                self.infer(&self.member_type(wanted, name), &self.type_of_places(&places), found, hops + 2);
            }
        }
        let each = self.by_any_key(wanted);
        if self.is_wanting(&each) {
            match self.by_any_key(given) {
                Ty::Unknown => self.names_of(given).unwrap_or_default().iter().take(20).for_each(|name| self.infer(&each, &self.member_type(given, name), found, hops + 1)),
                known => self.infer(&each, &known, found, hops + 1),
            }
        }
    }

    /// Infer through a type that waits: both branches of a conditional type. @param at: its node; @param env: the values around it; @param given: the type it met; @param found: the values so far; @param hops: how deep this is.
    fn infer_later(&self, at: At, env: &Env, given: &Ty, found: &mut Vec<(At, Ty)>, hops: usize) {
        let ty = Ty::Later(at, Rc::clone(env));
        let ready = self.eval(at, env);
        if ready != ty {
            self.infer(&ready, given, found, hops + 1);
            return;
        }
        let Some(file) = self.file(at.file) else { return };
        if file.ast.kind(at.node) == K::ConditionalType {
            for field in [Field::Consequence, Field::Alternative] {
                if let Some(node) = file.ast.child(at.node, field) {
                    self.infer(&self.eval(At { file: at.file, node }, env), given, found, hops + 1);
                }
            }
        }
    }

    /// Infer `T` from `{ [K in keyof T]: … }` when the value type is `T[K]` or names it. @param at: the mapped type; @param env: the values around it; @param given: the type it met; @param found: the values so far; @param hops: how deep this is.
    fn infer_mapped(&self, at: At, env: &Env, given: &Ty, found: &mut Vec<(At, Ty)>, hops: usize) {
        match self.mapped_over(at, env) {
            Some(Ty::Param(key)) => found.push((key, given.clone())),
            Some(other) => self.infer(&other, given, found, hops + 1),
            None => {
                let value = self.mapped_value(at, env, None);
                if let Some(names) = self.names_of(given) {
                    for name in names.iter().take(20) {
                        self.infer(&value, &self.member_type(given, name), found, hops + 1);
                    }
                }
            }
        }
    }

    /// An instance type seen as one of its bases. @param ty: the type; @param base: the base's declaration; @param hops: how many bases were passed.
    fn as_base(&self, ty: &Ty, base: At, hops: usize) -> Option<Ty> {
        let Ty::Named(decl, args) = ty else { return None };
        if *decl == base {
            return Some(ty.clone());
        }
        if hops > 12 {
            return None;
        }
        let env = self.instance_env(*decl, args, None);
        self.bases(*decl, &env).iter().find_map(|b| self.as_base(b, base, hops + 1)).or_else(|| self.implemented(*decl, &env).iter().find_map(|b| self.as_base(b, base, hops + 1)))
    }

    /// Whether a type is declared to be another: the same class or interface, or one that extends it. @param ty: the type; @param other: the other.
    pub(super) fn is_a(&self, ty: &Ty, other: &Ty) -> bool {
        match (ty, other) {
            (Ty::Param(key), _) if ty != other => self.unfold(*key, false, || self.is_a(&self.constraint(*key), other)),
            (Ty::Named(..), Ty::Named(base, _)) => self.as_base(ty, *base, 0).is_some(),
            _ => ty == other,
        }
    }

    /// The interfaces a class says it implements. @param decl: the class; @param env: the values inside it.
    fn implemented(&self, decl: At, env: &Env) -> Vec<Ty> {
        let Some(file) = self.file(decl.file) else { return Vec::new() };
        let ast = &file.ast;
        let clause = ast.child_of(decl.node, K::ClassHeritage).and_then(|h| ast.child_of(h, K::ImplementsClause));
        clause.map_or_else(Vec::new, |clause| ast.children(clause).map(|node| self.force(&self.eval(At { file: decl.file, node }, env))).collect())
    }

    /// Whether a value of one type can stand where another is wanted. @param given: its type; @param wanted: the other.
    pub fn fits(&self, given: &Ty, wanted: &Ty) -> Fits {
        self.fits_in(given, wanted, 0)
    }

    /// Whether a value of one type can stand where another is wanted. @param given: its type; @param wanted: the other; @param hops: how deep this is.
    fn fits_in(&self, given: &Ty, wanted: &Ty, hops: usize) -> Fits {
        if given == wanted {
            return Fits::Yes;
        }
        if hops > 6 || !self.spend() {
            return Fits::Maybe;
        }
        // @param answers: whether each part fits.
        let all = |answers: &mut dyn Iterator<Item = Fits>| {
            let mut all = Fits::Yes;
            for answer in answers {
                match answer {
                    Fits::No => return Fits::No,
                    Fits::Maybe => all = Fits::Maybe,
                    Fits::Yes => {}
                }
            }
            all
        };
        match (given, wanted) {
            (Ty::Unknown | Ty::Outside | Ty::Param(_) | Ty::Nullish, _) | (_, Ty::Unknown | Ty::Outside) => Fits::Maybe,
            (_, Ty::Param(_)) => Fits::Yes,
            (Ty::Later(..), _) => self.opened(given, Fits::Maybe, |given| self.fits_in(given, wanted, hops + 1)),
            (_, Ty::Later(..)) => self.opened(wanted, Fits::Maybe, |wanted| self.fits_in(given, wanted, hops + 1)),
            (Ty::Union(types), _) => all(&mut types.iter().map(|t| self.fits_in(t, wanted, hops + 1))),
            (_, Ty::Union(types)) => {
                let mut any = Fits::No;
                for ty in types.iter() {
                    match self.fits_in(given, ty, hops + 1) {
                        Fits::Yes => return Fits::Yes,
                        Fits::Maybe => any = Fits::Maybe,
                        Fits::No => {}
                    }
                }
                any
            }
            (_, Ty::Inter(types)) => all(&mut types.iter().map(|t| self.fits_in(given, t, hops + 1))),
            (Ty::Inter(types), _) => {
                let answers: Vec<Fits> = types.iter().map(|t| self.fits_in(t, wanted, hops + 1)).collect();
                if answers.contains(&Fits::Yes) { Fits::Yes } else { Fits::Maybe }
            }
            (Ty::Lit(_), Ty::Str) => Fits::Yes,
            (Ty::Str, Ty::Lit(_)) => Fits::Maybe,
            (Ty::Enum(_), Ty::Num | Ty::Str) => Fits::Maybe,
            (Ty::Enum(a), Ty::Enum(b)) => if a.file == b.file { Fits::Maybe } else { Fits::No },
            (Ty::Tuple(a), Ty::Tuple(b)) => {
                if a.len() < b.len() {
                    return Fits::No;
                }
                all(&mut a.iter().zip(b.iter()).map(|(a, b)| self.fits_in(a, b, hops + 1)))
            }
            (Ty::Tuple(types), Ty::Named(..)) => self.fits_in(&self.array(union(types.iter().cloned())), wanted, hops + 1),
            (Ty::Str | Ty::Lit(_) | Ty::Num | Ty::Bool | Ty::BigInt | Ty::Symbol | Ty::Enum(_), _) => match wanted {
                Ty::Object(at, _) if self.body_names(*at).is_some_and(|n| n.is_empty()) => Fits::Yes,
                Ty::Named(..) if self.lib_named(wanted, &["Iterable", "ArrayLike"]) && matches!(given, Ty::Str | Ty::Lit(_)) => Fits::Yes,
                Ty::Named(..) if self.lib_named(wanted, &["Object", "String", "Number", "Boolean"]) => Fits::Maybe,
                _ => Fits::No,
            },
            (_, Ty::Str | Ty::Lit(_) | Ty::Num | Ty::Bool | Ty::BigInt | Ty::Symbol | Ty::Enum(_)) => Fits::No,
            (Ty::Named(a, _), Ty::Named(b, wants)) => {
                if let Some(Ty::Named(_, gives)) = self.as_base(given, *b, 0) {
                    let args = all(&mut gives.iter().zip(wants.iter()).map(|(g, w)| self.fits_in(g, w, hops + 2)));
                    return if args == Fits::No { Fits::No } else { Fits::Yes };
                }
                let lists = ["Array", "ReadonlyArray", "Iterable", "ArrayLike"];
                if self.lib_named(given, &["Array", "ReadonlyArray"]) && self.lib_named(wanted, &lists) || self.lib_named(wanted, &["Object"]) {
                    return Fits::Maybe;
                }
                if self.lib_named(given, &["Map", "Set", "ReadonlyMap", "ReadonlySet", "Generator", "IterableIterator"]) && self.lib_named(wanted, &["Iterable"]) {
                    return Fits::Maybe;
                }
                if a.file == LIB && b.file == LIB && !self.lib_named(wanted, &["PromiseLike", "ArrayLike"]) {
                    return Fits::No;
                }
                self.fits_members(given, wanted, hops)
            }
            (Ty::Fun(_) | Ty::Statics(_), Ty::Named(..) | Ty::Object(..) | Ty::Fun(_)) => {
                if self.lib_named(wanted, &["Function", "Object"]) {
                    return Fits::Yes;
                }
                let calls = self.signatures(wanted);
                if let Some(want) = calls.last() {
                    let gives = self.signatures(given);
                    if gives.is_empty() {
                        return Fits::No;
                    }
                    let most = self.params(want).len();
                    return if gives.iter().any(|g| self.arity(g).0 <= most) || self.arity(want).1 == usize::MAX { Fits::Yes } else { Fits::No };
                }
                if !self.constructors(wanted).is_empty() {
                    return if matches!(given, Ty::Statics(_)) { Fits::Yes } else { Fits::No };
                }
                self.fits_members(given, wanted, hops)
            }
            (Ty::Named(..) | Ty::Object(..), Ty::Fun(_)) => {
                if self.signatures(given).is_empty() && self.constructors(given).is_empty() { Fits::No } else { Fits::Yes }
            }
            (Ty::Named(..) | Ty::Object(..), Ty::Named(..) | Ty::Object(..)) => self.fits_members(given, wanted, hops),
            _ => Fits::Maybe,
        }
    }

    /// Whether a type has the members another one needs. @param given: the type; @param wanted: the other; @param hops: how deep this is.
    fn fits_members(&self, given: &Ty, wanted: &Ty, hops: usize) -> Fits {
        if self.lib_named(wanted, &["Array", "ReadonlyArray"]) && matches!(self.member(given, "length"), Look::Missing) {
            return Fits::No;
        }
        let Some(names) = self.names_of(wanted) else { return Fits::Maybe };
        if !self.signatures(wanted).is_empty() && self.signatures(given).is_empty() {
            return Fits::No;
        }
        let mut answer = Fits::Yes;
        for name in names.iter().take(60) {
            let Look::Found(wants) = self.member(wanted, name) else { continue };
            match self.member(given, name) {
                Look::Found(places) => {
                    if hops < 3 && self.is_plain(&wants) {
                        match self.fits_in(&self.type_of_places(&places), &self.type_of_places(&wants), hops + 2) {
                            Fits::No => return Fits::No,
                            Fits::Maybe => answer = Fits::Maybe,
                            Fits::Yes => {}
                        }
                    }
                }
                Look::Missing if !self.may_lack(&wants) => return Fits::No,
                Look::Missing => {}
                _ => answer = Fits::Maybe,
            }
        }
        answer
    }

    /// Whether a member's type is a plain property worth comparing, not a method. @param places: the member's declarations.
    fn is_plain(&self, places: &[Place]) -> bool {
        matches!(places.first(), Some(Place::Member(at, _)) if matches!(self.kind(*at), K::PropertySignature | K::Field | K::Pair))
    }

    /// Whether a member may be left out: `name?: …`. @param places: its declarations.
    fn may_lack(&self, places: &[Place]) -> bool {
        matches!(places.first(), Some(Place::Member(at, _)) if self.file(at.file).is_some_and(|f| f.ast.has(at.node, K::WordOptional)))
    }
}
