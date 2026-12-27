//! Which method a call on a value reaches.

use super::super::solve::Choice;
use super::*;

/// Where a method may come from.
#[derive(Clone, Copy, Debug)]
enum From {
    Impl(DefId),
    /// A bound on the type itself: the trait's arguments there.
    Bound(L),
    Trait(DefId),
}

/// A method that may be meant.
#[derive(Clone, Copy, Debug)]
struct Choosable {
    from: From,
    member: DefId,
}

/// How sure it is that a type has a method.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sure {
    Yes,
    /// Not all types are known yet.
    Open,
    /// It rests on what another crate has an `impl` for.
    Guess,
}

/// How a value is handed to a method.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum By {
    Value,
    Reference,
    Change,
}

impl Checker {
    /// `a.b(c)`. @param at: the call; @param kids: the value, maybe type arguments, and the arguments; @param want: what is expected.
    pub(super) fn method_call(&mut self, at: At, kids: &[At], want: Option<T>) -> T {
        let tree = self.tree(at);
        let tok = tree.node(at.node).tok;
        let own = name(tree.name(at.node));
        let value = self.expr(kids[0], None);
        let value = self.facts.resolved(value);
        let args: Vec<At> = kids[1..].iter().copied().filter(|kid| tree.kind(kid.node) != N::GenericArgs).collect();
        let found = self.find_method(value, own, args.len()).or_else(|| self.method_of_far(value, own, args.len()));
        let Some((choice, given)) = found else {
            let is_far = self.is_far(value);
            self.note(&tree, at.node, tok, if is_far { What::Outside } else { What::Unknown });
            if !is_far {
                args.iter().for_each(|arg| _ = self.expr(*arg, None));
                return UNKNOWN;
            }
            let typed = kids[1..].iter().copied().find(|kid| tree.kind(kid.node) == N::GenericArgs);
            let mut from: Vec<T> = typed.map_or_else(Vec::new, |list| self.kids(list)).into_iter().map(|ty| self.written(ty)).collect();
            from.push(value);
            return self.given_to_far(&from, &args);
        };
        let before = match choice.from {
            From::Impl(id) | From::Trait(id) => {
                let count = self.facts.generics(id).count;
                self.facts.open_list(count)
            }
            From::Bound(args) => self.facts.types.of(args).to_vec(),
        };
        let all = self.facts.args(self.place(), choice.member, &before, Some((&tree, at.node)), true);
        let sig = self.facts.sig(choice.member);
        let mut parts = self.facts.types.of(sig.takes).to_vec();
        parts.push(sig.gives);
        for part in &mut parts {
            let ty = self.facts.types.subst(*part, &all);
            *part = self.facts.norm(ty);
        }
        self.same(parts[0], given);
        self.facts.ask_preds(choice.member, &all);
        let list = self.facts.types.list(&all);
        self.note(&tree, at.node, tok, What::Member(choice.member, list));
        let gives = parts.pop().unwrap_or(UNKNOWN);
        self.arguments(&args, &parts[1..], gives, want);
        if matches!(choice.from, From::Trait(_)) && self.is_far(value) {
            let far = self.facts.far_of(&[value]);
            self.facts.same(gives, far);
        }
        self.facts.shallow(gives)
    }

    /// The method of a value that another crate made: the one of what it was made from, if that is one. @param value: its type; @param own: the name; @param count: how many arguments it is given.
    fn method_of_far(&mut self, value: T, own: Name, count: usize) -> Option<(Choosable, T)> {
        let far = self.steps(value).into_iter().find(|ty| matches!(self.facts.types.get(*ty), Ty::Far(0, _)))?;
        let Ty::Far(_, given) = self.facts.types.get(far) else { return None };
        let is_maybe = self.facts.types.of(given).first() != Some(&NEVER) && self.is_of_maybe(own);
        let mut from = if is_maybe { self.facts.types.of(given).to_vec() } else { self.made_from(far) };
        if is_maybe {
            from.retain(|ty| !matches!(self.facts.types.get(self.facts.shallow(*ty)), Ty::Far(..)));
        }
        let owner = self.state.owner;
        let pin = super::super::sigs::find(&self.facts.index, "core::pin::Pin");
        let found = [0, 1, 2].into_iter().flat_map(|round| from.iter().map(move |ty| (round, *ty))).find_map(|(round, ty)| {
            let mut value = ty;
            if round == 2 {
                let of = self.reference(ty, true);
                value = self.adt(pin, &[of]);
            }
            let found = self.find_method(value, own, count)?;
            let is_std = self.facts.index.is_std(found.0.member);
            let is_guess = is_std && matches!(found.0.from, From::Trait(_)) && matches!(self.facts.types.get(self.facts.shallow(ty)), Ty::Far(..));
            Some(found).filter(|(choice, _)| choice.member != owner && !self.is_of_everyone(*choice, ty) && (!is_maybe || is_std) && (round > 0 || !is_guess))
        });
        found.or_else(|| self.lent_method(own, count).filter(|_| !is_maybe).map(|choice| (choice, far)))
    }

    /// The method that the project's own traits give types of other crates, if just one of that name may be used here. @param own: the name; @param count: how many arguments it is given.
    fn lent_method(&mut self, own: Name, count: usize) -> Option<Choosable> {
        let index = Arc::clone(&self.facts.index);
        let mut found = None;
        for id in self.traits_here(own) {
            if index.is_std(id) {
                return None;
            }
            let member = index.member(id, own, |kind| kind == D::Fn)?;
            let mut all = Vec::new();
            index.impls_of(id, &mut |found| {
                if matches!(found.head, Head::Outside | Head::Any) {
                    all.push(found);
                }
            });
            let of = match all.as_slice() {
                [] => continue,
                [one] if one.head == Head::Outside => &one.def,
                _ => return None,
            };
            let own = index.member(*of, own, |kind| kind == D::Fn);
            let choice = own.map_or(Choosable { from: From::Trait(id), member }, |member| Choosable { from: From::Impl(*of), member });
            let sig = self.facts.sig(choice.member);
            if !sig.has_self || self.facts.types.of(sig.takes).len() != count + 1 || found.replace(choice).is_some() {
                return None;
            }
        }
        found
    }

    /// Whether options or results have a method of a name. Much of what another crate gives is one: `get::<T>().is_none()` asks the option and not the `T`. @param own: the name.
    fn is_of_maybe(&mut self, own: Name) -> bool {
        let lang = self.facts.lang;
        [lang.option, lang.result].into_iter().any(|maybe| {
            let args = vec![UNKNOWN; self.facts.generics(maybe).count as usize];
            let ty = self.adt(maybe, &args);
            !self.members_of(ty, own).is_empty()
        })
    }

    /// Whether a method is one of a trait that is not the project's and that a type of the project has: then what another crate made of it has its own just as well, as a task that is polled or a service around a service. @param choice: the method; @param ty: the type.
    fn is_of_everyone(&mut self, choice: Choosable, ty: T) -> bool {
        let ty = self.facts.shallow(ty);
        let is_own = matches!(self.facts.types.get(ty), Ty::Adt(of, _) if !self.facts.index.is_std(of));
        let of = match choice.from {
            From::Trait(id) => id,
            From::Impl(id) => self.facts.header(id).of.map_or(NO_DEF, |(id, _)| id),
            From::Bound(_) => NO_DEF,
        };
        is_own && of != NO_DEF && (self.facts.index.is_std(of) || self.facts.index.is_far(of))
    }

    /// What another crate's function makes of its arguments, and of the value it is called on. @param of: that value, or the function, after the types it is given in `<…>`; @param args: the arguments.
    pub(super) fn given_to_far(&mut self, of: &[T], args: &[At]) -> T {
        let mut from = of.to_vec();
        for is_late in [false, true] {
            for arg in args.iter().filter(|arg| (self.kind(**arg) == N::Closure) == is_late).copied().collect::<Vec<_>>() {
                let hint = if is_late { Some(self.facts.far_of(&from)) } else { None };
                let got = self.expr(arg, hint);
                from.push(got);
            }
        }
        self.facts.far_of(&from)
    }

    /// Whether a value, or what it points to, is of a crate that is not here. @param ty: its type.
    fn is_far(&mut self, ty: T) -> bool {
        self.steps(ty).into_iter().any(|ty| matches!(self.facts.types.get(ty), Ty::Far(..)) || self.has_far_bound(ty))
    }

    /// Whether a type is one that has a trait of another crate, of which not everything is known. @param ty: the type.
    pub(super) fn has_far_bound(&mut self, ty: T) -> bool {
        let ty = self.facts.shallow(ty);
        let kind = self.facts.types.get(ty);
        if !matches!(kind, Ty::Param(_) | Ty::Proj(..) | Ty::Opaque(..) | Ty::Dyn(..)) {
            return false;
        }
        if matches!(kind, Ty::Proj(id, ..) if self.facts.index.is_far(id)) {
            return true;
        }
        let mut all = self.facts.bounds_of(ty);
        all.extend(self.facts.solving.env.iter().copied());
        all.into_iter().any(|pred| matches!(pred, Pred::Is(id, args) if self.facts.types.at(args, 0) == ty && self.facts.index.is_far(id)))
    }

    /// Functions and constants of a name in the `impl` blocks of other crates' traits that may be used here, each with its block. @param own: the name.
    pub(super) fn far_here(&mut self, own: Name) -> Vec<(DefId, DefId)> {
        let mut all = Vec::new();
        self.facts.index.far_members(own, &mut |of, member| all.push((of, member)));
        if !all.is_empty() {
            let known = self.traits_at_hand();
            all.retain(|(of, _)| self.facts.header(*of).of.is_some_and(|(id, _)| known.contains(&id) || id == self.state.of_trait));
        }
        all
    }

    /// The method that a name means for a value, and the type the value has when it is handed over; nothing where two bounds each give another one. @param value: its type; @param own: the name; @param count: how many arguments it is given.
    fn find_method(&mut self, value: T, own: Name, count: usize) -> Option<(Choosable, T)> {
        if value == UNKNOWN || matches!(self.facts.types.get(value), Ty::Var(_)) && !is_number(&self.facts, value) {
            return None;
        }
        let mut steps = self.steps(value);
        steps.retain(|ty| !matches!(self.facts.types.get(*ty), Ty::Far(0, _)));
        let from = self.state.scope;
        let mut inherent = Vec::new();
        for ty in &steps {
            for (of, member) in self.members_of(*ty, own).iter() {
                let def = self.facts.index.def(*member);
                if def.kind == D::Fn && self.facts.index.may_see(def.vis, from) {
                    inherent.push(Choosable { from: From::Impl(*of), member: *member });
                }
            }
            for (id, args) in self.bounds_with(*ty, own) {
                let member = self.facts.index.member(id, own, |kind| kind == D::Fn);
                inherent.extend(member.map(|member| Choosable { from: From::Bound(args), member }));
            }
        }
        let traits = self.traits_here(own).into_iter();
        let mut members: Vec<Choosable> = traits.filter_map(|id| Some(Choosable { from: From::Trait(id), member: self.facts.index.member(id, own, |kind| kind == D::Fn)? })).collect();
        for (of, member) in self.far_here(own) {
            members.push(Choosable { from: From::Impl(of), member });
        }
        for list in [&mut inherent, &mut members] {
            list.retain(|choice| {
                let sig = self.facts.sig(choice.member);
                sig.has_self && self.facts.types.of(sig.takes).len() == count + 1
            });
        }
        let mut guess = None;
        for is_off in [false, true] {
            for ty in &steps {
                let is_itself = self.is_itself(*ty, own);
                for by in [By::Value, By::Reference, By::Change] {
                    let given = match by {
                        By::Value => *ty,
                        _ => self.reference(*ty, by == By::Change),
                    };
                    for list in [&inherent, &members] {
                        let mut found: Option<(Choosable, Sure)> = None;
                        for choice in list {
                            if self.facts.index.def(choice.member).is_off != is_off || is_itself && matches!(choice.from, From::Trait(id) if id == self.state.of_trait) {
                                continue;
                            }
                            if let Some(is_sure) = self.is_method(*choice, given) {
                                if is_sure == Sure::Guess {
                                    guess = guess.filter(|(old, _): &(Choosable, T)| self.facts.index.is_std(old.member) || !self.facts.index.is_std(choice.member)).or(Some((*choice, given)));
                                } else if let (Some((Choosable { from: From::Bound(_), member }, Sure::Yes)), From::Bound(_), Sure::Yes) = (found, choice.from, is_sure) {
                                    if member != choice.member {
                                        return None;
                                    }
                                } else if found.is_none_or(|(_, was_sure)| is_sure == Sure::Yes && was_sure != Sure::Yes) {
                                    found = Some((*choice, is_sure));
                                }
                            }
                        }
                        if let Some((choice, _)) = found {
                            return Some((choice, given));
                        }
                    }
                }
            }
            if guess.is_some() {
                return guess;
            }
        }
        None
    }

    /// Whether a method of a name on a type is the one whose code this is: then a type of another crate has one itself that comes first. @param ty: the type; @param own: the name.
    pub(super) fn is_itself(&mut self, ty: T, own: Name) -> bool {
        let owner = *self.facts.index.def(self.state.owner);
        if !matches!(self.facts.types.get(ty), Ty::Far(..)) || owner.name != own || owner.parent == NO_DEF || self.facts.index.def(owner.parent).kind != D::Impl {
            return false;
        }
        let of = self.facts.header(owner.parent).ty;
        self.facts.norm(of) == ty
    }

    /// Whether a method can be called with a value; if so, whether that is sure. A type parameter, or a reference to one, has the traits its bounds name: what another crate may have an `impl` for is no reason there. Where a reference is asked for and none is given, or the other way round, no trial is needed.
    /// @param choice: the method; @param given: the value's type as it is handed over.
    fn is_method(&mut self, choice: Choosable, given: T) -> Option<Sure> {
        let sig = self.facts.sig(choice.member);
        let of = self.facts.types.at(sig.takes, 0);
        let (asked, got) = (self.facts.types.get(of), self.facts.types.get(given));
        let is_plain = match (asked, got) {
            (Ty::Ref(_, a), Ty::Ref(_, b)) => a == b,
            (Ty::Ref(..), Ty::Var(_)) => true,
            (Ty::Ref(..), _) => false,
            (Ty::Adt(a, _), Ty::Adt(b, _)) => a == b,
            (Ty::Adt(..), Ty::Ref(..)) => false,
            _ => true,
        };
        if !is_plain {
            return None;
        }
        let point = self.facts.point();
        let out = match choice.from {
            From::Impl(id) => {
                let count = self.facts.generics(id).count;
                let args = self.facts.open_list(count);
                let of = self.facts.types.subst(of, &args);
                let of = self.facts.norm(of);
                (self.facts.same(of, given) && self.holds_all(id, &args)).then_some(Sure::Yes)
            }
            From::Bound(args) => {
                let args = self.facts.types.of(args).to_vec();
                let of = self.facts.types.subst(of, &args);
                let of = self.facts.norm(of);
                self.facts.same(of, given).then_some(Sure::Yes)
            }
            From::Trait(id) => {
                let count = self.facts.generics(id).count;
                let args = self.facts.open_list(count);
                let of = self.facts.types.subst(of, &args);
                let of = self.facts.norm(of);
                let is_same = self.facts.same(of, given);
                let this = self.facts.shallow(args[0]);
                let is_known = !matches!(self.facts.types.get(this), Ty::Unknown | Ty::Var(_)) || is_number(&self.facts, this);
                let mut whose = this;
                while let Ty::Ref(of, _) = self.facts.types.get(whose) {
                    whose = self.facts.shallow(of);
                }
                let is_of_param = matches!(self.facts.types.get(whose), Ty::Param(_));
                if is_same && is_known {
                    let list = self.facts.types.list(&args);
                    match self.facts.select(id, list) {
                        Choice::Unknown if self.facts.index.is_std(id) && matches!(self.facts.types.get(this), Ty::Far(far, _) if far != 0) => Some(Sure::Guess),
                        Choice::No | Choice::Unknown => None,
                        Choice::Open => Some(Sure::Open),
                        Choice::Impl(found) if self.facts.is_guess(found, list) => (!is_of_param).then_some(Sure::Guess),
                        _ => Some(Sure::Yes),
                    }
                } else {
                    None
                }
            }
        };
        self.facts.back(point);
        out
    }

    /// Whether an `impl` is for a type; what its arguments are is taken in. @param id: the `impl`; @param args: its arguments; @param ty: the type.
    pub(super) fn is_for(&mut self, id: DefId, args: &[T], ty: T) -> bool {
        let of = self.facts.header(id).ty;
        let of = self.facts.types.subst(of, args);
        let of = self.facts.norm(of);
        self.facts.same(of, ty) && self.holds_all(id, args)
    }

    /// Whether nothing that an `impl` asks for is sure not to hold. @param id: the `impl`; @param args: its arguments.
    fn holds_all(&mut self, id: DefId, args: &[T]) -> bool {
        let preds = self.facts.preds(id);
        preds.iter().all(|pred| match self.facts.subst_pred(*pred, args) {
            Pred::Is(id, args) => {
                let this = self.facts.shallow(self.facts.types.at(args, 0));
                matches!(self.facts.types.get(this), Ty::Var(_)) || self.facts.may_have(id, args)
            }
            Pred::Eq(..) => true,
        })
    }

    /// The members of a name in the `impl` blocks of a type itself. @param ty: the type; @param own: the name.
    pub(super) fn members_of(&mut self, ty: T, own: Name) -> Members {
        let head = match self.facts.types.get(self.facts.shallow(ty)) {
            Ty::Var(_) if is_number(&self.facts, ty) => {
                let is_int = matches!(self.facts.types.get(self.facts.shallow(ty)), Ty::Var(var) if self.facts.vars.kind(var) == Kind::Int);
                Head::Prim(if is_int { Prim::I32 } else { Prim::F64 })
            }
            Ty::Var(_) | Ty::Unknown | Ty::Far(..) | Ty::Param(_) | Ty::Proj(..) | Ty::Opaque(..) => return Members::default(),
            _ => self.facts.head(ty),
        };
        if let Some(known) = self.members.get(&(head, own)) {
            return Arc::clone(known);
        }
        let mut out = Vec::new();
        let index = Arc::clone(&self.facts.index);
        index.impls_for(head, &mut |of| {
            let own = index.members(of).iter().filter(|(n, member)| *n == own && index.def(*member).kind != D::Alias);
            out.extend(own.map(|(_, member)| (of, *member)));
        });
        let out = Arc::new(out);
        self.members.insert((head, own), Arc::clone(&out));
        out
    }

    /// The traits with a member of a name that a bound gives a type: of a parameter, of `dyn Trait`, `impl Trait` and `T::Item`. @param ty: the type; @param own: the name.
    pub(super) fn bounds_with(&mut self, ty: T, own: Name) -> Vec<(DefId, L)> {
        let ty = self.facts.shallow(ty);
        let kind = self.facts.types.get(ty);
        if !matches!(kind, Ty::Param(_) | Ty::Proj(..) | Ty::Opaque(..) | Ty::Dyn(..)) {
            return Vec::new();
        }
        let mut all: Vec<Pred> = Vec::new();
        if !matches!(kind, Ty::Dyn(..)) {
            all.extend(self.facts.solving.env.iter().copied());
        }
        all.extend(self.facts.bounds_of(ty));
        let mut out = Vec::new();
        for pred in all {
            let Pred::Is(id, args) = pred else { continue };
            let is_it = self.facts.types.at(args, 0) == ty && self.facts.index.member(id, own, |kind| kind != D::Alias).is_some();
            if is_it && !out.contains(&(id, args)) {
                out.push((id, args));
            }
        }
        out
    }

    /// The traits that may be used here without naming them.
    fn traits_at_hand(&mut self) -> Arc<Set<DefId>> {
        let scope = self.state.scope;
        if let Some(known) = self.in_scope.get(&scope) {
            return Arc::clone(known);
        }
        let known = Arc::new(self.facts.index.traits_in(scope));
        self.in_scope.insert(scope, Arc::clone(&known));
        known
    }

    /// The traits with a member of a name that may be used here without naming them. @param own: the name.
    pub(super) fn traits_here(&mut self, own: Name) -> Vec<DefId> {
        let known = self.traits_at_hand();
        let own_trait = self.state.of_trait;
        let mut out = Vec::new();
        self.facts.index.traits_with(own, &mut |id| {
            if known.contains(&id) || id == own_trait {
                out.push(id);
            }
        });
        out
    }
}
