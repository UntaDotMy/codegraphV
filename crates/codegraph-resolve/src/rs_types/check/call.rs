//! Calls and what they name: paths as values, arguments, closures.

use super::super::items::Path;
use super::super::solve::Choice;
use super::*;

impl Checker {
    /// `f(a, b)`. A local that holds a function reaches that function. @param at: the call; @param kids: what is called, and the arguments; @param want: what is expected.
    pub(super) fn call(&mut self, at: At, kids: &[At], want: Option<T>) -> T {
        let callee = kids[0];
        let mut what = What::Value;
        let mut is_noted = true;
        let of = if self.kind(callee) == N::Path {
            let (ty, named) = self.path_value(callee);
            what = match (named, self.facts.types.get(self.facts.shallow(ty))) {
                (What::Value, Ty::Fn(id, args)) => if matches!(self.facts.index.def(self.facts.index.def(id).parent).kind, D::Trait | D::Impl) { What::Member(id, args) } else { What::Def(id) },
                _ => named,
            };
            ty
        } else {
            self.expr(callee, None)
        };
        let tree = self.tree(at);
        if tree.kind(callee.node) == N::Path {
            if let Some(seg) = tree.children(callee.node).filter(|c| tree.kind(*c) == N::Seg).last() {
                self.note(&tree, callee.node, tree.node(seg).tok, what);
                if Self::written_at(&tree, tree.node(seg).tok).is_none() {
                    is_noted = false;
                }
            }
        }
        let args = &kids[1..];
        if let What::Far(of, own, base) = what {
            let place = if is_noted { self.state.calls.pop().map(|(place, _)| place) } else { None };
            let takes: Vec<T> = args.iter().map(|arg| self.expr(*arg, None)).collect();
            let takes = self.facts.types.list(&takes);
            let gives = self.facts.open();
            if let Some(want) = want {
                self.same(gives, want);
            }
            let late = Late { place, of, own, base, takes, gives };
            let is_known = self.far_call(late).is_some();
            if !is_known {
                self.state.late.push(late);
            }
            let gives = self.facts.shallow(gives);
            if is_known && of == NO_DEF && matches!(self.facts.types.get(gives), Ty::Var(_)) {
                let from = self.facts.types.of(takes).to_vec();
                return self.facts.far_of(&from);
            }
            return gives;
        }
        let of = self.facts.resolved(of);
        let Some(list) = self.called(of) else {
            let far = self.steps(of).into_iter().find(|ty| matches!(self.facts.types.get(*ty), Ty::Far(..)));
            if let Some(of) = far {
                let tree = self.tree(callee);
                let typed: Vec<Id> = if tree.kind(callee.node) == N::Path { tree.children(callee.node).flat_map(|seg| tree.children(seg)).filter(|c| tree.kind(*c) == N::GenericArgs).collect() } else { Vec::new() };
                let typed: Vec<At> = typed.into_iter().flat_map(|list| self.kids(At { node: list, ..callee })).collect();
                let mut from: Vec<T> = typed.into_iter().map(|ty| self.written(ty)).collect();
                from.push(of);
                return self.given_to_far(&from, args);
            }
            args.iter().for_each(|arg| _ = self.expr(*arg, None));
            return UNKNOWN;
        };
        let all = self.facts.types.of(list).to_vec();
        let (gives, takes) = all.split_last().map_or((UNKNOWN, &[][..]), |(gives, takes)| (*gives, takes));
        self.arguments(args, takes, gives, want);
        self.facts.shallow(gives)
    }

    /// What a value that is called takes, and last what it gives. @param of: its type.
    fn called(&mut self, of: T) -> Option<L> {
        for ty in self.steps(of) {
            match self.facts.types.get(ty) {
                Ty::Fn(id, args) => return Some(self.facts.call_list(id, args)),
                Ty::FnPtr(list) => return Some(list),
                Ty::Closure(_, sig) => {
                    if let Ty::FnPtr(list) = self.facts.types.get(sig) {
                        return Some(list);
                    }
                }
                Ty::Param(_) | Ty::Proj(..) | Ty::Opaque(..) | Ty::Dyn(..) | Ty::Adt(..) => {
                    let lang = self.facts.lang;
                    for id in [lang.fn_, lang.fn_mut, lang.fn_once] {
                        let takes = self.facts.open();
                        let args = self.facts.types.list(&[ty, takes]);
                        let choice = if id == NO_DEF { Choice::No } else { self.facts.select(id, args) };
                        if !matches!(choice, Choice::Bound(_) | Choice::Impl(_)) {
                            continue;
                        }
                        self.facts.confirm(args, choice);
                        let gives = self.name_of(lang.fn_once, OUTPUT, &[ty, takes]);
                        let Ty::Tuple(list) = self.facts.types.get(self.facts.shallow(takes)) else { continue };
                        let mut all = self.facts.types.of(list).to_vec();
                        all.push(gives);
                        return Some(self.facts.types.list(&all));
                    }
                }
                Ty::Ref(..) => {}
                _ => return None,
            }
        }
        None
    }

    /// Goes through the arguments of a call: first those that say what the closures take. @param args: the arguments; @param takes: what is asked for; @param gives: what the call gives; @param want: what is expected of it.
    pub(super) fn arguments(&mut self, args: &[At], takes: &[T], gives: T, want: Option<T>) {
        let hints = want.map(|want| self.hints(takes, gives, want)).unwrap_or_default();
        for is_late in [false, true] {
            if is_late {
                if !args.iter().any(|arg| self.kind(*arg) == N::Closure) {
                    break;
                }
                self.facts.settle();
            }
            for (number, arg) in args.iter().enumerate() {
                if (self.kind(*arg) == N::Closure) != is_late {
                    continue;
                }
                let of = takes.get(number).copied();
                let hint = hints.get(number).copied().flatten().or(of);
                let got = self.expr(*arg, hint);
                if let Some(of) = of {
                    self.coerce(got, of);
                }
            }
        }
    }

    /// What the arguments should be so that the call gives what is expected. @param takes: what is asked for; @param gives: what the call gives; @param want: what is expected.
    fn hints(&mut self, takes: &[T], gives: T, want: T) -> Vec<Option<T>> {
        if matches!(self.facts.types.get(self.facts.shallow(want)), Ty::Var(_) | Ty::Unknown) || self.facts.types.flags(gives) & super::super::ty::HAS_VAR == 0 {
            return Vec::new();
        }
        let point = self.facts.point();
        let count = self.facts.vars.count();
        let mut out = Vec::new();
        if self.facts.same(gives, want) {
            for ty in takes {
                let ty = self.facts.deep(*ty);
                out.push(Some(ty).filter(|ty| !self.has_newer(*ty, count)));
            }
        }
        self.facts.back(point);
        out
    }

    /// Whether an open type that was made after a point is in a type. @param ty: the type; @param count: how many there were.
    fn has_newer(&mut self, ty: T, count: u32) -> bool {
        if self.facts.types.flags(ty) & super::super::ty::HAS_VAR == 0 {
            return false;
        }
        if let Ty::Var(var) = self.facts.types.get(ty) {
            return var >= count;
        }
        let mut parts = Vec::new();
        self.facts.types.map(ty, &mut |_, part| {
            parts.push(part);
            part
        });
        parts.into_iter().any(|part| self.has_newer(part, count))
    }

    /// `|a, b| c`. @param tree: the tree; @param at: the closure; @param want: what is expected.
    pub(super) fn closure(&mut self, tree: &Arc<Tree>, at: At, want: Option<T>) -> T {
        let node = tree.node(at.node);
        let is_async = (node.from..node.tok).any(|tok| tree.tokens.text(tok) == "async");
        let asked = want.and_then(|want| self.asked(want));
        let kids = self.kids(at);
        let (Some(params), Some(body)) = (kids.first(), kids.last()) else { return UNKNOWN };
        let params = self.kids(*params);
        let hints: &[T] = asked.as_ref().map_or(&[], |(takes, _)| takes);
        let mut takes = Vec::with_capacity(params.len());
        let mut patterns = Vec::with_capacity(params.len());
        for (number, param) in params.iter().enumerate() {
            let parts = self.kids(*param);
            let hint = hints.get(number).copied();
            let ty = match parts.get(1) {
                Some(ty) => {
                    let ty = self.written(*ty);
                    if let Some(hint) = hint {
                        self.same(ty, hint);
                    }
                    ty
                }
                None => match hint {
                    Some(hint) => self.taken_out(hint),
                    None => self.facts.open(),
                },
            };
            takes.push(ty);
            patterns.push(parts[0]);
        }
        let written = tree.child(at.node, N::Ret).and_then(|ret| tree.children(ret).next());
        let gives = match written {
            Some(ty) => self.written(At { node: ty, ..at }),
            None => asked.and_then(|(_, gives)| gives).filter(|_| !is_async).unwrap_or_else(|| self.facts.open()),
        };
        self.within(gives, |this| {
            for (pattern, ty) in patterns.iter().zip(&takes) {
                this.pattern(*pattern, *ty);
            }
            let got = this.expr(*body, Some(gives));
            this.join_into(got, gives);
            got
        });
        takes.push(if is_async { self.facts.types.add(Ty::Async(gives)) } else { gives });
        self.state.closures += 1;
        let list = self.facts.types.list(&takes);
        let sig = self.facts.types.add(Ty::FnPtr(list));
        self.facts.types.add(Ty::Closure(self.state.closures, sig))
    }

    /// What a closure should take and give so that it is what is expected. @param want: what is expected.
    fn asked(&mut self, want: T) -> Option<(Vec<T>, Option<T>)> {
        let want = self.facts.shallow(want);
        let bounds: Vec<Pred> = match self.facts.types.get(want) {
            Ty::FnPtr(list) => {
                let all = self.facts.types.of(list).to_vec();
                let (gives, takes) = all.split_last()?;
                return Some((takes.to_vec(), Some(*gives)));
            }
            Ty::Closure(_, sig) => return self.asked(sig),
            Ty::Far(..) => return Some((vec![want; MOST_PARAMS], None)),
            Ty::Dyn(..) | Ty::Opaque(..) => self.facts.bounds_of(want),
            Ty::Var(_) => {
                let goals: Vec<Pred> = self.facts.solving.goals.iter().filter_map(|goal| if let Goal::Pred(pred) = goal { Some(*pred) } else { None }).collect();
                goals.into_iter().filter(|(Pred::Is(_, args) | Pred::Eq(_, _, args, _))| self.facts.shallow(self.facts.types.at(*args, 0)) == want).collect()
            }
            _ => return None,
        };
        let lang = self.facts.lang;
        let (mut takes, mut gives) = (None, None);
        for pred in bounds {
            match pred {
                Pred::Is(id, args) => {
                    for (id, args) in self.facts.with_supers(id, args) {
                        if takes.is_none() && (id == lang.fn_ || id == lang.fn_mut || id == lang.fn_once) {
                            takes = Some(self.facts.types.at(args, 1));
                        }
                    }
                }
                Pred::Eq(id, own, args, ty) if id == lang.fn_once && own == OUTPUT => {
                    takes = takes.or(Some(self.facts.types.at(args, 1)));
                    gives = Some(ty);
                }
                Pred::Eq(..) => {}
            }
        }
        let takes = self.facts.norm(takes?);
        let gives = gives.map(|gives| self.facts.norm(gives));
        match self.facts.types.get(self.facts.shallow(takes)) {
            Ty::Tuple(list) => Some((self.facts.types.of(list).to_vec(), gives)),
            _ => None,
        }
    }

    /// The type of what a path names, and what that is. @param at: the path.
    pub(super) fn path_value(&mut self, at: At) -> (T, What) {
        let tree = self.tree(at);
        let segs: Vec<Id> = tree.children(at.node).filter(|c| tree.kind(*c) == N::Seg).collect();
        let Some(last) = segs.last().copied() else { return (UNKNOWN, What::Unknown) };
        let is_one = tree.children(at.node).count() == 1;
        if is_one {
            if let Some(ty) = self.local(&tree, tree.node(last).tok) {
                return (ty, What::Value);
            }
        }
        let own = name(tree.name(last));
        let place = self.place();
        let before = &segs[..segs.len() - 1];
        if let Some(qself) = tree.child(at.node, N::QSelf) {
            let of: Vec<Id> = tree.children(qself).collect();
            if let (Some(of_trait), true) = (of.get(1), before.is_empty()) {
                let base = self.written(At { node: of[0], ..at });
                return match self.facts.trait_ref(place, base, &tree, *of_trait) {
                    Some((id, args)) => self.of_trait(id, args, own, &tree, last),
                    None => (self.far(), What::Outside),
                };
            }
            let base = if before.is_empty() { self.facts.lower(place, &tree, of[0]) } else { self.facts.lower_segs(place, &tree, at.node, before, true) };
            let base = self.facts.norm(base);
            return self.of_type(base, own, &tree, last);
        }
        let path = self.facts.index.path_of(&tree, at.node);
        let owner = self.state.owner;
        if let (Start::Plain, Some(first)) = (path.start, path.names.first().copied()) {
            let is_self = first == super::super::sigs::SELF;
            let param = if is_self { None } else { self.facts.param(owner, first) };
            if is_self && path.names.len() == 1 {
                return match self.facts.self_type(owner).map(|ty| (ty, self.facts.types.get(ty))) {
                    Some((ty, Ty::Adt(id, args))) => {
                        let args = self.facts.types.of(args).to_vec();
                        let _ = ty;
                        (self.made_by(id, &args), What::Def(id))
                    }
                    _ => (UNKNOWN, What::Unknown),
                };
            }
            if param.is_some() && path.names.len() == 1 {
                return (self.facts.param_value(owner, first), What::Value);
            }
            if is_self || param.is_some() {
                let base = self.facts.lower_segs(place, &tree, at.node, before, true);
                let base = self.facts.norm(base);
                return self.of_type(base, own, &tree, last);
            }
        }
        match self.facts.index.resolve(self.state.scope, &path, Ns::Values) {
            None | Some((Target::Unknown, _)) => (UNKNOWN, What::Unknown),
            Some((Target::Outside(_), _)) => {
                let before = Path { start: path.start, names: path.names[..path.names.len().saturating_sub(1)].to_vec() };
                let of = match self.facts.index.resolve(self.state.scope, &before, Ns::Types) {
                    Some((Target::Outside(far), 0)) => self.facts.index.known_far(far),
                    _ => None,
                };
                if let Some(of) = of {
                    return (self.far(), What::Far(of, own, UNKNOWN));
                }
                let base = if before.names.is_empty() { UNKNOWN } else { self.facts.lower_segs(place, &tree, at.node, &segs[..segs.len() - 1], true) };
                let is_type = matches!(self.facts.types.get(base), Ty::Far(far, _) if far != 0);
                (self.far(), if is_type { What::Far(NO_DEF, own, base) } else { What::Outside })
            }
            Some((Target::Def(id), 0)) => self.item(id, &tree, &segs),
            Some((Target::Def(id), 1)) if self.facts.index.def(id).kind == D::Trait => {
                let subject = self.facts.open();
                let seg = before.last().map(|seg| (&tree, *seg));
                let args = self.facts.args(place, id, &[subject], seg, true);
                let args = self.facts.types.list(&args);
                self.of_trait(id, args, own, &tree, last)
            }
            Some((_, 0)) => (UNKNOWN, What::Unknown),
            Some(_) => {
                let base = self.facts.lower_segs(place, &tree, at.node, before, true);
                let base = self.facts.norm(base);
                self.of_type(base, own, &tree, last)
            }
        }
    }

    /// The type of an item as a value. The arguments of a variant may stand at the enum's name.
    /// @param id: the item; @param tree: the tree; @param segs: the names of the path that names it.
    fn item(&mut self, id: DefId, tree: &Arc<Tree>, segs: &[Id]) -> (T, What) {
        let def = *self.facts.index.def(id);
        let seg = segs.iter().rev().take(if def.kind == D::Variant { 2 } else { 1 }).find(|seg| tree.child(**seg, N::GenericArgs).is_some()).or(segs.last()).map(|seg| (tree, *seg));
        let place = self.place();
        match def.kind {
            D::Fn => {
                let args = self.facts.args(place, id, &[], seg, true);
                self.facts.ask_preds(id, &args);
                let args = self.facts.types.list(&args);
                (self.facts.types.add(Ty::Fn(id, args)), What::Def(id))
            }
            D::Variant | D::Struct | D::Union => {
                let of = if def.kind == D::Variant { def.parent } else { id };
                let args = self.facts.args(place, of, &[], seg, true);
                (self.made_by(id, &args), What::Def(id))
            }
            D::Const | D::Static => {
                (self.constant_of(id), What::Def(id))
            }
            _ => (UNKNOWN, What::Unknown),
        }
    }

    /// The type of a struct's or variant's name as a value: what makes it, or itself if it has nothing in it. @param id: the struct or variant; @param args: the arguments of its type.
    pub(super) fn made_by(&mut self, id: DefId, args: &[T]) -> T {
        let def = *self.facts.index.def(id);
        let has_fields = self.facts.index.tree(def.tree).child(def.node, N::TupleFields).is_some();
        if has_fields {
            let args = self.facts.types.list(args);
            return self.facts.types.add(Ty::Fn(id, args));
        }
        self.adt(if def.kind == D::Variant { def.parent } else { id }, args)
    }

    /// The type of a member of a trait or an `impl`. @param member: the member; @param args: the arguments of what it is in; @param tree: the tree; @param seg: its name there.
    fn member(&mut self, member: DefId, args: &[T], tree: &Arc<Tree>, seg: Id) -> (T, What) {
        if self.facts.index.def(member).kind != D::Fn {
            let ty = self.facts.constant(member);
            let ty = self.facts.types.subst(ty, args);
            return (self.facts.norm(ty), What::Def(member));
        }
        let args = self.facts.args(self.place(), member, args, Some((tree, seg)), true);
        self.facts.ask_preds(member, &args);
        let args = self.facts.types.list(&args);
        (self.facts.types.add(Ty::Fn(member, args)), What::Member(member, args))
    }

    /// Finds the `impl` that a call of a function of another crate's trait reaches; nothing if that is not known yet. @param late: the call.
    pub(super) fn far_call(&mut self, late: Late) -> Option<()> {
        let mut all = Vec::new();
        if late.of == NO_DEF {
            let index = Arc::clone(&self.facts.index);
            let given = self.facts.vars.deep_list(&mut self.facts.types, late.takes);
            let is_known = self.facts.types.of(given).iter().all(|ty| !matches!(self.facts.types.get(*ty), Ty::Unknown | Ty::Far(0, _)));
            for id in if is_known { self.traits_here(late.own) } else { Vec::new() } {
                index.impls_of(id, &mut |found| {
                    let is_it = found.head == Head::Outside && self.facts.header(found.def).ty == late.base;
                    all.extend(index.member(found.def, late.own, |kind| kind == D::Fn).filter(|_| is_it).map(|member| (found.def, member)));
                });
            }
        } else {
            self.facts.index.far_members(late.own, &mut |of, member| all.push((of, member)));
            all.retain(|(of, _)| self.facts.header(*of).of.is_some_and(|(id, _)| id == late.of));
        }
        let mut found = Vec::new();
        let gives = if let Ty::Var(var) = self.facts.types.get(self.facts.shallow(late.gives)) { Some(var) } else { None };
        for (_, member) in all {
            let point = self.facts.point();
            let is_it = self.is_far_call(member, &late);
            let has_self = self.facts.sig(member).has_self;
            let has_learnt = self.facts.vars.has_learnt(point.vars, gives.filter(|_| has_self));
            self.facts.back(point);
            if is_it {
                found.push((member, has_learnt));
            }
        }
        let what = match found.as_slice() {
            [] => What::Outside,
            [(member, false)] => {
                self.is_far_call(*member, &late);
                What::Def(*member)
            }
            _ => return None,
        };
        self.state.calls.extend(late.place.map(|place| (place, what)));
        Some(())
    }

    /// Whether a call can be one of a function; what follows from it is taken in. @param member: the function; @param late: the call.
    fn is_far_call(&mut self, member: DefId, late: &Late) -> bool {
        let count = self.facts.generics(member).count;
        let args = self.facts.open_list(count);
        let args = self.facts.types.list(&args);
        let list = self.facts.call_list(member, args);
        let all = self.facts.types.of(list).to_vec();
        let given = self.facts.types.of(late.takes).to_vec();
        let Some((gives, takes)) = all.split_last() else { return false };
        takes.len() == given.len() && given.iter().zip(takes).all(|(got, want)| self.coerce(*got, *want)) && self.same(*gives, late.gives)
    }

    /// `Trait::name`. @param id: the trait; @param args: the type and the trait's arguments; @param own: the name; @param tree: the tree; @param seg: the name there.
    fn of_trait(&mut self, id: DefId, args: L, own: Name, tree: &Arc<Tree>, seg: Id) -> (T, What) {
        for (id, args) in self.facts.with_supers(id, args) {
            if let Some(member) = self.facts.index.member(id, own, |kind| kind != D::Alias) {
                let args = self.facts.types.of(args).to_vec();
                return self.member(member, &args, tree, seg);
            }
        }
        if self.facts.index.is_far(id) {
            if let Choice::Impl(found) = self.facts.select(id, args) {
                if let Some(member) = self.facts.index.member(found, own, |kind| kind != D::Alias) {
                    let args = self.facts.confirm(args, Choice::Impl(found));
                    return self.member(member, &args, tree, seg);
                }
            }
            return (self.far(), What::Outside);
        }
        (UNKNOWN, What::Unknown)
    }

    /// `Type::name`. @param base: the type; @param own: the name; @param tree: the tree; @param seg: the name there.
    fn of_type(&mut self, base: T, own: Name, tree: &Arc<Tree>, seg: Id) -> (T, What) {
        let base = self.facts.resolved(base);
        let ty = self.facts.types.get(base);
        match ty {
            Ty::Unknown | Ty::Var(_) => return (UNKNOWN, What::Unknown),
            Ty::Adt(id, args) if self.facts.index.def(id).kind == D::Enum => {
                if let Some(variant) = self.facts.index.member(id, own, |kind| kind == D::Variant) {
                    let args = self.facts.types.of(args).to_vec();
                    return (self.made_by(variant, &args), What::Def(variant));
                }
            }
            _ => {}
        }
        let from = self.state.scope;
        for is_off in [false, true] {
            for (of, member) in self.members_of(base, own).iter() {
                let def = *self.facts.index.def(*member);
                if def.is_off != is_off || !self.facts.index.may_see(def.vis, from) {
                    continue;
                }
                let count = self.facts.generics(*of).count;
                let point = self.facts.point();
                let args = self.facts.open_list(count);
                if self.is_for(*of, &args, base) {
                    return self.member(*member, &args, tree, seg);
                }
                self.facts.back(point);
            }
        }
        let mut found = None;
        for (id, args) in self.bounds_with(base, own) {
            if let Some(member) = self.facts.index.member(id, own, |kind| kind != D::Alias) {
                let args = self.facts.types.of(args).to_vec();
                return self.member(member, &args, tree, seg);
            }
        }
        let is_itself = self.is_itself(base, own);
        for id in self.traits_here(own) {
            if is_itself && id == self.state.of_trait {
                continue;
            }
            let count = self.facts.generics(id).count;
            let mut args = vec![base];
            args.extend(self.facts.open_list(count - 1));
            let list = self.facts.types.list(&args);
            let Some(member) = self.facts.index.member(id, own, |kind| kind != D::Alias) else { continue };
            let is_off = self.facts.index.def(member).is_off;
            if self.facts.may_have(id, list) && (found.is_none() || !is_off) {
                found = Some((member, args));
                if !is_off {
                    break;
                }
            }
        }
        if found.is_none() {
            for (of, member) in self.far_here(own) {
                let count = self.facts.generics(of).count;
                let point = self.facts.point();
                let args = self.facts.open_list(count);
                if self.is_for(of, &args, base) {
                    return self.member(member, &args, tree, seg);
                }
                self.facts.back(point);
            }
        }
        match found {
            Some((member, args)) => self.member(member, &args, tree, seg),
            None if self.has_far_bound(base) => (self.far(), What::Outside),
            None if matches!(ty, Ty::Far(..)) => (self.far(), What::Outside),
            None => (UNKNOWN, What::Unknown),
        }
    }
}
