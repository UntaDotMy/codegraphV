//! What a file's own macros make of the names written in their calls: `handler!(get, GET);` declares the function `get` where it stands, and no other place in the code names it.

use super::lex::{self, Kind, Source, Tok, Tokens, NONE};
use super::macros::Rules;
use super::parse::{parse, Read};
use super::tree::{Id, Tree, N};
use std::collections::HashSet;
use std::sync::Arc;

/// How deep macros of a file may stand in what others of it make.
const DEEPEST: u32 = 16;

/// The macros that a file declares.
pub struct FileMacros {
    tokens: Arc<Tokens>,
    /// Each with its name and where it is declared.
    rules: Vec<(String, u32, Rules)>,
}

/// An item whose name was written in a macro's call.
pub struct Made {
    pub kind: Item,
    pub name: String,
    /// Where the name stands in the file.
    pub name_at: u32,
    /// From the first to the last byte that was written in the call for this item.
    pub span: (u32, u32),
    /// The type of the `impl` or the trait it was made in.
    pub owner: Option<String>,
    pub is_public: bool,
    /// `(self) -> T`
    pub signature: Option<String>,
    /// The type it returns, as text.
    pub returned: Option<String>,
    /// What it calls, each with where that stands in the file.
    pub calls: Vec<(String, u32)>,
}

/// What a made item is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    Function,
    Struct,
    Enum,
    Union,
    Trait,
    Alias,
}

impl FileMacros {
    /// Reads the macros that a file declares; nothing if it has none. @param text: the file's text.
    pub fn read(text: &str) -> Option<FileMacros> {
        let tokens = Arc::new(lex::mended(&Arc::from(text), 0));
        let mut rules = Vec::new();
        for at in 0..tokens.all.len().saturating_sub(3) as Tok {
            if tokens.text(at) != "macro_rules" || tokens.text(at + 1) != "!" || tokens.kind(at + 2) != Kind::Name || tokens.kind(at + 3) != Kind::Open {
                continue;
            }
            let group = (at + 3, tokens.mate(at + 3)? + 1);
            rules.push((tokens.text(at + 2).to_string(), tokens.all[at as usize].start, Rules::new(&tokens, &[group])));
        }
        (!rules.is_empty()).then_some(FileMacros { tokens, rules })
    }

    /// The rules a name stands for at a place: the last ones declared before it, or the first after it. @param name: the macro's name; @param at: the place.
    fn rules(&self, name: &str, at: u32) -> Option<&Rules> {
        let mut own = self.rules.iter().filter(|(own, ..)| own == name);
        let before = own.clone().rfind(|(_, from, _)| *from < at);
        before.or_else(|| own.next()).map(|(.., rules)| rules)
    }

    /// The items that a call of one of the file's macros makes; nothing if it calls another macro. @param name: the macro's name; @param group: where the bracket around its input begins; @param is_member: whether the call stands in an `impl` or a trait.
    pub fn made(&self, name: &str, group: u32, is_member: bool) -> Option<Vec<Made>> {
        let open = self.tokens.all.binary_search_by_key(&group, |t| t.start).ok()? as Tok;
        let range = (open + 1, self.tokens.mate(open)?);
        let written = (group, self.tokens.all[range.1 as usize].end);
        let mut maker = Maker { macros: self, written, marks: 0, made: Vec::new() };
        maker.expand(self.rules(name, group)?, &self.tokens, range, is_member, None, 0);
        for item in &mut maker.made {
            item.span.1 = self.closed(item.span);
        }
        Some(maker.made)
    }

    /// Where a span ends with the brackets closed that open in it. @param span: from the first to the last byte.
    fn closed(&self, span: (u32, u32)) -> u32 {
        let mut end = span.1;
        for at in self.tokens.all.partition_point(|t| t.start < span.0)..self.tokens.all.len() {
            if self.tokens.all[at].start >= end {
                break;
            }
            if let Some(mate) = self.tokens.mate(at as Tok) {
                end = end.max(self.tokens.all[mate as usize].end);
            }
        }
        end
    }
}

/// Goes through what one call makes.
struct Maker<'m> {
    macros: &'m FileMacros,
    /// The call's bytes.
    written: (u32, u32),
    marks: u32,
    made: Vec<Made>,
}

impl Maker<'_> {
    /// Takes in what a macro gives. @param rules: the macro; @param input: the tokens its input stands in; @param range: which of them; @param is_member: whether the call stands in an `impl` or a trait; @param owner: that of the `impl` or the trait if a macro made it; @param depth: how many macros made this call.
    fn expand(&mut self, rules: &Rules, input: &Tokens, range: (Tok, Tok), is_member: bool, owner: Option<&str>, depth: u32) {
        self.marks += 1;
        let Some(tokens) = (depth < DEEPEST).then(|| rules.expand(input, range, self.marks)).flatten() else { return };
        let run = tokens.run();
        let tree = parse(&Arc::new(tokens), run, if is_member { Read::Members } else { Read::Items }, false);
        if tree.fault == NONE {
            self.items(&tree, tree.root, is_member, owner, depth);
        }
    }

    /// Takes in the items below a node. @param tree: the tree; @param parent: the node; @param is_member: whether that is an `impl` or a trait; @param owner: its type, or it, if a macro made it; @param depth: how many macros made it.
    fn items(&mut self, tree: &Tree, parent: Id, is_member: bool, owner: Option<&str>, depth: u32) {
        for item in tree.children(parent) {
            let kind = match tree.kind(item) {
                N::Fn => Item::Function,
                N::Struct => Item::Struct,
                N::Enum => Item::Enum,
                N::Union => Item::Union,
                N::Trait => Item::Trait,
                N::Alias if !is_member => Item::Alias,
                N::Impl => {
                    let own = tree.children(item).filter(|c| is_type(tree.kind(*c))).last().map(|of| type_name(tree, of));
                    self.items(tree, item, true, own.as_deref(), depth);
                    continue;
                }
                N::Mod => {
                    self.items(tree, item, false, None, depth);
                    continue;
                }
                N::MacroCall => {
                    self.inner_call(tree, item, is_member, owner, depth);
                    continue;
                }
                _ => continue,
            };
            self.item(tree, item, kind, owner);
            if kind == Item::Trait {
                self.items(tree, item, true, Some(tree.name(item)), depth);
            }
        }
    }

    /// A macro called by what another one made. @param tree: the tree; @param call: the call; @param is_member: whether it stands in an `impl` or a trait; @param owner: as in [`Maker::items`]; @param depth: how many macros made it.
    fn inner_call(&mut self, tree: &Tree, call: Id, is_member: bool, owner: Option<&str>, depth: u32) {
        let mut parts = tree.parts(call);
        let (Some(path), Some(group)) = (parts.next(), parts.next()) else { return };
        let Some(own) = tree.children(path).last() else { return };
        let macros = self.macros;
        let Some(rules) = macros.rules(tree.name(own), self.written.0) else { return };
        let range = tree.node(group);
        self.expand(rules, &tree.tokens, (range.from + 1, range.to - 1), is_member, owner, depth + 1);
    }

    /// Where a token stands in the call, if it does. @param tokens: the tokens; @param at: the token.
    fn place(&self, tokens: &Tokens, at: Tok) -> Option<(u32, u32)> {
        let token = tokens.all.get(at as usize).filter(|t| !matches!(t.kind, Kind::OpenPart | Kind::ClosePart))?;
        (self.written.0 <= token.start && token.end <= self.written.1).then_some((token.start, token.end))
    }

    /// Takes in an item if its name was written in the call. @param tree: the tree; @param item: the item; @param kind: what it is; @param owner: as in [`Maker::items`].
    fn item(&mut self, tree: &Tree, item: Id, kind: Item, owner: Option<&str>) {
        let node = tree.node(item);
        let Some((name_at, name_end)) = self.place(&tree.tokens, node.tok) else { return };
        let mut span = (name_at, name_end);
        for at in node.from..node.to {
            if let Some((start, end)) = self.place(&tree.tokens, at) {
                span = (span.0.min(start), span.1.max(end));
            }
        }
        let signature = (kind == Item::Function).then(|| signature(tree, item)).flatten();
        let returned = tree.child(item, N::Ret).and_then(|ret| tree.children(ret).next()).map(|of| written(tree, of));
        let mut calls = Vec::new();
        if let Some(block) = tree.child(item, N::Block).filter(|_| kind == Item::Function) {
            self.calls(tree, block, &mut calls);
            let mut seen = HashSet::new();
            calls.retain(|call| seen.insert(call.clone()));
        }
        self.made.push(Made { kind, name: tree.name(item).to_string(), name_at, span, owner: owner.map(str::to_string), is_public: tree.child(item, N::Vis).is_some(), signature, returned, calls });
    }

    /// Takes in the calls below a node: those written in the macro's call as `().name`, which only types settle, and of the macro's own only what is named in full or called on `self`. @param tree: the tree; @param node: the node; @param out: takes them.
    fn calls(&self, tree: &Tree, node: Id, out: &mut Vec<(String, u32)>) {
        stack_guard!();
        for child in tree.children(node) {
            let found = match tree.kind(child) {
                N::Method => {
                    let is_self = tree.children(child).next().is_some_and(|base| tree.kind(base) == N::Path && written(tree, base) == "self");
                    Some((tree.node(child).tok, is_self.then(|| format!("self.{}", tree.name(child)))))
                }
                N::Call => {
                    let callee = tree.children(child).next().filter(|callee| tree.kind(*callee) == N::Path);
                    let last = callee.and_then(|path| tree.children(path).filter(|part| tree.kind(*part) == N::Seg).last());
                    last.map(|last| (tree.node(last).tok, callee.map(|path| path_name(tree, path)).filter(|name| !name.is_empty())))
                }
                N::MacroCall => {
                    self.named_calls(tree, child, out);
                    None
                }
                _ => None,
            };
            if let Some((tok, own)) = found {
                match (self.place(&tree.tokens, tok), own) {
                    (Some((at, _)), _) => out.push((format!("().{}", tree.tokens.text(tok)), at)),
                    (None, Some(own)) => out.push((own, tree.tokens.all[tok as usize].start)),
                    (None, None) => {}
                }
            }
            self.calls(tree, child, out);
        }
    }

    /// The names before a `(` in a macro's input, as far as they were written in the call. @param tree: the tree; @param call: the macro's call; @param out: takes them.
    fn named_calls(&self, tree: &Tree, call: Id, out: &mut Vec<(String, u32)>) {
        let (node, tokens) = (tree.node(call), &tree.tokens);
        for at in node.from..node.to.saturating_sub(1) {
            let is_called = tokens.kind(at) == Kind::Name && tokens.kind(at + 1) == Kind::Open && tokens.text(at + 1) == "(";
            if let Some((start, _)) = self.place(tokens, at).filter(|_| is_called) {
                out.push((format!("().{}", tokens.text(at)), start));
            }
        }
    }
}

/// @param kind: what a node is.
fn is_type(kind: N) -> bool {
    matches!(kind, N::Path | N::TRef | N::TRefMut | N::TPtr | N::TPtrMut | N::TSlice | N::TArray | N::TTuple | N::TFn | N::TNever | N::TDyn | N::TImpl | N::TMacro)
}

/// The name of a type, without the module it is in and its arguments. @param tree: the tree; @param of: the type.
fn type_name(tree: &Tree, of: Id) -> String {
    match tree.kind(of) {
        N::Path => tree.children(of).filter(|c| tree.kind(*c) == N::Seg).last().map_or_else(String::new, |last| tree.name(last).to_string()),
        N::TRef | N::TRefMut => tree.children(of).last().map_or_else(String::new, |inner| type_name(tree, inner)),
        _ => written(tree, of),
    }
}

/// A path without the arguments of its types. @param tree: the tree; @param path: the path.
fn path_name(tree: &Tree, path: Id) -> String {
    let segments: Vec<&str> = tree.children(path).filter(|c| tree.kind(*c) == N::Seg).map(|c| tree.name(c)).collect();
    segments.join("::")
}

/// `(self, n: u8) -> T`. @param tree: the tree; @param function: the function.
fn signature(tree: &Tree, function: Id) -> Option<String> {
    let mut text = written(tree, tree.child(function, N::Params)?);
    if let Some(returned) = tree.child(function, N::Ret).and_then(|ret| tree.children(ret).next()) {
        text.push_str(" -> ");
        text.push_str(&written(tree, returned));
    }
    Some(text)
}

/// A node as code: spaced as it was written where its tokens follow each other in one text, and else only where two words would become one. @param tree: the tree; @param node: the node.
fn written(tree: &Tree, node: Id) -> String {
    let (tokens, node) = (&tree.tokens, tree.node(node));
    let mut out = String::new();
    let mut last: Option<(&Source, u32)> = None;
    for token in &tokens.all[node.from as usize..node.to as usize] {
        if matches!(token.kind, Kind::OpenPart | Kind::ClosePart) {
            continue;
        }
        let source = &tokens.sources[token.source as usize];
        if let Some((before, end)) = last {
            let gap = if Arc::ptr_eq(&before.text, &source.text) { source.text.get(end as usize..token.start as usize) } else { None };
            let is_spaced = match gap {
                Some(gap) if gap.trim().is_empty() => !gap.is_empty(),
                _ => out.ends_with([',', ':', '>']) || (out.ends_with(is_word) && tokens.raw(*token).starts_with(is_word)),
            };
            if is_spaced {
                out.push(' ');
            }
        }
        out.push_str(tokens.raw(*token));
        last = Some((source, token.end));
    }
    out
}

/// @param c: a character.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
