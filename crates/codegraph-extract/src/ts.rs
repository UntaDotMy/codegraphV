//! The tree-sitter surface the walkers use, with byte offsets that always index
//! the UTF-8 source.
//!
//! The TypeScript engine parses an erroring file with web-tree-sitter, which reads
//! UTF-16. Error *recovery* weighs skipped text in bytes against fixed per-recovery
//! costs, so the same grammar resolves an erroring file differently over UTF-8 than
//! over UTF-16 (proven on Qt: a class vanishes from the UTF-8 tree and comes back in
//! the UTF-16 one). A clean file parses identically either way. So [`parse`] reads
//! UTF-8 first and, only when that tree has errors, parses again as UTF-16 — the tree
//! the wasm engine would have walked — and [`Tree`] translates that tree's offsets
//! (two bytes per unit) back to the UTF-8 source the walkers slice.
//!
//! [`Node`] wraps `tree_sitter::Node` for that translation. It carries the tree's
//! [`Offsets`] so there is no per-thread state: two trees can be alive at once.

use std::ops::Range;

pub use tree_sitter::{Language, Point, TreeCursor};

/// How a tree's raw byte offsets map to offsets in the UTF-8 source.
pub enum Offsets {
    /// Parsed from the UTF-8 source: raw offsets are source offsets.
    Utf8,
    /// Parsed from the source's UTF-16 units, an ASCII source: unit `i` is byte `i`.
    Utf16Ascii,
    /// Parsed from UTF-16, a source with non-ASCII text.
    Utf16Map {
        /// Source byte offset of each UTF-16 unit boundary (`units + 1` entries; the
        /// second unit of a surrogate pair maps to the end of its character).
        to_byte: Vec<u32>,
        /// Source byte offset of the start of each line.
        line_starts: Vec<u32>,
    },
}

impl Offsets {
    #[inline]
    fn byte(&self, raw: usize) -> usize {
        match self {
            Offsets::Utf8 => raw,
            Offsets::Utf16Ascii => raw >> 1,
            Offsets::Utf16Map { to_byte, .. } => to_byte[raw >> 1] as usize,
        }
    }

    fn point(&self, raw_byte: usize, raw: Point) -> Point {
        match self {
            Offsets::Utf8 => raw,
            Offsets::Utf16Ascii => Point { row: raw.row, column: raw.column >> 1 },
            Offsets::Utf16Map { to_byte, line_starts } => Point {
                row: raw.row,
                column: to_byte[raw_byte >> 1] as usize - line_starts[raw.row] as usize,
            },
        }
    }

    fn for_utf16(source: &str) -> Offsets {
        if source.is_ascii() {
            return Offsets::Utf16Ascii;
        }
        let mut to_byte: Vec<u32> = Vec::with_capacity(source.len() + 1);
        for (at, c) in source.char_indices() {
            to_byte.push(at as u32);
            if c.len_utf16() == 2 {
                to_byte.push((at + c.len_utf8()) as u32);
            }
        }
        to_byte.push(source.len() as u32);
        let mut line_starts: Vec<u32> = vec![0];
        line_starts.extend(source.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1));
        Offsets::Utf16Map { to_byte, line_starts }
    }
}

/// A parse tree plus the translation from its offsets to the source's.
pub struct Tree {
    inner: tree_sitter::Tree,
    offsets: Offsets,
}

impl Tree {
    pub fn root_node(&self) -> Node<'_> {
        Node { inner: self.inner.root_node(), off: &self.offsets }
    }

    /// Walk every node before its children: its depth, kind, whether it is named, its field, and its
    /// source bytes. @param visit: called for each node; false leaves the node's children out.
    pub fn visit(&self, visit: &mut dyn FnMut(usize, &'static str, bool, Option<&'static str>, usize, usize) -> bool) {
        let mut cursor = self.inner.walk();
        let mut depth = 0;
        loop {
            let node = cursor.node();
            let (start, end) = (self.offsets.byte(node.start_byte()), self.offsets.byte(node.end_byte()));
            if visit(depth, node.kind(), node.is_named(), cursor.field_name(), start, end) && cursor.goto_first_child() {
                depth += 1;
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    return;
                }
                depth -= 1;
            }
        }
    }
}

/// Parse `source` the way the wasm engine would see it. An erroring tree is refused
/// with a `defer:` message when `tolerate_errors` is off (the differential tests
/// compare clean files only); otherwise it is parsed again as UTF-16. The tree that
/// is returned is the one the walker uses, and `stack::note_tree_error` is told
/// whether *it* has errors.
pub fn parse(grammar: &Language, language: &str, source: &str) -> Result<Tree, String> {
    with_parser(grammar, language, |parser| parse_within(parser, source, codegraph_types::limits::parse_budget(source.len())))?
}

thread_local! {
    /// This thread's wasm store, lent to each parser of a wasm grammar (`crate::wasm_grammars`).
    static WASM_STORE: std::cell::RefCell<Option<tree_sitter::WasmStore>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with a parser set to `grammar`. A wasm grammar's parser gets this thread's wasm store,
/// which goes back to the thread afterwards, so its instance of the grammar is reused.
pub fn with_parser<R>(grammar: &Language, language: &str, f: impl FnOnce(&mut tree_sitter::Parser) -> R) -> Result<R, String> {
    let mut parser = tree_sitter::Parser::new();
    let wasm = grammar.is_wasm();
    if wasm {
        let store = match WASM_STORE.take() {
            Some(store) => store,
            None => tree_sitter::WasmStore::new(crate::wasm_grammars::engine()).map_err(|e| format!("wasm store: {}", e.message))?,
        };
        parser.set_wasm_store(store).map_err(|e| format!("set_wasm_store({language}) failed: {e}"))?;
    }
    let result = parser.set_language(grammar).map(|_| f(&mut parser)).map_err(|e| format!("set_language({language}) failed: {e}"));
    if wasm {
        if let Some(store) = parser.take_wasm_store() {
            WASM_STORE.set(Some(store));
        }
    }
    result
}

/// Parse within `budget` (none: no limit), or fail when it runs out: tree-sitter's error recovery
/// can loop forever on some malformed input (upstream #3274), and one file must not hold up the
/// index. The UTF-16 retry shares the same deadline.
fn parse_within(parser: &mut tree_sitter::Parser, source: &str, budget: Option<std::time::Duration>) -> Result<Tree, String> {
    let deadline = budget.map(|b| std::time::Instant::now() + b);
    let mut out_of_time = |_: &tree_sitter::ParseState| deadline.is_some_and(|d| std::time::Instant::now() >= d);
    let gave_up = || format!("parse gave up after {} ms (raise {})", budget.unwrap_or_default().as_millis(), codegraph_types::limits::PARSE_TIMEOUT_MS_ENV);
    let bytes = source.as_bytes();
    let utf8 = parser.parse_with_options(
        &mut |i, _| bytes.get(i..).unwrap_or_default(),
        None,
        Some(tree_sitter::ParseOptions::new().progress_callback(&mut out_of_time)),
    );
    let Some(utf8) = utf8 else {
        parser.reset();
        return Err(if deadline.is_some_and(|d| std::time::Instant::now() >= d) { gave_up() } else { "parser returned null tree".to_string() });
    };
    if !utf8.root_node().has_error() {
        return Ok(Tree { inner: utf8, offsets: Offsets::Utf8 });
    }
    if !crate::stack::tolerate_errors() {
        crate::stack::note_tree_error();
        return Err("defer: parse tree contains errors — wasm recovery is canonical".to_string());
    }
    let units: Vec<u16> = source.encode_utf16().collect();
    parser.reset();
    let utf16 = parser.parse_utf16_le_with_options(
        &mut |i, _| units.get(i..).unwrap_or_default(),
        None,
        Some(tree_sitter::ParseOptions::new().progress_callback(&mut out_of_time)),
    );
    let (inner, offsets) = match utf16 {
        Some(utf16) => (utf16, Offsets::for_utf16(source)),
        None => {
            parser.reset();
            (utf8, Offsets::Utf8)
        }
    };
    if inner.root_node().has_error() {
        crate::stack::note_tree_error();
    }
    Ok(Tree { inner, offsets })
}

/// `tree_sitter::Node` with source-relative offsets.
#[derive(Clone, Copy)]
pub struct Node<'t> {
    inner: tree_sitter::Node<'t>,
    off: &'t Offsets,
}

impl<'t> PartialEq for Node<'t> {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}
impl<'t> Eq for Node<'t> {}

impl<'t> std::fmt::Debug for Node<'t> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.inner.fmt(f)
    }
}

impl<'t> Node<'t> {
    #[inline]
    fn wrap(&self, inner: tree_sitter::Node<'t>) -> Node<'t> {
        Node { inner, off: self.off }
    }

    #[inline]
    pub fn kind(&self) -> &'static str {
        self.inner.kind()
    }
    #[inline]
    pub fn is_named(&self) -> bool {
        self.inner.is_named()
    }
    #[inline]
    pub fn has_error(&self) -> bool {
        self.inner.has_error()
    }
    #[inline]
    pub fn id(&self) -> usize {
        self.inner.id()
    }
    #[inline]
    pub fn child_count(&self) -> usize {
        self.inner.child_count()
    }
    #[inline]
    pub fn named_child_count(&self) -> usize {
        self.inner.named_child_count()
    }
    pub fn child(&self, i: usize) -> Option<Node<'t>> {
        self.inner.child(i).map(|n| self.wrap(n))
    }
    pub fn named_child(&self, i: usize) -> Option<Node<'t>> {
        self.inner.named_child(i).map(|n| self.wrap(n))
    }
    pub fn child_by_field_name(&self, name: impl AsRef<[u8]>) -> Option<Node<'t>> {
        self.inner.child_by_field_name(name).map(|n| self.wrap(n))
    }
    /// The field name of the `i`-th child, when the grammar labels it.
    pub fn field_name_for_child(&self, i: usize) -> Option<&'static str> {
        self.inner.field_name_for_child(i as u32)
    }
    pub fn is_named_child(&self, i: usize) -> bool {
        self.inner.child(i).is_some_and(|n| n.is_named())
    }
    pub fn parent(&self) -> Option<Node<'t>> {
        self.inner.parent().map(|n| self.wrap(n))
    }
    pub fn next_sibling(&self) -> Option<Node<'t>> {
        self.inner.next_sibling().map(|n| self.wrap(n))
    }
    pub fn prev_sibling(&self) -> Option<Node<'t>> {
        self.inner.prev_sibling().map(|n| self.wrap(n))
    }
    pub fn next_named_sibling(&self) -> Option<Node<'t>> {
        self.inner.next_named_sibling().map(|n| self.wrap(n))
    }
    pub fn prev_named_sibling(&self) -> Option<Node<'t>> {
        self.inner.prev_named_sibling().map(|n| self.wrap(n))
    }

    #[inline]
    pub fn start_byte(&self) -> usize {
        self.off.byte(self.inner.start_byte())
    }
    #[inline]
    pub fn end_byte(&self) -> usize {
        self.off.byte(self.inner.end_byte())
    }
    pub fn byte_range(&self) -> Range<usize> {
        self.start_byte()..self.end_byte()
    }
    pub fn start_position(&self) -> Point {
        self.off.point(self.inner.start_byte(), self.inner.start_position())
    }
    pub fn end_position(&self) -> Point {
        self.off.point(self.inner.end_byte(), self.inner.end_position())
    }

    /// The smallest node under this one that spans the source bytes `start..end`, as
    /// `tree_sitter::Node::descendant_for_byte_range` answers, but in source offsets: it descends
    /// by each child's mapped range, so a tree parsed from UTF-16 is read right as well.
    pub fn descendant_for_byte_range(&self, start: usize, end: usize) -> Option<Node<'t>> {
        if start < self.start_byte() || end > self.end_byte() {
            return None;
        }
        let mut node = *self;
        let mut cursor = self.inner.walk();
        loop {
            let inner = node
                .children(&mut cursor)
                .find(|child| child.start_byte() <= start && end <= child.end_byte() && child.start_byte() < child.end_byte());
            match inner {
                Some(child) => node = child,
                None => return Some(node),
            }
        }
    }

    pub fn walk(&self) -> TreeCursor<'t> {
        self.inner.walk()
    }
    pub fn children<'c>(&self, cursor: &'c mut TreeCursor<'t>) -> impl ExactSizeIterator<Item = Node<'t>> + 'c {
        let off = self.off;
        self.inner.children(cursor).map(move |inner| Node { inner, off })
    }
    pub fn named_children<'c>(
        &self,
        cursor: &'c mut TreeCursor<'t>,
    ) -> impl ExactSizeIterator<Item = Node<'t>> + 'c {
        let off = self.off;
        self.inner.named_children(cursor).map(move |inner| Node { inner, off })
    }
    pub fn children_by_field_name<'c>(
        &self,
        name: &str,
        cursor: &'c mut TreeCursor<'t>,
    ) -> impl Iterator<Item = Node<'t>> + 'c {
        let off = self.off;
        self.inner.children_by_field_name(name, cursor).map(move |inner| Node { inner, off })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grammar() -> Language {
        crate::langs::grammar_for("c").expect("c grammar")
    }

    fn function_text<'s>(tree: &Tree, src: &'s str) -> Vec<&'s str> {
        let root = tree.root_node();
        let mut cursor = root.walk();
        root.named_children(&mut cursor)
            .filter(|n| n.kind() == "function_definition")
            .map(|n| &src[n.byte_range()])
            .collect()
    }

    /// Upstream #3274: tree-sitter's error recovery never finishes on this half-typed TSX, so the
    /// parse gives up at its budget instead of holding the index up forever.
    #[test]
    fn a_parse_that_never_ends_gives_up_at_its_budget() {
        let tsx = crate::langs::grammar_for("tsx").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let result = crate::stack::with_error_tolerance(true, || {
                with_parser(&tsx, "tsx", |p| parse_within(p, "<a {{b:>c:d(e f)", Some(std::time::Duration::from_millis(500))))
            });
            let _ = tx.send((result.map(|r| r.is_err()), started.elapsed()));
        });
        let (gave_up, took) = rx.recv_timeout(std::time::Duration::from_secs(30)).expect("the parse never returned");
        assert_eq!(gave_up, Ok(true));
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
        // A file that parses in time still parses.
        let ok = crate::stack::with_error_tolerance(true, || {
            with_parser(&grammar(), "c", |p| parse_within(p, "int f(void) { return 1; }\n", Some(std::time::Duration::from_millis(500))))
        });
        assert!(ok.unwrap().is_ok());
    }

    #[test]
    fn clean_files_are_read_as_utf8() {
        let src = "int f(void) { return 1; }\n";
        let tree = crate::stack::with_error_tolerance(true, || parse(&grammar(), "c", src)).unwrap();
        assert!(matches!(tree.offsets, Offsets::Utf8));
        assert_eq!(function_text(&tree, src), vec!["int f(void) { return 1; }"]);
    }

    #[test]
    fn erroring_files_are_reparsed_as_utf16_with_source_offsets() {
        // `é😀` before and inside the erroring region: unit offsets and byte offsets diverge.
        let src = "/* é😀 */ int ok(void) { return 1; }\nint @@@ ;\nint after(void) { /* é */ return 2; }\n";
        let tree = crate::stack::with_error_tolerance(true, || parse(&grammar(), "c", src)).unwrap();
        assert!(matches!(tree.offsets, Offsets::Utf16Map { .. }));
        for text in function_text(&tree, src) {
            assert!(text.starts_with("int ") && text.ends_with('}'), "{text:?}");
        }
        let root = tree.root_node();
        let end = root.end_position();
        assert_eq!(end.row, 3);
    }

    #[test]
    fn strict_mode_defers_erroring_files() {
        let err = crate::stack::with_error_tolerance(false, || parse(&grammar(), "c", "int @@@ ;")).err();
        assert!(err.unwrap().starts_with("defer:"));
    }
}

/// Each parent's named children, read once. tree-sitter finds a child by index
/// (and a sibling) by walking from the first child, so reading a declaration's
/// siblings that way for every declaration costs quadratic time in a file of
/// many top-level declarations.
#[derive(Default)]
pub struct NamedSiblings<'t> {
    parents: std::collections::HashMap<usize, (Vec<Node<'t>>, std::collections::HashMap<usize, usize>)>,
}

impl<'t> NamedSiblings<'t> {
    /// The named children of `parent` before the first one starting at byte
    /// `start`, in source order; empty when no named child starts there.
    pub fn before(&mut self, parent: Node<'t>, start: usize) -> &[Node<'t>] {
        let (children, first_at) = self.parents.entry(parent.id()).or_insert_with(|| {
            let children: Vec<Node<'t>> = parent.named_children(&mut parent.walk()).collect();
            let mut first_at = std::collections::HashMap::new();
            for (i, child) in children.iter().enumerate() {
                first_at.entry(child.start_byte()).or_insert(i);
            }
            (children, first_at)
        });
        match first_at.get(&start) {
            Some(&i) => &children[..i],
            None => &[],
        }
    }
}
