//! Finds the types in the code of a function, and from them what each call in it reaches.

mod call;
mod method;
mod pattern;

use super::code::{self, At, Code, Made};
use super::items::{is_off, is_type, name, DefId, Head, Index, Map, Name, Ns, Prim, Set, Start, Target, D, NO_DEF};
use super::sigs::{is_async, Facts, Place, Pred, OUTPUT};
use super::solve::{FAR_LIMIT, is_number, Goal};
use super::ty::{Kind, Ty, BOOL, CHAR, L, NEVER, STR, T, UNIT, UNKNOWN, USIZE};
use codegraph_extract::rust::lex::{self, Tok, NONE};
use codegraph_extract::rust::tree::{Id, Tree, N};
use std::sync::Arc;

const ITEM: Name = name("Item");
const TARGET: Name = name("Target");
/// How often a value is looked through to what it points to.
const STEPS: usize = 12;
/// How many parameters of a closure get a type when another crate calls it.
const MOST_PARAMS: usize = 8;

/// What a called name means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Def(DefId),
    /// An item in a function's block, by its file and the first byte of its name.
    Inner(u32, u32),
    /// Something of a crate that is not here.
    Outside,
    /// A local value, a parameter or a field.
    Value,
    Unknown,
}

/// What a name is found to be while the types are not all known.
#[derive(Clone, Copy, Debug)]
enum What {
    Def(DefId),
    /// A member of a trait or an `impl`, with the arguments of both.
    Member(DefId, L),
    Outside,
    /// A member of a trait that is not here, or, with no trait, of a type that is not here.
    Far(DefId, Name, T),
    Value,
    Unknown,
}

/// A call of a trait's function where the trait is of another crate: which `impl` it reaches is known once the types are.
#[derive(Clone, Copy, Debug)]
struct Late {
    place: Option<(u32, u32)>,
    of: DefId,
    own: Name,
    /// The type in `Type::name`, where it is of another crate and `of` is no trait.
    base: T,
    takes: L,
    gives: T,
}

/// A local name.
#[derive(Clone, Copy, Debug)]
struct Local {
    name: Name,
    mark: u32,
    ty: T,
}

/// A loop or a block that `break` may leave.
#[derive(Clone, Copy, Debug)]
struct Loop {
    label: Name,
    is_loop: bool,
    is_left: bool,
    gives: Option<T>,
    want: Option<T>,
}

/// The function at hand.
#[derive(Default)]
struct State {
    code: Arc<Code>,
    owner: DefId,
    /// The trait whose `impl` or declaration the function is in: its methods can be called there without naming it.
    of_trait: DefId,
    scope: DefId,
    locals: Vec<Local>,
    /// The blocks around that declare items, each with the number of locals there were before it.
    rooms: Vec<(DefId, usize)>,
    gives: T2,
    loops: Vec<Loop>,
    /// Whether what comes next is never reached.
    is_dead: bool,
    calls: Vec<((u32, u32), What)>,
    late: Vec<Late>,
    closures: u32,
}

/// What the function or closure at hand gives.
#[derive(Clone, Copy, Debug)]
struct T2(T);

impl Default for T2 {
    fn default() -> T2 {
        T2(UNKNOWN)
    }
}

/// Functions and constants of a name in the `impl` blocks of a type, each with its block.
type Members = Arc<Vec<(DefId, DefId)>>;

/// Finds the types in functions, one after the other.
pub struct Checker {
    pub facts: Facts,
    project: Arc<Index>,
    /// What each called name means, by its file and its first byte.
    pub answers: Map<(u32, u32), Answer>,
    /// Where the call of each of those begins: the first byte of `a.b().c()` for `c`.
    pub starts: Map<(u32, u32), u32>,
    /// Those that are not called: a function given as a value, a struct that is made.
    pub values: Set<(u32, u32)>,
    state: State,
    members: Map<(Head, Name), Members>,
    /// The traits that may be used in a module without naming them.
    in_scope: Map<DefId, Arc<Set<DefId>>>,
}

impl Checker {
    /// @param project: the index of the project.
    pub fn new(project: Arc<Index>) -> Checker {
        let mut facts = Facts::new(Arc::clone(&project));
        facts.turn_to(&project, true);
        Checker { facts, project, answers: Map::default(), starts: Map::default(), values: Set::default(), state: State::default(), members: Map::default(), in_scope: Map::default() }
    }

    /// Finds what the calls in a function reach, and in the functions within it. @param id: the function, constant or static.
    pub fn check(&mut self, id: DefId) {
        let project = Arc::clone(&self.project);
        self.check_in(&project, id, 0);
        self.facts.turn_to(&project, true);
    }

    /// @param index: where it is declared; @param id: the function, constant or static; @param depth: how many functions it is within.
    fn check_in(&mut self, index: &Arc<Index>, id: DefId, depth: u32) {
        let Some((code, layer)) = code::read(index, id) else { return };
        let whole = layer.as_ref().unwrap_or(index);
        self.facts.turn_to(whole, false);
        let def = *index.def(id);
        let of_trait = match def.parent {
            NO_DEF => NO_DEF,
            parent if index.def(parent).kind == D::Trait => parent,
            parent if index.def(parent).kind == D::Impl => self.facts.header(parent).of.map_or(NO_DEF, |(id, _)| id),
            _ => NO_DEF,
        };
        self.state = State { code: Arc::new(code), owner: id, of_trait, scope: def.scope, ..State::default() };
        self.facts.take_bounds(id);
        self.enter(id);
        self.close();
        let Some(layer) = layer else { return };
        let first = layer.first();
        if depth < 8 {
            for inner in first..layer.next_def() {
                if code::has_code(&layer, inner) {
                    self.check_in(&layer, inner, depth + 1);
                }
            }
        }
        self.facts.forget(first);
        self.members.retain(|(head, _), _| !matches!(head, Head::Adt(id) | Head::Dyn(id) if *id >= first));
        self.in_scope.retain(|id, _| *id < first);
    }

    /// Goes through the function's own parameters and its block. @param id: the function, constant or static.
    fn enter(&mut self, id: DefId) {
        let def = *self.facts.index.def(id);
        let root = At { tree: 1, node: self.state.code.trees[1].root };
        let Some(body) = self.kids(root).into_iter().next() else { return };
        if def.kind != D::Fn {
            let ty = self.facts.constant(id);
            let ty = self.facts.norm(ty);
            self.coerced(body, ty);
            return;
        }
        let sig = self.facts.sig(id);
        let takes = self.facts.norm_list(sig.takes);
        let takes = self.facts.types.of(takes).to_vec();
        let params = At { tree: 0, node: def.node };
        let tree = self.tree(params);
        let list = tree.child(def.node, N::Params);
        let written: Vec<Id> = list.into_iter().flat_map(|list| tree.children(list)).filter(|p| !is_off(&tree, *p)).collect();
        for (param, ty) in written.into_iter().zip(takes) {
            if tree.kind(param) == N::SelfParam {
                self.bind(&tree, tree.node(param).tok, ty);
            } else if let Some(pattern) = tree.parts(param).find(|c| !is_type(tree.kind(*c)) || tree.kind(*c) == N::Path) {
                self.pattern(At { tree: 0, node: pattern }, ty);
            }
        }
        let gives = match self.facts.types.get(sig.gives) {
            Ty::Async(of) if is_async(&tree, def.node) => of,
            _ => sig.gives,
        };
        let gives = self.own_opaque(id, gives);
        let gives = self.facts.norm(gives);
        self.state.gives = T2(gives);
        self.coerced(body, gives);
    }

    /// Each `impl Trait` that the function at hand gives, made open: its own code says what it is. @param id: the function; @param ty: what it gives.
    fn own_opaque(&mut self, id: DefId, ty: T) -> T {
        let mut found = Vec::new();
        self.opaques(id, ty, &mut found);
        if found.is_empty() {
            return ty;
        }
        let open: Vec<(T, T)> = found.iter().map(|(ty, _)| (*ty, self.facts.open())).collect();
        for (_, node) in found {
            for pred in self.facts.opaque_bounds(id, node).iter() {
                let pred = match *pred {
                    Pred::Is(of, args) => Pred::Is(of, self.replaced_list(args, &open)),
                    Pred::Eq(of, own, args, is) => Pred::Eq(of, own, self.replaced_list(args, &open), self.replaced(is, &open)),
                };
                self.facts.solving.goals.push(Goal::Pred(pred));
            }
        }
        self.replaced(ty, &open)
    }

    /// @param id: a function; @param ty: a type; @param out: gets each `impl Trait` of the function's in it.
    fn opaques(&mut self, id: DefId, ty: T, out: &mut Vec<(T, Id)>) {
        if let Ty::Opaque(of, node, _) = self.facts.types.get(ty) {
            if of == id && !out.iter().any(|(known, _)| *known == ty) {
                out.push((ty, node));
            }
            return;
        }
        let mut parts = Vec::new();
        self.facts.types.map(ty, &mut |_, part| {
            parts.push(part);
            part
        });
        parts.into_iter().for_each(|part| self.opaques(id, part, out));
    }

    /// @param ty: a type; @param by: what comes in the place of what.
    fn replaced(&mut self, ty: T, by: &[(T, T)]) -> T {
        /// Puts it into one type. @param types: the types; @param ty: the type; @param by: what comes in the place of what.
        fn put(types: &mut super::ty::Types, ty: T, by: &[(T, T)]) -> T {
            match by.iter().find(|(old, _)| *old == ty) {
                Some((_, new)) => *new,
                None => types.map(ty, &mut |types, part| put(types, part, by)),
            }
        }
        put(&mut self.facts.types, ty, by)
    }

    /// @param list: several types; @param by: what comes in the place of what.
    fn replaced_list(&mut self, list: L, by: &[(T, T)]) -> L {
        let all: Vec<T> = self.facts.types.of(list).to_vec();
        let all: Vec<T> = all.into_iter().map(|ty| self.replaced(ty, by)).collect();
        self.facts.types.list(&all)
    }

    /// Settles what is left open, and notes what the calls mean.
    fn close(&mut self) {
        self.facts.settle();
        for var in 0..self.facts.vars.count() {
            let prim = match self.facts.vars.open_kind(var) {
                Some(Kind::Int) => Prim::I32,
                Some(Kind::Float) => Prim::F64,
                _ => continue,
            };
            let ty = self.facts.types.add(Ty::Prim(prim));
            self.facts.vars.set(var, ty);
        }
        for var in 0..self.facts.vars.count() {
            if let Some(hint) = self.facts.vars.hint(var) {
                self.facts.vars.set(var, hint);
            }
        }
        self.facts.settle();
        for late in std::mem::take(&mut self.state.late) {
            if self.far_call(late).is_none() {
                self.state.calls.extend(late.place.map(|place| (place, What::Unknown)));
            }
        }
        self.facts.settle();
        for (place, what) in std::mem::take(&mut self.state.calls) {
            let answer = match what {
                What::Def(id) => self.answer(id),
                What::Member(id, args) => {
                    let id = self.chosen(id, args);
                    self.answer(id)
                }
                What::Outside | What::Far(..) => Answer::Outside,
                What::Value => Answer::Value,
                What::Unknown => Answer::Unknown,
            };
            let known = self.answers.entry(place).or_insert(answer);
            if *known == Answer::Unknown {
                *known = answer;
            }
        }
    }

    /// @param id: the declaration that a name means.
    fn answer(&self, id: DefId) -> Answer {
        if id < self.project.next_def() {
            return Answer::Def(id);
        }
        let def = self.facts.index.def(id);
        let tree = self.facts.index.tree(def.tree);
        match tree.tokens.all.get(tree.node(def.node).tok as usize) {
            Some(token) => Answer::Inner(tree.tokens.sources[token.source as usize].file, token.start),
            None => Answer::Unknown,
        }
    }

    /// The function of an `impl` that stands for one of a trait, where the types say which. @param id: the member; @param args: its arguments.
    fn chosen(&mut self, id: DefId, args: L) -> DefId {
        let of = self.facts.index.def(id).parent;
        if of == NO_DEF || self.facts.index.def(of).kind != D::Trait {
            return id;
        }
        let count = self.facts.generics(of).count as usize;
        let args = self.facts.types.of(args)[..count].to_vec();
        let args = self.facts.types.list(&args);
        let args = self.facts.norm_list(args);
        match self.facts.select(of, args) {
            super::solve::Choice::Impl(found) => {
                let own = self.facts.index.def(id).name;
                self.facts.index.member(found, own, |kind| kind != D::Alias).unwrap_or(id)
            }
            _ => id,
        }
    }

    /// @param at: a place.
    fn tree(&self, at: At) -> Arc<Tree> {
        Arc::clone(&self.state.code.trees[at.tree as usize])
    }

    /// The parts of a node, without its attributes. @param at: the node.
    fn kids(&self, at: At) -> Vec<At> {
        self.state.code.trees[at.tree as usize].parts(at.node).map(|node| At { node, ..at }).collect()
    }

    /// @param at: a node.
    fn kind(&self, at: At) -> N {
        self.state.code.trees[at.tree as usize].kind(at.node)
    }

    /// Where a type in the code stands.
    fn place(&self) -> Place {
        Place { scope: self.state.scope, owner: self.state.owner, is_open: true }
    }

    /// A type as written in the code. @param at: the type.
    fn written(&mut self, at: At) -> T {
        let tree = self.tree(at);
        let ty = self.facts.lower(self.place(), &tree, at.node);
        self.facts.norm(ty)
    }

    /// Notes what a called name means. @param tree: the tree; @param node: the call or the path it stands in; @param tok: the name; @param what: what it means.
    fn note(&mut self, tree: &Tree, node: Id, tok: Tok, what: What) {
        let Some(place) = Self::written_at(tree, tok) else { return };
        self.state.calls.push((place, what));
        let first = (tree.node(node).from..tok).map(|at| tree.tokens.all[at as usize]).find(|token| token.kind != lex::Kind::OpenPart);
        if let Some(first) = first.filter(|first| first.mark == 0 && tree.tokens.sources[first.source as usize].file == place.0) {
            self.starts.insert(place, first.start);
        }
    }

    /// Notes what a name means that is not called. @param tree: the tree; @param node: the path it stands in; @param tok: the name; @param what: what it means.
    fn note_value(&mut self, tree: &Tree, node: Id, tok: Tok, what: What) {
        self.note(tree, node, tok, what);
        self.values.extend(Self::written_at(tree, tok));
    }

    /// The file and the first byte of a name, if it is in the code itself. @param tree: the tree; @param tok: the name.
    fn written_at(tree: &Tree, tok: Tok) -> Option<(u32, u32)> {
        let token = tree.tokens.all.get(tok as usize)?;
        (token.mark == 0 && token.kind == lex::Kind::Name).then(|| (tree.tokens.sources[token.source as usize].file, token.start))
    }

    /// Declares a local name. @param tree: the tree; @param tok: the name; @param ty: its type.
    fn bind(&mut self, tree: &Tree, tok: Tok, ty: T) {
        if tok != NONE {
            self.state.locals.push(Local { name: name(tree.tokens.text(tok)), mark: tree.tokens.all[tok as usize].mark, ty });
        }
    }

    /// The type of a local name, unless a block that was entered since has an item of that name. @param tree: the tree; @param tok: the name.
    fn local(&self, tree: &Tree, tok: Tok) -> Option<T> {
        let (own, mark) = (name(tree.tokens.text(tok)), tree.tokens.all[tok as usize].mark);
        // @param mark: the expansion the name is of.
        let find = |mark: u32| self.state.locals.iter().rposition(|local| local.name == own && local.mark == mark);
        let at = find(mark).or_else(|| if own == name("self") || self.state.code.open_marks.contains(&mark) { find(0) } else { None })?;
        let is_hidden = self.state.rooms.iter().any(|(room, before)| *before > at && self.facts.index.in_module(*room, own, Ns::Values).is_some());
        (!is_hidden).then(|| self.state.locals[at].ty)
    }

    /// Something of a crate that is not here.
    fn far(&mut self) -> T {
        self.facts.far_of(&[])
    }

    /// A value of a crate that is not here without the references to it; any other type as it is. @param ty: its type.
    fn bare(&mut self, ty: T) -> T {
        let ty = self.facts.resolved(ty);
        let mut at = ty;
        while let Ty::Ref(of, _) = self.facts.types.get(at) {
            at = self.facts.resolved(of);
        }
        if matches!(self.facts.types.get(at), Ty::Far(..)) { at } else { ty }
    }

    /// What `*`, `?`, `.await` or `for` takes out of a value of a crate that is not here: something of what its type holds. @param ty: its type.
    fn held_by_far(&mut self, ty: T) -> T {
        let Ty::Far(1.., args) = self.facts.types.get(self.facts.shallow(ty)) else { return ty };
        let args = self.facts.types.of(args).to_vec();
        self.facts.far_of(&args)
    }

    /// @param id: a type with parameters; @param args: its arguments.
    fn adt(&mut self, id: DefId, args: &[T]) -> T {
        if id == NO_DEF {
            return UNKNOWN;
        }
        let args = self.facts.types.list(args);
        self.facts.types.add(Ty::Adt(id, args))
    }

    /// @param ty: a type; @param is_mut: whether it may be changed.
    fn reference(&mut self, ty: T, is_mut: bool) -> T {
        self.facts.types.add(Ty::Ref(ty, is_mut))
    }

    /// Makes two types the same, or changes nothing. @param a: one; @param b: the other.
    fn same(&mut self, a: T, b: T) -> bool {
        let point = self.facts.point();
        let is_same = self.facts.same(a, b);
        if !is_same {
            self.facts.back(point);
        }
        is_same
    }

    /// `<ty as Trait<more>>::Name`. @param id: the trait; @param own: the name; @param args: the type and the trait's arguments.
    fn name_of(&mut self, id: DefId, own: Name, args: &[T]) -> T {
        if id == NO_DEF {
            return UNKNOWN;
        }
        let args = self.facts.types.list(args);
        let ty = self.facts.types.add(Ty::Proj(id, own, args));
        self.facts.norm(ty)
    }

    /// The type of an expression. @param at: the expression; @param want: what is expected, which it need not be.
    fn expr(&mut self, at: At, want: Option<T>) -> T {
        let ty = self.expr_of(at, want);
        if ty == NEVER {
            self.state.is_dead = true;
        }
        ty
    }

    /// An expression that has to become a type. @param at: the expression; @param want: the type.
    fn coerced(&mut self, at: At, want: T) -> T {
        let got = self.expr(at, Some(want));
        self.coerce(got, want);
        got
    }

    /// @param at: the expression; @param want: as in [`Checker::expr`].
    fn expr_of(&mut self, at: At, want: Option<T>) -> T {
        let tree = self.tree(at);
        let node = tree.node(at.node);
        let kids = self.kids(at);
        match node.kind {
            N::Lit => self.literal(&tree, node.tok),
            N::Path => {
                let (ty, what) = self.path_value(at);
                let last = tree.children(at.node).filter(|c| tree.kind(*c) == N::Seg).last();
                if let Some(seg) = last.filter(|_| !matches!(what, What::Unknown)) {
                    self.note_value(&tree, at.node, tree.node(seg).tok, what);
                }
                ty
            }
            N::Call => self.call(at, &kids, want),
            N::Method => self.method_call(at, &kids, want),
            N::MacroCall => self.macro_call(at, want, false),
            N::Block if node.tok != NONE => self.labelled(at, node.tok, want),
            N::Block => self.block(at, want),
            N::File => kids.first().map_or(UNIT, |inner| self.expr(*inner, want)),
            N::FieldOf => self.field(&tree, at, &kids),
            N::Index => self.index(&kids),
            N::Deref => {
                let inner = self.expr(kids[0], None);
                let inner = self.facts.resolved(inner);
                match self.facts.types.get(inner) {
                    Ty::Ptr(of, _) => of,
                    Ty::Unknown | Ty::Var(_) => UNKNOWN,
                    Ty::Far(..) => self.held_by_far(inner),
                    _ => self.deref(inner).unwrap_or(UNKNOWN),
                }
            }
            N::AddrOf | N::AddrOfMut => {
                let hint = want.and_then(|w| match self.facts.types.get(self.facts.shallow(w)) {
                    Ty::Ref(of, _) | Ty::Ptr(of, _) => Some(of),
                    _ => None,
                });
                let inner = self.expr(kids[0], hint);
                let is_raw = tree.tokens.text(node.tok + 1) == "raw" && matches!(tree.tokens.text(node.tok + 2), "const" | "mut");
                self.facts.types.add(if is_raw { Ty::Ptr(inner, node.kind == N::AddrOfMut) } else { Ty::Ref(inner, node.kind == N::AddrOfMut) })
            }
            N::Not | N::Neg => {
                let inner = self.expr(kids[0], want);
                let inner = self.facts.resolved(inner);
                if inner == BOOL || inner == UNKNOWN || inner == NEVER || is_number(&self.facts, inner) {
                    return inner;
                }
                let of = if node.kind == N::Not { self.facts.lang.not } else { self.facts.lang.neg };
                self.name_of(of, OUTPUT, &[inner])
            }
            N::Binary => self.binary(&tree, node.tok, &kids, want),
            N::Assign => {
                let to = self.expr(kids[0], None);
                self.coerced(kids[1], to);
                UNIT
            }
            N::AssignOp => {
                let to = self.expr(kids[0], None);
                let to = self.facts.resolved(to);
                let is_shift = matches!(tree.tokens.text(node.tok), "<" | ">");
                let is_count = is_number(&self.facts, to) && !is_shift;
                let by = self.expr(kids[1], is_count.then_some(to));
                if is_count && is_number(&self.facts, by) {
                    self.same(to, by);
                }
                UNIT
            }
            N::Cast => {
                let ty = self.written(kids[1]);
                let from = self.expr(kids[0], Some(ty));
                let is_fn = matches!(self.facts.types.get(ty), Ty::FnPtr(_));
                if is_fn {
                    self.coerce(from, ty);
                }
                ty
            }
            N::Try => {
                let inner = self.expr(kids[0], None);
                let inner = self.bare(inner);
                match self.facts.types.get(inner) {
                    Ty::Adt(id, args) if id == self.facts.lang.option || id == self.facts.lang.result => self.facts.types.at(args, 0),
                    Ty::Unknown => inner,
                    Ty::Far(0, args) => {
                        let args = self.facts.types.of(args).to_vec();
                        let held: Vec<T> = args.into_iter().map(|ty| self.held_by_far(ty)).collect();
                        self.facts.far_of(&held)
                    }
                    Ty::Far(..) => self.held_by_far(inner),
                    _ => self.name_of(self.facts.lang.try_, OUTPUT, &[inner]),
                }
            }
            N::Await => {
                let inner = self.expr(kids[0], None);
                let inner = self.facts.resolved(inner);
                match self.facts.types.get(inner) {
                    Ty::Async(of) => of,
                    Ty::Unknown => inner,
                    Ty::Far(..) => self.held_by_far(inner),
                    _ => self.name_of(self.facts.lang.into_future, OUTPUT, &[inner]),
                }
            }
            N::Range => self.range(&tree, node.from, node.tok, &kids),
            N::AsyncBlock => {
                let gives = self.facts.open();
                let of = self.within(gives, |this| this.expr(kids[0], None));
                self.join_into(of, gives);
                self.facts.types.add(Ty::Async(gives))
            }
            N::If => self.if_else(&kids, want),
            N::LetCond => {
                let value = self.expr(kids[1], None);
                self.pattern(kids[0], value);
                BOOL
            }
            N::Match => self.match_arms(&kids, want),
            N::Select => {
                let is_dead = self.state.is_dead;
                let target = want.filter(|w| self.is_target(*w));
                let (mut out, mut are_dead) = (None, true);
                for kid in &kids {
                    self.state.is_dead = is_dead;
                    let got = self.expr(*kid, want.or(out));
                    if self.kind(*kid) == N::Match {
                        self.join(&mut out, got, target);
                        are_dead &= self.state.is_dead;
                    }
                }
                self.state.is_dead = is_dead || are_dead;
                out.unwrap_or(UNKNOWN)
            }
            N::Loop | N::While | N::For => self.repeated(&tree, at, &kids, want),
            N::Closure => self.closure(&tree, at, want),
            N::Return => {
                let gives = self.state.gives.0;
                match kids.first() {
                    Some(value) => _ = self.coerced(*value, gives),
                    None => _ = self.same(gives, UNIT),
                }
                NEVER
            }
            N::Break => self.leave(&tree, node.tok, &kids),
            N::Continue => NEVER,
            N::StructLit => self.struct_literal(&tree, at, &kids, want),
            N::Tuple => {
                let hints = match want.map(|w| self.facts.types.get(self.facts.shallow(w))) {
                    Some(Ty::Tuple(list)) => self.facts.types.of(list).to_vec(),
                    _ => Vec::new(),
                };
                let mut parts = Vec::with_capacity(kids.len());
                for (at, kid) in kids.iter().enumerate() {
                    let hint = hints.get(at).copied();
                    let got = self.expr(*kid, hint);
                    let is_other = hint.is_some_and(|hint| self.is_target(hint) && self.coerce(got, hint));
                    parts.push(if is_other { hint.unwrap_or(got) } else { got });
                }
                self.facts.types.tuple(&parts)
            }
            N::Array => {
                let hint = self.element_hint(want);
                let mut of = None;
                for kid in &kids {
                    let got = self.expr(*kid, hint.or(of));
                    self.join(&mut of, got, hint);
                }
                let of = of.unwrap_or_else(|| self.facts.open());
                let len = self.facts.types.add(Ty::Num(kids.len() as u64));
                self.facts.types.add(Ty::Array(of, len))
            }
            N::Repeat => {
                let hint = self.element_hint(want);
                let of = self.expr(kids[0], hint);
                self.expr(kids[1], Some(USIZE));
                let len = self.facts.number(self.place(), &tree, kids[1].node);
                self.facts.types.add(Ty::Array(of, len))
            }
            N::Underscore => self.facts.open(),
            _ => {
                kids.iter().for_each(|kid| _ = self.expr(*kid, None));
                UNKNOWN
            }
        }
    }

    /// What the parts of an array should be. @param want: what the array should be.
    fn element_hint(&mut self, want: Option<T>) -> Option<T> {
        match self.facts.types.get(self.facts.shallow(want?)) {
            Ty::Array(of, _) | Ty::Slice(of) => Some(of),
            _ => None,
        }
    }

    /// @param tree: the tree; @param tok: the literal.
    fn literal(&mut self, tree: &Tree, tok: Tok) -> T {
        let text = tree.tokens.text(tok);
        // @param text: a number; @param is: whether a type it names will do.
        let named = |text: &str, is: fn(Prim) -> bool| super::items::prim_at_end(text).filter(|p| is(*p));
        let ty = match tree.tokens.kind(tok) {
            lex::Kind::Int if text.starts_with("0x") => named(text, super::ty::is_int),
            lex::Kind::Int | lex::Kind::Float => named(text, |_| true),
            lex::Kind::Str => return self.reference(STR, false),
            lex::Kind::Char => return CHAR,
            lex::Kind::Byte => Some(Prim::U8),
            lex::Kind::Bytes => {
                let byte = self.facts.types.add(Ty::Prim(Prim::U8));
                let len = self.facts.open();
                let bytes = self.facts.types.add(Ty::Array(byte, len));
                return self.reference(bytes, false);
            }
            lex::Kind::CStr => {
                let of = super::sigs::find(&self.facts.index, "core::ffi::CStr");
                let of = self.adt(of, &[]);
                return self.reference(of, false);
            }
            _ => return BOOL,
        };
        match ty {
            Some(prim) => self.facts.types.add(Ty::Prim(prim)),
            None => self.facts.open_as(if tree.tokens.kind(tok) == lex::Kind::Float { Kind::Float } else { Kind::Int }),
        }
    }

    /// `a..b` and its kin. @param tree: the tree; @param from: its first token; @param tok: the dots; @param kids: its ends.
    fn range(&mut self, tree: &Tree, from: Tok, tok: Tok, kids: &[At]) -> T {
        let is_closed = tree.tokens.text(tok + 2) == "=" && tree.tokens.all[tok as usize + 1].is_glued();
        let has_first = from != tok;
        let of = self.facts.open();
        for kid in kids {
            self.coerced(*kid, of);
        }
        let lang = self.facts.lang;
        let id = match (has_first, kids.len() - has_first as usize, is_closed) {
            (true, 1, false) => lang.range,
            (true, 1, true) => lang.range_inclusive,
            (true, ..) => lang.range_from,
            (false, 1, false) => lang.range_to,
            (false, 1, true) => lang.range_to_inclusive,
            _ => return self.adt(lang.range_full, &[]),
        };
        self.adt(id, &[of])
    }

    /// An operator between two values. @param tree: the tree; @param tok: the operator; @param kids: the values; @param want: what is expected.
    fn binary(&mut self, tree: &Tree, tok: Tok, kids: &[At], want: Option<T>) -> T {
        let (sign, next) = (tree.tokens.text(tok), tree.tokens.text((tok + 1).min(tree.tokens.all.len() as Tok - 1)));
        let is_glued = tree.tokens.all[tok as usize].is_glued();
        let is_double = is_glued && next == sign;
        if is_double && matches!(sign, "&" | "|") {
            self.coerced(kids[0], BOOL);
            let is_dead = self.state.is_dead;
            self.coerced(kids[1], BOOL);
            self.state.is_dead = is_dead;
            return BOOL;
        }
        let is_shift = is_double && matches!(sign, "<" | ">");
        let is_compared = !is_shift && matches!(sign, "<" | ">" | "=" | "!");
        let first = self.expr(kids[0], want.filter(|_| !is_compared));
        let first = self.facts.resolved(first);
        let is_count = is_number(&self.facts, first);
        let second = self.expr(kids[1], if is_shift || !is_count { None } else { Some(first) });
        let second = self.facts.resolved(second);
        if first == UNKNOWN {
            return if is_compared { BOOL } else { UNKNOWN };
        }
        let (a, b) = (self.behind(first), self.behind(second));
        let are_counts = is_number(&self.facts, a) && is_number(&self.facts, b);
        if are_counts && !is_shift {
            self.same(a, b);
        }
        if is_compared {
            if !are_counts && self.facts.lang.partial_eq != NO_DEF && matches!(sign, "=" | "!") {
                let args = self.facts.types.list(&[first, second]);
                let goal = Goal::Pred(Pred::Is(self.facts.lang.partial_eq, args));
                self.facts.solving.goals.push(goal);
            }
            return BOOL;
        }
        if are_counts || a == BOOL && b == BOOL {
            return a;
        }
        let at = match sign {
            "+" => 0,
            "-" => 1,
            "*" => 2,
            "/" => 3,
            "%" => 4,
            "&" => 5,
            "|" => 6,
            "^" => 7,
            "<" => 8,
            _ => 9,
        };
        self.name_of(self.facts.lang.operators[at], OUTPUT, &[first, second])
    }

    /// What a reference points to, or the type itself. @param ty: the type.
    fn behind(&mut self, ty: T) -> T {
        match self.facts.types.get(ty) {
            Ty::Ref(of, _) => self.facts.shallow(of),
            _ => ty,
        }
    }

    /// @param kids: the condition, the block and maybe what else; @param want: what is expected.
    fn if_else(&mut self, kids: &[At], want: Option<T>) -> T {
        let before = self.state.locals.len();
        self.coerced(kids[0], BOOL);
        let is_dead = self.state.is_dead;
        let target = want.filter(|w| self.is_target(*w));
        let first = self.expr(kids[1], want);
        let is_first_dead = std::mem::replace(&mut self.state.is_dead, is_dead);
        self.state.locals.truncate(before);
        let Some(other) = kids.get(2) else { return UNIT };
        let mut out = None;
        self.join(&mut out, first, target);
        let second = self.expr(*other, want.or(out));
        self.state.is_dead = is_dead || self.state.is_dead && is_first_dead;
        self.join(&mut out, second, target);
        out.unwrap_or(NEVER)
    }

    /// @param kids: the value and the arms; @param want: what is expected.
    fn match_arms(&mut self, kids: &[At], want: Option<T>) -> T {
        let value = self.expr(kids[0], None);
        let is_dead = self.state.is_dead;
        let target = want.filter(|w| self.is_target(*w));
        let mut out = None;
        let mut are_dead = true;
        for arm in &kids[1..] {
            let tree = self.tree(*arm);
            let is_out = is_off(&tree, arm.node);
            let before = self.state.locals.len();
            self.state.is_dead = is_dead;
            for part in self.kids(*arm) {
                match self.kind(part) {
                    N::Guard => {
                        if let Some(cond) = self.kids(part).first() {
                            self.coerced(*cond, BOOL);
                        }
                    }
                    kind if is_pattern(kind) => self.pattern(part, value),
                    _ => {
                        let got = self.expr(part, want.or(out));
                        if !is_out {
                            self.join(&mut out, got, target);
                        }
                    }
                }
            }
            are_dead &= self.state.is_dead || is_out;
            self.state.locals.truncate(before);
        }
        self.state.is_dead = is_dead || are_dead;
        out.unwrap_or(NEVER)
    }

    /// Whether a type is one that each branch of an expression can be made into. @param ty: the type.
    fn is_target(&self, ty: T) -> bool {
        let ty = self.facts.shallow(ty);
        ty != STR && !matches!(self.facts.types.get(ty), Ty::Var(_) | Ty::Unknown | Ty::Dyn(..) | Ty::Slice(_) | Ty::Never)
    }

    /// Takes in the type of one more branch. @param out: the type of those before; @param got: this one's; @param want: what all have to become, if that is known.
    fn join(&mut self, out: &mut Option<T>, got: T, want: Option<T>) {
        if got == NEVER {
            return;
        }
        if let Some(want) = want {
            self.coerce(got, want);
            *out = Some(want);
            return;
        }
        let Some(known) = *out else {
            *out = Some(got);
            return;
        };
        if self.facts.shallow(known) == UNKNOWN {
            *out = Some(got);
            return;
        }
        if self.same(known, got) || self.coerce(got, known) {
            return;
        }
        if self.coerce(known, got) {
            *out = Some(got);
            return;
        }
        if let (Some(a), Some(b)) = (self.as_pointer(known), self.as_pointer(got)) {
            self.same(a, b);
            *out = Some(a);
        }
    }

    /// @param got: a type; @param to: an open type that it is to be, unless it is never reached.
    fn join_into(&mut self, got: T, to: T) {
        if got != NEVER {
            self.coerce(got, to);
        }
    }

    /// A function's or a closure's type as a pointer to a function. @param ty: the type.
    fn as_pointer(&mut self, ty: T) -> Option<T> {
        match self.facts.types.get(self.facts.shallow(ty)) {
            Ty::Fn(id, args) => {
                let list = self.facts.call_list(id, args);
                Some(self.facts.types.add(Ty::FnPtr(list)))
            }
            Ty::Closure(_, sig) => Some(sig),
            Ty::FnPtr(_) => Some(ty),
            _ => None,
        }
    }

    /// `loop`, `while` and `for`. @param tree: the tree; @param at: the loop; @param kids: its parts; @param want: what is expected.
    fn repeated(&mut self, tree: &Tree, at: At, kids: &[At], want: Option<T>) -> T {
        let node = tree.node(at.node);
        let label = if node.tok == NONE { 0 } else { name(tree.tokens.text(node.tok)) };
        let before = self.state.locals.len();
        let is_plain = node.kind == N::Loop;
        let is_before = self.state.is_dead;
        self.state.loops.push(Loop { label, is_loop: true, is_left: false, gives: None, want: want.filter(|w| is_plain && self.is_target(*w)) });
        let mut is_dead = is_before;
        match node.kind {
            N::Loop => _ = self.expr(kids[0], Some(UNIT)),
            N::While => {
                self.coerced(kids[0], BOOL);
                is_dead = self.state.is_dead;
                self.expr(kids[1], Some(UNIT));
            }
            _ => {
                let from = self.expr(kids[1], None);
                is_dead = self.state.is_dead;
                let from = self.bare(from);
                let item = match self.facts.types.get(from) {
                    Ty::Unknown => UNKNOWN,
                    Ty::Far(1.., args) if self.facts.types.of(args).len() == 1 => self.held_by_far(from),
                    Ty::Far(..) => from,
                    _ => self.name_of(self.facts.lang.into_iterator, ITEM, &[from]),
                };
                self.pattern(kids[0], item);
                self.expr(kids[2], Some(UNIT));
            }
        }
        self.state.locals.truncate(before);
        self.state.is_dead = is_dead;
        let done = self.state.loops.pop();
        match done {
            Some(done) if is_plain => if done.is_left { done.gives.unwrap_or(UNIT) } else { NEVER },
            _ => UNIT,
        }
    }

    /// A block with a label. @param at: the block; @param tok: the label; @param want: what is expected.
    fn labelled(&mut self, at: At, tok: Tok, want: Option<T>) -> T {
        let label = name(self.tree(at).tokens.text(tok));
        let target = want.filter(|w| self.is_target(*w));
        self.state.loops.push(Loop { label, is_loop: false, is_left: false, gives: None, want: target });
        let is_dead = self.state.is_dead;
        let own = self.block(at, want);
        let Some(done) = self.state.loops.pop() else { return own };
        if done.is_left {
            self.state.is_dead = is_dead;
        }
        let mut out = done.gives;
        self.join(&mut out, own, target);
        out.unwrap_or(own)
    }

    /// `break`. @param tree: the tree; @param tok: its label or nothing; @param kids: its value.
    fn leave(&mut self, tree: &Tree, tok: Tok, kids: &[At]) -> T {
        let label = if tok == NONE { None } else { Some(name(tree.tokens.text(tok))) };
        let at = self.state.loops.iter().rposition(|l| label.map_or(l.is_loop, |label| l.label == label));
        let want = at.and_then(|at| self.state.loops[at].want.or(self.state.loops[at].gives));
        let got = kids.first().map_or(UNIT, |value| self.expr(*value, want));
        if let Some(at) = at {
            let mut gives = self.state.loops[at].gives;
            self.join(&mut gives, got, self.state.loops[at].want);
            self.state.loops[at].gives = gives;
            self.state.loops[at].is_left = true;
        }
        NEVER
    }

    /// Goes through code that gives something of its own: a closure's or that of `async`. @param gives: what `return` in it gives; @param each: goes through it.
    fn within(&mut self, gives: T, each: impl FnOnce(&mut Checker) -> T) -> T {
        let before = self.state.locals.len();
        let loops = std::mem::take(&mut self.state.loops);
        let own = std::mem::replace(&mut self.state.gives, T2(gives));
        let is_dead = std::mem::take(&mut self.state.is_dead);
        let out = each(self);
        self.state.locals.truncate(before);
        self.state.loops = loops;
        self.state.gives = own;
        self.state.is_dead = is_dead;
        out
    }

    /// @param at: the block; @param want: what is expected.
    fn block(&mut self, at: At, want: Option<T>) -> T {
        let before = self.state.locals.len();
        let own = self.state.code.scopes.get(&at).copied();
        let scope = self.state.scope;
        self.state.scope = own.unwrap_or(scope);
        self.state.rooms.extend(own.map(|own| (own, before)));
        let out = self.statements(at, want);
        self.state.rooms.truncate(self.state.rooms.len() - usize::from(own.is_some()));
        self.state.scope = scope;
        self.state.locals.truncate(before);
        out
    }

    /// The statements of a block, which may declare names for what follows. @param at: the block; @param want: what is expected; @returns what it gives.
    fn statements(&mut self, at: At, want: Option<T>) -> T {
        let tree = self.tree(at);
        let kids = self.kids(at);
        let mut out = None;
        for (number, kid) in kids.iter().enumerate() {
            let is_last = number + 1 == kids.len();
            let kind = tree.kind(kid.node);
            match kind {
                N::Let => self.declare(&tree, *kid),
                N::Semi => {
                    let before = self.state.locals.len();
                    for inner in self.kids(*kid) {
                        if tree.kind(inner.node) == N::MacroCall {
                            self.macro_call(inner, None, true);
                        } else {
                            self.expr(inner, None);
                        }
                    }
                    if is_off(&tree, kid.node) {
                        self.state.locals.truncate(before);
                    }
                }
                kind if code::is_item(kind) => {}
                N::MacroCall => {
                    let got = self.macro_call(*kid, want.filter(|_| is_last), true);
                    if got == NEVER {
                        self.state.is_dead = true;
                    }
                    out = is_last.then_some(got);
                }
                _ if is_last => out = Some(self.expr(*kid, want)),
                _ => _ = self.expr(*kid, Some(UNIT)),
            }
        }
        out.unwrap_or(if self.state.is_dead { NEVER } else { UNIT })
    }

    /// `let`. @param tree: the tree; @param at: the statement.
    fn declare(&mut self, tree: &Tree, at: At) {
        let before = self.state.locals.len();
        let kids = self.kids(at);
        let mut ty = None;
        let mut value = None;
        for kid in &kids[1..] {
            match tree.kind(kid.node) {
                N::Else => {
                    let is_dead = self.state.is_dead;
                    if let Some(block) = self.kids(*kid).first() {
                        self.expr(*block, None);
                    }
                    self.state.is_dead = is_dead;
                }
                kind if ty.is_none() && value.is_none() && is_type(kind) && self.is_after_colon(tree, *kid) => ty = Some(self.written(*kid)),
                _ => {
                    let got = match ty {
                        Some(ty) => self.coerced(*kid, ty),
                        None => self.expr(*kid, None),
                    };
                    value = Some(got);
                }
            }
        }
        let ty = match (ty, value) {
            (Some(ty), Some(got)) if self.facts.shallow(ty) == UNKNOWN => got,
            (Some(ty), _) => ty,
            (None, Some(got)) if got != NEVER => got,
            _ => self.facts.open(),
        };
        self.pattern(kids[0], ty);
        if is_off(tree, at.node) {
            self.state.locals.truncate(before);
        }
    }

    /// Whether a node stands after a `:`, as the type of a `let` does and its value does not. @param tree: the tree; @param at: the node.
    fn is_after_colon(&self, tree: &Tree, at: At) -> bool {
        let from = tree.node(at.node).from;
        let mut before = from.saturating_sub(1);
        while before > 0 && tree.tokens.kind(before) == lex::Kind::OpenPart {
            before -= 1;
        }
        tree.tokens.text(before) == ":"
    }

    /// A macro call as an expression or a statement. @param at: the call; @param want: what is expected; @param is_statement: whether what it declares is for what follows too.
    fn macro_call(&mut self, at: At, want: Option<T>, is_statement: bool) -> T {
        let Some(made) = self.state.code.made.get(&at).copied() else { return UNKNOWN };
        let (Made::Tree(number) | Made::BuiltIn(_, number) | Made::List(number)) = made;
        let root = At { tree: number, node: self.state.code.trees[number as usize].root };
        let own = match made {
            Made::Tree(_) if is_statement => return self.statements(root, want),
            Made::Tree(_) => return self.block(root, want),
            Made::BuiltIn(own, _) => Some(own),
            Made::List(_) => None,
        };
        let all: Vec<T> = self.kids(root).into_iter().map(|kid| self.expr(kid, None)).collect();
        let first = all.first().copied();
        let Some(own) = own else { return self.facts.far_of(&all) };
        // @param text: a macro's name.
        let is = |text: &str| own == name(text);
        if is("panic") || is("unreachable") || is("compile_error") {
            self.state.is_dead = true;
            return NEVER;
        }
        if is("assert") || is("debug_assert") || is("asm") || is("global_asm") || is("naked_asm") {
            return UNIT;
        }
        if is("line") || is("column") {
            return self.facts.types.add(Ty::Prim(Prim::U32));
        }
        if is("cfg") {
            return BOOL;
        }
        if is("offset_of") {
            return USIZE;
        }
        if is("format_args") || is("format_args_nl") || is("const_format_args") {
            return self.adt(self.facts.lang.arguments, &[]);
        }
        if is("pin") {
            let of = self.reference(first.unwrap_or(UNKNOWN), true);
            let pin = super::sigs::find(&self.facts.index, "core::pin::Pin");
            return self.adt(pin, &[of]);
        }
        if is("include") {
            return UNKNOWN;
        }
        if is("include_bytes") || is("concat_bytes") {
            let byte = self.facts.types.add(Ty::Prim(Prim::U8));
            let len = self.facts.open();
            let of = self.facts.types.add(Ty::Array(byte, len));
            return self.reference(of, false);
        }
        let text = self.reference(STR, false);
        if is("option_env") { self.adt(self.facts.lang.option, &[text]) } else { text }
    }

    /// Lets a value of one type stand where another is asked for. @param got: its type; @param want: the other; @returns whether it can.
    fn coerce(&mut self, got: T, want: T) -> bool {
        let (got, want) = (self.facts.shallow(got), self.facts.shallow(want));
        if got == want || got == NEVER {
            return true;
        }
        match (self.facts.types.get(got), self.facts.types.get(want)) {
            (Ty::Var(_) | Ty::Unknown, _) | (_, Ty::Var(_) | Ty::Unknown) => self.same(got, want),
            (Ty::Ref(a, is_mut), Ty::Ref(b, is_changed)) if is_mut || !is_changed => {
                let mut ty = a;
                for _ in 0..STEPS {
                    if self.same(ty, b) || self.unsize(ty, b) {
                        return true;
                    }
                    let Some(next) = self.deref(ty) else { return false };
                    ty = next;
                }
                false
            }
            (Ty::Ref(a, _), Ty::Ptr(b, _)) | (Ty::Ptr(a, true), Ty::Ptr(b, false)) => self.same(a, b) || self.unsize(a, b),
            (Ty::Fn(..) | Ty::Closure(..), Ty::FnPtr(_)) => self.as_pointer(got).is_some_and(|got| self.same(got, want)),
            (Ty::Adt(a, p), Ty::Adt(b, q)) if a == b => {
                if self.same(got, want) {
                    return true;
                }
                let (p, q) = (self.facts.types.of(p).to_vec(), self.facts.types.of(q).to_vec());
                p.iter().zip(&q).fold(true, |is_fit, (p, q)| (self.same(*p, *q) || self.unsize(*p, *q)) && is_fit)
            }
            _ => self.same(got, want),
        }
    }

    /// `[T; N]` as `[T]`, and any type as `dyn Trait`. @param got: the type; @param want: what it is to become.
    fn unsize(&mut self, got: T, want: T) -> bool {
        let (got, want) = (self.facts.shallow(got), self.facts.shallow(want));
        match (self.facts.types.get(got), self.facts.types.get(want)) {
            (Ty::Array(a, _), Ty::Slice(b)) => self.same(a, b),
            (Ty::Var(_) | Ty::Unknown, _) => false,
            (_, Ty::Dyn(id, list)) => {
                let mut args = vec![got];
                let mut binds = Vec::new();
                for part in self.facts.types.of(list) {
                    match self.facts.types.get(*part) {
                        Ty::Bind(own, of) => binds.push((own, of)),
                        _ => args.push(*part),
                    }
                }
                let args = self.facts.types.list(&args);
                if !self.facts.may_have(id, args) {
                    return false;
                }
                self.facts.solving.goals.push(Goal::Pred(Pred::Is(id, args)));
                for (own, of) in binds {
                    if let Some((id, args)) = self.facts.trait_with(id, args, own) {
                        self.facts.solving.goals.push(Goal::Pred(Pred::Eq(id, own, args, of)));
                    }
                }
                true
            }
            (Ty::Ref(a, _), Ty::Ref(b, _)) | (Ty::Ptr(a, _), Ty::Ptr(b, _)) => self.unsize(a, b),
            (Ty::Adt(a, p), Ty::Adt(b, q)) if a == b => {
                let (p, q) = (self.facts.types.of(p).to_vec(), self.facts.types.of(q).to_vec());
                p.iter().zip(&q).fold(true, |is_fit, (p, q)| (self.same(*p, *q) || self.unsize(*p, *q)) && is_fit)
            }
            _ => false,
        }
    }

    /// What `*` gives for a value, by itself or by its `Deref`. @param ty: the value's type.
    fn deref(&mut self, ty: T) -> Option<T> {
        let ty = self.facts.resolved(ty);
        match self.facts.types.get(ty) {
            Ty::Ref(of, _) => Some(self.facts.shallow(of)),
            Ty::Adt(..) | Ty::Param(_) | Ty::Proj(..) | Ty::Opaque(..) => {
                let id = self.facts.lang.deref;
                if id == NO_DEF || matches!(self.facts.types.get(ty), Ty::Adt(..)) && !self.facts.has_impl(id, ty) {
                    return None;
                }
                let args = self.facts.types.list(&[ty]);
                if !self.facts.may_have(id, args) {
                    return None;
                }
                let of = self.name_of(id, TARGET, &[ty]);
                Some(self.facts.shallow(of)).filter(|of| *of != UNKNOWN && *of != ty)
            }
            _ => None,
        }
    }

    /// A value, what it points to, and so on; an array at the end also as a slice. @param ty: its type.
    fn steps(&mut self, ty: T) -> Vec<T> {
        let mut out = vec![self.facts.shallow(ty)];
        while out.len() < STEPS {
            let Some(next) = self.deref(out[out.len() - 1]) else { break };
            if out.contains(&next) {
                break;
            }
            out.push(next);
        }
        if let Ty::Array(of, _) = self.facts.types.get(out[out.len() - 1]) {
            out.push(self.facts.types.add(Ty::Slice(of)));
        }
        out
    }

    /// `a.b`. @param tree: the tree; @param at: the expression; @param kids: what is before the dot.
    fn field(&mut self, tree: &Tree, at: At, kids: &[At]) -> T {
        let base = self.expr(kids[0], None);
        let base = self.facts.resolved(base);
        self.field_of(base, name(tree.field_name(at.node)), tree.field_name(at.node))
    }

    /// @param base: a type; @param own: the name of a field; @param text: the same as written.
    fn field_of(&mut self, base: T, own: Name, text: &str) -> T {
        for ty in self.steps(base) {
            match self.facts.types.get(ty) {
                Ty::Tuple(list) => {
                    if let Some(of) = text.parse::<usize>().ok().and_then(|at| self.facts.types.of(list).get(at).copied()) {
                        return of;
                    }
                }
                Ty::Adt(id, args) => {
                    let from = self.state.scope;
                    let fields = self.facts.fields(id);
                    let found = fields.iter().find(|f| f.name == own && self.facts.index.may_see(f.vis, from));
                    if let Some(field) = found {
                        let args = self.facts.types.of(args).to_vec();
                        let of = self.facts.types.subst(field.ty, &args);
                        return self.facts.norm(of);
                    }
                }
                Ty::Far(..) => return self.field_of_far(ty, own),
                _ => {}
            }
        }
        UNKNOWN
    }

    /// A field of something that another crate made. @param ty: its type; @param own: the field's name.
    fn field_of_far(&mut self, ty: T, own: Name) -> T {
        for of in self.made_from(ty) {
            if let Ty::Adt(id, args) = self.facts.types.get(of) {
                if let Some(field) = self.facts.fields(id).iter().find(|f| f.name == own) {
                    let args = self.facts.types.of(args).to_vec();
                    let of = self.facts.types.subst(field.ty, &args);
                    return self.facts.norm(of);
                }
            }
        }
        self.facts.far_of(&[ty])
    }

    /// The types that something of another crate was made from, with what these are made of, the nearest first. @param ty: its type.
    fn made_from(&mut self, ty: T) -> Vec<T> {
        let Ty::Far(0, list) = self.facts.types.get(ty) else { return Vec::new() };
        let mut out: Vec<T> = self.facts.types.of(list).iter().copied().filter(|ty| *ty != NEVER).collect();
        let mut at = 0;
        while at < out.len() && out.len() < FAR_LIMIT * 4 {
            let of = self.facts.shallow(out[at]);
            let mut parts = Vec::new();
            self.facts.types.map(of, &mut |_, part| {
                parts.push(part);
                part
            });
            parts.extend(self.named_for_far(of));
            for part in parts {
                if !out.contains(&part) {
                    out.push(part);
                }
            }
            at += 1;
        }
        out
    }

    /// The types that a type names for another crate, as what a service answers or a stream gives. @param ty: the type.
    fn named_for_far(&mut self, ty: T) -> Vec<T> {
        let mut out = Vec::new();
        if matches!(self.facts.types.get(ty), Ty::Param(_) | Ty::Opaque(..) | Ty::Proj(..)) {
            let mut all = self.facts.bounds_of(ty);
            all.extend(self.facts.solving.env.iter().copied());
            for pred in all {
                match pred {
                    Pred::Eq(id, _, args, of) if self.facts.index.is_far(id) && self.facts.types.at(args, 0) == ty => out.push(of),
                    _ => {}
                }
            }
            return out;
        }
        if !matches!(self.facts.types.get(ty), Ty::Adt(id, _) if !self.facts.index.is_std(id)) {
            return out;
        }
        let head = self.facts.head(ty);
        let index = Arc::clone(&self.facts.index);
        index.far_impls(head, &mut |of| {
            let point = self.facts.point();
            let count = self.facts.generics(of).count;
            let args = self.facts.open_list(count);
            if self.is_for(of, &args, ty) {
                for (_, member) in index.members(of).iter().filter(|(_, member)| index.def(*member).kind == D::Alias) {
                    let Some(given) = self.facts.alias(*member) else { continue };
                    let given = self.facts.types.subst(given, &args);
                    let given = self.facts.norm(given);
                    let given = self.facts.deep(given);
                    if self.facts.types.flags(given) & super::ty::HAS_VAR == 0 {
                        out.push(given);
                    }
                }
            }
            self.facts.back(point);
        });
        out
    }

    /// `a[b]`. @param kids: both.
    fn index(&mut self, kids: &[At]) -> T {
        let base = self.expr(kids[0], None);
        let by = self.expr(kids[1], None);
        let base = self.facts.resolved(base);
        let by = self.facts.resolved(by);
        let is_place = matches!(self.facts.types.get(by), Ty::Var(_)) && is_number(&self.facts, by) || by == USIZE;
        for ty in self.steps(base) {
            match self.facts.types.get(ty) {
                Ty::Array(of, _) | Ty::Slice(of) if is_place => {
                    self.same(by, USIZE);
                    return self.facts.shallow(of);
                }
                Ty::Far(..) => return ty,
                Ty::Unknown | Ty::Var(_) => return UNKNOWN,
                _ => {}
            }
            let args = self.facts.types.list(&[ty, by]);
            let id = self.facts.lang.index;
            if id != NO_DEF && self.facts.has_impl(id, ty) && self.facts.may_have(id, args) {
                let of = self.name_of(id, OUTPUT, &[ty, by]);
                return self.facts.resolved(of);
            }
        }
        UNKNOWN
    }

    /// `S { a: b }`. @param tree: the tree; @param at: the expression; @param kids: the path and the fields; @param want: what is expected.
    fn struct_literal(&mut self, tree: &Arc<Tree>, at: At, kids: &[At], want: Option<T>) -> T {
        let path = kids[0];
        let made = self.maker(tree, At { tree: at.tree, node: path.node });
        let (id, ty) = match made {
            Some((id, ty)) => (id, ty),
            None => (NO_DEF, self.written(path)),
        };
        if let Some(seg) = tree.children(path.node).filter(|c| tree.kind(*c) == N::Seg).last() {
            self.note_value(tree, path.node, tree.node(seg).tok, if id == NO_DEF { What::Unknown } else { What::Def(id) });
        }
        if let Some(want) = want.filter(|w| !matches!(self.facts.types.get(self.facts.shallow(*w)), Ty::Var(_))) {
            self.same(ty, want);
        }
        let args = if let Ty::Adt(_, args) = self.facts.types.get(ty) { self.facts.types.of(args).to_vec() } else { Vec::new() };
        let fields = if id == NO_DEF { Arc::default() } else { self.facts.fields(id) };
        for part in &kids[1..] {
            let value = self.kids(*part).first().copied();
            if tree.kind(part.node) == N::Base {
                if let Some(value) = value {
                    let got = self.expr(value, Some(ty));
                    self.same(got, ty);
                }
                continue;
            }
            let tok = tree.node(part.node).tok;
            if tok == NONE {
                continue;
            }
            let own = name(tree.tokens.text(tok));
            let of = fields.iter().find(|f| f.name == own).map(|f| f.ty);
            let of = of.map(|of| {
                let of = self.facts.types.subst(of, &args);
                self.facts.norm(of)
            });
            let got = match value {
                Some(value) => self.expr(value, of),
                None => self.local(tree, tok).or_else(|| self.constant_named(own)).unwrap_or(UNKNOWN),
            };
            if let Some(of) = of {
                self.coerce(got, of);
            }
        }
        ty
    }

    /// The type of a constant or static that a single name means. @param own: the name.
    fn constant_named(&mut self, own: Name) -> Option<T> {
        match self.facts.index.lookup(self.state.scope, own, Ns::Values)? {
            Target::Def(id) if matches!(self.facts.index.def(id).kind, D::Const | D::Static) => Some(self.constant_of(id)),
            _ => None,
        }
    }

    /// The type of a constant or static where its name is used. @param id: it.
    fn constant_of(&mut self, id: DefId) -> T {
        let ty = self.facts.constant(id);
        let ty = self.facts.norm(ty);
        let def = self.facts.index.def(id);
        if def.kind == D::Static && def.extra == 1 {
            let key = super::sigs::find(&self.facts.index, "std::thread::LocalKey");
            return self.adt(key, &[ty]);
        }
        ty
    }
}

/// Whether a node is a pattern. @param kind: what it is.
fn is_pattern(kind: N) -> bool {
    matches!(kind, N::PBind | N::PWild | N::PRest | N::PTuple | N::PTupleStruct | N::PStruct | N::PField | N::PPath | N::PRef | N::POr | N::PSlice | N::PLit | N::PMacro)
}
