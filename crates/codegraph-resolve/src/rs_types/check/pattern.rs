//! Patterns: the names they bring, each with its type.

use super::*;

/// How the names in a pattern hold what they stand for, if the value was behind a reference.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    Value,
    Reference,
    Change,
}

impl Checker {
    /// Declares the names in a pattern. @param at: the pattern; @param ty: the type of what it stands for.
    pub(super) fn pattern(&mut self, at: At, ty: T) {
        self.pattern_in(at, ty, Hold::Value);
    }

    /// What another crate's value is where its shape tells: the type it was made from that has this shape, or the value's own type. @param ty: its type; @param is_it: whether a type has the shape.
    fn found_in_far(&mut self, ty: T, is_it: impl Fn(&Self, Ty) -> bool) -> T {
        self.made_from(ty).into_iter().find(|of| is_it(self, self.facts.types.get(*of))).unwrap_or(ty)
    }

    /// What was in a value of another crate, as `Some` has it, or what a closure is given: seldom an option itself, which the first of its types says. @param ty: the type of the whole.
    pub(super) fn taken_out(&mut self, ty: T) -> T {
        let ty = self.facts.resolved(ty);
        match self.facts.types.get(ty) {
            Ty::Ref(of, is_mut) => {
                let of = self.taken_out(of);
                self.reference(of, is_mut)
            }
            Ty::Far(0, list) if self.facts.types.of(list).first() != Some(&NEVER) => {
                let mut all = vec![NEVER];
                all.extend(self.facts.types.of(list));
                let list = self.facts.types.list(&all);
                self.facts.types.add(Ty::Far(0, list))
            }
            _ => ty,
        }
    }

    /// What the parts of an entry are that was found in a map of another crate, or in one like it: what the map was given in `<…>`. @param ty: the type of the entry; @param count: how many parts there are.
    fn entry_in_far(&mut self, ty: T, count: usize) -> Option<Vec<T>> {
        let of = self.made_from(ty).into_iter().find_map(|of| match self.facts.types.get(of) {
            Ty::Far(1.., args) if count > 1 && self.facts.types.of(args).len() == count => Some(args),
            _ => None,
        })?;
        let parts = self.facts.types.of(of).to_vec();
        Some(parts.into_iter().map(|part| self.reference(part, true)).collect())
    }

    /// @param at: the pattern; @param ty: the type of what it stands for; @param hold: how its names hold it.
    fn pattern_in(&mut self, at: At, ty: T, hold: Hold) {
        let tree = self.tree(at);
        let node = tree.node(at.node);
        let kids = self.kids(at);
        let (mut ty, mut hold) = (self.facts.resolved(ty), hold);
        let is_name = node.kind == N::PBind && !self.is_constant(&tree, at);
        if !is_name && !matches!(node.kind, N::PWild | N::PRest | N::PRef | N::POr | N::PMacro) && !self.is_text(&tree, at) {
            while let Ty::Ref(of, is_mut) = self.facts.types.get(ty) {
                ty = self.facts.resolved(of);
                hold = if is_mut && hold != Hold::Reference { Hold::Change } else { Hold::Reference };
            }
        }
        match node.kind {
            N::PBind if is_name => {
                let words: Vec<&str> = (node.from..node.tok).map(|tok| tree.tokens.text(tok)).collect();
                let is_ref = words.contains(&"ref");
                let is_mut = words.contains(&"mut");
                let own = match hold {
                    _ if is_ref => self.reference(ty, is_mut),
                    Hold::Reference if !is_mut => self.reference(ty, false),
                    Hold::Change if !is_mut => self.reference(ty, true),
                    _ => ty,
                };
                if let Some(inner) = kids.first() {
                    if tree.kind(inner.node) != N::PRest {
                        self.pattern_in(*inner, ty, hold);
                    }
                }
                self.bind(&tree, node.tok, own);
            }
            N::PBind | N::PPath => {
                let path = if node.kind == N::PPath { kids.first().copied() } else { None };
                let of = match path {
                    Some(path) => self.path_value(path).0,
                    None => self.constant_or_unit(name(tree.tokens.text(node.tok))),
                };
                self.same(of, ty);
            }
            N::PRef => {
                let of = match self.facts.types.get(ty) {
                    Ty::Ref(of, _) => of,
                    Ty::Var(_) => {
                        let of = self.facts.open();
                        let whole = self.reference(of, false);
                        self.same(ty, whole);
                        of
                    }
                    Ty::Far(..) => ty,
                    _ => UNKNOWN,
                };
                if let Some(inner) = kids.first() {
                    self.pattern_in(*inner, of, Hold::Value);
                }
            }
            N::POr => kids.iter().for_each(|kid| self.pattern_in(*kid, ty, hold)),
            N::PTuple => {
                if matches!(self.facts.types.get(ty), Ty::Var(_)) && !kids.iter().any(|kid| tree.kind(kid.node) == N::PRest) {
                    let parts = self.facts.open_list(kids.len() as u32);
                    let whole = self.facts.types.tuple(&parts);
                    self.same(ty, whole);
                    ty = self.facts.shallow(ty);
                }
                let parts = match self.facts.types.get(ty) {
                    Ty::Tuple(list) => self.facts.types.of(list).to_vec(),
                    Ty::Far(..) => {
                        let count = kids.len();
                        let found = self.found_in_far(ty, |this, other| matches!(other, Ty::Tuple(list) if this.facts.types.of(list).len() == count));
                        let parts = if let Ty::Tuple(list) = self.facts.types.get(found) { self.facts.types.of(list).to_vec() } else { Vec::new() };
                        let is_it = parts.iter().zip(&kids).all(|(part, kid)| tree.kind(kid.node) != N::PTuple || matches!(self.facts.types.get(self.facts.shallow(*part)), Ty::Tuple(_) | Ty::Far(..)));
                        let entry = if parts.is_empty() || !is_it { self.entry_in_far(ty, count) } else { None };
                        entry.unwrap_or(if parts.is_empty() || !is_it { vec![ty; count] } else { parts })
                    }
                    _ => Vec::new(),
                };
                self.in_order(&tree, &kids, &parts, hold);
            }
            N::PTupleStruct | N::PStruct => {
                let made = kids.first().and_then(|path| self.maker(&tree, *path));
                let mut fields = Vec::new();
                if let Some((id, of)) = made {
                    let whole = self.facts.types.get(self.facts.shallow(of));
                    if let Ty::Adt(id, _) = whole {
                        ty = self.found_in_far(ty, |_, other| matches!(other, Ty::Adt(other, _) if other == id));
                    }
                    self.same(of, ty);
                    if let Ty::Adt(_, args) = self.facts.types.get(of) {
                        let mut args = self.facts.types.of(args).to_vec();
                        if matches!(self.facts.types.get(ty), Ty::Far(..)) {
                            let part = self.taken_out(ty);
                            for arg in &mut args {
                                let is_open = matches!(self.facts.types.get(self.facts.shallow(*arg)), Ty::Var(_));
                                *arg = if is_open { part } else { *arg };
                            }
                        }
                        for field in self.facts.fields(id).iter() {
                            let ty = self.facts.types.subst(field.ty, &args);
                            fields.push((field.name, self.facts.norm(ty)));
                        }
                    }
                }
                if node.kind == N::PTupleStruct {
                    let mut parts: Vec<T> = fields.iter().map(|(_, ty)| *ty).collect();
                    if let (None, Ty::Far(of, _)) = (made, self.facts.types.get(ty)) {
                        let part = if of == 0 { ty } else { self.facts.far_of(&[ty]) };
                        let part = self.taken_out(part);
                        parts = vec![part; kids.len()];
                    }
                    self.in_order(&tree, &kids[1..], &parts, hold);
                    return;
                }
                for kid in kids.iter().skip(1).filter(|kid| tree.kind(kid.node) == N::PField) {
                    let own = name(tree.name(kid.node));
                    let of = fields.iter().find(|(n, _)| *n == own).map_or(UNKNOWN, |(_, ty)| *ty);
                    if let Some(inner) = self.kids(*kid).first() {
                        self.pattern_in(*inner, of, hold);
                    }
                }
            }
            N::PSlice => {
                let of = match self.facts.types.get(ty) {
                    Ty::Slice(of) | Ty::Array(of, _) => of,
                    Ty::Far(..) => ty,
                    _ => UNKNOWN,
                };
                for kid in &kids {
                    let is_rest = tree.kind(kid.node) == N::PBind && self.kids(*kid).first().is_some_and(|inner| tree.kind(inner.node) == N::PRest);
                    let part = if is_rest && of != UNKNOWN { self.facts.types.add(Ty::Slice(of)) } else { of };
                    self.pattern_in(*kid, part, hold);
                }
            }
            N::PLit if node.tok != NONE && node.to == node.from + 1 => {
                let of = self.literal(&tree, node.tok);
                self.same(of, ty);
            }
            N::PMacro => {
                if let Some(Made::Tree(number)) = self.state.code.made.get(&at).copied() {
                    let root = At { tree: number, node: self.state.code.trees[number as usize].root };
                    self.kids(root).iter().for_each(|kid| self.pattern_in(*kid, ty, hold));
                }
            }
            _ => {}
        }
    }

    /// The parts of a tuple's pattern, of which `..` may leave some out. @param tree: the tree; @param kids: the patterns; @param parts: the types; @param hold: how the names hold what they stand for.
    fn in_order(&mut self, tree: &Tree, kids: &[At], parts: &[T], hold: Hold) {
        let rest = kids.iter().position(|kid| tree.kind(kid.node) == N::PRest);
        for (number, kid) in kids.iter().enumerate() {
            let at = match rest {
                Some(rest) if number > rest => (parts.len() + number).checked_sub(kids.len()),
                _ => Some(number),
            };
            let ty = at.and_then(|at| parts.get(at).copied()).unwrap_or(UNKNOWN);
            self.pattern_in(*kid, ty, hold);
        }
    }

    /// Whether a pattern is a text or bytes, which stand for a reference themselves. @param tree: the tree; @param at: the pattern.
    fn is_text(&self, tree: &Tree, at: At) -> bool {
        let node = tree.node(at.node);
        node.kind == N::PLit && node.tok != NONE && matches!(tree.tokens.kind(node.tok), lex::Kind::Str | lex::Kind::Bytes | lex::Kind::CStr)
    }

    /// Whether a single name in a pattern is a constant or a variant and brings no name. @param tree: the tree; @param at: the pattern.
    fn is_constant(&self, tree: &Tree, at: At) -> bool {
        let node = tree.node(at.node);
        if node.from != node.tok || node.to != node.tok + 1 {
            return false;
        }
        match self.facts.index.lookup(self.state.scope, name(tree.tokens.text(node.tok)), Ns::Values) {
            Some(Target::Def(id)) => {
                let def = self.facts.index.def(id);
                let is_unit = matches!(def.kind, D::Variant | D::Struct) && self.facts.index.tree(def.tree).child(def.node, N::TupleFields).is_none();
                is_unit || def.kind == D::Const
            }
            _ => false,
        }
    }

    /// The type of a constant, or of a struct or variant with nothing in it. @param own: its name.
    fn constant_or_unit(&mut self, own: Name) -> T {
        let Some(Target::Def(id)) = self.facts.index.lookup(self.state.scope, own, Ns::Values) else { return UNKNOWN };
        let def = *self.facts.index.def(id);
        if def.kind == D::Const {
            let ty = self.facts.constant(id);
            return self.facts.norm(ty);
        }
        let of = if def.kind == D::Variant { def.parent } else { id };
        let count = self.facts.generics(of).count;
        let args = self.facts.open_list(count);
        self.made_by(id, &args)
    }

    /// The struct or variant that a path before braces or brackets means, and its type. @param tree: the tree; @param path: the path.
    pub(super) fn maker(&mut self, tree: &Arc<Tree>, path: At) -> Option<(DefId, T)> {
        let place = self.place();
        let segs: Vec<Id> = tree.children(path.node).filter(|c| tree.kind(*c) == N::Seg).collect();
        let names = self.facts.index.path_of(tree, path.node);
        let has_own = names.start == Start::Plain && names.names.first() == Some(&super::super::sigs::SELF) || tree.child(path.node, N::QSelf).is_some();
        if !has_own {
            if let Some((Target::Def(id), 0)) = self.facts.index.resolve(self.state.scope, &names, Ns::Types) {
                let def = *self.facts.index.def(id);
                if def.kind == D::Variant {
                    let seg = segs.iter().rev().take(2).find(|seg| tree.child(**seg, N::GenericArgs).is_some()).map(|seg| (tree, *seg));
                    let args = self.facts.args(place, def.parent, &[], seg, true);
                    return Some((id, self.adt(def.parent, &args)));
                }
            }
        }
        let whole = self.facts.lower_segs(place, tree, path.node, &segs, true);
        let whole = self.facts.norm(whole);
        if let Ty::Adt(id, _) = self.facts.types.get(whole) {
            return Some((id, whole)).filter(|_| self.facts.index.def(id).kind != D::Enum);
        }
        let (last, before) = segs.split_last()?;
        if before.is_empty() {
            return None;
        }
        let base = self.facts.lower_segs(place, tree, path.node, before, true);
        let base = self.facts.norm(base);
        let Ty::Adt(id, _) = self.facts.types.get(base) else { return None };
        let variant = self.facts.index.member(id, name(tree.name(*last)), |kind| kind == D::Variant)?;
        Some((variant, base))
    }
}
