//! Reads the code of a function or a constant: its tree, what each of its macros gives, and the items that stand in its blocks.

use super::items::{choices, name, Builder, Def, DefId, Index, Map, Name, Ns, Path, Set, Start, Target, Vis, D, NO_DEF};
use codegraph_extract::rust::lex::Tok;
use codegraph_extract::rust::parse::{parse, Read};
use codegraph_extract::rust::tree::{Id, Tree, N};
use std::sync::Arc;

/// How deep macros may give macros, and how many a function may have.
const DEEPEST: u32 = 64;
const MOST: usize = 20_000;
/// The number of a function's first expansion; those at the places of items have lower ones.
const FIRST_MARK: u32 = 1 << 24;

/// The macros that the compiler has built in: their input is a list of expressions.
const BUILT_IN: [&str; 26] = [
    "assert", "cfg", "column", "compile_error", "concat", "concat_bytes", "const_format_args", "env", "file", "format_args", "format_args_nl", "include", "include_bytes", "include_str", "line",
    "module_path", "option_env", "panic", "unreachable", "stringify", "pin", "offset_of", "asm", "global_asm", "naked_asm", "debug_assert",
];

/// A place in the code of a function: one of its trees, and a node in it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct At {
    pub tree: u32,
    pub node: Id,
}

/// What a macro call is.
#[derive(Clone, Copy, Debug)]
pub enum Made {
    /// Its rules gave this tree.
    Tree(u32),
    /// The compiler has it built in; the tree has the expressions in its input.
    BuiltIn(Name, u32),
    /// It is not known; the tree has the expressions in its input.
    List(u32),
}

/// The code of a function.
#[derive(Default)]
pub struct Code {
    /// The tree the function is declared in, that of its block, and one for each macro call.
    pub trees: Vec<Arc<Tree>>,
    pub made: Map<At, Made>,
    /// The blocks with items of their own.
    pub scopes: Map<At, DefId>,
    /// The expansions of macros that are declared in the function: what they name may be a local name around them.
    pub open_marks: Set<u32>,
}

/// Whether a node is an item, which a block has for all of its code. @param kind: what it is.
pub fn is_item(kind: N) -> bool {
    matches!(kind, N::Fn | N::Struct | N::Enum | N::Union | N::Trait | N::Impl | N::Alias | N::Const | N::Static | N::Use | N::Mod | N::ModFile | N::ExternCrate | N::ExternBlock | N::MacroRules)
}

/// Goes through a function's code, its macros' expansions included, for the items that its blocks declare.
struct Reader<'i> {
    index: &'i Arc<Index>,
    layer: Option<Builder>,
    code: Code,
    /// The number that a tree has in the index of the block's items.
    known: Map<u32, u32>,
    /// The trees that hold statics of which each thread has its own.
    per_thread: Vec<u32>,
    marks: u32,
}

/// The code of a function, and an index with the items of its blocks if it has any. @param index: where the function is declared; @param id: the function, constant or static.
pub fn read(index: &Arc<Index>, id: DefId) -> Option<(Code, Option<Arc<Index>>)> {
    let def = *index.def(id);
    let tree = Arc::clone(index.tree(def.tree));
    let body = tree.node(tree.child(def.node, N::Unread)?);
    let own = parse(&tree.tokens, (body.from, body.to), Read::Expression, true);
    let code = Code { trees: vec![tree, Arc::new(own)], ..Code::default() };
    let mut reader = Reader { index, layer: None, code, known: Map::default(), per_thread: Vec::new(), marks: FIRST_MARK };
    let root = At { tree: 1, node: reader.code.trees[1].root };
    reader.walk(root, def.scope, 0);
    let layer = reader.layer.map(|mut layer| {
        layer.settle();
        Arc::new(layer.finish())
    });
    Some((reader.code, layer))
}

impl Reader<'_> {
    /// Where names are looked for.
    fn names(&self) -> &Index {
        self.layer.as_ref().map_or(self.index, |layer| &layer.index)
    }

    /// Goes through a node and all in it. @param at: the node; @param scope: the module or block it stands in; @param depth: how many macros gave it.
    fn walk(&mut self, at: At, scope: DefId, depth: u32) {
        let tree = Arc::clone(&self.code.trees[at.tree as usize]);
        match tree.kind(at.node) {
            N::Block => {
                let scope = self.items(at, at, scope, depth);
                for child in tree.children(at.node).filter(|c| !is_item(tree.kind(*c))) {
                    self.walk(At { node: child, ..at }, scope, depth);
                }
            }
            N::MacroCall | N::PMacro => {
                if !self.code.made.contains_key(&at) {
                    self.expand(at, scope, depth);
                }
                if let Some(Made::Tree(made) | Made::BuiltIn(_, made) | Made::List(made)) = self.code.made.get(&at).copied() {
                    let root = At { tree: made, node: self.code.trees[made as usize].root };
                    self.walk(root, scope, depth + 1);
                }
            }
            kind if is_item(kind) => {}
            _ => {
                for child in tree.children(at.node) {
                    self.walk(At { node: child, ..at }, scope, depth);
                }
            }
        }
    }

    /// Takes in the items among the statements of a block, also those that macros give there. @param block: the block they belong to; @param at: the block, or what a macro in it gave; @param scope: the module or block around it; @param depth: how many macros gave it; @returns the module of the block, or the one around it if it has no items.
    fn items(&mut self, block: At, at: At, scope: DefId, depth: u32) -> DefId {
        let tree = Arc::clone(&self.code.trees[at.tree as usize]);
        let mut scope = scope;
        if tree.children(at.node).any(|c| is_item(tree.kind(c))) {
            scope = self.scope_of(block, scope);
            let number = self.number_of(at.tree);
            if let Some(layer) = &mut self.layer {
                let first = layer.index.next_def();
                for child in tree.children(at.node).filter(|c| is_item(tree.kind(*c))) {
                    layer.item(scope, number, &tree, child, false, depth);
                }
                if self.per_thread.contains(&at.tree) {
                    layer.set_per_thread(first);
                }
                layer.settle();
            }
        }
        for child in tree.children(at.node) {
            let call = match tree.kind(child) {
                N::MacroCall => child,
                N::Semi => match tree.children(child).last() {
                    Some(inner) if tree.kind(inner) == N::MacroCall => inner,
                    _ => continue,
                },
                _ => continue,
            };
            let call = At { node: call, ..at };
            self.expand(call, scope, depth);
            if let Some(Made::Tree(made)) = self.code.made.get(&call).copied() {
                if depth < DEEPEST {
                    let root = At { tree: made, node: self.code.trees[made as usize].root };
                    scope = self.items(block, root, scope, depth + 1);
                }
            }
        }
        scope
    }

    /// The module that a block's items are in, made when it is first asked for. @param block: the block; @param around: the module or block around it.
    fn scope_of(&mut self, block: At, around: DefId) -> DefId {
        if let Some(known) = self.code.scopes.get(&block) {
            return *known;
        }
        let tree = self.number_of(block.tree);
        let krate = self.names().module(around).krate;
        let Some(layer) = &mut self.layer else { return around };
        let def = Def { kind: D::Block, name: 0, tree, node: block.node, parent: around, scope: around, vis: Vis::Public, is_off: false, extra: 0 };
        let id = layer.add_module(def, Some(krate), String::new());
        self.code.scopes.insert(block, id);
        id
    }

    /// The number of a tree in the index of the blocks' items. @param tree: its number here.
    fn number_of(&mut self, tree: u32) -> u32 {
        let index = self.index;
        let layer = self.layer.get_or_insert_with(|| Builder::new(Some(Arc::clone(index)), &[]));
        let nodes = &self.code.trees[tree as usize];
        *self.known.entry(tree).or_insert_with(|| layer.add_tree(Arc::clone(nodes)))
    }

    /// The macro that a path means; nothing where it is not known. @param scope: where it is called; @param path: the path.
    fn find(&self, scope: DefId, path: &Path) -> Option<DefId> {
        let names = self.names();
        if let (Start::Plain, [one]) = (path.start, path.names.as_slice()) {
            let mut at = scope;
            let mut is_own = true;
            loop {
                if let (true, Some(Target::Def(id))) = (is_own, names.in_module(at, *one, Ns::Macros).map(|entry| entry.target)) {
                    return Some(id);
                }
                if let Some(id) = names.textual(at, *one) {
                    return Some(id);
                }
                is_own &= names.def(at).kind == D::Block;
                at = match names.outer(at) {
                    Some(outer) => outer,
                    None => break,
                };
            }
        }
        match names.resolve(scope, path, Ns::Macros) {
            Some((Target::Def(id), 0)) if names.def(id).kind == D::Macro => Some(id),
            _ => None,
        }
    }

    /// Finds what a macro call gives. @param at: the call; @param scope: where it stands; @param depth: how many macros gave it.
    fn expand(&mut self, at: At, scope: DefId, depth: u32) {
        let tree = Arc::clone(&self.code.trees[at.tree as usize]);
        let (Some(path), Some(group)) = (tree.child(at.node, N::Path), tree.child(at.node, N::Group)) else { return };
        if depth >= DEEPEST || self.code.trees.len() > MOST {
            return;
        }
        let path = self.names().path_of(&tree, path);
        let is_pattern = tree.kind(at.node) == N::PMacro;
        let group = tree.node(group);
        let range: (Tok, Tok) = (group.from + 1, group.to - 1);
        let found = self.find(scope, &path);
        let own = path.names.last().filter(|_| !is_pattern && found.is_none_or(|id| self.names().is_std(id)));
        if let Some(all) = own.and_then(|own| choices(&tree.tokens, *own, range)) {
            if let Some((_, range)) = all.into_iter().find(|(is_on, _)| *is_on) {
                let number = self.keep(parse(&tree.tokens, range, Read::Statements, true));
                self.code.made.insert(at, Made::Tree(number));
            }
            return;
        }
        if own == Some(&name("thread_local")) {
            let number = self.keep(parse(&tree.tokens, range, Read::Items, true));
            self.per_thread.push(number);
            self.code.made.insert(at, Made::Tree(number));
            return;
        }
        let first = self.index.next_def();
        let mut built_in = None;
        if let Some(id) = found {
            let names = self.names();
            let own = names.def(id).name;
            built_in = Some(own).filter(|own| names.is_std(id) && BUILT_IN.iter().any(|text| name(text) == *own));
            if built_in.is_none() {
                self.marks += 1;
                let mark = self.marks;
                if let Some(tokens) = self.names().rules(id).expand(&tree.tokens, range, mark) {
                    let tokens = Arc::new(tokens);
                    let made = parse(&tokens, tokens.run(), if is_pattern { Read::Pattern } else { Read::Statements }, true);
                    if id >= first {
                        self.code.open_marks.insert(mark);
                    }
                    let number = self.keep(made);
                    self.code.made.insert(at, Made::Tree(number));
                    return;
                }
            }
        }
        if is_pattern {
            return;
        }
        if built_in.is_none() && path.names.last().is_some_and(|own| *own == name("select") || *own == name("select_biased")) {
            let code = parse(&tree.tokens, range, Read::Select, true);
            if code.fault == codegraph_extract::rust::lex::NONE {
                let number = self.keep(code);
                self.code.made.insert(at, Made::Tree(number));
                return;
            }
        }
        let list = parse(&tree.tokens, range, Read::List, true);
        if built_in.is_none() && list.fault != codegraph_extract::rust::lex::NONE {
            let code = parse(&tree.tokens, range, Read::Statements, true);
            if code.fault == codegraph_extract::rust::lex::NONE {
                let number = self.keep(code);
                self.code.made.insert(at, Made::Tree(number));
            }
            return;
        }
        let number = self.keep(list);
        self.code.made.insert(at, built_in.map_or(Made::List(number), |own| Made::BuiltIn(own, number)));
    }

    /// @param tree: a tree to keep; @returns its number.
    fn keep(&mut self, tree: Tree) -> u32 {
        self.code.trees.push(Arc::new(tree));
        self.code.trees.len() as u32 - 1
    }
}

/// Whether a declaration has code of its own. @param index: the index; @param id: the declaration.
pub fn has_code(index: &Index, id: DefId) -> bool {
    let def = index.def(id);
    id != NO_DEF && matches!(def.kind, D::Fn | D::Const | D::Static) && index.tree(def.tree).child(def.node, N::Unread).is_some()
}
