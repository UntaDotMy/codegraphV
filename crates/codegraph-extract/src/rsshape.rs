//! What other files can read a type from in a Rust file, as `shape` has it for scripts. A function says what it returns, so of its body nothing counts; what an `impl` gives to a type and what a `use` or a `mod` brings into sight count by the names they are reached by.
//! A name moves in one of two ways: it stands for something else now, or it is still the same and something found through it is not (`docs/design/type-aware-sync.md`).

use crate::rust::lex::{mended, Kind, Tok, Tokens, NONE};
use crate::rust::parse::{parse, Read};
use crate::rust::tree::{Id, Tree, N};
use crate::shape::{hash_of, mixed};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// What the hash of a name goes by when something found through the name moved. @param name: the hash.
pub(crate) fn through(name: u64) -> u64 {
    mixed(name, b" through")
}

/// What it goes by when every name in the module or the enum it names moved. @param name: the hash.
fn inside(name: u64) -> u64 {
    mixed(name, b" inside")
}

/// What it goes by when a type got or lost the trait it names. @param name: the hash.
fn implemented(name: u64) -> u64 {
    mixed(name, b" implemented")
}

/// Whether a name moved in any way. @param name: its hash; @param names: hashes of names that moved.
pub(crate) fn is_moved(name: u64, names: &HashSet<u64>) -> bool {
    names.contains(&name) || [through, inside, implemented].iter().any(|way| names.contains(&way(name)))
}

/// Whether every name of a file moved with the module that it is. @param path: the file; @param names: hashes of names that moved.
pub fn is_inside(path: &str, names: &HashSet<u64>) -> bool {
    let mut parts = path.rsplit('/');
    let stem = parts.next().unwrap_or_default().trim_end_matches(".rs");
    let name = match stem {
        "lib" | "main" => "crate",
        "mod" => parts.next().unwrap_or_default(),
        stem => stem,
    };
    names.contains(&inside(hash_of(name))) || names.contains(&inside(hash_of("super")))
}

/// What a declaration does with the names it reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Its names stand for what those stand for: an alias, an import, a module, a macro.
    Alias,
    /// A type or a trait: it is there or not, and what is found through it follows from what it reads.
    Place,
    /// Its names are reached through something else: a field, a method, what an `impl` gives to a type.
    Reached,
}

/// One declaration.
struct Part {
    way: Way,
    names: Vec<u64>,
    /// What moves with it, as it is called in the rows.
    marks: Vec<u64>,
    /// The identifiers it reads.
    words: HashSet<u64>,
    /// What moves it when it is among the names that moved, exactly so called.
    places: Vec<u64>,
    text: u64,
    /// Whether no other file sees it.
    is_own: bool,
}

/// The declarations of a file.
pub struct Parts(Vec<Part>);

impl Parts {
    /// @param source: the file's text.
    pub fn new(source: &str) -> Parts {
        let tokens = Arc::new(mended(&Arc::from(source), 0));
        let tree = parse(&tokens, tokens.run(), Read::Items, true);
        // @param at: a token.
        let is_module_file = |at: Tok| tokens.text(at) == "mod" && tokens.kind(at + 1) == Kind::Name && tokens.text(at + 2) == ";";
        let has_files = (0..tokens.all.len().saturating_sub(2) as Tok).any(is_module_file);
        let mut reader = Reader { found: Vec::new(), has_files };
        reader.module(&tree, tree.root, &Scope { path: hash_of(""), ..Scope::default() }, &[]);
        Parts(reader.found)
    }

    /// The names other files see and what they are declared as, as pairs of hashes.
    pub fn rows(&self) -> Vec<(u64, u64)> {
        let mut rows = Vec::new();
        for part in self.0.iter().filter(|part| !part.is_own) {
            rows.extend(part.names.iter().map(|name| (if part.way == Way::Reached { through(*name) } else { *name }, part.text)));
            rows.extend(part.marks.iter().map(|mark| (*mark, part.text)));
        }
        rows
    }

    /// Add to `found` what moves with `names`. @param names: hashes of names that moved; @param found: where to.
    pub fn moved(&self, names: &HashSet<u64>, found: &mut HashSet<u64>) {
        for part in &self.0 {
            let is_other = part.words.iter().any(|word| names.contains(word)) || part.places.iter().any(|place| names.contains(place));
            if is_other && part.way == Way::Alias {
                found.extend(part.names.iter().chain(&part.marks));
            } else if is_other || part.words.iter().any(|word| names.contains(&through(*word))) {
                found.extend(part.names.iter().map(|name| through(*name)));
                found.extend(part.marks.iter().filter(|_| part.way == Way::Reached));
            }
        }
    }

    /// Every name the file declares, as it is called when it stands for something else. @param found: where to add them.
    pub fn all(&self, found: &mut HashSet<u64>) {
        found.extend(self.0.iter().flat_map(|part| part.names.iter().chain(&part.marks)));
    }
}

/// What the names of a module are read with.
#[derive(Default)]
struct Scope<'s> {
    /// What each imported name stands for, as the hash of its path.
    uses: HashMap<&'s str, u64>,
    /// The paths whose names it takes whole.
    globs: u64,
    /// The modules it is in and the conditions they are built under.
    path: u64,
    /// What moves everything in it.
    places: Vec<u64>,
    outer: Option<&'s Scope<'s>>,
}

impl<'s> Scope<'s> {
    /// This and those around it.
    fn chain(&self) -> impl Iterator<Item = &Scope<'s>> {
        std::iter::successors(Some(self), |scope| scope.outer)
    }
}

/// Finds the declarations.
struct Reader {
    found: Vec<Part>,
    /// Whether the file has modules in other files, which see its imports.
    has_files: bool,
}

/// The tokens of a node. @param tree: its tree; @param id: the node.
fn range(tree: &Tree, id: Id) -> (Tok, Tok) {
    let node = tree.node(id);
    (node.from, node.to)
}

/// Whether a node is a type. @param kind: its kind.
fn is_type(kind: N) -> bool {
    use N::{Path, TArray, TDyn, TFn, TImpl, TInfer, TMacro, TNever, TPtr, TPtrMut, TRef, TRefMut, TSlice, TTuple};
    matches!(kind, Path | TRef | TRefMut | TPtr | TPtrMut | TSlice | TArray | TTuple | TFn | TNever | TInfer | TDyn | TImpl | TMacro)
}

/// The name that a type or a trait is known by: `b::C` in `&a::b::C<D>`. @param tree: the tree; @param ty: the type.
fn head(tree: &Tree, ty: Id) -> Option<&str> {
    let mut at = ty;
    loop {
        at = match tree.kind(at) {
            N::Path => return tree.children(at).filter(|c| tree.kind(*c) == N::Seg).last().map(|seg| tree.name(seg)),
            _ => tree.children(at).next()?,
        }
    }
}

/// The hash of a name that means something. @param tokens: the tokens; @param at: one of them.
fn word(tokens: &Tokens, at: Tok) -> Option<u64> {
    let is_word = tokens.kind(at) == Kind::Name && !tokens.all[at as usize].is_keyword() && (at == 0 || tokens.text(at - 1) != "$");
    is_word.then(|| hash_of(tokens.text(at)))
}

/// The names that a macro's text seems to declare: those after a word such as `fn` or before a `:`, those of an `impl`, and all of them in an enum. @param tokens: the tokens; @param range: which of them.
fn declared(tokens: &Tokens, range: (Tok, Tok)) -> Vec<u64> {
    let has_enum = (range.0..range.1).any(|at| tokens.text(at) == "enum");
    let mut is_impl = false;
    let mut found = Vec::new();
    for at in range.0..range.1 {
        is_impl = tokens.text(at) == "impl" || is_impl && tokens.text(at) != "{";
        // @param at: a token.
        let text = |at: Tok| if at < range.1 { tokens.text(at) } else { "" };
        let is_declared = at > 0 && matches!(tokens.text(at - 1), "fn" | "struct" | "enum" | "union" | "trait" | "type" | "const" | "static" | "mod" | "as" | "use");
        let is_field = text(at + 1) == ":" && !tokens.all[at as usize + 1].is_glued();
        if has_enum || is_impl || is_declared || is_field {
            found.extend(word(tokens, at));
        }
    }
    found
}

impl Reader {
    /// Adds a declaration. @param tree: the tree; @param scope: what its names are read with; @param way: what it does with the names it reads; @param names: its names; @param ranges: the tokens that say what it is.
    fn add(&mut self, tree: &Tree, scope: &Scope, way: Way, names: Vec<u64>, ranges: &[(Tok, Tok)]) -> &mut Part {
        let mut text = scope.chain().fold(scope.path, |text, scope| mixed(text, &scope.globs.to_le_bytes()));
        let mut words = HashSet::new();
        for at in ranges.iter().flat_map(|range| range.0..range.1) {
            let written = tree.tokens.text(at);
            text = mixed(mixed(text, written.as_bytes()), &[0]);
            let Some(word) = word(&tree.tokens, at) else { continue };
            words.insert(word);
            if let Some(path) = scope.chain().find_map(|scope| scope.uses.get(written)) {
                text = mixed(text, &path.to_le_bytes());
            }
        }
        let places = scope.chain().flat_map(|scope| scope.places.iter().copied()).collect();
        self.found.push(Part { way, names, marks: Vec::new(), words, places, text, is_own: false });
        let last = self.found.len() - 1;
        &mut self.found[last]
    }

    /// The items of a file, a module, a trait, an `impl`, or what a macro is given. @param tree: the tree; @param holder: the node they are in; @param scope: the names around them; @param of: the type or trait whose members they are.
    fn module(&mut self, tree: &Tree, holder: Id, scope: &Scope, of: &[u64]) {
        let mut own = Scope { path: scope.path, outer: Some(scope), ..Scope::default() };
        for child in tree.children(holder) {
            match tree.kind(child) {
                N::Attr if tree.name(child) == "cfg" => own.path = self.said(tree, own.path, range(tree, child)),
                N::Use => {
                    let when = tree.children(child).filter(|c| tree.kind(*c) == N::Attr).fold(hash_of(""), |text, c| self.said(tree, text, range(tree, c)));
                    imports(tree, child, when, &mut |import| match import.name {
                        Some(name) => _ = own.uses.insert(name, import.path),
                        None => own.globs = mixed(own.globs, &import.path.to_le_bytes()),
                    });
                }
                _ => {}
            }
        }
        for child in tree.children(holder) {
            self.item(tree, child, &own, of);
        }
    }

    /// @param tree: the tree; @param text: a hash; @param range: tokens to add to it.
    fn said(&self, tree: &Tree, text: u64, range: (Tok, Tok)) -> u64 {
        (range.0..range.1).fold(text, |text, at| mixed(mixed(text, tree.tokens.text(at).as_bytes()), &[0]))
    }

    /// One item. @param tree: the tree; @param id: the item; @param scope: the names around it; @param of: the type or trait whose member it is.
    fn item(&mut self, tree: &Tree, id: Id, scope: &Scope, of: &[u64]) {
        let node = tree.node(id);
        let name = || vec![hash_of(tree.name(id))];
        let heads: Vec<(Tok, Tok)> = tree.children(id).filter(|c| matches!(tree.kind(*c), N::Attr | N::Vis)).map(|c| range(tree, c)).collect();
        // @param kinds: which of its children say what it is too.
        let with = |kinds: &[N]| heads.iter().copied().chain(tree.children(id).filter(|c| kinds.contains(&tree.kind(*c))).map(|c| range(tree, c))).collect::<Vec<_>>();
        let body = tree.child(id, N::Unread).map_or(node.to, |body| tree.node(body).from);
        match node.kind {
            N::Fn => {
                let mut from = node.tok.min(body);
                while from > node.from && (tree.tokens.all[from as usize - 1].is_keyword() || tree.tokens.kind(from - 1) == Kind::Str) {
                    from -= 1;
                }
                let part = self.add(tree, scope, Way::Reached, name(), &[heads, vec![(from, body)]].concat());
                part.text = mixed(part.text, &[u8::from(body < node.to)]);
                part.places.extend(of);
            }
            N::Const | N::Static | N::Alias => {
                let way = if node.kind == N::Alias && of.is_empty() { Way::Alias } else { Way::Reached };
                let part = self.add(tree, scope, way, name(), &[heads, vec![(node.tok.min(body), body)]].concat());
                part.places.extend(of);
                if node.kind == N::Alias {
                    part.names.extend(of.first());
                }
            }
            N::Struct | N::Union => {
                self.add(tree, scope, Way::Place, name(), &with(&[N::Generics, N::Where, N::TupleFields]));
                self.fields(tree, id, scope);
            }
            N::Enum => {
                self.add(tree, scope, Way::Place, name(), &with(&[N::Generics, N::Where]));
                for variant in tree.children(id).filter(|c| tree.kind(*c) == N::Variant) {
                    let part = self.add(tree, scope, Way::Reached, vec![hash_of(tree.name(variant))], &[range(tree, variant)]);
                    part.places.push(inside(hash_of(tree.name(id))));
                    self.fields(tree, variant, scope);
                }
            }
            N::Trait => {
                self.add(tree, scope, Way::Place, name(), &with(&[N::Generics, N::Bounds, N::Where]));
                let own = hash_of(tree.name(id));
                self.members(tree, id, scope, &[implemented(own), own]);
            }
            N::Impl => self.implementation(tree, id, scope, &with(&[N::Generics, N::Negative, N::Where])),
            N::ExternBlock => tree.children(id).for_each(|child| self.item(tree, child, scope, of)),
            N::Use => {
                let is_own = !self.has_files && tree.child(id, N::Vis).is_none();
                let mut found = Vec::new();
                imports(tree, id, hash_of(""), &mut |import| found.push((import.name.map(hash_of), import.marks, import.range)));
                for (name, marks, range) in found {
                    let part = self.add(tree, scope, Way::Alias, name.into_iter().collect(), &[&heads[..], &range].concat());
                    (part.marks, part.is_own) = (marks, is_own);
                }
            }
            N::ExternCrate => {
                let rename = tree.child(id, N::Rename).unwrap_or(id);
                self.add(tree, scope, Way::Alias, vec![hash_of(tree.name(rename))], &[heads, vec![(node.tok, node.to)]].concat());
            }
            N::Mod => {
                let own = hash_of(tree.name(id));
                let path = heads.iter().fold(mixed(scope.path, &own.to_le_bytes()), |text, range| self.said(tree, text, *range));
                self.add(tree, scope, Way::Alias, name(), &heads);
                self.module(tree, id, &Scope { path, places: vec![inside(own)], outer: Some(scope), ..Scope::default() }, &[]);
            }
            N::ModFile => {
                let elsewhere = tree.children(id).filter(|c| tree.kind(*c) == N::Attr).flat_map(|c| tree.node(c).from..tree.node(c).to).filter(|at| tree.tokens.kind(*at) == Kind::Str);
                let stems = elsewhere.filter_map(|at| tree.tokens.text(at).trim_matches('"').rsplit('/').find(|part| *part != "mod.rs").map(|part| part.trim_end_matches(".rs")));
                let marks = std::iter::once(tree.name(id)).chain(stems).map(|name| inside(hash_of(name))).collect();
                self.add(tree, scope, Way::Alias, name(), &heads).marks = marks;
            }
            N::MacroRules => {
                let names = [name(), declared(&tree.tokens, (node.tok, node.to))].concat();
                self.add(tree, scope, Way::Alias, names, &[heads, vec![(node.tok, node.to)]].concat());
            }
            N::MacroCall => self.macro_call(tree, id, scope, of),
            _ => {}
        }
    }

    /// The members of a trait or an `impl`. @param tree: the tree; @param id: it; @param scope: the names around it; @param of: what it is of.
    fn members(&mut self, tree: &Tree, id: Id, scope: &Scope, of: &[u64]) {
        // @param kind: what a node is.
        let is_member = |kind: N| matches!(kind, N::Fn | N::Const | N::Alias | N::MacroCall);
        for child in tree.children(id).filter(|c| is_member(tree.kind(*c))) {
            self.item(tree, child, scope, of);
        }
    }

    /// The named fields of a struct or a variant. @param tree: the tree; @param id: it; @param scope: the names around it.
    fn fields(&mut self, tree: &Tree, id: Id, scope: &Scope) {
        for field in tree.child(id, N::Fields).into_iter().flat_map(|fields| tree.children(fields)).filter(|c| tree.kind(*c) == N::Field) {
            self.add(tree, scope, Way::Reached, vec![hash_of(tree.name(field))], &[range(tree, field)]);
        }
    }

    /// An `impl`: the type gets something, and the trait another type. One of a plain type gives it only the names in it. @param tree: the tree; @param id: it; @param scope: the names around it; @param heads: what says when it holds.
    fn implementation(&mut self, tree: &Tree, id: Id, scope: &Scope, heads: &[(Tok, Tok)]) {
        let types: Vec<Id> = tree.children(id).filter(|c| is_type(tree.kind(*c))).collect();
        let Some(ty) = types.last().copied() else { return };
        let open: Vec<&str> = tree.child(id, N::Generics).into_iter().flat_map(|generics| tree.children(generics)).map(|param| tree.name(param)).collect();
        let own = head(tree, ty).filter(|name| !open.contains(name)).map(hash_of);
        let of = (types.len() > 1).then(|| head(tree, types[0])).flatten().map(hash_of);
        if types.len() > 1 || !heads.is_empty() || range(tree, ty).1 - range(tree, ty).0 > 1 {
            let ranges = heads.iter().copied().chain(types.iter().map(|ty| range(tree, *ty))).collect::<Vec<_>>();
            self.add(tree, scope, Way::Reached, own.into_iter().collect(), &ranges).marks.extend(of.map(implemented));
        }
        let of: Vec<u64> = own.into_iter().chain(of).collect();
        self.members(tree, id, scope, if of.is_empty() { &[0] } else { &of });
    }

    /// What a macro is given: items, if it can be read as some, or some in braces as in `cfg_if!`; else each name in it may be one that the macro declares. @param tree: the tree; @param id: the call; @param scope: the names around it; @param of: the type or trait whose member it is.
    fn macro_call(&mut self, tree: &Tree, id: Id, scope: &Scope, of: &[u64]) {
        let Some(group) = tree.child(id, N::Group) else { return };
        let called = tree.child(id, N::Path).and_then(|path| head(tree, path)).map(hash_of);
        let inner = Scope { path: scope.path, places: called.into_iter().collect(), outer: Some(scope), ..Scope::default() };
        let whole = (tree.node(group).from + 1, tree.node(group).to.saturating_sub(1));
        if self.items_of(tree, whole, &inner, of) {
            return;
        }
        let mut loose = Vec::new();
        let mut at = whole.0;
        while at < whole.1 {
            let end = if tree.tokens.kind(at) == Kind::Open { tree.tokens.mate(at).unwrap_or(at) + 1 } else { at + 1 };
            let is_read = tree.tokens.text(at) == "{" && self.items_of(tree, (at + 1, end - 1), &inner, of);
            if !is_read {
                loose.push((at, end));
            }
            at = end;
        }
        let names = loose.iter().flat_map(|range| if range.1 - range.0 > 1 && tree.tokens.text(range.0) == "{" { declared(&tree.tokens, *range) } else { (range.0..range.1).filter_map(|at| word(&tree.tokens, at)).collect() });
        let names = names.chain(called).collect();
        let part = self.add(tree, &inner, Way::Alias, names, &loose);
        part.places.extend(of);
    }

    /// Reads some tokens as items, if they are some. @param tree: the tree they are in; @param tokens: which of them; @param scope: the names around them; @param of: the type or trait whose members they are.
    fn items_of(&mut self, tree: &Tree, tokens: (Tok, Tok), scope: &Scope, of: &[u64]) -> bool {
        let is_some = tokens.0 < tokens.1;
        let inner = is_some.then(|| parse(&tree.tokens, tokens, Read::Items, true)).filter(|inner| inner.fault == NONE);
        if let Some(inner) = &inner {
            self.module(inner, inner.root, scope, of);
        }
        inner.is_some() || !is_some
    }
}

/// One name that a `use` brings.
struct Import<'t> {
    /// Nothing for every name of a module.
    name: Option<&'t str>,
    path: u64,
    /// What moves with it.
    marks: Vec<u64>,
    /// The tokens of its path and its new name.
    range: Vec<(Tok, Tok)>,
}

/// Goes through what a `use` brings. @param tree: the tree; @param item: the `use`; @param path: the hash its paths begin with; @param visit: called with each.
fn imports<'t>(tree: &'t Tree, item: Id, path: u64, visit: &mut dyn FnMut(Import<'t>)) {
    for child in tree.children(item).filter(|c| tree.kind(*c) == N::UseTree) {
        import(tree, child, path, &mut Vec::new(), visit);
    }
}

/// @param tree: the tree; @param node: the part of a `use`; @param path: the hash of what is before it; @param before: the names before it; @param visit: called with each name.
fn import<'t>(tree: &'t Tree, node: Id, mut path: u64, before: &mut Vec<Id>, visit: &mut dyn FnMut(Import<'t>)) {
    let count = before.len();
    let mut name = None;
    for child in tree.children(node) {
        // @param before: the names of the path.
        let tokens = |before: &[Id]| before.iter().map(|seg| (tree.node(*seg).tok, tree.node(*seg).tok + 1)).collect::<Vec<_>>();
        match tree.kind(child) {
            N::Seg => {
                before.push(child);
                path = mixed(mixed(path, tree.name(child).as_bytes()), &[0]);
                name = Some(child);
            }
            N::Rename => name = Some(child),
            N::UseGroup => {
                tree.children(child).filter(|c| tree.kind(*c) == N::UseTree).for_each(|part| import(tree, part, path, before, visit));
                name = None;
                break;
            }
            N::UseStar => {
                let from = before.last().map_or("crate", |seg| tree.name(*seg));
                let is_module = tree.children(tree.root).any(|c| matches!(tree.kind(c), N::Mod | N::ModFile) && tree.name(c) == from);
                let is_crate = before.len() == 1 && !is_module;
                let marks = std::iter::once(from).chain(is_crate.then_some("crate")).map(|name| inside(hash_of(name))).collect();
                visit(Import { name: None, path: mixed(path, b"*"), marks, range: tokens(before) });
                name = None;
                break;
            }
            _ => {}
        }
    }
    if let Some(last) = name {
        let is_self = tree.name(last) == "self" && before.len() > 1;
        let shown = if is_self { before[before.len() - 2] } else { last };
        let range = before.iter().chain((tree.kind(last) == N::Rename).then_some(&last)).map(|seg| (tree.node(*seg).tok, tree.node(*seg).tok + 1)).collect();
        visit(Import { name: Some(tree.name(shown)), path, marks: Vec::new(), range });
    }
    before.truncate(count);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shape::{bytes_of, changed};

    /// Which names are among those that moved: as they are if they stand for something else, with `>` if what is found through them does, `*` if all that is in them does, `+` if a type has the trait or has it no more. @param found: the hashes; @param names: names to look for.
    fn shown(found: &HashSet<u64>, names: &[&str]) -> Vec<String> {
        type Way = (&'static str, fn(u64) -> u64);
        let ways: [Way; 4] = [("", std::convert::identity), (">", through), ("*", inside), ("+", implemented)];
        let all = names.iter().flat_map(|name| ways.iter().map(move |(sign, way)| (format!("{name}{sign}"), way(hash_of(name)))));
        all.filter(|(_, hash)| found.contains(hash)).map(|(shown, _)| shown).collect()
    }

    /// A file's rows as they are kept. @param text: the file.
    fn packed(text: &str) -> Vec<u8> {
        let mut rows = Parts::new(text).rows();
        rows.sort_unstable();
        bytes_of(&rows)
    }

    #[test]
    fn an_edit_moves_what_other_files_read() {
        let all = ["A", "B", "S", "T", "a", "b", "crate", "f", "m", "n", "x"];
        for (before, after, moved) in [
            ("pub fn f() -> A { 1 }", "/// Said.\npub fn f() -> A { 2 }", ""),
            ("pub fn f() -> A {}", "pub fn f() -> B {}", "f>"),
            ("pub struct S { x: A }", "pub struct S { x: B }", "x>"),
            ("pub struct S(A);", "pub struct S(B);", "S"),
            ("pub enum S { A }", "pub enum S { A, B }", "B>"),
            ("impl S { fn m(&self) {} }", "impl S { fn m(&self) {} fn n(&self) {} }", "n>"),
            ("pub trait T { fn m(&self); }", "pub trait T { fn m(&self) {} }", "m>"),
            ("struct S;", "struct S; impl T for S {}", "S> T+"),
            ("pub type A = S;", "pub type A = T;", "A"),
            ("use a::x;", "use b::x;", ""),
            ("use a::S; pub fn f() -> S {}", "use b::S; pub fn f() -> S {}", "f>"),
            ("mod m; use a::x;", "mod m; use b::x;", "x"),
            ("pub use a::x;", "pub use a::T as x;", "x"),
            ("pub use a::*;", "pub use b::*;", "a* b* crate*"),
            ("", "mod m;", "m m*"),
            ("mod m { pub fn f() {} }", "#[cfg(x)] mod m { pub fn f() {} }", "f> m"),
            ("macro_rules! m { () => { fn f() {} } }", "macro_rules! m { () => { fn f() -> A {} } }", "f m"),
            ("m! { pub fn f() -> A {} }", "m! { pub fn f() -> B {} }", "f>"),
        ] {
            let found = changed(&packed(before), &packed(after));
            assert_eq!(shown(&found, &all).join(" "), moved, "{before} -> {after}");
        }
    }

    #[test]
    fn a_declaration_moves_with_the_names_it_reads() {
        let text = "use m::A; pub use m::*; pub type B = A; pub struct S { x: A } pub fn f() -> A {} impl T for S { fn n(&self) {} }";
        let all = ["A", "B", "S", "T", "f", "n", "x"];
        let (a, t, m) = (hash_of("A"), hash_of("T"), hash_of("m"));
        for (names, moved) in [
            (vec![a], "A B f> x>"),
            (vec![through(a)], "A> B> f> x>"),
            (vec![t], "S> T+ n>"),
            (vec![inside(m)], ""),
            (vec![hash_of("B")], "B"),
        ] {
            let mut found = HashSet::new();
            Parts::new(text).moved(&names.into_iter().collect(), &mut found);
            assert_eq!(shown(&found, &all).join(" "), moved);
        }
    }

    #[test]
    fn a_file_moves_with_its_module() {
        for (path, name, is_it) in [("src/a.rs", "a", true), ("src/a/mod.rs", "a", true), ("src/lib.rs", "crate", true), ("src/b.rs", "a", false), ("src/b.rs", "super", true)] {
            assert_eq!(is_inside(path, &HashSet::from([inside(hash_of(name))])), is_it, "{path} with {name}");
        }
    }
}
