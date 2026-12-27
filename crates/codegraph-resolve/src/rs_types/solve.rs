//! Finds which `impl`, bound or rule of the language gives a type a trait, and what the trait's own types are for it.

use super::items::{name, DefId, Head, Index, Map, Name, Prim, D, Set};
use super::sigs::{Facts, Pred, OUTPUT};
use super::ty::{is_int, Kind, Mark, Ty, HAS_MADE, HAS_PARAM, HAS_PROJ, HAS_UNKNOWN, HAS_VAR, L, T, UNKNOWN};
use std::sync::Arc;

/// How deep the conditions of conditions are looked at.
const DEEPEST: u32 = 24;
/// Open types from here on stand in questions that were looked at before.
const NUMBERED: u32 = 1 << 31;
/// How often the open questions are gone through again.
const ROUNDS: u32 = 16;
/// How many types are kept that a far value was made from.
pub const FAR_LIMIT: usize = 8;

/// What is to be found out once more is known.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Goal {
    Pred(Pred),
    /// Two types are the same, of which one is a trait's.
    Same(T, T),
}

/// Why a type has a trait.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Choice {
    Impl(DefId),
    /// A bound says so: the trait's arguments there.
    Bound(L),
    /// The language itself, or a `derive`.
    Own,
    /// It can be called: what it takes, and last what it gives.
    Call(L),
    /// It has not.
    No,
    /// Not known yet.
    Open,
    /// The type is not known at all.
    Unknown,
}

/// What a name of a trait's is.
enum Found {
    Is(T),
    Later,
    /// It stays what it is: `T::Item` for any `T`.
    Itself,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    Yes,
    Maybe,
    /// It rests on what another crate has an `impl` for, and nothing here says that it has.
    Guess,
    No,
}

/// A point to go back to.
#[derive(Clone, Copy)]
pub struct Point {
    pub vars: Mark,
    goals: usize,
    done: usize,
}

/// The questions of the function at hand.
#[derive(Default)]
pub struct Solving {
    /// The index that the lists below are made from.
    whole: Option<Arc<Index>>,
    impls: Map<(DefId, Head), Arc<Vec<DefId>>>,
    chosen: Map<(DefId, L), Choice>,
    /// The same for the function at hand, with open types numbered as they come.
    looked: Map<(DefId, L), Choice>,
    /// How often a look ended because the same was being asked, or too much.
    cuts: usize,
    /// What the function's own bounds say.
    pub env: Vec<Pred>,
    pub goals: Vec<Goal>,
    /// The questions that nothing more follows from, as they were when they were done with.
    done: Vec<Goal>,
    is_done: Set<Goal>,
    /// Those that are being looked at.
    asked: Vec<(DefId, L)>,
    depth: u32,
    /// How much was known, and how much was open, when nothing more could be found out.
    seen: (usize, usize),
}

impl Facts {
    /// Turns to another index. @param index: the project's, or one that stands on it for the items in a function's block. @param is_whole: whether it is the project's.
    pub fn turn_to(&mut self, index: &Arc<Index>, is_whole: bool) {
        self.index = Arc::clone(index);
        self.solving.looked.clear();
        if is_whole {
            self.solving.whole = Some(Arc::clone(index));
        }
    }

    pub fn point(&self) -> Point {
        Point { vars: self.vars.mark(), goals: self.solving.goals.len(), done: self.solving.done.len() }
    }

    /// Forgets what was found out since. @param point: since when.
    pub fn back(&mut self, point: Point) {
        self.vars.back(point.vars);
        self.solving.goals.truncate(point.goals);
        for goal in self.solving.done.drain(point.done..) {
            self.solving.is_done.remove(&goal);
        }
    }

    /// Makes two types the same if they can be. @param a: one; @param b: the other.
    pub fn same(&mut self, a: T, b: T) -> bool {
        let mut later = Vec::new();
        let is_same = self.vars.unify(&self.types, a, b, &mut later);
        self.solving.goals.extend(later.into_iter().map(|(a, b)| Goal::Same(a, b)));
        is_same
    }

    /// @param a: several types; @param b: as many.
    pub fn same_lists(&mut self, a: L, b: L) -> bool {
        let mut later = Vec::new();
        let is_same = self.vars.unify_lists(&self.types, a, b, &mut later);
        self.solving.goals.extend(later.into_iter().map(|(a, b)| Goal::Same(a, b)));
        is_same
    }

    /// Whether two types could be the same; nothing changes. @param a: one; @param b: the other.
    pub fn could_be(&mut self, a: T, b: T) -> bool {
        let point = self.point();
        let could = self.same(a, b);
        self.back(point);
        could
    }

    /// @param ty: a type.
    pub fn shallow(&self, ty: T) -> T {
        self.vars.shallow(&self.types, ty)
    }

    /// @param ty: a type.
    pub fn deep(&mut self, ty: T) -> T {
        self.vars.deep(&mut self.types, ty)
    }

    /// What a type is, with the open questions looked at if it is not known yet. @param ty: the type.
    pub fn resolved(&mut self, ty: T) -> T {
        let known = self.shallow(ty);
        if !matches!(self.types.get(known), Ty::Var(_)) {
            return known;
        }
        self.settle();
        let known = self.shallow(known);
        match self.types.get(known) {
            Ty::Var(var) => self.vars.hint(var).unwrap_or(known),
            _ => known,
        }
    }

    /// Takes in the bounds of the function whose block comes next. A bound that is worked out is kept so only where nothing in it is still open: that would belong to this look and not to the function's code.
    /// @param owner: the function or constant.
    pub fn take_bounds(&mut self, owner: DefId) {
        self.solving.env.clear();
        let mut out: Vec<Pred> = self.preds(owner).to_vec();
        let mut at = 0;
        while at < out.len() && out.len() < 512 {
            if let Pred::Is(id, args) = out[at] {
                let given = self.types.of(args).to_vec();
                let of_self = self.preds(id);
                for pred in of_self.iter() {
                    let new = self.subst_pred(*pred, &given);
                    if !out.contains(&new) {
                        out.push(new);
                    }
                }
            }
            at += 1;
        }
        self.solving.env.clone_from(&out);
        for (at, pred) in out.into_iter().enumerate() {
            let (id, own, args, ty) = match pred {
                Pred::Is(id, args) => (id, None, self.norm_list(args), UNKNOWN),
                Pred::Eq(id, own, args, ty) => (id, Some(own), self.norm_list(args), self.norm(ty)),
            };
            if (self.types.list_flags(args) | self.types.flags(ty)) & HAS_VAR == 0 {
                self.solving.env[at] = own.map_or(Pred::Is(id, args), |own| Pred::Eq(id, own, args, ty));
            }
        }
        self.solving.goals.clear();
        self.solving.looked.clear();
        self.solving.done.clear();
        self.solving.is_done.clear();
        self.vars.clear();
    }

    /// @param pred: what holds for an item; @param args: the item's arguments.
    pub fn subst_pred(&mut self, pred: Pred, args: &[T]) -> Pred {
        match pred {
            Pred::Is(id, list) => Pred::Is(id, self.types.subst_list(list, args)),
            Pred::Eq(id, name, list, ty) => Pred::Eq(id, name, self.types.subst_list(list, args), self.types.subst(ty, args)),
        }
    }

    /// Has what an item asks for looked at later, as far as something is open in it. @param id: the item; @param args: its arguments.
    pub fn ask_preds(&mut self, id: DefId, args: &[T]) {
        let args: Vec<T> = args.iter().map(|ty| self.deep(*ty)).collect();
        for pred in self.preds(id).iter() {
            let pred = self.subst_pred(*pred, &args);
            let flags = match pred {
                Pred::Is(_, args) => self.types.list_flags(args),
                Pred::Eq(_, _, args, ty) => self.types.list_flags(args) | self.types.flags(ty),
            };
            if flags & HAS_VAR != 0 {
                self.solving.goals.push(Goal::Pred(pred));
            }
        }
    }

    /// What an `impl` can be for, as far as one look at a type tells. @param ty: the type.
    pub fn head(&self, ty: T) -> Head {
        match self.types.get(self.shallow(ty)) {
            Ty::Adt(id, _) => Head::Adt(id),
            Ty::Prim(prim) => Head::Prim(prim),
            Ty::Ref(..) => Head::Ref,
            Ty::Ptr(..) => Head::Ptr,
            Ty::Tuple(list) => Head::Tuple(self.types.of(list).len() as u32),
            Ty::Slice(_) => Head::Slice,
            Ty::Array(..) => Head::Array,
            Ty::Dyn(id, _) => Head::Dyn(id),
            Ty::FnPtr(_) => Head::Fn,
            Ty::Never => Head::Never,
            Ty::Far(..) => Head::Outside,
            _ => Head::Any,
        }
    }

    /// The `impl` blocks of a trait that may be for a type. @param id: the trait; @param head: the type at first look.
    fn impls(&mut self, id: DefId, head: Head) -> Arc<Vec<DefId>> {
        let whole = self.solving.whole.clone().unwrap_or_else(|| Arc::clone(&self.index));
        // @param index: where to look; @param first: the first declaration that counts; @param out: gets them.
        let look = |index: &Index, first: DefId, out: &mut Vec<DefId>| {
            index.impls_of(id, &mut |found| {
                if found.def >= first && (found.head == head || found.head == Head::Any) {
                    out.push(found.def);
                }
            });
        };
        let known = match self.solving.impls.get(&(id, head)) {
            Some(known) => Arc::clone(known),
            None => {
                let mut out = Vec::new();
                look(&whole, 0, &mut out);
                let out = Arc::new(out);
                self.solving.impls.insert((id, head), Arc::clone(&out));
                out
            }
        };
        if Arc::ptr_eq(&whole, &self.index) {
            return known;
        }
        let mut own = Vec::new();
        look(&self.index, whole.next_def(), &mut own);
        if own.is_empty() {
            return known;
        }
        own.extend(known.iter());
        Arc::new(own)
    }

    /// Whether a trait has an `impl` that may be for a type, at first look. @param id: the trait; @param ty: the type.
    pub fn has_impl(&mut self, id: DefId, ty: T) -> bool {
        let head = self.head(ty);
        !self.impls(id, head).is_empty()
    }

    /// Why a type has a trait. For a type or a trait of another crate a missing `impl` says nothing: there may be one that is not known.
    /// @param id: the trait; @param args: the type and the trait's arguments.
    pub fn select(&mut self, id: DefId, args: L) -> Choice {
        let args = self.vars.deep_list(&mut self.types, args);
        let is_fixed = self.types.list_flags(args) & (HAS_VAR | HAS_PARAM | HAS_PROJ | HAS_UNKNOWN) == 0;
        if is_fixed {
            if let Some(known) = self.solving.chosen.get(&(id, args)) {
                return *known;
            }
        }
        let numbered = if is_fixed { args } else { self.numbered(args) };
        if let Some(known) = self.solving.looked.get(&(id, numbered)) {
            return *known;
        }
        if self.solving.depth > DEEPEST || self.solving.asked.contains(&(id, args)) {
            self.solving.cuts += 1;
            return Choice::Open;
        }
        self.solving.asked.push((id, args));
        self.solving.depth += 1;
        let cuts = self.solving.cuts;
        let choice = self.choose(id, args);
        self.solving.depth -= 1;
        self.solving.asked.pop();
        let is_open = matches!(choice, Choice::Bound(list) | Choice::Call(list) if self.types.list_flags(list) & HAS_VAR != 0);
        if cuts == self.solving.cuts && !is_open {
            self.solving.looked.insert((id, numbered), choice);
        }
        let is_whole = self.solving.whole.as_ref().is_some_and(|whole| Arc::ptr_eq(whole, &self.index));
        if is_fixed && is_whole && self.solving.depth == 0 {
            self.solving.chosen.insert((id, args), choice);
        }
        choice
    }

    /// Types with what is open in them numbered as it comes, so that the same question is known again. @param args: the types, with all that is known put in.
    fn numbered(&mut self, args: L) -> L {
        /// Numbers what is open in one type. @param vars: what is known of the open ones; @param types: the types; @param ty: the type; @param seen: the open ones met so far.
        fn put(vars: &super::ty::Vars, types: &mut super::ty::Types, ty: T, seen: &mut Vec<u32>) -> T {
            if types.flags(ty) & HAS_VAR == 0 {
                return ty;
            }
            let Ty::Var(var) = types.get(ty) else { return types.map(ty, &mut |types, part| put(vars, types, part, seen)) };
            let at = seen.iter().position(|known| *known == var).unwrap_or_else(|| {
                seen.push(var);
                seen.len() - 1
            });
            types.add(Ty::Var(NUMBERED + at as u32 * 3 + vars.kind(var) as u32))
        }
        let mut seen = Vec::new();
        let all: Vec<T> = self.types.of(args).to_vec();
        let all: Vec<T> = all.into_iter().map(|ty| put(&self.vars, &mut self.types, ty, &mut seen)).collect();
        self.types.list(&all)
    }

    /// The bound among some that fits. @param bounds: the bounds; @param id: the trait; @param args: the type and the trait's arguments; @returns the arguments there, or whether several fit.
    fn bound_among(&mut self, bounds: &[Pred], id: DefId, args: L) -> Result<Option<L>, ()> {
        let mut found = None;
        for pred in bounds {
            let Pred::Is(of, there) = pred else { continue };
            if *of != id {
                continue;
            }
            if *there == args {
                return Ok(Some(args));
            }
            let point = self.point();
            let is_fit = self.same_lists(*there, args);
            self.back(point);
            if is_fit {
                if found.is_some_and(|found| found != *there) {
                    return Err(());
                }
                found = Some(*there);
            }
        }
        Ok(found)
    }

    /// What is said of a type itself: of `dyn Trait`, `impl Trait` and `T::Item`. @param ty: the type.
    pub fn bounds_of(&mut self, ty: T) -> Vec<Pred> {
        let mut out = Vec::new();
        match self.types.get(ty) {
            Ty::Dyn(id, list) => {
                let mut args = vec![ty];
                let mut binds = Vec::new();
                for part in self.types.of(list) {
                    match self.types.get(*part) {
                        Ty::Bind(name, of) => binds.push((name, of)),
                        _ => args.push(*part),
                    }
                }
                let args = self.types.list(&args);
                out.push(Pred::Is(id, args));
                for (name, of) in binds {
                    out.extend(self.trait_with(id, args, name).map(|(id, args)| Pred::Eq(id, name, args, of)));
                }
            }
            Ty::Opaque(id, node, args) => {
                let given = self.types.of(args).to_vec();
                let own = self.opaque_bounds(id, node);
                out.extend(own.iter().map(|pred| self.subst_pred(*pred, &given)));
            }
            Ty::Proj(id, name, args) => {
                let given = self.types.of(args).to_vec();
                let own = self.assoc_bounds(id, name);
                out.extend(own.iter().map(|pred| self.subst_pred(*pred, &given)));
            }
            _ => return out,
        }
        let mut at = 0;
        while at < out.len() && out.len() < 128 {
            if let Pred::Is(id, args) = out[at] {
                let given = self.types.of(args).to_vec();
                for pred in self.preds(id).iter() {
                    let new = self.subst_pred(*pred, &given);
                    if !out.contains(&new) {
                        out.push(new);
                    }
                }
            }
            at += 1;
        }
        for pred in &mut out {
            *pred = match *pred {
                Pred::Is(id, args) => Pred::Is(id, self.norm_args(args)),
                Pred::Eq(id, name, args, ty) => Pred::Eq(id, name, self.norm_args(args), self.norm(ty)),
            };
        }
        out
    }

    /// Normalises the arguments of a trait but not the type that has it. @param args: them.
    fn norm_args(&mut self, args: L) -> L {
        if self.types.list_flags(args) & HAS_PROJ == 0 {
            return args;
        }
        let mut all = self.types.of(args).to_vec();
        for ty in all.iter_mut().skip(1) {
            *ty = self.norm(*ty);
        }
        self.types.list(&all)
    }

    /// @param id: the trait; @param args: the type and the trait's arguments, with all that is known put in.
    fn choose(&mut self, id: DefId, args: L) -> Choice {
        let this = self.types.at(args, 0);
        let ty = self.types.get(this);
        if ty == Ty::Unknown {
            return Choice::Unknown;
        }
        let kind = if let Ty::Var(var) = ty { Some(self.vars.kind(var)) } else { None };
        if !self.solving.env.is_empty() && kind != Some(Kind::Any) {
            let env = std::mem::take(&mut self.solving.env);
            let found = self.bound_among(&env, id, args);
            self.solving.env = env;
            match found {
                Ok(Some(there)) => return Choice::Bound(there),
                Err(()) => return Choice::Open,
                Ok(None) => {}
            }
        }
        if self.lang.automatic.contains(&id) {
            return Choice::Own;
        }
        let is_call = id == self.lang.fn_ || id == self.lang.fn_mut || id == self.lang.fn_once;
        match ty {
            Ty::Var(_) if kind == Some(Kind::Any) => return Choice::Open,
            Ty::Dyn(..) | Ty::Opaque(..) | Ty::Proj(..) => {
                let bounds = self.bounds_of(this);
                match self.bound_among(&bounds, id, args) {
                    Ok(Some(there)) => return Choice::Bound(there),
                    Err(()) => return Choice::Open,
                    Ok(None) => {}
                }
            }
            Ty::Closure(_, sig) if is_call => {
                if let Ty::FnPtr(list) = self.types.get(sig) {
                    return Choice::Call(list);
                }
            }
            Ty::FnPtr(list) if is_call => return Choice::Call(list),
            Ty::Fn(def, list) if is_call => return Choice::Call(self.call_list(def, list)),
            Ty::Async(_) if id == self.lang.future => return Choice::Own,
            Ty::Tuple(_) | Ty::Array(..) | Ty::Closure(..) | Ty::Fn(..) | Ty::FnPtr(_) | Ty::Never if id == self.lang.clone || id == self.lang.copy => return Choice::Own,
            Ty::Adt(def, _) => {
                let derives = self.index.derives(def);
                if !derives.is_empty() && derives.contains(&self.index.def(id).name) && self.is_with_itself(args) {
                    return Choice::Own;
                }
            }
            _ => {}
        }
        match self.among_impls(id, args, kind) {
            Choice::No if matches!(ty, Ty::Far(..)) || self.index.is_far(id) => Choice::Unknown,
            choice => choice,
        }
    }

    /// Whether the arguments of a trait may be the type itself, which is what `derive` makes them. @param args: the type and the trait's arguments.
    fn is_with_itself(&mut self, args: L) -> bool {
        let all = self.types.of(args).to_vec();
        let point = self.point();
        let is_same = all.iter().skip(1).all(|arg| self.same(all[0], *arg));
        self.back(point);
        is_same
    }

    /// What a function or a maker takes and gives, as one list. @param def: it; @param args: its arguments.
    pub fn call_list(&mut self, def: DefId, args: L) -> L {
        let sig = self.sig(def);
        let given = self.types.of(args).to_vec();
        let mut parts = self.types.of(sig.takes).to_vec();
        parts.push(sig.gives);
        for part in &mut parts {
            let ty = self.types.subst(*part, &given);
            *part = self.norm(ty);
        }
        self.types.list(&parts)
    }

    /// The one `impl` that fits; where several do, one that needs nothing more to hold, unless an argument is not known, because then any of them seems to, and else one that is not for every type. @param id: the trait; @param args: the type and the trait's arguments; @param kind: which number the type is, if that is all that is known.
    fn among_impls(&mut self, id: DefId, args: L, kind: Option<Kind>) -> Choice {
        let this = self.types.at(args, 0);
        let mut fits: Vec<(DefId, Holds)> = Vec::new();
        let heads: Vec<Head> = match kind {
            Some(Kind::Int) => INTS.iter().map(|p| Head::Prim(*p)).collect(),
            Some(_) => vec![Head::Prim(Prim::F32), Head::Prim(Prim::F64)],
            None => vec![self.head(this)],
        };
        let has_open = self.types.list_flags(args) & HAS_VAR != 0;
        let mut has_on = false;
        for head in heads {
            for found in self.impls(id, head).iter() {
                if fits.iter().any(|(known, _)| known == found) {
                    continue;
                }
                let is_off = self.index.def(*found).is_off;
                if is_off && has_on {
                    continue;
                }
                let holds = self.fits(*found, args);
                if holds == Holds::No {
                    continue;
                }
                if !is_off && !has_on {
                    has_on = true;
                    fits.clear();
                }
                fits.push((*found, holds));
                if has_open && fits.len() > 1 {
                    return Choice::Open;
                }
            }
        }
        match fits.as_slice() {
            [] => Choice::No,
            [(one, _)] => Choice::Impl(*one),
            _ => {
                let sure: Vec<DefId> = fits.iter().filter(|(_, holds)| *holds == Holds::Yes).map(|(id, _)| *id).collect();
                if let ([one], 0) = (sure.as_slice(), self.types.list_flags(args) & (HAS_UNKNOWN | HAS_MADE)) {
                    return Choice::Impl(*one);
                }
                let closest = fits.iter().map(|(id, _)| *id).find(|id| !matches!(self.header(*id).ty, of if matches!(self.types.get(of), Ty::Param(_))));
                Choice::Impl(closest.unwrap_or(fits[0].0))
            }
        }
    }

    /// Whether an `impl` is for a type. @param id: the `impl`; @param args: the type and the trait's arguments.
    fn fits(&mut self, id: DefId, args: L) -> Holds {
        let Some((_, of)) = self.header(id).of else { return Holds::No };
        let point = self.point();
        let count = self.generics(id).count;
        let own = self.open_list(count);
        let of = self.types.subst_list(of, &own);
        let of = self.norm_list(of);
        let is_known = self.types.flags(self.types.at(of, 0)) & HAS_UNKNOWN == 0;
        let mut holds = if is_known && self.same_lists(of, args) { Holds::Yes } else { Holds::No };
        if holds == Holds::Yes {
            let preds = self.preds(id);
            for pred in preds.iter() {
                let pred = self.subst_pred(*pred, &own);
                match self.holds(pred) {
                    Holds::No => {
                        holds = Holds::No;
                        break;
                    }
                    Holds::Guess => holds = Holds::Guess,
                    Holds::Maybe if holds == Holds::Yes => holds = Holds::Maybe,
                    Holds::Maybe | Holds::Yes => {}
                }
            }
        }
        self.back(point);
        holds
    }

    /// @param pred: what may hold.
    fn holds(&mut self, pred: Pred) -> Holds {
        match pred {
            Pred::Is(id, args) => {
                let args = self.norm_list(args);
                match self.select(id, args) {
                    Choice::No => Holds::No,
                    Choice::Unknown => Holds::Guess,
                    Choice::Open => Holds::Maybe,
                    choice => {
                        self.confirm(args, choice);
                        Holds::Yes
                    }
                }
            }
            Pred::Eq(id, name, args, ty) => {
                let args = self.norm_list(args);
                let ty = self.norm(ty);
                match self.find_name(id, name, args) {
                    Found::Is(found) => {
                        if self.same(found, ty) { Holds::Yes } else { Holds::No }
                    }
                    Found::Later | Found::Itself => Holds::Maybe,
                }
            }
        }
    }

    /// Whether an `impl` that was chosen rests on what another crate has an `impl` for. @param id: the `impl`; @param args: the type and the trait's arguments.
    pub fn is_guess(&mut self, id: DefId, args: L) -> bool {
        let args = self.vars.deep_list(&mut self.types, args);
        self.fits(id, args) == Holds::Guess
    }

    /// Whether a type may have a trait, or whether it is sure that it has not. @param id: the trait; @param args: the type and the trait's arguments.
    pub fn may_have(&mut self, id: DefId, args: L) -> bool {
        let point = self.point();
        let args = self.norm_list(args);
        let may = self.select(id, args) != Choice::No;
        self.back(point);
        may
    }

    /// Takes in what follows from a choice. @param args: the type and the trait's arguments; @param choice: why it has the trait; @returns the arguments of the `impl`.
    pub fn confirm(&mut self, args: L, choice: Choice) -> Vec<T> {
        match choice {
            Choice::Impl(id) => {
                let count = self.generics(id).count;
                let own = self.open_list(count);
                if let Some((_, of)) = self.header(id).of {
                    let of = self.types.subst_list(of, &own);
                    let of = self.norm_list(of);
                    self.same_lists(of, args);
                }
                self.ask_preds(id, &own);
                own
            }
            Choice::Bound(there) => {
                self.same_lists(there, args);
                Vec::new()
            }
            Choice::Call(list) => {
                let takes = self.types.of(list).to_vec();
                let takes = self.types.tuple(&takes[..takes.len().saturating_sub(1)]);
                let asked = self.types.at(args, 1);
                self.same(asked, takes);
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// What `<T as Trait>::Name` is. @param id: the trait; @param own: the name; @param args: `T`, the trait's arguments and those of the name itself.
    fn find_name(&mut self, id: DefId, own: Name, args: L) -> Found {
        let args = self.vars.deep_list(&mut self.types, args);
        let this = self.types.at(args, 0);
        if this == UNKNOWN {
            return Found::Is(UNKNOWN);
        }
        let env = std::mem::take(&mut self.solving.env);
        let said = self.said(&env, id, own, args);
        self.solving.env = env;
        if let Some(ty) = said {
            return Found::Is(ty);
        }
        let count = self.generics(id).count as usize;
        let all = self.types.of(args).to_vec();
        let of_trait = self.types.list(&all[..count.min(all.len())]);
        let choice = self.select(id, of_trait);
        match choice {
            Choice::Open => Found::Later,
            Choice::Unknown => Found::Is(self.far_of(&[this])),
            Choice::No => match self.types.get(this) {
                Ty::Param(_) | Ty::Proj(..) => Found::Itself,
                _ => Found::Is(UNKNOWN),
            },
            Choice::Bound(_) => {
                self.confirm(of_trait, choice);
                let bounds = self.bounds_of(this);
                match self.said(&bounds, id, own, args) {
                    Some(ty) => Found::Is(ty),
                    None if matches!(self.types.get(this), Ty::Dyn(..)) => Found::Is(UNKNOWN),
                    None => Found::Itself,
                }
            }
            Choice::Own => match self.types.get(this) {
                Ty::Async(of) => Found::Is(of),
                _ => Found::Is(UNKNOWN),
            },
            Choice::Call(list) => {
                self.confirm(of_trait, choice);
                let gives = self.types.of(list).last().copied().unwrap_or(UNKNOWN);
                Found::Is(if own == OUTPUT { gives } else { UNKNOWN })
            }
            Choice::Impl(found) => {
                let mut given = self.confirm(of_trait, choice);
                let (from, member) = match self.index.member(found, own, |kind| kind == D::Alias) {
                    Some(member) => (found, member),
                    None => match self.index.member(id, own, |kind| kind == D::Alias) {
                        Some(member) => (id, member),
                        None => return Found::Is(UNKNOWN),
                    },
                };
                if from == id {
                    given = all[..count.min(all.len())].to_vec();
                }
                given.extend(all.iter().skip(count));
                let of = self.alias(member).unwrap_or(UNKNOWN);
                let of = self.types.subst(of, &given);
                Found::Is(self.norm(of))
            }
        }
    }

    /// Something that a crate that is not here makes of values: what they are may still tell what it is. @param from: their types.
    pub fn far_of(&mut self, from: &[T]) -> T {
        let mut out: Vec<T> = Vec::new();
        let mut left: Vec<T> = from.iter().rev().copied().collect();
        while let Some(ty) = left.pop() {
            let ty = self.shallow(ty);
            match self.types.get(ty) {
                Ty::Far(0, all) => left.extend(self.types.of(all).iter().rev()),
                Ty::Ref(of, _) => left.push(of),
                Ty::Closure(_, of) => left.push(of),
                Ty::FnPtr(all) => left.extend(self.types.of(all).last()),
                Ty::Unknown | Ty::Var(_) | Ty::Never | Ty::Prim(_) => {}
                _ if out.contains(&ty) || out.len() == FAR_LIMIT => {}
                _ => out.push(ty),
            }
        }
        let all = self.types.list(&out);
        self.types.add(Ty::Far(0, all))
    }

    /// What bounds say that a name of a trait's is. @param bounds: the bounds; @param id: the trait; @param own: the name; @param args: the type and the trait's arguments.
    fn said(&mut self, bounds: &[Pred], id: DefId, own: Name, args: L) -> Option<T> {
        let mut found = None;
        for pred in bounds {
            let Pred::Eq(of, name, there, ty) = pred else { continue };
            if *of != id || *name != own {
                continue;
            }
            if *there == args {
                return Some(*ty);
            }
            let point = self.point();
            let is_fit = self.same_lists(*there, args);
            self.back(point);
            if is_fit && found.is_none() {
                found = Some((*there, *ty));
            }
        }
        let (there, ty) = found.filter(|_| !matches!(self.types.get(self.types.at(args, 0)), Ty::Var(_)))?;
        self.same_lists(there, args);
        Some(ty)
    }

    /// Puts in what the names of traits are. @param ty: a type.
    pub fn norm(&mut self, ty: T) -> T {
        if self.types.flags(ty) & HAS_PROJ == 0 {
            return ty;
        }
        if self.solving.depth > DEEPEST * 4 {
            return UNKNOWN;
        }
        self.solving.depth += 1;
        let out = self.norm_deep(ty);
        self.solving.depth -= 1;
        out
    }

    /// @param ty: a type with a name of a trait's in it.
    fn norm_deep(&mut self, ty: T) -> T {
        if let Ty::Proj(id, own, args) = self.types.get(ty) {
            let args = self.norm_list(args);
            return match self.find_name(id, own, args) {
                Found::Is(found) => found,
                Found::Later => {
                    let open = self.open();
                    self.solving.goals.push(Goal::Pred(Pred::Eq(id, own, args, open)));
                    open
                }
                Found::Itself => self.types.add(Ty::Proj(id, own, args)),
            };
        }
        let mut parts = Vec::new();
        self.types.map(ty, &mut |_, part| {
            parts.push(part);
            part
        });
        let mut parts = parts.into_iter().map(|part| self.norm(part)).collect::<Vec<_>>().into_iter();
        self.types.map(ty, &mut |_, part| parts.next().unwrap_or(part))
    }

    /// @param list: several types.
    pub fn norm_list(&mut self, list: L) -> L {
        if self.types.list_flags(list) & HAS_PROJ == 0 {
            return list;
        }
        let all: Vec<T> = self.types.of(list).to_vec();
        let all: Vec<T> = all.into_iter().map(|ty| self.norm(ty)).collect();
        self.types.list(&all)
    }

    /// Looks at the open questions until nothing more is found out.
    pub fn settle(&mut self) {
        for _ in 0..ROUNDS {
            let now = (self.vars.changes(), self.solving.goals.len());
            if now == self.solving.seen {
                return;
            }
            let goals = std::mem::take(&mut self.solving.goals);
            let mut left = Vec::with_capacity(goals.len());
            let mut waiting = Set::default();
            let mut has_moved = false;
            for goal in goals {
                let goal = self.goal_now(goal);
                if self.solving.is_done.contains(&goal) || waiting.contains(&goal) {
                    continue;
                }
                if self.reach(goal) {
                    has_moved = true;
                    if self.solving.is_done.insert(goal) {
                        self.solving.done.push(goal);
                    }
                } else {
                    waiting.insert(goal);
                    left.push(goal);
                }
            }
            left.append(&mut self.solving.goals);
            self.solving.goals = left;
            if !has_moved {
                self.solving.seen = (self.vars.changes(), self.solving.goals.len());
                return;
            }
        }
    }

    /// A question with all that is known put in. @param goal: the question.
    fn goal_now(&mut self, goal: Goal) -> Goal {
        match goal {
            Goal::Pred(Pred::Is(id, args)) => Goal::Pred(Pred::Is(id, self.vars.deep_list(&mut self.types, args))),
            Goal::Pred(Pred::Eq(id, own, args, ty)) => Goal::Pred(Pred::Eq(id, own, self.vars.deep_list(&mut self.types, args), self.deep(ty))),
            Goal::Same(a, b) => Goal::Same(self.deep(a), self.deep(b)),
        }
    }

    /// Tries one open question; whether it is done with. @param goal: the question.
    fn reach(&mut self, goal: Goal) -> bool {
        // @param facts: what is known; @param args: the type that is asked about, and more.
        let is_open = |facts: &Facts, args: L| matches!(facts.types.get(facts.shallow(facts.types.at(args, 0))), Ty::Var(var) if facts.vars.kind(var) == Kind::Any);
        match goal {
            Goal::Pred(Pred::Is(id, args)) => {
                let args = self.norm_list(args);
                if is_open(self, args) {
                    return false;
                }
                match self.select(id, args) {
                    Choice::Open => false,
                    choice => {
                        self.confirm(args, choice);
                        true
                    }
                }
            }
            Goal::Pred(Pred::Eq(id, own, args, ty)) => {
                let args = self.norm_list(args);
                if is_open(self, args) {
                    return false;
                }
                match self.find_name(id, own, args) {
                    Found::Later => false,
                    Found::Is(found) => {
                        let ty = self.norm(ty);
                        self.same(found, ty);
                        true
                    }
                    Found::Itself => {
                        let found = self.types.add(Ty::Proj(id, own, args));
                        let ty = self.norm(ty);
                        if self.types.flags(found) & HAS_VAR == 0 || matches!(self.types.get(self.shallow(ty)), Ty::Var(_)) {
                            self.same(found, ty);
                        }
                        true
                    }
                }
            }
            Goal::Same(a, b) => {
                let (a, b) = (self.deep(a), self.deep(b));
                let count = self.solving.goals.len();
                let (c, d) = (self.norm(a), self.norm(b));
                let is_stuck = (c, d) == (a, b) || self.solving.goals.len() > count;
                if is_stuck && self.types.flags(c) & HAS_VAR != 0 {
                    self.solving.goals.truncate(count);
                    return false;
                }
                self.same(c, d);
                true
            }
        }
    }
}

const INTS: [Prim; 12] = [Prim::I32, Prim::U8, Prim::U16, Prim::U32, Prim::U64, Prim::U128, Prim::Usize, Prim::I8, Prim::I16, Prim::I64, Prim::I128, Prim::Isize];

/// Whether a type is a number that the language itself counts with. @param facts: the types; @param ty: the type.
pub fn is_number(facts: &Facts, ty: T) -> bool {
    match facts.types.get(facts.shallow(ty)) {
        Ty::Prim(prim) => is_int(prim) || matches!(prim, Prim::F16 | Prim::F32 | Prim::F64 | Prim::F128),
        Ty::Var(var) => facts.vars.kind(var) != Kind::Any,
        _ => false,
    }
}

/// The name of a trait's function that is called when a value is called.
pub const CALL: Name = name("call");
