//! What the crates of a project declare and where: modules, names, imports, macros at the places of items, and the `impl` blocks.
//! An [`Index`] may stand on another: a project's on the one of the standard library, that of a function's own items on the project's.

use super::cargo::{join, Package};
use super::projection;
use crate::threads;
use codegraph_extract::rust::lex::{self, Tok, Tokens, NONE};
use codegraph_extract::rust::macros::Rules;
use codegraph_extract::rust::parse::{parse, Read};
use codegraph_extract::rust::tree::{Id, Tree, N};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// A declaration, by its number.
pub type DefId = u32;
/// A tree of an [`Index`]: a file's, or what a macro gave.
pub type TreeId = u32;
/// A name, by its hash.
pub type Name = u64;

/// No declaration.
pub const NO_DEF: DefId = u32::MAX;
/// How deep macros may give macros.
const DEEPEST: u32 = 64;

/// The number of a name. @param text: the name.
pub const fn name(text: &str) -> Name {
    let bytes = text.as_bytes();
    let (mut hash, mut at) = (0xcbf2_9ce4_8422_2325u64, 0);
    while at < bytes.len() {
        hash = (hash ^ bytes[at] as u64).wrapping_mul(0x100_0000_01b3);
        at += 1;
    }
    hash
}

/// Hashes numbers that are hashes already, or that count up.
#[derive(Default)]
pub struct Plain(u64);

impl Hasher for Plain {
    fn finish(&self) -> u64 {
        self.0
    }

    /// Takes in bytes. @param bytes: the bytes.
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u64(*b as u64));
    }

    /// Takes in a number. @param n: the number.
    fn write_u8(&mut self, n: u8) {
        self.write_u64(n as u64);
    }

    /// Takes in a number. @param n: the number.
    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }

    /// Takes in a number. @param n: the number.
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    /// Takes in a number. @param n: the number.
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

pub type Map<K, V> = HashMap<K, V, BuildHasherDefault<Plain>>;
pub type Set<K> = HashSet<K, BuildHasherDefault<Plain>>;

/// The types that every crate has.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Prim {
    Bool,
    Char,
    Str,
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    F16,
    F32,
    F64,
    F128,
}

/// @param text: a name.
fn prim(text: &str) -> Option<Prim> {
    use Prim::*;
    let names = [
        ("bool", Bool), ("char", Char), ("str", Str), ("i8", I8), ("i16", I16), ("i32", I32), ("i64", I64), ("i128", I128), ("isize", Isize), ("u8", U8), ("u16", U16), ("u32", U32), ("u64", U64),
        ("u128", U128), ("usize", Usize), ("f16", F16), ("f32", F32), ("f64", F64), ("f128", F128),
    ];
    names.iter().find(|(n, _)| *n == text).map(|(_, p)| *p)
}

/// The type that a number names at its end: `1u8`. @param text: the number.
pub fn prim_at_end(text: &str) -> Option<Prim> {
    let at = text.rfind(['u', 'i', 'f'])?;
    prim(&text[at..])
}

/// What a declaration is.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum D {
    Mod,
    /// The items of a block in a function.
    Block,
    Fn,
    Struct,
    Enum,
    Union,
    Variant,
    Trait,
    Alias,
    Const,
    Static,
    Impl,
    Macro,
}

/// Who may see a declaration.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Vis {
    Public,
    /// A module and what is in it.
    In(DefId),
}

/// A declaration.
#[derive(Clone, Copy, Debug)]
pub struct Def {
    pub kind: D,
    pub name: Name,
    pub tree: TreeId,
    pub node: Id,
    /// What it is a part of: a module, a block, an `impl`, a trait or an enum.
    pub parent: DefId,
    /// The module or block it stands in.
    pub scope: DefId,
    pub vis: Vis,
    /// Whether it is left out where the project is built as usual.
    pub is_off: bool,
    /// Its place among the modules, the lists of members or the macros.
    pub(super) extra: u32,
}

/// A name of a crate that is not here, by hashes of its path.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Far {
    krate: u32,
    /// The first part of the crate's name: `tower` for `tower` and for `tower_service`.
    family: u32,
    last: u32,
    path: u32,
}

impl Far {
    /// @param krate: the name of a crate; @param family: the first part of it.
    fn of(krate: Name, family: Name) -> Far {
        let own = short(krate);
        Far { krate: own, family: short(family), last: own, path: own }
    }

    /// What a name in it leads to. @param next: the name.
    fn join(self, next: Name) -> Far {
        let last = short(next);
        Far { last, path: after(self.path, last), ..self }
    }

    /// Whether both can mean the same: a crate may have at its top what it declares deeper down, or what a crate of its family does. @param other: the other.
    fn is_same(self, other: Far) -> bool {
        // @param far: a path.
        let is_at_top = |far: Far| far.path == after(far.krate, far.last);
        self.path == other.path || self.family == other.family && self.last == other.last && (is_at_top(self) || is_at_top(other))
    }
}

/// @param name: a name's hash.
fn short(name: Name) -> u32 {
    (name ^ (name >> 32)) as u32
}

/// @param path: the hash of a path; @param next: that of its next name.
fn after(path: u32, next: u32) -> u32 {
    (path ^ next).wrapping_mul(0x9e37_79b1).rotate_left(13)
}

/// What a name leads to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Target {
    Def(DefId),
    Prim(Prim),
    /// Something of a crate that is not here.
    Outside(Far),
    /// Something that could not be found out.
    Unknown,
}

/// The three kinds of names.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ns {
    Types,
    Values,
    Macros,
}

const ALL: [Ns; 3] = [Ns::Types, Ns::Values, Ns::Macros];

/// A name in a module.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub target: Target,
    pub vis: Vis,
    /// A name that is declared goes before one that `*` brings, and both before one that is left out.
    rank: u8,
}

/// Where a path begins.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Start {
    Plain,
    /// `::`
    Root,
    /// `crate`, or the crate of a macro.
    Crate(DefId),
    /// `self`, or that many times `super`.
    Up(u32),
}

/// The names of a path.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Path {
    pub start: Start,
    pub names: Vec<Name>,
}

/// What `use` brings.
struct Import {
    path: Path,
    /// The name it gets; nothing for `*`.
    name: Option<Name>,
    vis: Vis,
    is_off: bool,
    /// `as _`
    is_unnamed: bool,
    /// `a::{self}` brings a module only.
    is_self: bool,
    found: [bool; 3],
    /// How often the module behind `*` had changed when its names were last taken.
    seen: u32,
}

/// The names of a module or a block.
#[derive(Default)]
pub struct Module {
    /// The module at the top of its crate.
    pub krate: DefId,
    names: [Map<Name, Entry>; 3],
    imports: Vec<Import>,
    /// Traits that have no name here: `use X as _`.
    pub unnamed: Vec<DefId>,
    /// The same of crates that are not here.
    unnamed_far: Vec<Far>,
    /// The folder of the modules in it.
    dir: String,
    /// Whether a `mod` names it.
    is_declared: bool,
    /// Whether `*` brings names of a crate that is not here.
    pub has_outside: bool,
    /// The macros that code in it, also in the modules in it, has without a path: `macro_rules!` of its own and of modules with `#[macro_use]`.
    textual: Map<Name, DefId>,
    changes: u32,
}

/// A crate that another one knows.
#[derive(Clone, Copy, Debug)]
pub enum Dep {
    Here(DefId),
    /// It is not here: the first part of its name.
    Outside(Name),
}

impl Dep {
    /// @param root: the module at its top, if it is here; @param package: the name of its package.
    pub fn of(root: Option<DefId>, package: &str) -> Dep {
        root.map_or_else(|| Dep::Outside(name(package.split(['-', '_']).next().unwrap_or(package))), Dep::Here)
    }
}

/// A crate, by the module at its top.
#[derive(Default)]
pub struct Crate {
    pub name: Name,
    /// The crates it knows by name.
    pub deps: Map<Name, Dep>,
    /// The crates whose macros it has without naming them.
    macros: Vec<DefId>,
    /// Whether no manifest says which crates it knows.
    is_loose: bool,
}

/// What an `impl` is for, as far as one look tells.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Head {
    Adt(DefId),
    Prim(Prim),
    Ref,
    Ptr,
    Tuple(u32),
    Slice,
    Array,
    Dyn(DefId),
    Fn,
    Never,
    /// Any type, or one that only a closer look tells.
    Any,
    Outside,
}

/// An `impl` block.
#[derive(Clone, Copy, Debug)]
pub struct Impl {
    pub def: DefId,
    pub head: Head,
}

/// A function's block or a constant's value in a file.
#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub start: u32,
    pub end: u32,
    pub def: DefId,
}

/// All of it.
#[derive(Default)]
pub struct Index {
    base: Option<Arc<Index>>,
    first_def: DefId,
    first_tree: TreeId,
    first_file: u32,
    pub defs: Vec<Def>,
    trees: Vec<Arc<Tree>>,
    /// The paths of the files, by their numbers.
    pub files: Vec<String>,
    modules: Vec<Module>,
    members: Vec<Vec<(Name, DefId)>>,
    macros: Vec<Rules>,
    crates: Map<DefId, Crate>,
    /// The crate that a file's `$crate` means.
    file_crates: Map<u32, DefId>,
    pub inherent: Map<Head, Vec<DefId>>,
    of_trait: Map<DefId, Vec<Impl>>,
    traits_with: Map<Name, Vec<DefId>>,
    /// The traits of crates that are not here for which there is an `impl`.
    far_traits: Vec<(Far, DefId)>,
    /// What stands for every other one.
    far_any: DefId,
    /// Functions and constants in the `impl` blocks of such traits, each with its block.
    far_members: Map<Name, Vec<(DefId, DefId)>>,
    /// The names in the `derive` of a type.
    pub derives: Map<DefId, Vec<Name>>,
    pub bodies: Map<u32, Vec<Body>>,
    /// The library that every crate has.
    pub std: DefId,
    pub core: DefId,
    /// Whether every name has what it means.
    is_whole: bool,
    /// Modules of the same name in the same place, of which a build has one: by the one that counts, the others.
    twins: Map<DefId, Vec<DefId>>,
    /// Whether what the module that counts does not have is looked for in the others.
    has_twins: bool,
}

impl Index {
    /// @param id: a declaration.
    pub fn def(&self, id: DefId) -> &Def {
        match &self.base {
            Some(base) if id < self.first_def => base.def(id),
            _ => &self.defs[(id - self.first_def) as usize],
        }
    }

    /// The number the next declaration gets.
    pub fn next_def(&self) -> DefId {
        self.first_def + self.defs.len() as DefId
    }

    /// The first declaration that is not of the index this one stands on.
    pub fn first(&self) -> DefId {
        self.first_def
    }

    /// @param id: a tree.
    pub fn tree(&self, id: TreeId) -> &Arc<Tree> {
        match &self.base {
            Some(base) if id < self.first_tree => base.tree(id),
            _ => &self.trees[(id - self.first_tree) as usize],
        }
    }

    /// @param file: a file's number.
    pub fn file(&self, file: u32) -> &str {
        match &self.base {
            Some(base) if file < self.first_file => base.file(file),
            _ => &self.files[(file - self.first_file) as usize],
        }
    }

    /// The number of the first file that is not of the index this one stands on.
    pub fn first_file(&self) -> u32 {
        self.first_file
    }

    /// Whether a declaration is of the standard library. @param id: the declaration.
    pub fn is_std(&self, id: DefId) -> bool {
        self.base.as_ref().map_or(self.first_def == 0 && self.std != NO_DEF && self.base.is_none(), |base| id < self.first_def && base.is_std(id))
    }

    /// @param id: a module or a block.
    pub fn module(&self, id: DefId) -> &Module {
        match &self.base {
            Some(base) if id < self.first_def => base.module(id),
            _ => &self.modules[self.def(id).extra as usize],
        }
    }

    /// What an `impl`, a trait or an enum holds. @param id: it.
    pub fn members(&self, id: DefId) -> &[(Name, DefId)] {
        match &self.base {
            Some(base) if id < self.first_def => base.members(id),
            _ if matches!(self.def(id).kind, D::Impl | D::Trait | D::Enum) => &self.members[self.def(id).extra as usize],
            _ => &[],
        }
    }

    /// A member by its name; one that is left out only if there is no other. @param id: an `impl`, a trait or an enum; @param name: the name; @param is: whether it is what is looked for.
    pub fn member(&self, id: DefId, name: Name, is: impl Fn(D) -> bool) -> Option<DefId> {
        let mut found = None;
        for (_, member) in self.members(id).iter().filter(|(n, _)| *n == name) {
            let def = self.def(*member);
            if is(def.kind) {
                if !def.is_off {
                    return Some(*member);
                }
                found = found.or(Some(*member));
            }
        }
        found
    }

    /// @param id: a macro.
    pub fn rules(&self, id: DefId) -> &Rules {
        match &self.base {
            Some(base) if id < self.first_def => base.rules(id),
            _ => &self.macros[self.def(id).extra as usize],
        }
    }

    /// @param root: the module at the top of a crate.
    pub fn krate(&self, root: DefId) -> Option<&Crate> {
        self.crates.get(&root).or_else(|| self.base.as_ref()?.krate(root))
    }

    /// The crate a file belongs to, as `$crate` has it. @param file: the file.
    pub fn crate_of_file(&self, file: u32) -> DefId {
        self.file_crates.get(&file).copied().or_else(|| Some(self.base.as_ref()?.crate_of_file(file))).unwrap_or(NO_DEF)
    }

    /// The `impl` blocks of a trait. @param id: the trait; @param each: gets them.
    pub fn impls_of(&self, id: DefId, each: &mut dyn FnMut(Impl)) {
        if let Some(base) = &self.base {
            base.impls_of(id, each);
        }
        self.of_trait.get(&id).into_iter().flatten().for_each(|found| each(*found));
    }

    /// The `impl` blocks without a trait for a type. @param head: the type; @param each: gets them.
    pub fn impls_for(&self, head: Head, each: &mut dyn FnMut(DefId)) {
        if let Some(base) = &self.base {
            base.impls_for(head, each);
        }
        self.inherent.get(&head).into_iter().flatten().for_each(|found| each(*found));
    }

    /// The traits that have a function or a constant of a name. @param name: the name; @param each: gets them.
    pub fn traits_with(&self, name: Name, each: &mut dyn FnMut(DefId)) {
        if let Some(base) = &self.base {
            base.traits_with(name, each);
        }
        self.traits_with.get(&name).into_iter().flatten().for_each(|found| each(*found));
    }

    /// A trait of a crate that is not here. @param far: its path.
    pub fn far_trait(&self, far: Far) -> DefId {
        self.known_far(far).unwrap_or_else(|| self.any_far())
    }

    /// The same, if there is an `impl` for it. @param far: its path.
    pub fn known_far(&self, far: Far) -> Option<DefId> {
        let found = self.far_traits.iter().find(|(known, _)| known.is_same(far)).map(|(_, id)| *id);
        found.or_else(|| self.base.as_ref()?.known_far(far))
    }

    /// What stands for the traits of crates that are not here and that nothing here has.
    fn any_far(&self) -> DefId {
        match &self.base {
            Some(base) if self.far_any == NO_DEF => base.any_far(),
            _ => self.far_any,
        }
    }

    /// Whether a trait is of a crate that is not here. @param id: the trait.
    pub fn is_far(&self, id: DefId) -> bool {
        let def = self.def(id);
        def.kind == D::Trait && self.tree(def.tree).tokens.sources[0].file == NO_FILE
    }

    /// Functions and constants of a name in the `impl` blocks of traits that are not here. @param name: the name; @param each: gets the block and the member.
    pub fn far_members(&self, name: Name, each: &mut dyn FnMut(DefId, DefId)) {
        if let Some(base) = &self.base {
            base.far_members(name, each);
        }
        self.far_members.get(&name).into_iter().flatten().for_each(|(of, member)| each(*of, *member));
    }

    /// The `impl` blocks of traits that are not here for a type. @param head: the type at first look; @param each: gets them.
    pub fn far_impls(&self, head: Head, each: &mut dyn FnMut(DefId)) {
        for (_, id) in &self.far_traits {
            self.impls_of(*id, &mut |found| {
                if found.head == head {
                    each(found.def);
                }
            });
        }
        if let Some(base) = &self.base {
            base.far_impls(head, each);
        }
    }

    /// @param id: a type.
    pub fn derives(&self, id: DefId) -> &[Name] {
        match &self.base {
            Some(base) if id < self.first_def => base.derives(id),
            _ => self.derives.get(&id).map_or(&[], Vec::as_slice),
        }
    }

    /// The name of a declaration as written. @param id: the declaration.
    pub fn text(&self, id: DefId) -> &str {
        let def = self.def(id);
        self.tree(def.tree).name(def.node)
    }

    /// The file and the first byte of a declaration's name, if it is written in one. @param id: the declaration.
    pub fn written_at(&self, id: DefId) -> Option<(u32, u32)> {
        let def = self.def(id);
        let tree = self.tree(def.tree);
        let token = tree.tokens.all.get(tree.node(def.node).tok as usize)?;
        let file = tree.tokens.sources[token.source as usize].file;
        (file != u32::MAX).then_some((file, token.start))
    }

    /// The module that a module or block stands in. @param id: it.
    pub fn outer(&self, id: DefId) -> Option<DefId> {
        Some(self.def(id).parent).filter(|parent| *parent != NO_DEF)
    }

    /// The nearest module, past blocks. @param id: a module or a block.
    pub fn module_of(&self, mut id: DefId) -> DefId {
        while self.def(id).kind == D::Block {
            id = self.def(id).parent;
        }
        id
    }

    /// Whether a module may see something. @param vis: who may; @param from: the module.
    pub fn may_see(&self, vis: Vis, from: DefId) -> bool {
        let Vis::In(outer) = vis else { return true };
        let mut at = Some(from);
        while let Some(id) = at {
            if id == outer {
                return true;
            }
            at = self.outer(id);
        }
        false
    }

    /// A name in a module, without looking around it. @param module: the module; @param name: the name; @param ns: what kind of name.
    pub fn in_module(&self, module: DefId, name: Name, ns: Ns) -> Option<Entry> {
        self.module(module).names[ns as usize].get(&name).copied()
    }

    /// A name that a module does not have and one that stands in its place in another build does. @param module: the module; @param name: the name; @param ns: what kind of name.
    fn in_twin(&self, module: DefId, name: Name, ns: Ns) -> Option<Entry> {
        self.twins.get(&module)?.iter().find_map(|twin| self.in_module(*twin, name, ns))
    }

    /// A macro that code has without a path because of the module it is in. @param module: the module; @param name: the macro.
    pub fn textual(&self, module: DefId, name: Name) -> Option<DefId> {
        self.module(module).textual.get(&name).copied()
    }

    /// The names of a kind that a module has. @param module: the module; @param ns: the kind.
    pub fn names(&self, module: DefId, ns: Ns) -> impl Iterator<Item = (Name, Entry)> + '_ {
        self.module(module).names[ns as usize].iter().map(|(n, e)| (*n, *e))
    }

    /// What a name means at a place: in its block, in its module, as a crate, or as something every crate has. @param from: the module or block; @param name: the name; @param ns: what kind of name.
    pub fn lookup(&self, from: DefId, name: Name, ns: Ns) -> Option<Target> {
        let mut at = from;
        loop {
            if let Some(entry) = self.in_module(at, name, ns) {
                return Some(entry.target);
            }
            if self.def(at).kind != D::Block {
                break;
            }
            at = self.def(at).parent;
        }
        if ns == Ns::Types {
            if let Some(found) = self.crate_named(from, name) {
                return Some(found);
            }
        }
        if let Some(entry) = self.of_prelude(name, ns) {
            return Some(entry);
        }
        if ns == Ns::Types {
            if let Some(prim) = PRIMS.iter().find(|(n, _)| *n == name) {
                return Some(Target::Prim(prim.1));
            }
        }
        if ns == Ns::Macros {
            let own = self.krate(self.module(at).krate).into_iter().flat_map(|krate| krate.macros.iter().copied());
            let found = own.chain([self.std, self.core]).filter(|root| *root != NO_DEF).find_map(|root| self.in_module(root, name, Ns::Macros));
            if found.is_some() {
                return found.map(|entry| entry.target);
            }
        }
        self.module(at).has_outside.then_some(if ns == Ns::Types { Target::Outside(Far::of(name, name)) } else { Target::Unknown })
    }

    /// A crate by its name in code. @param from: a module that names it; @param name: the name.
    fn crate_named(&self, from: DefId, name: Name) -> Option<Target> {
        let root = self.module(from).krate;
        match self.krate(root).and_then(|krate| krate.deps.get(&name)) {
            Some(Dep::Here(root)) => Some(Target::Def(*root)),
            Some(Dep::Outside(family)) => Some(Target::Outside(Far::of(name, *family))),
            None => None,
        }
    }

    /// What every module has without asking. @param name: the name; @param ns: what kind of name.
    fn of_prelude(&self, name: Name, ns: Ns) -> Option<Target> {
        let prelude = self.prelude()?;
        self.in_module(prelude, name, ns).map(|entry| entry.target)
    }

    /// The module whose names every module has.
    pub fn prelude(&self) -> Option<DefId> {
        // @param module: a module; @param child: the name of one in it.
        let step = |module: DefId, child: Name| match self.in_module(module, child, Ns::Types)?.target {
            Target::Def(id) if self.def(id).kind == D::Mod => Some(id),
            _ => None,
        };
        let root = if self.std != NO_DEF { self.std } else { return None };
        let prelude = step(root, name("prelude"))?;
        step(prelude, name("rust_2021")).or_else(|| step(prelude, name("v1")))
    }

    /// Follows a path as far as modules, enums and names go: what it leads to, and how many names are left. @param from: the module or block it stands in; @param path: the path; @param ns: what kind of name its last one is.
    pub fn resolve(&self, from: DefId, path: &Path, ns: Ns) -> Option<(Target, usize)> {
        let count = path.names.len();
        // @param at: the place of a name in the path.
        let ns_of = |at: usize| if at + 1 == count { ns } else { Ns::Types };
        let (mut at, mut here) = match path.start {
            Start::Plain => {
                let first = *path.names.first()?;
                let is_far = || count > 1 && self.is_whole && self.krate(self.module(from).krate).is_some_and(|krate| krate.is_loose);
                (1, self.lookup(from, first, ns_of(0)).or_else(|| is_far().then(|| Target::Outside(Far::of(first, first))))?)
            }
            Start::Root => {
                let first = *path.names.first()?;
                let root = self.module(from).krate;
                let found = self.crate_named(from, first).or_else(|| self.in_module(root, first, ns_of(0)).map(|e| e.target));
                (1, found?)
            }
            Start::Crate(root) if root == NO_DEF => return Some((Target::Unknown, count)),
            Start::Crate(root) => (0, Target::Def(root)),
            Start::Up(levels) => {
                let mut module = self.module_of(from);
                for _ in 0..levels {
                    module = self.module_of(self.outer(module)?);
                }
                (0, Target::Def(module))
            }
        };
        while at < count {
            let next = path.names[at];
            let id = match here {
                Target::Def(id) => id,
                Target::Outside(far) => {
                    here = Target::Outside(far.join(next));
                    at += 1;
                    continue;
                }
                _ => return Some((here, count - at)),
            };
            match self.def(id).kind {
                D::Mod => match self.in_module(id, next, ns_of(at)) {
                    Some(entry) => here = entry.target,
                    None if self.has_twins && self.in_twin(id, next, ns_of(at)).is_some() => here = self.in_twin(id, next, ns_of(at)).map_or(Target::Unknown, |entry| entry.target),
                    None if self.module(id).has_outside => here = Target::Unknown,
                    None => return None,
                },
                D::Enum => match self.member(id, next, |kind| kind == D::Variant) {
                    Some(variant) => here = Target::Def(variant),
                    None => return Some((here, count - at)),
                },
                _ => return Some((here, count - at)),
            }
            at += 1;
        }
        if let (Target::Def(id), Start::Plain, [one], Ns::Types) = (here, path.start, path.names.as_slice(), ns) {
            if self.def(id).kind == D::Mod {
                if let Some(prim) = PRIMS.iter().find(|(n, _)| n == one) {
                    here = Target::Prim(prim.1);
                }
            }
        }
        Some((here, 0))
    }

    /// The names of a path node, without what stands in `<…>`. @param tree: the tree; @param node: a path or the path of a `use`.
    pub fn path_of(&self, tree: &Tree, node: Id) -> Path {
        let mut out = Path { start: Start::Plain, names: Vec::new() };
        for part in tree.children(node) {
            match tree.kind(part) {
                N::Root => out.start = Start::Root,
                N::Seg => self.add_name(tree, tree.node(part).tok, &mut out),
                _ => {}
            }
        }
        out
    }

    /// @param tree: the tree; @param tok: the token of the next name; @param out: the path.
    pub fn add_name(&self, tree: &Tree, tok: Tok, out: &mut Path) {
        if tok == NONE {
            return;
        }
        let token = tree.tokens.all[tok as usize];
        let is_first = out.names.is_empty();
        match tree.tokens.raw(token) {
            "$crate" if is_first => out.start = Start::Crate(self.crate_of_file(tree.tokens.sources[token.source as usize].file)),
            "crate" if is_first => out.start = Start::Crate(self.crate_of_file(tree.tokens.sources[token.source as usize].file)),
            "self" if is_first && out.start == Start::Plain => out.start = Start::Up(0),
            "super" if is_first => {
                out.start = match out.start {
                    Start::Up(n) => Start::Up(n + 1),
                    _ => Start::Up(1),
                }
            }
            _ => out.names.push(name(tree.tokens.text(tok))),
        }
    }

    /// Who may see an item or a field. @param tree: the tree; @param node: it; @param module: the module it stands in.
    pub fn vis_of(&self, tree: &Tree, node: Id, module: DefId) -> Vis {
        let Some(vis) = tree.child(node, N::Vis) else { return Vis::In(self.module_of(module)) };
        let range = tree.node(vis);
        if range.to - range.from == 1 {
            return Vis::Public;
        }
        match tree.tokens.text(range.from + 2) {
            "self" => Vis::In(module),
            "super" => Vis::In(self.outer(module).unwrap_or(module)),
            _ => Vis::In(self.module(module).krate),
        }
    }

    /// The traits that may be used at a place without naming them. @param from: the module or block.
    pub fn traits_in(&self, from: DefId) -> Set<DefId> {
        let mut out = Set::default();
        let mut at = from;
        // @param module: a module whose names count here; @param out: gets its traits.
        let take = |module: &Module, out: &mut Set<DefId>| {
            let named = module.names[Ns::Types as usize].values().filter_map(|e| if let Target::Def(id) = e.target { Some(id) } else { None });
            out.extend(named.chain(module.unnamed.iter().copied()).filter(|id| self.def(*id).kind == D::Trait));
            let far = module.names[Ns::Types as usize].values().filter_map(|e| if let Target::Outside(far) = e.target { Some(far) } else { None });
            out.extend(far.chain(module.unnamed_far.iter().copied()).filter_map(|far| self.known_far(far)));
            if module.has_outside {
                self.all_far(out);
            }
        };
        loop {
            take(self.module(at), &mut out);
            if self.def(at).kind != D::Block {
                break;
            }
            at = self.def(at).parent;
        }
        if let Some(prelude) = self.prelude() {
            take(self.module(prelude), &mut out);
        }
        out
    }

    /// @param out: gets every trait of other crates that has an `impl` here.
    fn all_far(&self, out: &mut Set<DefId>) {
        out.extend(self.far_traits.iter().map(|(_, id)| *id));
        if let Some(base) = &self.base {
            base.all_far(out);
        }
    }
}

/// The file that the traits of other crates are said to be in.
const NO_FILE: u32 = u32::MAX;

static PRIMS: std::sync::LazyLock<Vec<(Name, Prim)>> = std::sync::LazyLock::new(|| {
    ["bool", "char", "str", "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f16", "f32", "f64", "f128"].iter().filter_map(|n| Some((name(n), prim(n)?))).collect()
});

/// What the attributes of an item say.
#[derive(Default)]
struct Attrs {
    is_off: bool,
    path: Option<String>,
    derives: Vec<Name>,
    takes_macros: bool,
    is_exported: bool,
}

/// Whether a condition holds on Linux with every feature. Of what only a build script knows, `x = "64"` holds and `x = "32"` does not. @param tokens: the tokens; @param at: where it begins; @param end: where it ends.
fn holds(tokens: &Tokens, mut at: Tok, mut end: Tok) -> bool {
    while at < end && tokens.kind(at) == lex::Kind::OpenPart {
        at += 1;
        end -= 1;
    }
    let word = tokens.text(at);
    let is_list = at + 1 < end && tokens.text(at + 1) == "(";
    if is_list {
        let close = tokens.mates[at as usize + 1];
        let mut parts = Vec::new();
        let mut from = at + 2;
        while from < close {
            let mut to = from;
            while to < close && tokens.text(to) != "," {
                to = if matches!(tokens.kind(to), lex::Kind::Open | lex::Kind::OpenPart) { tokens.mates[to as usize] + 1 } else { to + 1 };
            }
            parts.push(holds(tokens, from, to));
            from = to + 1;
        }
        return match word {
            "not" => !parts.first().copied().unwrap_or(false),
            "all" => parts.iter().all(|p| *p),
            "any" => parts.iter().any(|p| *p),
            _ => false,
        };
    }
    let value = if at + 2 < end && tokens.text(at + 1) == "=" { tokens.text(at + 2).trim_matches('"') } else { "" };
    match word {
        "feature" | "target_has_atomic" | "target_has_atomic_load_store" => true,
        "test" | "unix" | "debug_assertions" | "true" => true,
        "target_os" => value == "linux",
        "target_family" => value == "unix",
        "target_env" => value == "gnu",
        "target_arch" => value == "x86_64",
        "target_pointer_width" => value == "64",
        "target_endian" => value == "little",
        "panic" => value == "unwind",
        "target_vendor" => value == "unknown",
        "target_feature" => matches!(value, "sse" | "sse2" | "fxsr"),
        _ => value == "64",
    }
}

/// The parts of `cfg_if! { … }` or `cfg_select! { … }`, each with whether it is the one that counts; nothing where it is neither. @param tokens: the tokens; @param own: the macro's name; @param range: what its brackets hold.
pub fn choices(tokens: &Tokens, own: Name, range: (Tok, Tok)) -> Option<Vec<(bool, (Tok, Tok))>> {
    let is_select = own == name("cfg_select");
    if !is_select && own != name("cfg_if") {
        return None;
    }
    let mut out: Vec<(bool, (Tok, Tok))> = Vec::new();
    let (mut at, end) = range;
    while at < end {
        // @param at: where to begin; @param text: a sign.
        let find = |mut at: Tok, text: &str| {
            while at < end && tokens.text(at) != text {
                at = if tokens.kind(at) == lex::Kind::Open { tokens.mates[at as usize] + 1 } else { at + 1 };
            }
            at
        };
        let (holds, open) = if is_select {
            let mut arrow = find(at, "=");
            while arrow + 1 < end && tokens.text(arrow + 1) != ">" {
                arrow = find(arrow + 1, "=");
            }
            (tokens.text(at) == "_" || self::holds(tokens, at, arrow), arrow + 2)
        } else {
            let bracket = find(at, "[");
            let brace = find(at, "{");
            let is_asked = bracket + 2 < brace && tokens.text(bracket + 2) == "(";
            (!is_asked || self::holds(tokens, bracket + 3, tokens.mates[bracket as usize + 2]), brace)
        };
        if open >= end {
            return None;
        }
        let is_first = holds && !out.iter().any(|(is_on, _)| *is_on);
        if tokens.text(open) == "{" {
            let close = tokens.mates[open as usize];
            out.push((is_first, (open + 1, close)));
            at = close + 1;
        } else {
            at = find(open, ",");
            out.push((is_first, (open, at)));
        }
        at += (at < end && tokens.text(at) == ",") as Tok;
    }
    Some(out)
}

/// Whether something is left out by its own attributes. @param tree: the tree; @param node: the item, statement, arm or field.
pub fn is_off(tree: &Tree, node: Id) -> bool {
    tree.children(node).take_while(|c| tree.kind(*c) == N::Attr).any(|attr| tree.name(attr) == "cfg" && is_false(tree, attr))
}

/// Whether the standard library does not let others use a function yet. @param tree: the tree; @param node: the function.
fn is_unstable(tree: &Tree, node: Id) -> bool {
    tree.children(node).take_while(|c| tree.kind(*c) == N::Attr).any(|attr| tree.name(attr) == "unstable")
}

/// @param tree: the tree; @param attr: a `cfg` or `cfg_attr`.
fn is_false(tree: &Tree, attr: Id) -> bool {
    let open = tree.node(attr).tok + 1;
    match tree.tokens.mate(open) {
        Some(close) if close > open + 1 => !holds(&tree.tokens, open + 1, close),
        _ => false,
    }
}

/// @param tree: the tree; @param node: an item.
fn attrs(tree: &Tree, node: Id) -> Attrs {
    let mut out = Attrs::default();
    for attr in tree.children(node).take_while(|c| tree.kind(*c) == N::Attr) {
        let tok = tree.node(attr).tok;
        let end = tree.tokens.mates[tok as usize - 1];
        match tree.name(attr) {
            "cfg" => out.is_off |= is_false(tree, attr),
            "cfg_attr" if !is_false(tree, attr) => {
                let close = tree.tokens.mates.get(tok as usize + 1).copied().unwrap_or(end).min(end);
                let word = (tok + 2..close).find(|at| matches!(tree.tokens.text(*at), "path" | "derive"));
                if let Some(at) = word {
                    attribute(tree, at, close, &mut out);
                }
            }
            _ => attribute(tree, tok, end, &mut out),
        }
    }
    out
}

/// @param tree: the tree; @param tok: the attribute's name; @param end: where it ends; @param out: gets what it says.
fn attribute(tree: &Tree, tok: Tok, end: Tok, out: &mut Attrs) {
    let tokens = &tree.tokens;
    match tokens.text(tok) {
        "path" if tok + 2 < end => out.path = Some(tokens.text(tok + 2).trim_matches('"').to_string()),
        "derive" | "derive_const" => out.derives.extend((tok + 2..end).filter(|at| tokens.kind(*at) == lex::Kind::Name && !(at + 1 < end && tokens.text(at + 1) == ":")).map(|at| name(tokens.text(at)))),
        "macro_use" => out.takes_macros = true,
        "macro_export" => out.is_exported = true,
        _ => {}
    }
}

/// A macro call at the place of an item whose macro was not known yet.
#[derive(Clone, Copy)]
struct Pending {
    /// A module, an `impl` or a trait.
    place: DefId,
    tree: TreeId,
    node: Id,
    is_off: bool,
    depth: u32,
}

/// What the items that a macro gives are more than what is written.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Gives {
    Plain,
    /// Types that `project()` looks into.
    Pinned,
    /// Statics that each thread has its own of: [`Def::extra`] is 1.
    Local,
}

/// How far [`Builder::settle`] is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Looks {
    /// Only macros that are known are followed.
    Known,
    /// What a macro that is not known is given counts as what it gives.
    Unknown,
    /// An import that is not found is of something that is not here.
    Last,
}

/// A name that `extern crate` gives a crate.
struct NamedCrate {
    /// The crate that says so.
    root: DefId,
    /// The crate that is named; nothing for `self`.
    krate: Option<Name>,
    own: Name,
    takes_macros: bool,
}

/// The path of a file and what is in it.
pub type FileText = (String, Arc<str>);

/// Puts an [`Index`] together.
pub struct Builder {
    pub index: Index,
    file_trees: HashMap<String, TreeId>,
    pub reached: HashSet<String>,
    /// The crates whose folder holds the modules that no file declares.
    homes: Vec<DefId>,
    pending: Vec<Pending>,
    named_crates: Vec<NamedCrate>,
    /// The macros by the order in which they are written, as far as they reach.
    textual: Vec<(Name, DefId)>,
    impls: Vec<DefId>,
    marks: u32,
}

impl Builder {
    /// @param base: the index it stands on; @param files: the files there are.
    pub fn new(base: Option<Arc<Index>>, files: &[FileText]) -> Builder {
        let mut index = Index { std: NO_DEF, core: NO_DEF, far_any: NO_DEF, ..Index::default() };
        if let Some(base) = base {
            (index.first_def, index.first_tree, index.first_file) = (base.next_def(), base.first_tree + base.trees.len() as TreeId, base.first_file + base.files.len() as u32);
            (index.std, index.core) = (base.std, base.core);
            index.base = Some(base);
        }
        let numbered: Vec<(u32, &Arc<str>)> = (index.first_file..).zip(files.iter().map(|(_, text)| text)).collect();
        index.trees = threads::map(&numbered, 16, |(number, text)| {
            let tokens = Arc::new(lex::mended(text, *number));
            Arc::new(parse(&tokens, tokens.run(), Read::Items, true))
        });
        index.files = files.iter().map(|(path, _)| path.clone()).collect();
        let file_trees = index.files.iter().cloned().zip(index.first_tree..).collect();
        Builder { index, file_trees, reached: HashSet::new(), homes: Vec::new(), pending: Vec::new(), named_crates: Vec::new(), textual: Vec::new(), impls: Vec::new(), marks: 1 }
    }

    /// @param tree: a tree to keep.
    pub(super) fn add_tree(&mut self, tree: Arc<Tree>) -> TreeId {
        self.index.trees.push(tree);
        self.index.first_tree + self.index.trees.len() as TreeId - 1
    }

    /// @param def: a declaration to keep.
    fn add(&mut self, def: Def) -> DefId {
        self.index.defs.push(def);
        self.index.next_def() - 1
    }

    /// A new module. @param def: its declaration; @param krate: its crate, or itself if there is none yet; @param dir: the folder of the modules in it.
    pub(super) fn add_module(&mut self, def: Def, krate: Option<DefId>, dir: String) -> DefId {
        let extra = self.index.modules.len() as u32;
        let id = self.add(Def { extra, ..def });
        self.index.modules.push(Module { krate: krate.unwrap_or(id), dir, is_declared: true, ..Module::default() });
        id
    }

    /// Reads a crate from its first file on. @param root: the file; @param named: its name in code, if others may name it.
    pub fn add_crate(&mut self, root: &str, named: &str) -> Option<DefId> {
        let tree = *self.file_trees.get(root)?;
        let file = self.index.tree(tree).tokens.sources[0].file;
        let node = self.index.tree(tree).root;
        let dir = root.rsplit_once('/').map_or("", |(dir, _)| dir).to_string();
        let def = Def { kind: D::Mod, name: name(named), tree, node, parent: NO_DEF, scope: NO_DEF, vis: Vis::Public, is_off: false, extra: 0 };
        let id = self.add_module(def, None, dir);
        self.index.file_crates.entry(file).or_insert(id);
        self.index.crates.insert(id, Crate { name: name(named), ..Crate::default() });
        self.reached.insert(root.to_string());
        self.textual.clear();
        self.items(id, tree, node, false, 0);
        Some(id)
    }

    /// Tells a crate which others it knows. @param root: the crate; @param deps: their names, and where they are if they are here.
    pub fn add_deps(&mut self, root: DefId, deps: impl IntoIterator<Item = (Name, Dep)>) {
        if let Some(krate) = self.index.crates.get_mut(&root) {
            krate.deps.extend(deps);
        }
    }

    /// Gives a module a name. @param module: the module; @param ns: what kind of name; @param name: the name; @param entry: what it means.
    fn put(&mut self, module: DefId, ns: Ns, name: Name, entry: Entry) -> bool {
        let extra = self.index.defs[(module - self.index.first_def) as usize].extra as usize;
        let old = self.index.modules[extra].names[ns as usize].get(&name).copied();
        let is_new = old.is_none_or(|old| old.rank < entry.rank);
        if let (Some(Target::Def(old)), Target::Def(new)) = (old.map(|old| old.target), entry.target) {
            let is_own = [old, new].iter().all(|id| self.index.def(*id).kind == D::Mod && self.index.def(*id).parent == module && self.index.module(*id).is_declared);
            if is_own && old != new {
                let (one, other) = if is_new { (new, old) } else { (old, new) };
                let mut others = self.index.twins.remove(&one).unwrap_or_default();
                others.push(other);
                others.extend(self.index.twins.remove(&other).unwrap_or_default());
                self.index.twins.insert(one, others);
            }
        }
        let module = &mut self.index.modules[extra];
        if is_new {
            module.names[ns as usize].insert(name, entry);
            module.changes += 1;
        }
        is_new
    }

    /// Takes in the items of a node. @param module: the module they are in; @param tree: the tree; @param node: the node; @param is_off: whether all of it is left out; @param depth: how many macros gave it.
    fn items(&mut self, module: DefId, tree: TreeId, node: Id, is_off: bool, depth: u32) {
        let nodes = Arc::clone(self.index.tree(tree));
        let is_off = is_off || nodes.children(node).any(|c| nodes.kind(c) == N::Attr && nodes.name(c) == "cfg" && is_false(&nodes, c));
        for item in nodes.children(node) {
            self.item(module, tree, &nodes, item, is_off, depth);
        }
    }

    /// Takes in one item. @param module: the module it is in; @param tree: the tree; @param nodes: its nodes; @param item: the item; @param is_off: whether what it is in is left out; @param depth: how many macros gave it.
    pub(super) fn item(&mut self, module: DefId, tree: TreeId, nodes: &Arc<Tree>, item: Id, is_off: bool, depth: u32) {
        let kind = match nodes.kind(item) {
            N::Mod => D::Mod,
            N::ModFile => D::Mod,
            N::Fn => D::Fn,
            N::Struct => D::Struct,
            N::Enum => D::Enum,
            N::Union => D::Union,
            N::Trait => D::Trait,
            N::Alias => D::Alias,
            N::Const => D::Const,
            N::Static => D::Static,
            N::Impl => D::Impl,
            N::MacroRules => D::Macro,
            N::Use => return self.import(module, nodes, item, is_off),
            N::ExternCrate => return self.extern_crate(module, nodes, item, is_off),
            N::ExternBlock => {
                let is_off = is_off || attrs(nodes, item).is_off;
                for inner in nodes.children(item) {
                    self.item(module, tree, nodes, inner, is_off, depth);
                }
                return;
            }
            N::MacroCall => return self.macro_call(Pending { place: module, tree, node: item, is_off: is_off || attrs(nodes, item).is_off, depth }, true, false),
            _ => return,
        };
        let attrs = attrs(nodes, item);
        let is_off = is_off || attrs.is_off;
        let own = name(nodes.name(item));
        let vis = self.index.vis_of(nodes, item, module);
        let def = Def { kind, name: own, tree, node: item, parent: module, scope: module, vis, is_off, extra: 0 };
        if matches!(kind, D::Struct | D::Enum) && nodes.children(item).any(|c| nodes.kind(c) == N::Attr && nodes.name(c) == "pin_project") {
            self.projection(module, nodes, item, is_off, false);
        }
        // @param id: the item.
        let entry = |id: DefId| Entry { target: Target::Def(id), vis, rank: if is_off { 1 } else { 3 } };
        match kind {
            D::Mod => {
                let id = self.module_item(def, nodes, &attrs, depth);
                self.put(module, Ns::Types, own, entry(id));
            }
            D::Impl | D::Trait | D::Enum => {
                let extra = self.index.members.len() as u32;
                self.index.members.push(Vec::new());
                let id = self.add(Def { extra, ..def });
                match kind {
                    D::Impl => self.impls.push(id),
                    _ => _ = self.put(module, Ns::Types, own, entry(id)),
                }
                if kind == D::Enum {
                    self.variants(id, def, nodes);
                    self.index.derives.insert(id, attrs.derives);
                } else {
                    self.member_items(id, tree, nodes, item, is_off, depth);
                }
            }
            D::Macro => {
                let groups: Vec<(Tok, Tok)> = nodes.children(item).filter(|c| nodes.kind(*c) == N::Group).map(|g| (nodes.node(g).from, nodes.node(g).to)).collect();
                let extra = self.index.macros.len() as u32;
                self.index.macros.push(Rules::new(&nodes.tokens, &groups));
                let id = self.add(Def { extra, ..def });
                let is_new = nodes.tokens.text(nodes.node(item).tok - 1) == "macro";
                if is_new {
                    self.put(module, Ns::Macros, own, entry(id));
                    return;
                }
                if !is_off || !self.textual.iter().any(|(n, _)| *n == own) {
                    self.textual.push((own, id));
                    let extra = self.index.def(module).extra as usize;
                    self.index.modules[extra].textual.insert(own, id);
                }
                let root = self.index.module(module).krate;
                if attrs.is_exported && self.index.first_def <= root {
                    self.put(root, Ns::Macros, own, Entry { vis: Vis::Public, ..entry(id) });
                }
                self.put(module, Ns::Macros, own, Entry { rank: 0, ..entry(id) });
            }
            _ => {
                let id = self.add(def);
                let is_type = matches!(kind, D::Struct | D::Union | D::Alias);
                if is_type {
                    self.put(module, Ns::Types, own, entry(id));
                }
                let is_value = matches!(kind, D::Fn | D::Const | D::Static) || kind == D::Struct && nodes.child(item, N::Fields).is_none();
                if is_value {
                    self.put(module, Ns::Values, own, entry(id));
                }
                if matches!(kind, D::Struct | D::Union) {
                    self.index.derives.insert(id, attrs.derives);
                }
            }
        }
    }

    /// The variants of an enum. @param id: the enum; @param of: its declaration; @param nodes: its tree.
    fn variants(&mut self, id: DefId, of: Def, nodes: &Tree) {
        for variant in nodes.children(of.node).filter(|c| nodes.kind(*c) == N::Variant) {
            let own = name(nodes.name(variant));
            let is_off = of.is_off || is_off(nodes, variant);
            let member = self.add(Def { kind: D::Variant, name: own, node: variant, parent: id, is_off, ..of });
            self.member(id, own, member);
        }
    }

    /// @param id: an `impl`, a trait or an enum; @param name: a member's name; @param member: the member.
    fn member(&mut self, id: DefId, name: Name, member: DefId) {
        let extra = self.index.defs[(id - self.index.first_def) as usize].extra as usize;
        self.index.members[extra].push((name, member));
    }

    /// Takes in what stands in an `impl` or a trait. @param id: it; @param tree: the tree; @param nodes: its nodes; @param node: whose children they are; @param is_off: whether all is left out; @param depth: how many macros gave it.
    fn member_items(&mut self, id: DefId, tree: TreeId, nodes: &Arc<Tree>, node: Id, is_off: bool, depth: u32) {
        let of = *self.index.def(id);
        for item in nodes.children(node) {
            let kind = match nodes.kind(item) {
                N::Fn => D::Fn,
                N::Const => D::Const,
                N::Alias => D::Alias,
                N::MacroCall => {
                    self.macro_call(Pending { place: id, tree, node: item, is_off: is_off || attrs(nodes, item).is_off, depth }, true, false);
                    continue;
                }
                _ => continue,
            };
            let own = name(nodes.name(item));
            let vis = if of.kind == D::Trait { Vis::Public } else { self.index.vis_of(nodes, item, of.scope) };
            let member = self.add(Def { kind, name: own, tree, node: item, parent: id, scope: of.scope, vis, is_off: is_off || self::is_off(nodes, item) || is_unstable(nodes, item), extra: 0 });
            self.member(id, own, member);
        }
    }

    /// A module, in braces or in its own file. @param def: its declaration; @param nodes: the tree it is declared in; @param attrs: its attributes; @param depth: how many macros gave it.
    fn module_item(&mut self, def: Def, nodes: &Arc<Tree>, attrs: &Attrs, depth: u32) -> DefId {
        let outer = self.index.module(def.parent);
        let (krate, dir) = (outer.krate, outer.dir.clone());
        let own = nodes.name(def.node).to_string();
        let before = self.textual.len();
        let id = if nodes.kind(def.node) == N::Mod {
            let inner = attrs.path.as_deref().map_or_else(|| join(&dir, &own), |path| join(&dir, path));
            let id = self.add_module(def, Some(krate), inner);
            self.items(id, def.tree, def.node, def.is_off, depth);
            id
        } else {
            let choices = match &attrs.path {
                Some(path) => {
                    let file = nodes.tokens.sources[nodes.tokens.all[nodes.node(def.node).tok as usize].source as usize].file;
                    let folder = self.index.file(file).rsplit_once('/').map_or("", |(dir, _)| dir).to_string();
                    let is_inline = self.index.def(def.parent).node != self.index.tree(self.index.def(def.parent).tree).root;
                    vec![(join(if is_inline { &dir } else { &folder }, path), None)]
                }
                None => vec![(join(&dir, &format!("{own}.rs")), Some(join(&dir, &own))), (join(&dir, &format!("{own}/mod.rs")), Some(join(&dir, &own)))],
            };
            let found = choices.into_iter().find(|(path, _)| self.file_trees.contains_key(path));
            let id_dir = match &found {
                Some((_, Some(dir))) => dir.clone(),
                Some((path, None)) => path.rsplit_once('/').map_or("", |(dir, _)| dir).to_string(),
                None => join(&dir, &own),
            };
            let tree = found.as_ref().and_then(|(path, _)| self.file_trees.get(path).copied());
            let (at, node) = tree.map_or((def.tree, def.node), |tree| (tree, self.index.tree(tree).root));
            let id = self.add_module(Def { tree: at, node, ..def }, Some(krate), id_dir);
            if let (Some(tree), Some((path, _))) = (tree, found) {
                self.reached.insert(path);
                let file = self.index.tree(tree).tokens.sources[0].file;
                self.index.file_crates.entry(file).or_insert(krate);
                self.items(id, tree, node, def.is_off, depth);
            }
            id
        };
        if attrs.takes_macros {
            let extra = self.index.def(def.parent).extra as usize;
            self.index.modules[extra].textual.extend(self.textual[before..].iter().copied());
        } else {
            self.textual.truncate(before);
        }
        id
    }

    /// @param module: the module; @param nodes: the tree; @param item: the `extern crate`; @param is_off: whether it is left out.
    fn extern_crate(&mut self, module: DefId, nodes: &Tree, item: Id, is_off: bool) {
        let attrs = attrs(nodes, item);
        let krate = name(nodes.name(item));
        let renamed = nodes.child(item, N::Rename).map(|r| name(nodes.name(r)));
        let is_self = nodes.name(item) == "self";
        let path = Path { start: if is_self { Start::Crate(self.index.module(module).krate) } else { Start::Root }, names: if is_self { Vec::new() } else { vec![krate] } };
        let vis = self.index.vis_of(nodes, item, module);
        let extra = self.index.def(module).extra as usize;
        let root = self.index.module(module).krate;
        self.index.modules[extra].imports.push(Import { path, name: Some(renamed.unwrap_or(krate)), vis, is_off: is_off || attrs.is_off, is_unnamed: false, is_self: true, found: [false; 3], seen: u32::MAX });
        if module == root {
            self.named_crates.push(NamedCrate { root, krate: (!is_self).then_some(krate), own: renamed.unwrap_or(krate), takes_macros: attrs.takes_macros });
        }
    }

    /// Lets every module of a crate use the names that `extern crate` gives at its top.
    fn name_crates(&mut self) {
        for NamedCrate { root, krate, own, takes_macros } in std::mem::take(&mut self.named_crates) {
            let Some(at) = self.index.crates.get_mut(&root) else { continue };
            let found = match krate {
                Some(krate) => at.deps.get(&krate).copied().unwrap_or(Dep::Outside(krate)),
                None => Dep::Here(root),
            };
            at.deps.entry(own).or_insert(found);
            if let (Dep::Here(found), true) = (found, takes_macros) {
                at.macros.push(found);
            }
        }
    }

    /// @param module: the module; @param nodes: the tree; @param item: the `use`; @param is_off: whether it is left out.
    fn import(&mut self, module: DefId, nodes: &Tree, item: Id, is_off: bool) {
        let is_off = is_off || attrs(nodes, item).is_off;
        let vis = self.index.vis_of(nodes, item, module);
        let mut out = Vec::new();
        for part in nodes.children(item).filter(|c| nodes.kind(*c) == N::UseTree) {
            self.use_tree(nodes, part, &Path { start: Start::Plain, names: Vec::new() }, &mut out);
        }
        let extra = self.index.defs[(module - self.index.first_def) as usize].extra as usize;
        self.index.modules[extra].imports.extend(out.into_iter().map(|(path, name, is_unnamed, is_self)| Import { path, name, vis, is_off, is_unnamed, is_self, found: [false; 3], seen: u32::MAX }));
    }

    /// The names that a part of a `use` brings. @param nodes: the tree; @param node: the part; @param before: the path it follows; @param out: gets path, name, whether it has no name, and whether it is a module only.
    fn use_tree(&self, nodes: &Tree, node: Id, before: &Path, out: &mut Vec<(Path, Option<Name>, bool, bool)>) {
        let mut path = before.clone();
        let is_inner = !before.names.is_empty() || before.start != Start::Plain;
        let (mut last, mut is_done, mut renamed) = (None, false, None);
        for part in nodes.children(node) {
            match nodes.kind(part) {
                N::Root if !is_inner => path.start = Start::Root,
                N::Seg if is_inner && nodes.name(part) == "self" => last = path.names.last().copied().map(|n| (n, true)),
                N::Seg => {
                    self.index.add_name(nodes, nodes.node(part).tok, &mut path);
                    last = Some((name(nodes.name(part)), false));
                }
                N::UseStar => {
                    out.push((path.clone(), None, false, false));
                    is_done = true;
                }
                N::UseGroup => {
                    nodes.children(part).for_each(|inner| self.use_tree(nodes, inner, &path, out));
                    is_done = true;
                }
                N::Rename => renamed = Some(nodes.name(part)),
                _ => {}
            }
        }
        let Some((own, is_self)) = last.filter(|_| !is_done) else { return };
        out.push((path, Some(renamed.map_or(own, name)), renamed == Some("_"), is_self));
    }

    /// Takes in what a macro at the place of an item gives, or waits until its macro is known. @param call: the call; @param is_textual: whether macros go by the order in which they are written; @param is_last: whether a macro that is still not known stays so, and what it is given counts as what it gives.
    fn macro_call(&mut self, call: Pending, is_textual: bool, is_last: bool) {
        let nodes = Arc::clone(self.index.tree(call.tree));
        let Some(path_node) = nodes.child(call.node, N::Path) else { return };
        let Some(group) = nodes.child(call.node, N::Group) else { return };
        let path = self.index.path_of(&nodes, path_node);
        let scope = self.index.def(call.place).scope;
        let module = if matches!(self.index.def(call.place).kind, D::Mod | D::Block) { call.place } else { scope };
        let by_order = path.names.first().filter(|_| is_textual && path.names.len() == 1 && path.start == Start::Plain).and_then(|n| self.textual.iter().rev().find(|(own, _)| own == n)).map(|(_, id)| *id);
        let found = by_order.or_else(|| match self.index.resolve(module, &path, Ns::Macros) {
            Some((Target::Def(id), 0)) if self.index.def(id).kind == D::Macro => Some(id),
            _ => None,
        });
        let range = nodes.node(group);
        let range = (range.from + 1, range.to - 1);
        let own = path.names.last().filter(|_| found.is_none_or(|id| self.index.is_std(id)));
        if let Some(all) = own.and_then(|own| choices(&nodes.tokens, *own, range)) {
            for (is_on, range) in all {
                self.made(Pending { is_off: call.is_off || !is_on, ..call }, module, &nodes.tokens, range, Gives::Plain);
            }
            return;
        }
        if own == Some(&name("thread_local")) {
            return self.made(call, module, &nodes.tokens, range, Gives::Local);
        }
        let Some(id) = found else {
            if is_last {
                let is_pinned = path.names.last() == Some(&name("pin_project"));
                self.made(call, module, &nodes.tokens, range, if is_pinned { Gives::Pinned } else { Gives::Plain });
            } else {
                self.pending.push(call);
            }
            return;
        };
        if call.depth > DEEPEST {
            return;
        }
        self.marks += 1;
        let Some(tokens) = self.index.rules(id).expand(&nodes.tokens, range, self.marks) else { return };
        let run = tokens.run();
        self.made(call, module, &Arc::new(tokens), run, Gives::Plain);
    }

    /// Takes in what a macro gives where items stand. @param call: the macro's call; @param module: the module it is in; @param tokens: the tokens; @param range: which of them. @param gives: what the macro is known to give.
    fn made(&mut self, call: Pending, module: DefId, tokens: &Arc<Tokens>, range: (Tok, Tok), gives: Gives) {
        let is_module = module == call.place;
        let first = self.index.next_def();
        let made = Arc::new(parse(tokens, range, if is_module { Read::Items } else { Read::Members }, true));
        if made.fault != NONE {
            return;
        }
        let tree = self.add_tree(Arc::clone(&made));
        if is_module {
            self.items(module, tree, made.root, call.is_off, call.depth + 1);
            if gives == Gives::Local {
                self.set_per_thread(first);
            }
            if gives == Gives::Pinned {
                let types = made.children(made.root).filter(|c| matches!(made.kind(*c), N::Struct | N::Enum));
                types.for_each(|item| self.projection(module, &made, item, call.is_off, true));
            }
        } else {
            self.member_items(call.place, tree, &made, made.root, call.is_off, call.depth + 1);
        }
    }

    /// Notes that each thread has its own of the statics taken in last. @param first: the first declaration of them.
    pub(super) fn set_per_thread(&mut self, first: DefId) {
        for def in &mut self.index.defs[(first - self.index.first_def) as usize..] {
            def.extra |= (def.kind == D::Static) as u32;
        }
    }

    /// Takes in what `pin_project!` adds to a type. @param module: the module it is in; @param nodes: its tree; @param item: the type; @param is_off: whether it is left out; @param is_lite: whether it is the macro of `pin_project_lite`.
    fn projection(&mut self, module: DefId, nodes: &Tree, item: Id, is_off: bool, is_lite: bool) {
        if let Some(tree) = self.written(&projection::written(nodes, item, is_lite)) {
            let root = self.index.tree(tree).root;
            self.items(module, tree, root, is_off, 0);
        }
    }

    /// The tree of code that is in no file. @param text: the code.
    fn written(&mut self, text: &str) -> Option<TreeId> {
        let mut tokens = lex::tokens(&text.into(), NO_FILE)?;
        if !tokens.pair() {
            return None;
        }
        let tokens = Arc::new(tokens);
        Some(self.add_tree(Arc::new(parse(&tokens, tokens.run(), Read::Items, true))))
    }

    /// Finds what the imports bring and what the macros give that were not known at first, until nothing changes.
    pub fn settle(&mut self) {
        self.name_crates();
        let mut looks = Looks::Known;
        let mut is_all = false;
        self.index.has_twins = false;
        loop {
            while self.imports(looks == Looks::Last) {}
            let waiting = std::mem::take(&mut self.pending);
            let count = waiting.len();
            for call in waiting {
                self.macro_call(call, false, looks != Looks::Known);
            }
            if self.pending.len() == count {
                looks = match looks {
                    Looks::Known if !is_all => {
                        is_all = true;
                        self.undeclared();
                        Looks::Known
                    }
                    Looks::Known if !self.index.has_twins => {
                        self.index.has_twins = true;
                        Looks::Known
                    }
                    Looks::Known => Looks::Unknown,
                    Looks::Unknown => Looks::Last,
                    Looks::Last => return,
                };
            }
        }
    }

    /// Takes in the files that no file declares, as one that has just been written is until its `mod` is: each stands where a file of its path is looked for, and only names that lead nowhere else find it.
    fn undeclared(&mut self) {
        let mut left: Vec<String> = self.file_trees.keys().filter(|path| !self.reached.contains(*path)).cloned().collect();
        left.sort_by_cached_key(|path| (path.trim_end_matches("/mod.rs").matches('/').count(), path.clone()));
        for path in left {
            let Some(tree) = self.file_trees.get(&path).copied().filter(|_| !self.reached.contains(&path)) else { continue };
            let homes = self.homes.iter().filter_map(|home| under(&path, &self.index.module(*home).dir).map(|rest| (*home, rest)));
            let Some((root, rest)) = homes.reduce(|a, b| if b.1.len() < a.1.len() { b } else { a }) else { continue };
            let names: Vec<String> = rest.trim_end_matches(".rs").trim_end_matches("/mod").split('/').map(String::from).collect();
            let node = self.index.tree(tree).root;
            let mut module = root;
            for (at, part) in names.iter().enumerate() {
                let own = name(part);
                let known = self.index.in_module(module, own, Ns::Types).map(|entry| entry.target);
                let is_last = at + 1 == names.len();
                if let Some(Target::Def(id)) = known.filter(|known| !is_last && matches!(known, Target::Def(id) if self.index.def(*id).kind == D::Mod)) {
                    module = id;
                    continue;
                }
                let dir = super::cargo::join(&self.index.module(module).dir, part);
                let def = Def { kind: D::Mod, name: own, tree, node, parent: module, scope: module, vis: Vis::Public, is_off: true, extra: 0 };
                let id = self.add_module(def, Some(root), dir);
                let extra = self.index.def(id).extra as usize;
                self.index.modules[extra].is_declared = false;
                self.put(module, Ns::Types, own, Entry { target: Target::Def(id), vis: Vis::Public, rank: 0 });
                module = id;
            }
            self.reached.insert(path);
            let file = self.index.tree(tree).tokens.sources[0].file;
            self.index.file_crates.entry(file).or_insert(root);
            let extra = self.index.def(root).extra as usize;
            self.textual = self.index.modules[extra].textual.iter().map(|(own, id)| (*own, *id)).collect();
            self.items(module, tree, node, true, 0);
        }
    }

    /// One look at all imports; whether something was found. @param is_last: whether what is still not found counts as not here.
    fn imports(&mut self, is_last: bool) -> bool {
        let mut has_changed = false;
        for at in 0..self.index.defs.len() {
            let def = self.index.defs[at];
            if !matches!(def.kind, D::Mod | D::Block) {
                continue;
            }
            let module = self.index.first_def + at as DefId;
            let mut imports = std::mem::take(&mut self.index.modules[def.extra as usize].imports);
            for import in &mut imports {
                has_changed |= match import.name {
                    None => self.star(module, import, is_last),
                    Some(name) => self.named(module, import, name, is_last),
                };
            }
            self.index.modules[def.extra as usize].imports = imports;
        }
        has_changed
    }

    /// Gives a module the names of an import. A crate imported under its own name, as in `use serde;`, does not find itself, and what this build leaves out counts only if nothing else turns up later.
    /// @param module: the module that imports; @param import: the import; @param name: the name it gets; @param is_last: whether what is not found counts as not here.
    fn named(&mut self, module: DefId, import: &mut Import, name: Name, is_last: bool) -> bool {
        let mut has_changed = false;
        for ns in ALL {
            if import.found[ns as usize] || import.is_self && ns != Ns::Types {
                continue;
            }
            let itself = self.index.in_module(module, name, ns).is_some() && import.path.names.len() == 1 && import.path.start == Start::Plain && import.path.names[0] == name;
            let target = match self.index.resolve(module, &import.path, ns) {
                _ if itself => None,
                Some((target, 0)) => Some(target),
                _ if is_last && import.found == [false; 3] => Some(self.not_here(module, &import.path)),
                _ => None,
            };
            let Some(target) = target else { continue };
            let is_out = !is_last && !import.is_off && matches!(target, Target::Def(id) if self.index.def(id).is_off);
            if is_out && !import.is_unnamed {
                has_changed |= self.put(module, ns, name, Entry { target, vis: import.vis, rank: 1 });
                continue;
            }
            import.found[ns as usize] = true;
            has_changed = true;
            if import.is_unnamed {
                let extra = self.index.def(module).extra as usize;
                match target {
                    Target::Def(id) => self.index.modules[extra].unnamed.push(id),
                    Target::Outside(far) => self.index.modules[extra].unnamed_far.push(far),
                    _ => continue,
                }
                self.index.modules[extra].changes += 1;
                continue;
            }
            self.put(module, ns, name, Entry { target, vis: import.vis, rank: if import.is_off { 1 } else { 3 } });
        }
        has_changed
    }

    /// What a path that leads nowhere means: of another crate if its first name is nothing here. @param module: the module; @param path: the path.
    fn not_here(&self, module: DefId, path: &Path) -> Target {
        let is_first_known = match (path.start, path.names.first()) {
            (Start::Plain, Some(first)) => self.index.lookup(module, *first, Ns::Types).is_some_and(|t| !matches!(t, Target::Outside(_))),
            (Start::Root, Some(first)) => self.index.crate_named(module, *first).is_some_and(|t| !matches!(t, Target::Outside(_))),
            _ => true,
        };
        match path.names.split_first() {
            Some((first, rest)) if !is_first_known => Target::Outside(rest.iter().fold(Far::of(*first, *first), |far, next| far.join(*next))),
            _ => Target::Unknown,
        }
    }

    /// Takes the names that `*` brings. @param module: the module that imports; @param import: the import; @param is_last: whether what is not found counts as not here.
    fn star(&mut self, module: DefId, import: &mut Import, is_last: bool) -> bool {
        let found = if import.path.names.is_empty() && import.path.start == Start::Plain { None } else { self.index.resolve(module, &import.path, Ns::Types) };
        let from = match found {
            Some((Target::Def(id), 0)) => id,
            Some((Target::Outside(_), _)) => NO_DEF,
            _ if is_last => NO_DEF,
            _ => return false,
        };
        let from = self.type_behind(from);
        let extra = self.index.def(module).extra as usize;
        if from == NO_DEF {
            let is_new = !std::mem::replace(&mut import.found[0], true);
            self.index.modules[extra].has_outside = true;
            return is_new;
        }
        let rank = if import.is_off { 0 } else { 2 };
        if self.index.def(from).kind == D::Enum {
            if std::mem::replace(&mut import.found[0], true) {
                return false;
            }
            let variants: Vec<(Name, DefId)> = self.index.members(from).to_vec();
            for (name, id) in variants {
                for ns in [Ns::Types, Ns::Values] {
                    self.put(module, ns, name, Entry { target: Target::Def(id), vis: import.vis, rank });
                }
            }
            return true;
        }
        if from == module || !matches!(self.index.def(from).kind, D::Mod | D::Block) {
            return false;
        }
        let twins = self.index.twins.get(&from).cloned().filter(|_| self.index.has_twins).unwrap_or_default();
        let mut has_changed = false;
        for twin in twins {
            has_changed |= self.take_names(module, twin, import.vis, 0);
        }
        if self.index.module(from).changes == import.seen {
            return has_changed;
        }
        import.seen = self.index.module(from).changes;
        let is_new = self.index.module(from).has_outside && !self.index.module(module).has_outside;
        self.index.modules[extra].has_outside |= is_new;
        has_changed |= is_new;
        has_changed |= self.take_names(module, from, import.vis, rank);
        let unnamed: Vec<DefId> = self.index.module(from).unnamed.iter().copied().filter(|id| !self.index.module(module).unnamed.contains(id)).collect();
        has_changed |= !unnamed.is_empty();
        self.index.modules[extra].unnamed.extend(unnamed);
        has_changed
    }

    /// Gives a module the names that another has and it may see; whether one was new. @param module: the module; @param from: the other; @param vis: who may see them there; @param rank: how much they count at most.
    fn take_names(&mut self, module: DefId, from: DefId, vis: Vis, rank: u8) -> bool {
        let mut has_changed = false;
        for ns in ALL {
            let names: Vec<(Name, Entry)> = self.index.names(from, ns).filter(|(_, e)| self.index.may_see(e.vis, module)).collect();
            for (name, entry) in names {
                has_changed |= self.put(module, ns, name, Entry { target: entry.target, vis, rank: rank.min(entry.rank) });
            }
        }
        has_changed
    }

    /// The enum that `type X = Enum;` stands for, or the declaration itself. @param id: the declaration.
    fn type_behind(&self, mut id: DefId) -> DefId {
        for _ in 0..8 {
            if id == NO_DEF || self.index.def(id).kind != D::Alias {
                return id;
            }
            let def = self.index.def(id);
            let tree = self.index.tree(def.tree);
            let Some(path) = tree.children(def.node).filter(|c| tree.kind(*c) == N::Path).last() else { return NO_DEF };
            id = match self.index.resolve(def.scope, &self.index.path_of(tree, path), Ns::Types) {
                Some((Target::Def(next), 0)) => next,
                _ => NO_DEF,
            };
        }
        NO_DEF
    }

    /// Sorts the `impl` blocks by what they are for, and notes where the code of functions stands. Called when all names are known.
    pub fn finish(mut self) -> Index {
        self.index.is_whole = true;
        let mut far: Vec<(Far, Impl)> = Vec::new();
        for id in std::mem::take(&mut self.impls) {
            let def = *self.index.def(id);
            let tree = Arc::clone(self.index.tree(def.tree));
            let types: Vec<Id> = tree.children(def.node).filter(|c| is_type(tree.kind(*c))).collect();
            let is_negative = tree.child(def.node, N::Negative).is_some();
            let Some(of) = types.last().filter(|_| !is_negative) else { continue };
            let generics = generic_names(&tree, def.node);
            let head = self.index.head(&tree, *of, def.scope, &generics, 0);
            if types.len() < 2 {
                self.index.inherent.entry(head).or_default().push(id);
                continue;
            }
            let path = self.index.path_of(&tree, types[0]);
            match self.index.resolve(def.scope, &path, Ns::Types) {
                Some((Target::Def(of_trait), 0)) => self.index.of_trait.entry(of_trait).or_default().push(Impl { def: id, head }),
                Some((Target::Outside(path), 0)) => far.push((path, Impl { def: id, head })),
                _ => {}
            }
        }
        self.far(&far);
        for at in 0..self.index.defs.len() {
            let def = self.index.defs[at];
            let id = self.index.first_def + at as DefId;
            match def.kind {
                D::Trait => {
                    let names: Vec<Name> = self.index.members(id).iter().filter(|(_, m)| self.index.def(*m).kind != D::Alias).map(|(n, _)| *n).collect();
                    for name in names {
                        let traits = self.index.traits_with.entry(name).or_default();
                        if traits.last() != Some(&id) {
                            traits.push(id);
                        }
                    }
                }
                D::Fn | D::Const | D::Static => self.body(id, def),
                _ => {}
            }
        }
        for bodies in self.index.bodies.values_mut() {
            bodies.sort_by_key(|b| (b.start, std::cmp::Reverse(b.end)));
        }
        self.index
    }

    /// Declares the traits of other crates that have an `impl` here, as far as their `impl` blocks tell what is in them. One named at the top of its crate is the same as one named further down, and the latter gives the trait its name. @param impls: the blocks, each with the trait's path.
    fn far(&mut self, impls: &[(Far, Impl)]) {
        if self.index.base.is_some() && self.index.any_far() == NO_DEF {
            self.index.far_any = self.far_trait("Outside", 0, &[]);
        }
        let mut at_top: Vec<&(Far, Impl)> = impls.iter().collect();
        at_top.sort_by_key(|(far, _)| far.path == after(far.krate, far.last));
        let mut groups: Vec<(Vec<Far>, Vec<Impl>)> = Vec::new();
        for (far, found) in at_top {
            match groups.iter_mut().find(|(paths, _)| paths.iter().any(|path| path.is_same(*far))) {
                Some((paths, all)) => {
                    if !paths.contains(far) {
                        paths.push(*far);
                    }
                    all.push(*found);
                }
                None => groups.push((vec![*far], vec![*found])),
            }
        }
        for (paths, impls) in groups {
            let mut count = 0;
            let mut own = String::new();
            let mut names: Vec<String> = Vec::new();
            for found in &impls {
                let def = *self.index.def(found.def);
                let tree = self.index.tree(def.tree);
                let path = tree.children(def.node).find(|c| is_type(tree.kind(*c)));
                let seg = path.and_then(|path| tree.children(path).filter(|c| tree.kind(*c) == N::Seg).last());
                let Some(seg) = seg else { continue };
                own = tree.name(seg).to_string();
                let args = tree.child(seg, N::GenericArgs).map_or(0, |list| tree.children(list).filter(|c| tree.kind(*c) != N::AssocArg).count());
                count = count.max(args);
                for (_, member) in self.index.members(found.def) {
                    let member = self.index.def(*member);
                    if member.kind == D::Alias {
                        let text = self.index.tree(member.tree).name(member.node).to_string();
                        if !names.contains(&text) {
                            names.push(text);
                        }
                    }
                }
            }
            let known = paths.iter().find_map(|path| self.index.known_far(*path));
            let id = known.unwrap_or_else(|| self.far_trait(&own, count, &names));
            if id == NO_DEF {
                continue;
            }
            self.index.far_traits.extend(paths.into_iter().map(|path| (path, id)));
            for found in impls {
                self.index.of_trait.entry(id).or_default().push(found);
                for (own, member) in self.index.members(found.def).to_vec() {
                    if self.index.def(member).kind != D::Alias {
                        self.index.far_members.entry(own).or_default().push((found.def, member));
                    }
                }
            }
        }
    }

    /// @param own: the trait's name; @param count: how many arguments it has; @param names: the types in it.
    fn far_trait(&mut self, own: &str, count: usize, names: &[String]) -> DefId {
        let args: Vec<String> = (0..count).map(|at| format!("A{at}")).collect();
        let types: Vec<String> = names.iter().map(|own| format!("type {own};")).collect();
        let Some(tree) = self.written(&format!("trait {own}<{}> {{ {} }}", args.join(", "), types.join(" "))) else { return NO_DEF };
        let nodes = Arc::clone(self.index.tree(tree));
        let def = Def { kind: D::Mod, name: 0, tree, node: nodes.root, parent: NO_DEF, scope: NO_DEF, vis: Vis::Public, is_off: false, extra: 0 };
        let module = self.add_module(def, None, String::new());
        let first = self.index.next_def();
        for item in nodes.children(nodes.root) {
            self.item(module, tree, &nodes, item, false, 0);
        }
        if first < self.index.next_def() { first } else { NO_DEF }
    }

    /// Notes where the code of a function or a constant stands. @param id: it; @param def: its declaration.
    fn body(&mut self, id: DefId, def: Def) {
        let tree = Arc::clone(self.index.tree(def.tree));
        let Some(body) = tree.child(def.node, N::Unread) else { return };
        let (from, to) = (tree.node(body).from as usize, tree.node(body).to as usize);
        let tokens = &tree.tokens.all[from..to];
        let mut places: Map<u32, (u32, u32)> = Map::default();
        // @param token: a token; whether it was written there, not by a macro.
        let is_written = |token: &lex::Token| token.mark == 0 && !matches!(token.kind, lex::Kind::OpenPart | lex::Kind::ClosePart);
        let ends = [tokens.first().copied(), tokens.last().copied()];
        let is_whole = ends.iter().flatten().all(is_written);
        let written: &mut dyn Iterator<Item = lex::Token> = if is_whole { &mut ends.into_iter().flatten() } else { &mut tokens.iter().copied().filter(is_written) };
        for token in written {
            let place = places.entry(tree.tokens.sources[token.source as usize].file).or_insert((token.start, token.end));
            *place = (place.0.min(token.start), place.1.max(token.end));
        }
        for (file, (start, end)) in places {
            self.index.bodies.entry(file).or_default().push(Body { start, end, def: id });
        }
    }
}

/// Whether a node is a type. @param kind: what it is.
pub fn is_type(kind: N) -> bool {
    matches!(kind, N::Path | N::TRef | N::TRefMut | N::TPtr | N::TPtrMut | N::TSlice | N::TArray | N::TTuple | N::TFn | N::TNever | N::TInfer | N::TDyn | N::TImpl | N::TMacro)
}

/// The names of an item's own parameters. @param tree: the tree; @param node: the item.
pub fn generic_names(tree: &Tree, node: Id) -> Vec<Name> {
    let list = tree.child(node, N::Generics);
    list.into_iter().flat_map(|list| tree.children(list)).map(|p| name(tree.name(p))).collect()
}

impl Index {
    /// What a type is at first look. @param tree: the tree; @param node: the type; @param scope: the module it stands in; @param generics: the names that stand for any type; @param depth: how many other names led here.
    fn head(&self, tree: &Tree, node: Id, scope: DefId, generics: &[Name], depth: u32) -> Head {
        match tree.kind(node) {
            N::TRef | N::TRefMut => Head::Ref,
            N::TPtr | N::TPtrMut => Head::Ptr,
            N::TTuple => Head::Tuple(tree.children(node).count() as u32),
            N::TSlice => Head::Slice,
            N::TArray => Head::Array,
            N::TFn => Head::Fn,
            N::TNever => Head::Never,
            N::TDyn => {
                let first = tree.children(node).next().and_then(|b| tree.children(b).find(|c| tree.kind(*c) == N::Path));
                match first.and_then(|p| self.resolve(scope, &self.path_of(tree, p), Ns::Types)) {
                    Some((Target::Def(id), 0)) => Head::Dyn(id),
                    _ => Head::Outside,
                }
            }
            N::Path => {
                let path = self.path_of(tree, node);
                let is_param = path.start == Start::Plain && path.names.first().is_some_and(|first| generics.contains(first));
                if is_param || tree.child(node, N::QSelf).is_some() || depth > 8 {
                    return Head::Any;
                }
                match self.resolve(scope, &path, Ns::Types) {
                    Some((Target::Prim(prim), 0)) => Head::Prim(prim),
                    Some((Target::Def(id), 0)) => match self.def(id).kind {
                        D::Struct | D::Enum | D::Union => Head::Adt(id),
                        D::Trait => Head::Dyn(id),
                        D::Alias => {
                            let def = self.def(id);
                            let tree = self.tree(def.tree);
                            let of = tree.children(def.node).filter(|c| is_type(tree.kind(*c))).last();
                            of.map_or(Head::Any, |of| self.head(tree, of, def.scope, &generic_names(tree, def.node), depth + 1))
                        }
                        _ => Head::Any,
                    },
                    Some((Target::Outside(_), _)) => Head::Outside,
                    _ => Head::Any,
                }
            }
            _ => Head::Any,
        }
    }

    /// The function, constant or static whose code stands at a place; the innermost if several do. @param file: the file; @param byte: the place.
    pub fn body_at(&self, file: u32, byte: u32) -> Vec<DefId> {
        let mut found: Vec<&Body> = self.bodies.get(&file).into_iter().flatten().filter(|b| b.start <= byte && byte < b.end).collect();
        found.sort_by_key(|b| b.end - b.start);
        found.into_iter().map(|b| b.def).collect()
    }
}

/// What follows a folder in a path; nothing if the path is not in it. @param path: the path; @param dir: the folder.
fn under<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() { Some(path) } else { path.strip_prefix(dir)?.strip_prefix('/') }
}

/// The index of a project: its packages' crates, and the files that no crate reaches, in the crate whose folder they are in or else each by itself. A package also knows the others by name if its manifest does not name them. @param base: the standard library's; @param packages: its packages; @param files: its Rust files.
pub fn project(base: &Arc<Index>, packages: &[Package], files: &[FileText]) -> Index {
    let mut builder = Builder::new(Some(Arc::clone(base)), files);
    let std_crates: Vec<(Name, Dep)> = base.crates.iter().map(|(root, krate)| (krate.name, Dep::Here(*root))).collect();
    let mut libs: HashMap<&str, DefId> = HashMap::new();
    let mut roots: Vec<(DefId, &Package, bool)> = Vec::new();
    for package in packages {
        if let Some((name, file)) = &package.lib {
            if let Some(root) = builder.add_crate(file, name) {
                libs.insert(&package.name, root);
                roots.push((root, package, true));
            }
        }
    }
    for package in packages {
        for file in &package.roots {
            roots.extend(builder.add_crate(file, "").map(|root| (root, package, false)));
        }
    }
    builder.homes = roots.iter().filter(|(_, package, is_lib)| *is_lib || package.lib.is_none()).map(|(root, ..)| *root).collect();
    builder.homes.extend(roots.iter().filter(|(_, package, is_lib)| !is_lib && package.lib.is_some()).map(|(root, ..)| *root));
    builder.homes.retain(|root| !builder.index.file(builder.index.tree(builder.index.def(*root).tree).tokens.sources[0].file).ends_with("build.rs"));
    let left: HashSet<String> = files.iter().map(|(path, _)| path).filter(|path| !builder.reached.contains(*path)).cloned().collect();
    for file in super::cargo::loose_roots(&left) {
        let has_home = builder.homes.iter().any(|home| under(&file, &builder.index.module(*home).dir).is_some());
        if has_home || builder.reached.contains(&file) {
            continue;
        }
        let owner = packages.iter().filter(|p| under(&file, &p.dir).is_some()).max_by_key(|p| p.dir.len());
        let Some(root) = builder.add_crate(&file, "") else { continue };
        if file.ends_with("lib.rs") || file.ends_with("main.rs") {
            builder.homes.push(root);
        }
        match owner {
            Some(package) => roots.push((root, package, false)),
            None => {
                builder.add_deps(root, std_crates.iter().copied());
                builder.index.crates.entry(root).or_default().is_loose = true;
            }
        }
    }
    for (root, package, is_lib) in roots {
        builder.add_deps(root, std_crates.iter().copied());
        builder.add_deps(root, package.deps.iter().map(|(own, of)| (name(own), Dep::of(libs.get(of.as_str()).copied(), of))));
        if let Some((own, _)) = package.lib.as_ref().filter(|_| !is_lib) {
            builder.add_deps(root, [(name(own), Dep::of(libs.get(package.name.as_str()).copied(), &package.name))]);
        }
        for (own, lib) in packages.iter().filter_map(|p| Some((&p.lib.as_ref()?.0, *libs.get(p.name.as_str())?))) {
            builder.index.crates.entry(root).or_default().deps.entry(name(own)).or_insert(Dep::Here(lib));
        }
    }
    builder.settle();
    builder.finish()
}

/// The index of the standard library. @param roots: its crates' names and first files, `core` first; @param files: its files.
pub fn library(roots: &[(&str, &str)], files: &[FileText]) -> Index {
    let mut builder = Builder::new(None, files);
    let mut found: Vec<(Name, Dep)> = Vec::new();
    for (own, file) in roots {
        let Some(root) = builder.add_crate(file, own) else { continue };
        builder.add_deps(root, found.iter().copied());
        found.push((name(own), Dep::Here(root)));
        match *own {
            "core" => builder.index.core = root,
            "std" => builder.index.std = root,
            _ => {}
        }
    }
    builder.settle();
    builder.finish()
}
