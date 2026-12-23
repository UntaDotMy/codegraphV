//! What a declaration says in types: its parameters and their bounds, its fields, what a function takes and gives.

use super::items::{is_type, name, DefId, Index, Map, Name, Ns, Path, Start, Target, Vis, D, NO_DEF};
use super::solve::Solving;
use super::ty::{Kind, Ty, Types, Vars, EMPTY, L, NEVER, T, UNIT, UNKNOWN};
use codegraph_extract::rust::lex::{self, NONE};
use codegraph_extract::rust::tree::{Id, Tree, N};
use std::sync::Arc;

pub const SELF: Name = name("Self");
pub const OUTPUT: Name = name("Output");

/// The parameters of an item.
#[derive(Default, Debug)]
pub struct Generics {
    /// How many the item around it has.
    pub outer: u32,
    pub names: Vec<Name>,
    defaults: Vec<Option<Id>>,
    /// Each `impl Trait` among what a function takes.
    unnamed: Vec<Id>,
    pub count: u32,
}

/// What has to hold.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Pred {
    /// A type, the first of the list, has a trait.
    Is(DefId, L),
    /// A name of a trait's is a type.
    Eq(DefId, Name, L, T),
}

/// What a function takes and gives.
#[derive(Clone, Copy, Debug)]
pub struct Sig {
    pub takes: L,
    pub gives: T,
    pub has_self: bool,
}

/// A field of a struct, a union or a variant.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: Name,
    pub ty: T,
    pub vis: Vis,
}

/// What an `impl` is for.
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub of: Option<(DefId, L)>,
    pub ty: T,
}

/// Where a type stands.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// The module or block.
    pub scope: DefId,
    /// The item whose parameters it may name.
    pub owner: DefId,
    /// Whether what is left out is found from the code around it, as in a function's block.
    pub is_open: bool,
}

/// The declarations of the standard library that the language itself knows.
#[derive(Clone, Copy, Debug)]
pub struct Lang {
    pub deref: DefId,
    pub index: DefId,
    pub index_mut: DefId,
    pub fn_once: DefId,
    pub fn_mut: DefId,
    pub fn_: DefId,
    pub iterator: DefId,
    pub into_iterator: DefId,
    pub future: DefId,
    pub into_future: DefId,
    pub try_: DefId,
    pub neg: DefId,
    pub not: DefId,
    pub partial_eq: DefId,
    pub clone: DefId,
    pub copy: DefId,
    pub option: DefId,
    pub result: DefId,
    pub boxed: DefId,
    pub string: DefId,
    pub vec: DefId,
    pub arguments: DefId,
    pub range: DefId,
    pub range_from: DefId,
    pub range_to: DefId,
    pub range_full: DefId,
    pub range_inclusive: DefId,
    pub range_to_inclusive: DefId,
    /// `+ - * / % & | ^ << >>`
    pub operators: [DefId; 10],
    /// Traits that nothing says about a type whether it has them, or that all types have.
    pub automatic: [DefId; 16],
}

/// A declaration by its path. @param index: where; @param path: the path, from the crate on.
pub fn find(index: &Index, path: &str) -> DefId {
    let mut names = path.split("::").map(name);
    let root = match names.next() {
        Some(first) if first == name("core") => index.core,
        _ => index.std,
    };
    if root == NO_DEF {
        return NO_DEF;
    }
    let path = Path { start: Start::Crate(root), names: names.collect() };
    match index.resolve(root, &path, Ns::Types) {
        Some((Target::Def(id), 0)) => id,
        _ => NO_DEF,
    }
}

impl Lang {
    /// @param index: the index of the standard library.
    pub fn new(index: &Index) -> Lang {
        // @param path: a declaration of `core`.
        let of = |path: &str| find(index, &format!("core::{path}"));
        Lang {
            deref: of("ops::Deref"),
            index: of("ops::Index"),
            index_mut: of("ops::IndexMut"),
            fn_once: of("ops::FnOnce"),
            fn_mut: of("ops::FnMut"),
            fn_: of("ops::Fn"),
            iterator: of("iter::Iterator"),
            into_iterator: of("iter::IntoIterator"),
            future: of("future::Future"),
            into_future: of("future::IntoFuture"),
            try_: of("ops::Try"),
            neg: of("ops::Neg"),
            not: of("ops::Not"),
            partial_eq: of("cmp::PartialEq"),
            clone: of("clone::Clone"),
            copy: of("marker::Copy"),
            option: of("option::Option"),
            result: of("result::Result"),
            boxed: find(index, "std::boxed::Box"),
            string: find(index, "std::string::String"),
            vec: find(index, "std::vec::Vec"),
            arguments: of("fmt::Arguments"),
            range: of("ops::Range"),
            range_from: of("ops::RangeFrom"),
            range_to: of("ops::RangeTo"),
            range_full: of("ops::RangeFull"),
            range_inclusive: of("ops::RangeInclusive"),
            range_to_inclusive: of("ops::RangeToInclusive"),
            operators: ["Add", "Sub", "Mul", "Div", "Rem", "BitAnd", "BitOr", "BitXor", "Shl", "Shr"].map(|n| of(&format!("ops::{n}"))),
            automatic: [
                "marker::Send", "marker::Sync", "marker::Unpin", "panic::UnwindSafe", "panic::RefUnwindSafe", "marker::Sized", "marker::MetaSized", "marker::PointeeSized", "marker::Tuple", "marker::Destruct", "marker::Freeze", "marker::Unsize", "ops::CoerceUnsized",
                "ops::DispatchFromDyn", "marker::DiscriminantKind", "ptr::Pointee",
            ]
            .map(of),
        }
    }
}

/// The types that declarations speak of, each read once.
pub struct Facts {
    pub index: Arc<Index>,
    pub types: Types,
    pub vars: Vars,
    pub lang: Lang,
    generics: Map<DefId, Arc<Generics>>,
    preds: Map<DefId, Arc<Vec<Pred>>>,
    supers: Map<DefId, Arc<Vec<(DefId, L)>>>,
    sigs: Map<DefId, Sig>,
    headers: Map<DefId, Header>,
    aliases: Map<DefId, Option<T>>,
    fields: Map<DefId, Arc<Vec<Field>>>,
    assoc: Map<(DefId, u64), Arc<Vec<Pred>>>,
    pub solving: Solving,
}

impl Facts {
    /// @param index: the index of the standard library, or one that stands on it.
    pub fn new(index: Arc<Index>) -> Facts {
        Facts {
            lang: Lang::new(&index),
            index,
            types: Types::default(),
            vars: Vars::default(),
            generics: Map::default(),
            preds: Map::default(),
            supers: Map::default(),
            sigs: Map::default(),
            headers: Map::default(),
            aliases: Map::default(),
            fields: Map::default(),
            assoc: Map::default(),
            solving: Solving::default(),
        }
    }

    /// Forgets the items of a function's block. @param limit: the first of them.
    pub fn forget(&mut self, limit: DefId) {
        self.generics.retain(|id, _| *id < limit);
        self.preds.retain(|id, _| *id < limit);
        self.supers.retain(|id, _| *id < limit);
        self.sigs.retain(|id, _| *id < limit);
        self.headers.retain(|id, _| *id < limit);
        self.aliases.retain(|id, _| *id < limit);
        self.fields.retain(|id, _| *id < limit);
        self.assoc.retain(|(id, _), _| *id < limit);
    }

    /// A type that is still open.
    pub fn open(&mut self) -> T {
        self.open_as(Kind::Any)
    }

    /// @param kind: what it may become.
    pub fn open_as(&mut self, kind: Kind) -> T {
        let ty = self.vars.open(kind);
        self.types.add(ty)
    }

    /// @param count: how many open types.
    pub fn open_list(&mut self, count: u32) -> Vec<T> {
        (0..count).map(|_| self.open()).collect()
    }

    /// The item that a member belongs to, if its parameters count for the member. @param id: an item.
    fn around(&self, id: DefId) -> Option<DefId> {
        let def = self.index.def(id);
        let is_member = def.parent != NO_DEF && matches!(self.index.def(def.parent).kind, D::Impl | D::Trait | D::Enum);
        is_member.then_some(def.parent)
    }

    /// @param id: an item.
    pub fn generics(&mut self, id: DefId) -> Arc<Generics> {
        if let Some(known) = self.generics.get(&id) {
            return Arc::clone(known);
        }
        let def = *self.index.def(id);
        if def.kind == D::Variant {
            return self.generics(def.parent);
        }
        let outer = self.around(id).map_or(0, |around| self.generics(around).count);
        let mut out = Generics { outer, ..Generics::default() };
        if def.kind == D::Trait {
            out.names.push(SELF);
            out.defaults.push(None);
        }
        let tree = Arc::clone(self.index.tree(def.tree));
        if matches!(def.kind, D::Fn | D::Struct | D::Enum | D::Union | D::Trait | D::Alias | D::Impl) {
            for param in tree.child(def.node, N::Generics).into_iter().flat_map(|list| tree.children(list)) {
                out.names.push(name(tree.name(param)));
                let default = tree.children(param).filter(|c| tree.kind(param) == N::TypeParam && is_type(tree.kind(*c))).last();
                out.defaults.push(default);
            }
        }
        if def.kind == D::Fn {
            if let Some(params) = tree.child(def.node, N::Params) {
                hidden(&tree, params, &mut out.unnamed);
            }
        }
        out.count = outer + (out.names.len() + out.unnamed.len()) as u32;
        let out = Arc::new(out);
        self.generics.insert(id, Arc::clone(&out));
        out
    }

    /// The parameters of an item in their own places. @param id: the item.
    pub fn identity(&mut self, id: DefId) -> L {
        let count = self.generics(id).count;
        let own: Vec<T> = (0..count).map(|at| self.types.add(Ty::Param(at))).collect();
        self.types.list(&own)
    }

    /// Which parameter a name means. @param owner: the item; @param name: the name.
    pub fn param(&mut self, owner: DefId, name: Name) -> Option<u32> {
        if owner == NO_DEF {
            return None;
        }
        let generics = self.generics(owner);
        if let Some(at) = generics.names.iter().rposition(|n| *n == name) {
            return Some(generics.outer + at as u32).filter(|_| name != SELF);
        }
        let around = self.around(owner)?;
        self.param(around, name)
    }

    /// What `Self` means in an item. @param owner: the item.
    pub fn self_type(&mut self, owner: DefId) -> Option<T> {
        if owner == NO_DEF {
            return None;
        }
        match self.index.def(owner).kind {
            D::Impl => Some(self.header(owner).ty),
            D::Trait => Some(self.types.add(Ty::Param(0))),
            D::Struct | D::Enum | D::Union => {
                let args = self.identity(owner);
                Some(self.types.add(Ty::Adt(owner, args)))
            }
            _ => {
                let around = self.around(owner)?;
                self.self_type(around)
            }
        }
    }

    /// The place of what an item says. @param id: the item.
    fn place(&self, id: DefId) -> Place {
        Place { scope: self.index.def(id).scope, owner: id, is_open: false }
    }

    /// Reads a type. @param place: where it stands; @param tree: the tree; @param node: the type.
    pub fn lower(&mut self, place: Place, tree: &Arc<Tree>, node: Id) -> T {
        let kind = tree.kind(node);
        // @param at: which child.
        let child = |at: usize| tree.children(node).nth(at);
        match kind {
            N::Path => self.lower_path(place, tree, node, false),
            N::TRef | N::TRefMut | N::TPtr | N::TPtrMut | N::TSlice => {
                let inner = child(0).map_or(UNKNOWN, |c| self.lower(place, tree, c));
                self.types.add(match kind {
                    N::TRef | N::TRefMut => Ty::Ref(inner, kind == N::TRefMut),
                    N::TPtr | N::TPtrMut => Ty::Ptr(inner, kind == N::TPtrMut),
                    _ => Ty::Slice(inner),
                })
            }
            N::TArray => {
                let inner = child(0).map_or(UNKNOWN, |c| self.lower(place, tree, c));
                let len = child(1).map_or(UNKNOWN, |c| self.number(place, tree, c));
                self.types.add(Ty::Array(inner, len))
            }
            N::TTuple => {
                let parts: Vec<T> = tree.children(node).map(|c| self.lower(place, tree, c)).collect();
                self.types.tuple(&parts)
            }
            N::TNever => NEVER,
            N::TInfer if place.is_open => self.open(),
            N::TFn => {
                let params = tree.child(node, N::Params);
                let mut parts: Vec<T> = params.into_iter().flat_map(|p| tree.children(p)).map(|c| self.lower(place, tree, c)).collect();
                parts.push(self.returned(place, tree, node));
                let list = self.types.list(&parts);
                self.types.add(Ty::FnPtr(list))
            }
            N::TDyn => child(0).map_or(UNKNOWN, |bounds| self.lower_dyn(place, tree, bounds)),
            N::TImpl if place.owner != NO_DEF && self.index.def(place.owner).kind == D::Fn => {
                let generics = self.generics(place.owner);
                let is_own = Arc::ptr_eq(tree, self.index.tree(self.index.def(place.owner).tree));
                if let Some(at) = generics.unnamed.iter().position(|n| *n == node).filter(|_| is_own) {
                    return self.types.add(Ty::Param(generics.outer + (generics.names.len() + at) as u32));
                }
                let args = self.identity(place.owner);
                self.types.add(Ty::Opaque(place.owner, node, args))
            }
            _ => UNKNOWN,
        }
    }

    /// What stands after `->`, or `()`. @param place: where; @param tree: the tree; @param node: what has it.
    fn returned(&mut self, place: Place, tree: &Arc<Tree>, node: Id) -> T {
        match tree.child(node, N::Ret).and_then(|ret| tree.children(ret).next()) {
            Some(ty) => self.lower(place, tree, ty),
            None => UNIT,
        }
    }

    /// A number among types. @param place: where it stands; @param tree: the tree; @param node: the expression.
    pub fn number(&mut self, place: Place, tree: &Arc<Tree>, node: Id) -> T {
        match tree.kind(node) {
            N::Lit => match int(tree.name(node)) {
                Some(n) => self.types.add(Ty::Num(n)),
                None => UNKNOWN,
            },
            N::Block | N::ConstArg | N::File if tree.children(node).count() == 1 => tree.children(node).next().map_or(UNKNOWN, |c| self.number(place, tree, c)),
            N::Path => {
                let path = self.index.path_of(tree, node);
                if let (Start::Plain, [one]) = (path.start, path.names.as_slice()) {
                    if let Some(at) = self.param(place.owner, *one) {
                        return self.types.add(Ty::Param(at));
                    }
                }
                let Some((Target::Def(id), 0)) = self.index.resolve(place.scope, &path, Ns::Values) else { return UNKNOWN };
                let def = *self.index.def(id);
                let of = Arc::clone(self.index.tree(def.tree));
                let value = of.child(def.node, N::Unread).filter(|_| def.kind == D::Const).map(|value| of.node(value));
                match value.filter(|value| value.to == value.from + 1 && of.tokens.kind(value.from) == lex::Kind::Int).and_then(|value| int(of.tokens.text(value.from))) {
                    Some(n) => self.types.add(Ty::Num(n)),
                    None => UNKNOWN,
                }
            }
            N::Underscore if place.is_open => self.open(),
            _ => UNKNOWN,
        }
    }

    /// `dyn A + B`: its first trait that says something. @param place: where; @param tree: the tree; @param bounds: the traits.
    fn lower_dyn(&mut self, place: Place, tree: &Arc<Tree>, bounds: Id) -> T {
        let mut all = Vec::new();
        self.bounds(place, UNKNOWN, tree, bounds, &mut all);
        let main = all.iter().find_map(|p| match p {
            Pred::Is(id, args) if !self.lang.automatic.contains(id) => Some((*id, *args)),
            _ => None,
        });
        let main = main.or_else(|| all.iter().find_map(|p| if let Pred::Is(id, args) = p { Some((*id, *args)) } else { None }));
        let Some((id, args)) = main else {
            let first = tree.children(bounds).find(|c| tree.kind(*c) == N::Path).and_then(|p| self.index.path_of(tree, p).names.last().copied());
            return first.map_or(UNKNOWN, |first| self.types.add(Ty::Far(first, EMPTY)));
        };
        let mut parts: Vec<T> = self.types.of(args)[1..].to_vec();
        for pred in &all {
            if let Pred::Eq(_, name, _, ty) = pred {
                parts.push(self.types.add(Ty::Bind(*name, *ty)));
            }
        }
        let list = self.types.list(&parts);
        self.types.add(Ty::Dyn(id, list))
    }

    /// The arguments of an item at one of the names of a path. @param place: where the path stands; @param id: the item; @param before: the first arguments, which are known; @param at: the tree and the name; @param is_value: whether what is left out is open even if it has a default.
    pub fn args(&mut self, place: Place, id: DefId, before: &[T], at: Option<(&Arc<Tree>, Id)>, is_value: bool) -> Vec<T> {
        let generics = self.generics(id);
        let mut out = before.to_vec();
        let mut given = Vec::new();
        let mut has_list = false;
        if let Some((tree, seg)) = at {
            for list in tree.children(seg) {
                match tree.kind(list) {
                    N::GenericArgs => {
                        for arg in tree.children(list) {
                            match tree.kind(arg) {
                                N::AssocArg | N::Error => continue,
                                N::ConstArg => given.push(self.number(place, tree, arg)),
                                _ => given.push(self.lower(place, tree, arg)),
                            }
                        }
                        has_list = !given.is_empty();
                    }
                    N::FnArgs => {
                        let takes: Vec<T> = tree.children(list).filter(|c| tree.kind(*c) != N::Ret).map(|c| self.lower(place, tree, c)).collect();
                        given.push(self.types.tuple(&takes));
                        has_list = true;
                    }
                    _ => {}
                }
            }
        }
        let mut given = given.into_iter();
        let def = *self.index.def(id);
        while out.len() < generics.count as usize {
            let own = (out.len() as u32).checked_sub(generics.outer).map(|at| at as usize);
            let default = own.and_then(|at| generics.defaults.get(at).copied().flatten()).filter(|_| has_list || !is_value);
            let is_named = own.is_some_and(|at| at < generics.names.len());
            let next = match given.next().filter(|_| is_named) {
                Some(ty) => ty,
                None => match default {
                    Some(node) => {
                        let tree = Arc::clone(self.index.tree(def.tree));
                        let ty = self.lower(self.place(id), &tree, node);
                        self.types.subst(ty, &out)
                    }
                    None if place.is_open => self.open(),
                    None => UNKNOWN,
                },
            };
            out.push(next);
        }
        out.truncate(generics.count as usize);
        out
    }

    /// Reads a path as a type. @param place: where it stands; @param tree: the tree; @param node: the path; @param is_value: whether it is before `::name` in a value, where what is left out is open.
    pub fn lower_path(&mut self, place: Place, tree: &Arc<Tree>, node: Id, is_value: bool) -> T {
        let segs: Vec<Id> = tree.children(node).filter(|c| tree.kind(*c) == N::Seg).collect();
        self.lower_segs(place, tree, node, &segs, is_value)
    }

    /// Reads the first names of a path as a type. @param place: where it stands; @param tree: the tree; @param node: the path; @param segs: the names; @param is_value: as in [`Facts::lower_path`].
    pub fn lower_segs(&mut self, place: Place, tree: &Arc<Tree>, node: Id, segs: &[Id], is_value: bool) -> T {
        if let Some(qself) = tree.child(node, N::QSelf) {
            let parts: Vec<Id> = tree.children(qself).collect();
            let base = parts.first().map_or(UNKNOWN, |p| self.lower(place, tree, *p));
            let (mut ty, mut rest) = (base, segs);
            if let (Some(of), Some(first)) = (parts.get(1), segs.first()) {
                let Some((id, args)) = self.trait_ref(place, base, tree, *of) else { return UNKNOWN };
                ty = self.projection(place, id, args, name(tree.name(*first)), Some((tree, *first)));
                rest = &segs[1..];
            }
            return rest.iter().fold(ty, |ty, seg| self.assoc(place, ty, false, tree, *seg));
        }
        let mut path = self.index.path_of(tree, node);
        let all = tree.children(node).filter(|c| tree.kind(*c) == N::Seg).count();
        let words = all - path.names.len();
        if segs.len() < words {
            return UNKNOWN;
        }
        path.names.truncate(segs.len() - words);
        let segs = &segs[words..];
        if let (Start::Plain, Some(first)) = (path.start, path.names.first()) {
            let own = if *first == SELF { self.self_type(place.owner) } else { self.param(place.owner, *first).map(|at| self.types.add(Ty::Param(at))) };
            if let Some(ty) = own {
                return segs[1..].iter().enumerate().fold(ty, |ty, (at, seg)| self.assoc(place, ty, at == 0 && *first == SELF, tree, *seg));
            }
        }
        let Some((target, left)) = self.index.resolve(place.scope, &path, Ns::Types) else { return UNKNOWN };
        let done = path.names.len() - left;
        let seg = done.checked_sub(1).map(|at| segs[at]);
        let ty = match target {
            Target::Prim(prim) => self.types.add(Ty::Prim(prim)),
            Target::Unknown => return UNKNOWN,
            Target::Outside(_) => {
                let Some(last) = path.names.last() else { return UNKNOWN };
                let mut args = Vec::new();
                for list in segs.last().into_iter().flat_map(|seg| tree.children(*seg)).filter(|c| tree.kind(*c) == N::GenericArgs) {
                    args.extend(tree.children(list).filter(|c| is_type(tree.kind(*c))).map(|c| self.lower(place, tree, c)));
                }
                let args = self.types.list(&args);
                return self.types.add(Ty::Far(*last, args));
            }
            Target::Def(id) => match self.index.def(id).kind {
                D::Struct | D::Enum | D::Union => {
                    let args = self.args(place, id, &[], seg.map(|s| (tree, s)), is_value);
                    let args = self.types.list(&args);
                    self.types.add(Ty::Adt(id, args))
                }
                D::Alias => {
                    let args = self.args(place, id, &[], seg.map(|s| (tree, s)), is_value);
                    let of = self.alias(id).unwrap_or(UNKNOWN);
                    self.types.subst(of, &args)
                }
                D::Trait if left == 0 => {
                    let args = self.args(place, id, &[UNKNOWN], seg.map(|s| (tree, s)), is_value);
                    let args = self.types.list(&args[1..]);
                    self.types.add(Ty::Dyn(id, args))
                }
                _ => return UNKNOWN,
            },
        };
        segs[done..].iter().fold(ty, |ty, seg| self.assoc(place, ty, false, tree, *seg))
    }

    /// `<T as Trait>::Name`. @param place: where it stands; @param id: the trait; @param args: the type and the trait's arguments; @param name: the name; @param at: the tree and the name in it, which may have arguments of its own.
    fn projection(&mut self, place: Place, id: DefId, args: L, name: Name, at: Option<(&Arc<Tree>, Id)>) -> T {
        let known = self.trait_with(id, args, name).or_else(|| self.index.is_far(id).then_some((id, args)));
        let Some((id, args)) = known else { return UNKNOWN };
        let mut all = self.types.of(args).to_vec();
        if let Some(member) = self.index.member(id, name, |kind| kind == D::Alias) {
            if self.generics(member).count as usize > all.len() {
                all = self.args(place, member, &all, at, true);
            }
        }
        let args = self.types.list(&all);
        self.types.add(Ty::Proj(id, name, args))
    }

    /// The trait that declares a type's name: itself, or one it stands on. @param id: a trait; @param args: the type and its arguments; @param name: the name.
    pub fn trait_with(&mut self, id: DefId, args: L, name: Name) -> Option<(DefId, L)> {
        let all = self.with_supers(id, args);
        all.into_iter().find(|(id, _)| self.index.member(*id, name, |kind| kind == D::Alias).is_some())
    }

    /// A trait and all that it stands on. @param id: the trait; @param args: the type and the trait's arguments.
    pub fn with_supers(&mut self, id: DefId, args: L) -> Vec<(DefId, L)> {
        let mut out = vec![(id, args)];
        let mut at = 0;
        while at < out.len() && out.len() < 64 {
            let (id, args) = out[at];
            let supers = self.supers(id);
            if !supers.is_empty() {
                let given = self.types.of(args).to_vec();
                for (above, of) in supers.iter() {
                    let of = self.types.subst_list(*of, &given);
                    if !out.contains(&(*above, of)) {
                        out.push((*above, of));
                    }
                }
            }
            at += 1;
        }
        out
    }

    /// The traits that a trait stands on, in its own parameters. @param id: the trait.
    fn supers(&mut self, id: DefId) -> Arc<Vec<(DefId, L)>> {
        if let Some(known) = self.supers.get(&id) {
            return Arc::clone(known);
        }
        self.supers.insert(id, Arc::default());
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let place = self.place(id);
        let subject = self.types.add(Ty::Param(0));
        let mut out = Vec::new();
        for bounds in self.bounds_of_self(&tree, def.node) {
            let paths: Vec<Id> = tree.children(bounds).filter(|c| tree.kind(*c) == N::Path).collect();
            for path in paths {
                out.extend(self.trait_ref(place, subject, &tree, path));
            }
        }
        let out = Arc::new(out);
        self.supers.insert(id, Arc::clone(&out));
        out
    }

    /// The bounds that a trait has for `Self`. @param tree: its tree; @param node: the trait.
    fn bounds_of_self(&self, tree: &Tree, node: Id) -> Vec<Id> {
        let own = tree.children(node).filter(|c| tree.kind(*c) == N::Bounds);
        let conditions = tree.children(node).filter(|c| tree.kind(*c) == N::Where).flat_map(|c| tree.children(c));
        let of_self = conditions.filter_map(|pred| {
            let mut parts = tree.children(pred);
            let (ty, bounds) = (parts.next()?, parts.next()?);
            let is_self = tree.kind(ty) == N::Path && tree.children(ty).count() == 1 && tree.child(ty, N::Seg).is_some_and(|seg| tree.name(seg) == "Self");
            is_self.then_some(bounds)
        });
        own.chain(of_self).collect()
    }

    /// A trait with its arguments, the type first. @param place: where it stands; @param subject: the type; @param tree: the tree; @param path: the trait's path.
    pub fn trait_ref(&mut self, place: Place, subject: T, tree: &Arc<Tree>, path: Id) -> Option<(DefId, L)> {
        if tree.kind(path) != N::Path {
            return None;
        }
        let names = self.index.path_of(tree, path);
        let id = match self.index.resolve(place.scope, &names, Ns::Types)? {
            (Target::Def(id), 0) if self.index.def(id).kind == D::Trait => id,
            (Target::Outside(far), 0) => self.index.far_trait(far),
            _ => return None,
        };
        if id == NO_DEF {
            return None;
        }
        let seg = tree.children(path).filter(|c| tree.kind(*c) == N::Seg).last();
        let args = self.args(place, id, &[subject], seg.map(|seg| (tree, seg)), false);
        Some((id, self.types.list(&args)))
    }

    /// A name of a type: `T::Item`. In `impl<I: Iterator> IntoIterator for I`, `I::Item` is the iterator's and not the block's own.
    /// @param place: where it stands; @param base: the type; @param is_self: whether it is written `Self`; @param tree: the tree; @param seg: the name.
    fn assoc(&mut self, place: Place, base: T, is_self: bool, tree: &Arc<Tree>, seg: Id) -> T {
        let own = name(tree.name(seg));
        if base == UNKNOWN || matches!(self.types.get(base), Ty::Far(..)) {
            return UNKNOWN;
        }
        let mut owner = Some(place.owner).filter(|owner| *owner != NO_DEF);
        while let Some(id) = owner {
            let kind = self.index.def(id).kind;
            match kind {
                D::Impl if self.header(id).ty == base && (is_self || !matches!(self.types.get(base), Ty::Param(_))) => {
                    if let Some(alias) = self.index.member(id, own, |kind| kind == D::Alias) {
                        let before = self.identity(id);
                        let before = self.types.of(before).to_vec();
                        let args = self.args(place, alias, &before, Some((tree, seg)), true);
                        let of = self.alias(alias).unwrap_or(UNKNOWN);
                        return self.types.subst(of, &args);
                    }
                    if let Some((of, args)) = self.header(id).of {
                        if self.trait_with(of, args, own).is_some() {
                            return self.projection(place, of, args, own, Some((tree, seg)));
                        }
                    }
                }
                D::Trait if self.types.get(base) == Ty::Param(0) => {
                    let args = self.identity(id);
                    if self.trait_with(id, args, own).is_some() {
                        return self.projection(place, id, args, own, Some((tree, seg)));
                    }
                }
                _ => {}
            }
            for (of, args) in self.bounds_on(id, base) {
                if self.trait_with(of, args, own).is_some() {
                    return self.projection(place, of, args, own, Some((tree, seg)));
                }
            }
            owner = self.around(id);
        }
        let mut owner = Some(place.owner).filter(|owner| *owner != NO_DEF);
        while let Some(id) = owner {
            if let Some((of, args)) = self.bounds_on(id, base).into_iter().find(|(of, _)| self.index.is_far(*of)) {
                return self.projection(place, of, args, own, None);
            }
            owner = self.around(id);
        }
        if let Ty::Proj(of, name, args) = self.types.get(base) {
            let given = self.types.of(args).to_vec();
            for pred in self.assoc_bounds(of, name).iter() {
                let Pred::Is(id, args) = pred else { continue };
                let args = self.types.subst_list(*args, &given);
                if self.types.at(args, 0) == base && self.trait_with(*id, args, own).is_some() {
                    return self.projection(place, *id, args, own, Some((tree, seg)));
                }
            }
        }
        UNKNOWN
    }

    /// The traits that an item says a type of its own has; read from the text, for the item's bounds may ask for this themselves. @param id: the item; @param subject: the type.
    fn bounds_on(&mut self, id: DefId, subject: T) -> Vec<(DefId, L)> {
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let place = self.place(id);
        let param = if let Ty::Param(at) = self.types.get(subject) { Some(at) } else { None };
        let mut found = Vec::new();
        for list in tree.child(def.node, N::Generics).into_iter().flat_map(|list| tree.children(list)) {
            if param.is_some() && self.param(id, name(tree.name(list))) == param {
                found.extend(tree.child(list, N::Bounds));
            }
        }
        for pred in tree.children(def.node).filter(|c| tree.kind(*c) == N::Where).flat_map(|c| tree.children(c)) {
            let mut parts = tree.children(pred);
            let (Some(ty), Some(bounds)) = (parts.next(), parts.next()) else { continue };
            let is_one = tree.kind(ty) == N::Path && tree.children(ty).count() == 1;
            let is_it = match param {
                Some(_) => is_one && tree.child(ty, N::Seg).is_some_and(|seg| self.param(id, name(tree.name(seg))) == param),
                None => !is_one && tree.kind(ty) == N::Path && self.lower(place, &tree, ty) == subject,
            };
            if is_it {
                found.push(bounds);
            }
        }
        let mut out = Vec::new();
        for bounds in found {
            let paths: Vec<Id> = tree.children(bounds).filter(|c| tree.kind(*c) == N::Path).collect();
            out.extend(paths.into_iter().filter_map(|path| self.trait_ref(place, subject, &tree, path)));
        }
        out
    }

    /// What bounds say about a type. @param place: where they stand; @param subject: the type; @param tree: the tree; @param bounds: the bounds; @param out: gets it.
    pub fn bounds(&mut self, place: Place, subject: T, tree: &Arc<Tree>, bounds: Id, out: &mut Vec<Pred>) {
        for bound in tree.children(bounds) {
            if tree.kind(bound) == N::Bounds {
                self.bounds(place, subject, tree, bound, out);
                continue;
            }
            let Some((id, args)) = self.trait_ref(place, subject, tree, bound) else { continue };
            out.push(Pred::Is(id, args));
            let Some(seg) = tree.children(bound).filter(|c| tree.kind(*c) == N::Seg).last() else { continue };
            for list in tree.children(seg) {
                if tree.kind(list) == N::FnArgs {
                    let gives = self.returned(place, tree, list);
                    let of = self.trait_with(id, args, OUTPUT);
                    out.extend(of.map(|(of, args)| Pred::Eq(of, OUTPUT, args, gives)));
                    continue;
                }
                for arg in tree.children(list).filter(|a| tree.kind(*a) == N::AssocArg) {
                    let own = name(tree.name(arg));
                    let Some((of, args)) = self.trait_with(id, args, own) else { continue };
                    let Some(value) = tree.children(arg).nth(1) else { continue };
                    match tree.kind(value) {
                        N::Bounds => {
                            let subject = self.types.add(Ty::Proj(of, own, args));
                            self.bounds(place, subject, tree, value, out);
                        }
                        N::ConstArg => {}
                        _ => {
                            let ty = self.lower(place, tree, value);
                            out.push(Pred::Eq(of, own, args, ty));
                        }
                    }
                }
            }
        }
    }

    /// What has to hold for an item, with what the item around it asks for. @param id: the item.
    pub fn preds(&mut self, id: DefId) -> Arc<Vec<Pred>> {
        if let Some(known) = self.preds.get(&id) {
            return Arc::clone(known);
        }
        self.preds.insert(id, Arc::default());
        let def = *self.index.def(id);
        let mut out = Vec::new();
        if let Some(around) = self.around(id) {
            out.extend_from_slice(&self.preds(around));
        }
        let tree = Arc::clone(self.index.tree(def.tree));
        let place = self.place(id);
        if def.kind == D::Trait {
            let args = self.identity(id);
            out.push(Pred::Is(id, args));
            let subject = self.types.add(Ty::Param(0));
            for bounds in tree.children(def.node).filter(|c| tree.kind(*c) == N::Bounds) {
                self.bounds(place, subject, &tree, bounds, &mut out);
            }
        }
        if !matches!(def.kind, D::Mod | D::Block | D::Variant | D::Macro) {
            for param in tree.child(def.node, N::Generics).into_iter().flat_map(|list| tree.children(list)) {
                let Some(bounds) = tree.child(param, N::Bounds) else { continue };
                let Some(at) = self.param(id, name(tree.name(param))) else { continue };
                let subject = self.types.add(Ty::Param(at));
                self.bounds(place, subject, &tree, bounds, &mut out);
            }
            for pred in tree.children(def.node).filter(|c| tree.kind(*c) == N::Where).flat_map(|c| tree.children(c)) {
                let mut parts = tree.children(pred);
                if let (Some(ty), Some(bounds)) = (parts.next(), parts.next()) {
                    let subject = self.lower(place, &tree, ty);
                    self.bounds(place, subject, &tree, bounds, &mut out);
                }
            }
        }
        let unnamed = self.generics(id).unnamed.clone();
        for node in unnamed {
            let subject = self.lower(place, &tree, node);
            if let Some(bounds) = tree.child(node, N::Bounds) {
                self.bounds(place, subject, &tree, bounds, &mut out);
            }
        }
        let out = Arc::new(out);
        self.preds.insert(id, Arc::clone(&out));
        out
    }

    /// What a trait says about one of its types, in the trait's parameters and those of the type itself. @param id: the trait; @param own: the type's name.
    pub fn assoc_bounds(&mut self, id: DefId, own: Name) -> Arc<Vec<Pred>> {
        if let Some(known) = self.assoc.get(&(id, own)) {
            return Arc::clone(known);
        }
        self.assoc.insert((id, own), Arc::default());
        let mut out = Vec::new();
        if let Some(member) = self.index.member(id, own, |kind| kind == D::Alias) {
            let def = *self.index.def(member);
            let tree = Arc::clone(self.index.tree(def.tree));
            let args = self.identity(member);
            let subject = self.types.add(Ty::Proj(id, own, args));
            for bounds in tree.children(def.node).filter(|c| tree.kind(*c) == N::Bounds) {
                self.bounds(self.place(member), subject, &tree, bounds, &mut out);
            }
            let whole = Arc::clone(&self.preds(id));
            out.extend(whole.iter().filter(|p| matches!(p, Pred::Is(_, args) if self.types.at(*args, 0) == subject) || matches!(p, Pred::Eq(_, _, args, _) if self.types.at(*args, 0) == subject)));
        }
        let out = Arc::new(out);
        self.assoc.insert((id, own), Arc::clone(&out));
        out
    }

    /// What is known of an `impl Trait` that a function gives, in the function's parameters. @param id: the function; @param node: the type in its tree.
    pub fn opaque_bounds(&mut self, id: DefId, node: Id) -> Arc<Vec<Pred>> {
        let key = (id, u64::from(node) | 1 << 40);
        if let Some(known) = self.assoc.get(&key) {
            return Arc::clone(known);
        }
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let mut out = Vec::new();
        let place = self.place(id);
        let subject = self.lower(place, &tree, node);
        if let Some(bounds) = tree.child(node, N::Bounds) {
            self.bounds(place, subject, &tree, bounds, &mut out);
        }
        let out = Arc::new(out);
        self.assoc.insert(key, Arc::clone(&out));
        out
    }

    /// What a function takes and gives, or what makes a struct or a variant. @param id: it.
    pub fn sig(&mut self, id: DefId) -> Sig {
        if let Some(known) = self.sigs.get(&id) {
            return *known;
        }
        let def = *self.index.def(id);
        let sig = if def.kind == D::Fn {
            self.function(id)
        } else {
            let of = if def.kind == D::Variant { def.parent } else { id };
            let fields: Vec<T> = self.fields(id).iter().map(|field| field.ty).collect();
            let args = self.identity(of);
            Sig { takes: self.types.list(&fields), gives: self.types.add(Ty::Adt(of, args)), has_self: false }
        };
        self.sigs.insert(id, sig);
        sig
    }

    /// @param id: a function.
    fn function(&mut self, id: DefId) -> Sig {
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let place = self.place(id);
        let mut takes = Vec::new();
        let mut has_self = false;
        for param in tree.child(def.node, N::Params).into_iter().flat_map(|list| tree.children(list)) {
            if super::items::is_off(&tree, param) {
                continue;
            }
            let ty = tree.children(param).filter(|c| is_type(tree.kind(*c))).last();
            if tree.kind(param) == N::SelfParam {
                has_self = true;
                takes.push(match ty {
                    Some(ty) => self.lower(place, &tree, ty),
                    None => {
                        let own = self.self_type(id).unwrap_or(UNKNOWN);
                        let node = tree.node(param);
                        // @param word: a word before `self`.
                        let has = |word: &str| (node.from..node.tok).any(|at| tree.tokens.text(at) == word);
                        if has("&") { self.types.add(Ty::Ref(own, has("mut"))) } else { own }
                    }
                });
                continue;
            }
            takes.push(ty.map_or(UNKNOWN, |ty| self.lower(place, &tree, ty)));
        }
        let mut gives = self.returned(place, &tree, def.node);
        if is_async(&tree, def.node) {
            gives = self.types.add(Ty::Async(gives));
        }
        Sig { takes: self.types.list(&takes), gives, has_self }
    }

    /// The fields of a struct, a union or a variant; those without a name by their number. @param id: it.
    pub fn fields(&mut self, id: DefId) -> Arc<Vec<Field>> {
        if let Some(known) = self.fields.get(&id) {
            return Arc::clone(known);
        }
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let place = Place { owner: if def.kind == D::Variant { def.parent } else { id }, ..self.place(id) };
        let mut out = Vec::new();
        for list in tree.children(def.node).filter(|c| matches!(tree.kind(*c), N::Fields | N::TupleFields)) {
            let mut number = 0;
            for field in tree.children(list) {
                let is_off = super::items::is_off(&tree, field);
                let ty = tree.children(field).filter(|c| is_type(tree.kind(*c))).last();
                let ty = ty.map_or(UNKNOWN, |ty| self.lower(place, &tree, ty));
                let own = if tree.kind(list) == N::Fields { name(tree.name(field)) } else { name(&number.to_string()) };
                if !is_off {
                    number += 1;
                    let vis = if def.kind == D::Variant { Vis::Public } else { self.index.vis_of(&tree, field, def.scope) };
                    out.push(Field { name: own, ty, vis });
                }
            }
        }
        let out = Arc::new(out);
        self.fields.insert(id, Arc::clone(&out));
        out
    }

    /// @param id: an `impl`.
    pub fn header(&mut self, id: DefId) -> Header {
        if let Some(known) = self.headers.get(&id) {
            return *known;
        }
        self.headers.insert(id, Header { of: None, ty: UNKNOWN });
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let place = self.place(id);
        let types: Vec<Id> = tree.children(def.node).filter(|c| is_type(tree.kind(*c))).collect();
        let ty = types.last().map_or(UNKNOWN, |ty| self.lower(place, &tree, *ty));
        self.headers.insert(id, Header { of: None, ty });
        let of = if types.len() > 1 { self.trait_ref(place, ty, &tree, types[0]) } else { None };
        let header = Header { of, ty };
        self.headers.insert(id, header);
        header
    }

    /// The type that another name stands for, in the parameters of that name. @param id: the name's declaration.
    pub fn alias(&mut self, id: DefId) -> Option<T> {
        if let Some(known) = self.aliases.get(&id) {
            return *known;
        }
        self.aliases.insert(id, None);
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let of = tree.children(def.node).filter(|c| is_type(tree.kind(*c))).last();
        let of = of.map(|of| self.lower(self.place(id), &tree, of));
        self.aliases.insert(id, of);
        of
    }

    /// The type of a number that is a parameter, as a value. @param owner: the item; @param own: the parameter's name.
    pub fn param_value(&mut self, owner: DefId, own: Name) -> T {
        let mut at = Some(owner);
        while let Some(id) = at {
            let def = *self.index.def(id);
            let tree = Arc::clone(self.index.tree(def.tree));
            let found = tree.child(def.node, N::Generics).and_then(|list| tree.children(list).find(|p| tree.kind(*p) == N::ConstParam && name(tree.name(*p)) == own));
            if let Some(ty) = found.and_then(|param| tree.children(param).find(|c| is_type(tree.kind(*c)))) {
                return self.lower(self.place(id), &tree, ty);
            }
            at = self.around(id);
        }
        UNKNOWN
    }

    /// The type of a constant or a static. @param id: it.
    pub fn constant(&mut self, id: DefId) -> T {
        let def = *self.index.def(id);
        let tree = Arc::clone(self.index.tree(def.tree));
        let of = tree.children(def.node).find(|c| is_type(tree.kind(*c)));
        of.map_or(UNKNOWN, |of| self.lower(self.place(id), &tree, of))
    }
}

/// Whether a function is `async`. @param tree: its tree; @param node: the function.
pub fn is_async(tree: &Tree, node: Id) -> bool {
    let tok = tree.node(node).tok;
    if tok == NONE {
        return false;
    }
    let from = tree.node(node).from;
    let words = (from..tok.saturating_sub(1)).rev().map(|at| tree.tokens.raw(tree.tokens.all[at as usize]));
    words.take_while(|word| matches!(*word, "const" | "async" | "unsafe" | "safe" | "default" | "extern" | "gen") || word.ends_with('"')).any(|word| word == "async")
}

/// Each `impl Trait` in a node. @param tree: the tree; @param node: the node; @param out: gets them.
fn hidden(tree: &Tree, node: Id, out: &mut Vec<Id>) {
    for child in tree.children(node) {
        if tree.kind(child) == N::TImpl {
            out.push(child);
        }
        hidden(tree, child, out);
    }
}

/// The value of a number as written. @param text: the number.
pub fn int(text: &str) -> Option<u64> {
    let text: String = text.chars().filter(|c| *c != '_').collect();
    let (digits, radix) = match text.get(..2) {
        Some("0x") => (&text[2..], 16),
        Some("0o") => (&text[2..], 8),
        Some("0b") => (&text[2..], 2),
        _ => (&text[..], 10),
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    u64::from_str_radix(&digits[..end], radix).ok()
}
