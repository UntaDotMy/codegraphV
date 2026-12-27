//! The types of Rust, each kept once, and the unknown ones that an expression leaves open until more is known.

use super::items::{DefId, Map, Name, Prim};
use std::collections::HashMap;

/// A type, by its number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct T(pub u32);

/// Several types after one another, by their number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct L(pub u32);

/// What a type is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ty {
    /// It could not be found out.
    Unknown,
    Never,
    Prim(Prim),
    Adt(DefId, L),
    /// A type of a crate that is not here, by its name.
    Far(Name, L),
    Tuple(L),
    Slice(T),
    /// The second is its length.
    Array(T, T),
    /// Whether it may be changed.
    Ref(T, bool),
    Ptr(T, bool),
    /// A function, or what makes a struct or a variant.
    Fn(DefId, L),
    /// The parameters, and last what it gives.
    FnPtr(L),
    /// Its number and its [`Ty::FnPtr`].
    Closure(u32, T),
    /// What `async` code gives once it is awaited.
    Async(T),
    /// A trait, its arguments without the type itself, and then a [`Ty::Bind`] for each of its names that is told.
    Dyn(DefId, L),
    Bind(Name, T),
    /// A parameter of the item at hand, counted from the outermost.
    Param(u32),
    /// `impl Trait` that a function gives: the function, which one, and the function's arguments.
    Opaque(DefId, u32, L),
    /// `<A as Trait<B, C>>::Name`: the trait, the name, and `A, B, C`.
    Proj(DefId, Name, L),
    /// One that is still open.
    Var(u32),
    /// A number among the arguments of a type.
    Num(u64),
}

/// Has an open type in it.
pub const HAS_VAR: u8 = 1;
/// Has a parameter in it.
pub const HAS_PARAM: u8 = 2;
/// Has a [`Ty::Proj`] in it.
pub const HAS_PROJ: u8 = 4;
/// Has something unknown in it.
pub const HAS_UNKNOWN: u8 = 8;
/// Has something in it that another crate made: it is only known of what.
pub const HAS_MADE: u8 = 16;

pub const UNKNOWN: T = T(0);
pub const NEVER: T = T(1);
pub const UNIT: T = T(2);
pub const BOOL: T = T(3);
pub const CHAR: T = T(4);
pub const STR: T = T(5);
pub const USIZE: T = T(6);
pub const EMPTY: L = L(0);

/// All types.
pub struct Types {
    all: Vec<(Ty, u8)>,
    ids: Map<Ty, T>,
    items: Vec<T>,
    lists: Vec<(u32, u32, u8)>,
    list_ids: HashMap<Box<[T]>, L, std::hash::BuildHasherDefault<super::items::Plain>>,
}

impl Default for Types {
    fn default() -> Types {
        let mut types = Types { all: Vec::new(), ids: Map::default(), items: Vec::new(), lists: Vec::new(), list_ids: HashMap::default() };
        types.list(&[]);
        for ty in [Ty::Unknown, Ty::Never, Ty::Tuple(EMPTY), Ty::Prim(Prim::Bool), Ty::Prim(Prim::Char), Ty::Prim(Prim::Str), Ty::Prim(Prim::Usize)] {
            types.add(ty);
        }
        types
    }
}

impl Types {
    /// @param ty: a type.
    pub fn add(&mut self, ty: Ty) -> T {
        if let Some(id) = self.ids.get(&ty) {
            return *id;
        }
        let flags = match ty {
            Ty::Unknown => HAS_UNKNOWN,
            Ty::Never | Ty::Prim(_) | Ty::Num(_) => 0,
            Ty::Far(0, args) => self.list_flags(args) | HAS_MADE,
            Ty::Adt(_, args) | Ty::Far(_, args) | Ty::Tuple(args) | Ty::Fn(_, args) | Ty::FnPtr(args) | Ty::Dyn(_, args) | Ty::Opaque(_, _, args) => self.list_flags(args),
            Ty::Slice(a) | Ty::Ref(a, _) | Ty::Ptr(a, _) | Ty::Closure(_, a) | Ty::Async(a) | Ty::Bind(_, a) => self.flags(a),
            Ty::Array(a, b) => self.flags(a) | self.flags(b),
            Ty::Param(_) => HAS_PARAM,
            Ty::Proj(_, _, args) => self.list_flags(args) | HAS_PROJ,
            Ty::Var(_) => HAS_VAR,
        };
        let id = T(self.all.len() as u32);
        self.all.push((ty, flags));
        self.ids.insert(ty, id);
        id
    }

    /// @param id: a type.
    pub fn get(&self, id: T) -> Ty {
        self.all[id.0 as usize].0
    }

    /// @param id: a type.
    pub fn flags(&self, id: T) -> u8 {
        self.all[id.0 as usize].1
    }

    /// @param id: several types.
    pub fn list_flags(&self, id: L) -> u8 {
        self.lists[id.0 as usize].2
    }

    /// @param types: types after one another.
    pub fn list(&mut self, types: &[T]) -> L {
        if let Some(id) = self.list_ids.get(types) {
            return *id;
        }
        let id = L(self.lists.len() as u32);
        let flags = types.iter().fold(0, |flags, t| flags | self.flags(*t));
        self.lists.push((self.items.len() as u32, types.len() as u32, flags));
        self.items.extend_from_slice(types);
        self.list_ids.insert(types.into(), id);
        id
    }

    /// @param id: several types.
    pub fn of(&self, id: L) -> &[T] {
        let (start, len, _) = self.lists[id.0 as usize];
        &self.items[start as usize..(start + len) as usize]
    }

    /// @param id: several types; @param at: which one.
    pub fn at(&self, id: L, at: usize) -> T {
        self.of(id).get(at).copied().unwrap_or(UNKNOWN)
    }

    /// How many types there are.
    pub fn count(&self) -> usize {
        self.all.len()
    }

    /// The type of a tuple. @param types: those of its parts.
    pub fn tuple(&mut self, types: &[T]) -> T {
        let list = self.list(types);
        self.add(Ty::Tuple(list))
    }

    /// Makes a type anew from its parts. @param id: the type; @param each: what comes in the place of a part.
    pub fn map(&mut self, id: T, each: &mut dyn FnMut(&mut Types, T) -> T) -> T {
        let ty = self.get(id);
        let new = match ty {
            Ty::Unknown | Ty::Never | Ty::Prim(_) | Ty::Num(_) | Ty::Param(_) | Ty::Var(_) => return id,
            Ty::Adt(def, args) => Ty::Adt(def, self.map_list(args, each)),
            Ty::Far(name, args) => Ty::Far(name, self.map_list(args, each)),
            Ty::Tuple(args) => Ty::Tuple(self.map_list(args, each)),
            Ty::Slice(a) => Ty::Slice(each(self, a)),
            Ty::Array(a, b) => Ty::Array(each(self, a), each(self, b)),
            Ty::Ref(a, is_mut) => Ty::Ref(each(self, a), is_mut),
            Ty::Ptr(a, is_mut) => Ty::Ptr(each(self, a), is_mut),
            Ty::Fn(def, args) => Ty::Fn(def, self.map_list(args, each)),
            Ty::FnPtr(args) => Ty::FnPtr(self.map_list(args, each)),
            Ty::Closure(number, a) => Ty::Closure(number, each(self, a)),
            Ty::Async(a) => Ty::Async(each(self, a)),
            Ty::Dyn(def, args) => Ty::Dyn(def, self.map_list(args, each)),
            Ty::Bind(name, a) => Ty::Bind(name, each(self, a)),
            Ty::Opaque(def, at, args) => Ty::Opaque(def, at, self.map_list(args, each)),
            Ty::Proj(def, name, args) => Ty::Proj(def, name, self.map_list(args, each)),
        };
        if new == ty { id } else { self.add(new) }
    }

    /// @param id: several types; @param each: what comes in the place of one.
    pub fn map_list(&mut self, id: L, each: &mut dyn FnMut(&mut Types, T) -> T) -> L {
        let mut out: Vec<T> = self.of(id).to_vec();
        let mut is_same = true;
        for t in &mut out {
            let new = each(self, *t);
            is_same &= new == *t;
            *t = new;
        }
        if is_same { id } else { self.list(&out) }
    }

    /// Puts arguments in the place of parameters. @param id: a type; @param args: the arguments.
    pub fn subst(&mut self, id: T, args: &[T]) -> T {
        if self.flags(id) & HAS_PARAM == 0 {
            return id;
        }
        if let Ty::Param(at) = self.get(id) {
            return args.get(at as usize).copied().unwrap_or(UNKNOWN);
        }
        self.map(id, &mut |types, part| types.subst(part, args))
    }

    /// @param id: several types; @param args: what comes in the place of the parameters.
    pub fn subst_list(&mut self, id: L, args: &[T]) -> L {
        if self.list_flags(id) & HAS_PARAM == 0 {
            return id;
        }
        self.map_list(id, &mut |types, part| types.subst(part, args))
    }
}

/// What an open type may become.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Any,
    Int,
    Float,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Value {
    Open(Kind),
    /// Open, but if nothing better is found out it is this value of another crate.
    Hint(T),
    Is(T),
}

/// The open types of a function, and what was found out about them.
#[derive(Default)]
pub struct Vars {
    values: Vec<Value>,
    log: Vec<(u32, Value)>,
    /// How often something was opened, found out or forgotten.
    changes: usize,
}

/// A point to go back to.
#[derive(Clone, Copy)]
pub struct Mark(usize, usize);

impl Vars {
    /// @param kind: what it may become.
    pub fn open(&mut self, kind: Kind) -> Ty {
        self.changes += 1;
        self.values.push(Value::Open(kind));
        Ty::Var(self.values.len() as u32 - 1)
    }

    pub fn mark(&self) -> Mark {
        Mark(self.values.len(), self.log.len())
    }

    /// Forgets what was found out since. @param mark: since when.
    pub fn back(&mut self, mark: Mark) {
        self.changes += 1;
        while self.log.len() > mark.1 {
            if let Some((var, old)) = self.log.pop() {
                self.values[var as usize] = old;
            }
        }
        self.values.truncate(mark.0);
    }

    pub fn clear(&mut self) {
        self.changes += 1;
        self.values.clear();
        self.log.clear();
    }

    /// How many there are.
    pub fn count(&self) -> u32 {
        self.values.len() as u32
    }

    /// A number that is another whenever something was opened, found out or forgotten.
    pub fn changes(&self) -> usize {
        self.changes
    }

    /// Whether something was found out about an open type that was there before. @param mark: since when; @param but: an open type that does not count.
    pub fn has_learnt(&self, mark: Mark, but: Option<u32>) -> bool {
        self.log[mark.1..].iter().any(|(var, _)| (*var as usize) < mark.0 && Some(*var) != but && !matches!(self.values[*var as usize], Value::Hint(_)))
    }

    /// What an open type may become. @param var: the type.
    pub fn kind(&self, var: u32) -> Kind {
        match self.values[var as usize] {
            Value::Open(kind) => kind,
            Value::Hint(_) | Value::Is(_) => Kind::Any,
        }
    }

    /// What an open type may become, or nothing if it is known. @param var: the type.
    pub fn open_kind(&self, var: u32) -> Option<Kind> {
        match self.values[var as usize] {
            Value::Open(kind) => Some(kind),
            Value::Hint(_) => Some(Kind::Any),
            Value::Is(_) => None,
        }
    }

    /// @param var: an open type; @param ty: what it is.
    pub fn set(&mut self, var: u32, ty: T) {
        self.changes += 1;
        self.log.push((var, self.values[var as usize]));
        self.values[var as usize] = Value::Is(ty);
    }

    /// What a type is known to be, without looking at its parts. @param types: the types; @param id: the type.
    pub fn shallow(&self, types: &Types, mut id: T) -> T {
        while let Ty::Var(var) = types.get(id) {
            match self.values[var as usize] {
                Value::Is(next) => id = next,
                Value::Open(_) | Value::Hint(_) => break,
            }
        }
        id
    }

    /// What an open type is if nothing better is found out. @param var: the type.
    pub fn hint(&self, var: u32) -> Option<T> {
        if let Value::Hint(ty) = self.values[var as usize] { Some(ty) } else { None }
    }

    /// A type with all that is known put in. @param types: the types; @param id: the type.
    pub fn deep(&self, types: &mut Types, id: T) -> T {
        let id = self.shallow(types, id);
        if types.flags(id) & HAS_VAR == 0 {
            return id;
        }
        types.map(id, &mut |types, part| self.deep(types, part))
    }

    /// @param types: the types; @param id: several types.
    pub fn deep_list(&self, types: &mut Types, id: L) -> L {
        if types.list_flags(id) & HAS_VAR == 0 {
            return id;
        }
        types.map_list(id, &mut |types, part| self.deep(types, part))
    }

    /// Whether an open type stands in another type. @param types: the types; @param var: the open one; @param id: the other.
    fn is_in(&self, types: &Types, var: u32, id: T) -> bool {
        let id = self.shallow(types, id);
        if types.flags(id) & HAS_VAR == 0 {
            return false;
        }
        match types.get(id) {
            Ty::Var(other) => other == var,
            Ty::Adt(_, args) | Ty::Far(_, args) | Ty::Tuple(args) | Ty::Fn(_, args) | Ty::FnPtr(args) | Ty::Dyn(_, args) | Ty::Opaque(_, _, args) | Ty::Proj(_, _, args) => types.of(args).iter().any(|a| self.is_in(types, var, *a)),
            Ty::Slice(a) | Ty::Ref(a, _) | Ty::Ptr(a, _) | Ty::Closure(_, a) | Ty::Async(a) | Ty::Bind(_, a) => self.is_in(types, var, a),
            Ty::Array(a, b) => self.is_in(types, var, a) || self.is_in(types, var, b),
            _ => false,
        }
    }

    /// Makes two types the same if they can be; what was found out on the way stays even if they cannot. @param types: the types; @param a: one; @param b: the other; @param later: gets pairs of which one is a name of a trait's that is not known yet.
    pub fn unify(&mut self, types: &Types, a: T, b: T, later: &mut Vec<(T, T)>) -> bool {
        let (a, b) = (self.shallow(types, a), self.shallow(types, b));
        if a == b {
            return true;
        }
        let (x, y) = (types.get(a), types.get(b));
        match (x, y) {
            (Ty::Var(v), Ty::Var(w)) => {
                let (from, to) = if self.kind(v) == Kind::Any { (v, b) } else { (w, a) };
                let is_fit = self.kind(from) == Kind::Any || self.kind(v) == self.kind(w);
                if is_fit {
                    let hint = self.hint(from);
                    self.set(from, to);
                    if let (Some(hint), Ty::Var(to)) = (hint, types.get(to)) {
                        self.bind(types, to, hint);
                    }
                }
                is_fit
            }
            (Ty::Var(v), _) => self.bind(types, v, b),
            (_, Ty::Var(v)) => self.bind(types, v, a),
            (Ty::Unknown, _) | (_, Ty::Unknown) => true,
            (Ty::Far(0, _), _) => self.hint_in(types, b, a),
            (_, Ty::Far(0, _)) => self.hint_in(types, a, b),
            (Ty::Proj(d, n, p), Ty::Proj(e, m, q)) if d == e && n == m && (types.list_flags(p) | types.list_flags(q)) & HAS_VAR == 0 => self.unify_lists(types, p, q, later),
            (Ty::Proj(..), _) | (_, Ty::Proj(..)) => {
                if (types.flags(a) | types.flags(b)) & HAS_VAR == 0 {
                    return false;
                }
                later.push((a, b));
                true
            }
            (Ty::Adt(d, p), Ty::Adt(e, q)) | (Ty::Fn(d, p), Ty::Fn(e, q)) => d == e && self.unify_lists(types, p, q, later),
            (Ty::Dyn(d, p), Ty::Dyn(e, q)) => d == e && self.unify_lists(types, p, q, later),
            (Ty::Far(n, p), Ty::Far(m, q)) => n == m && self.unify_lists(types, p, q, later),
            (Ty::Opaque(d, n, p), Ty::Opaque(e, m, q)) => d == e && n == m && self.unify_lists(types, p, q, later),
            (Ty::Tuple(p), Ty::Tuple(q)) | (Ty::FnPtr(p), Ty::FnPtr(q)) => types.of(p).len() == types.of(q).len() && self.unify_lists(types, p, q, later),
            (Ty::Slice(c), Ty::Slice(d)) | (Ty::Async(c), Ty::Async(d)) => self.unify(types, c, d, later),
            (Ty::Closure(n, c), Ty::Closure(m, d)) => n == m && self.unify(types, c, d, later),
            (Ty::Bind(n, c), Ty::Bind(m, d)) => n == m && self.unify(types, c, d, later),
            (Ty::Ref(c, m), Ty::Ref(d, n)) | (Ty::Ptr(c, m), Ty::Ptr(d, n)) => m == n && self.unify(types, c, d, later),
            (Ty::Array(c, m), Ty::Array(d, n)) => self.unify(types, m, n, later) && self.unify(types, c, d, later),
            _ => false,
        }
    }

    /// What is open in a type may be of another crate's value. @param types: the types; @param id: the type; @param far: that value's; @returns `true`, as nothing speaks against it.
    fn hint_in(&mut self, types: &Types, id: T, far: T) -> bool {
        if types.flags(id) & HAS_VAR != 0 {
            match types.get(id) {
                Ty::Var(_) => {
                    if let Ty::Var(var) = types.get(self.shallow(types, id)) {
                        _ = self.bind(types, var, far);
                    }
                }
                Ty::Adt(_, args) | Ty::Tuple(args) => types.of(args).to_vec().into_iter().for_each(|part| _ = self.hint_in(types, part, far)),
                Ty::Ref(of, _) => _ = self.hint_in(types, of, far),
                _ => {}
            }
        }
        true
    }

    /// @param types: the types; @param p: several types; @param q: as many; @param later: as in [`Vars::unify`].
    pub fn unify_lists(&mut self, types: &Types, p: L, q: L, later: &mut Vec<(T, T)>) -> bool {
        let mut is_same = true;
        for at in 0..types.of(p).len().min(types.of(q).len()) {
            is_same &= self.unify(types, types.of(p)[at], types.of(q)[at], later);
        }
        is_same
    }

    /// An open type becomes another one; one that is not known may still be found out elsewhere. @param types: the types; @param var: the open type; @param ty: what it is to be.
    fn bind(&mut self, types: &Types, var: u32, ty: T) -> bool {
        let is_fit = match (self.kind(var), types.get(ty)) {
            (_, Ty::Unknown) => return true,
            (_, Ty::Far(0, _)) => {
                if self.values[var as usize] == Value::Open(Kind::Any) && !self.is_in(types, var, ty) {
                    self.changes += 1;
                    self.log.push((var, self.values[var as usize]));
                    self.values[var as usize] = Value::Hint(ty);
                }
                return true;
            }
            (Kind::Any, _) => true,
            (Kind::Int, Ty::Prim(prim)) => is_int(prim),
            (Kind::Float, Ty::Prim(prim)) => matches!(prim, Prim::F16 | Prim::F32 | Prim::F64 | Prim::F128),
            _ => false,
        };
        if is_fit && !self.is_in(types, var, ty) {
            self.set(var, ty);
        }
        is_fit
    }
}

/// @param prim: a type every crate has.
pub fn is_int(prim: Prim) -> bool {
    use Prim::*;
    matches!(prim, I8 | I16 | I32 | I64 | I128 | Isize | U8 | U16 | U32 | U64 | U128 | Usize)
}
