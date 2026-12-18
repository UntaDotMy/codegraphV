//! Small helpers the dynamic-edge synthesizers share — port of `src/resolution/synth-utils.ts`.

use crate::types::{NodeList, NodeRef};
use codegraph_types::NodeKind;
use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

/// The kinds a call site can be attributed to.
pub fn is_fn_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Method | NodeKind::Function | NodeKind::Component)
}

/// Per-match line resolver over `src`, 1-based at `base_line`. Builds the newline index once —
/// lazily, since most sources never produce a match — then answers each call by binary search.
/// `idx` is a byte offset into `src`.
pub struct LineAt<'a> {
    src: &'a str,
    base_line: u32,
    nl: OnceCell<Vec<usize>>,
}

/// @param src: source text; @param base_line: first line number.
pub fn make_line_at(src: &str, base_line: u32) -> LineAt<'_> {
    LineAt { src, base_line, nl: OnceCell::new() }
}

impl LineAt<'_> {
    /// @param idx: byte offset into the source.
    pub fn at(&self, idx: usize) -> u32 {
        let nl = self.nl.get_or_init(|| self.src.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i).collect());
        // Count newlines strictly before idx.
        let lo = nl.partition_point(|&p| p < idx);
        self.base_line + lo as u32
    }
}

const KEEP_FROM_NODES: usize = 64;

struct KeptByLine {
    list: Weak<Vec<NodeRef>>,
    by_line: HashMap<u32, Option<NodeRef>>,
}

thread_local! {
    static ENCLOSING_FN: RefCell<HashMap<usize, KeptByLine>> = RefCell::new(HashMap::new());
    static ENCLOSING_VALUE: RefCell<HashMap<usize, KeptByLine>> = RefCell::new(HashMap::new());
}

/// @param nodes: file nodes; @param line: queried line; @param accept: accepted node kind.
fn enclosing_scan(nodes: &[NodeRef], line: u32, accept: fn(NodeKind) -> bool) -> Option<NodeRef> {
    let mut best: Option<&NodeRef> = None;
    for n in nodes {
        if accept(n.kind) && n.start_line <= line && n.end_line >= line && (best.is_none() || n.start_line >= best.unwrap().start_line) {
            best = Some(n);
        }
    }
    best.cloned()
}

/// @param cache: per-list answers; @param nodes: file nodes; @param line: queried line; @param accept: accepted node kind.
fn kept_by_line(
    cache: &'static std::thread::LocalKey<RefCell<HashMap<usize, KeptByLine>>>,
    nodes: &NodeList,
    line: u32,
    accept: fn(NodeKind) -> bool,
) -> Option<NodeRef> {
    if nodes.len() < KEEP_FROM_NODES {
        return enclosing_scan(nodes, line, accept);
    }
    /// @param kept: cached answers by node list.
    let answer = |kept: &mut HashMap<usize, KeptByLine>| kept_answer(kept, nodes, line, accept);
    cache.with_borrow_mut(answer)
}

/// @param kept: cached answers by node list; @param nodes: file nodes; @param line: queried line; @param accept: accepted node kind.
fn kept_answer(kept: &mut HashMap<usize, KeptByLine>, nodes: &NodeList, line: u32, accept: fn(NodeKind) -> bool) -> Option<NodeRef> {
    let key = Rc::as_ptr(nodes) as usize;
    if !kept.contains_key(&key) && kept.len() >= 1024 && kept.len().is_power_of_two() {
        let mut dead = Vec::new();
        for (kept_key, entry) in kept.iter() {
            if entry.list.strong_count() == 0 {
                dead.push(*kept_key);
            }
        }
        for kept_key in dead {
            kept.remove(&kept_key);
        }
    }
    if !kept.contains_key(&key) {
        kept.insert(key, KeptByLine { list: Rc::downgrade(nodes), by_line: HashMap::new() });
    }
    let entry = kept.get_mut(&key).unwrap();
    if !entry.list.ptr_eq(&Rc::downgrade(nodes)) {
        *entry = KeptByLine { list: Rc::downgrade(nodes), by_line: HashMap::new() };
    }
    if !entry.by_line.contains_key(&line) {
        let answer = enclosing_scan(nodes, line, accept);
        entry.by_line.insert(line, answer);
    }
    entry.by_line.get(&line).unwrap().clone()
}

/// Innermost function/method node whose line range contains `line`.
/// @param nodes_in_file: file nodes; @param line: queried line.
pub fn enclosing_fn(nodes_in_file: &NodeList, line: u32) -> Option<NodeRef> {
    kept_by_line(&ENCLOSING_FN, nodes_in_file, line, is_fn_kind)
}

/// @param kind: node kind.
fn is_value_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Constant | NodeKind::Variable)
}

/// The smallest `constant` / `variable` node whose lines contain `line`.
/// @param nodes_in_file: file nodes; @param line: queried line.
pub fn enclosing_value(nodes_in_file: &NodeList, line: u32) -> Option<NodeRef> {
    kept_by_line(&ENCLOSING_VALUE, nodes_in_file, line, is_value_kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_types::{Language, Node};

    /// @param id: node id; @param kind: node kind; @param start_line: first line; @param end_line: last line.
    fn node(id: &str, kind: NodeKind, start_line: u32, end_line: u32) -> NodeRef {
        Rc::new(Node::new(id, kind, id, id, "bundle.min.js", Language::JavaScript, start_line, end_line, 0, 1, 0))
    }

    /// @param prefix: id prefix; @param count: node count.
    fn one_line_nodes(prefix: &str, count: usize) -> NodeList {
        let mut nodes: Vec<NodeRef> = Vec::new();
        for i in 0..count {
            nodes.push(node(&format!("{prefix}-fn-{i}"), NodeKind::Function, 1, 1));
        }
        nodes.push(node(&format!("{prefix}-value"), NodeKind::Constant, 1, 1));
        Rc::new(nodes)
    }

    #[test]
    fn enclosing_answers_are_kept_by_list_and_line() {
        let first = one_line_nodes("first", KEEP_FROM_NODES);
        let second = one_line_nodes("second", KEEP_FROM_NODES);
        assert_eq!(enclosing_fn(&first, 1).unwrap().id, "first-fn-63");
        assert_eq!(enclosing_fn(&first, 1).unwrap().id, "first-fn-63");
        assert_eq!(enclosing_fn(&second, 1).unwrap().id, "second-fn-63");
        assert_eq!(enclosing_value(&first, 1).unwrap().id, "first-value");
        assert!(enclosing_fn(&first, 2).is_none());
        assert!(enclosing_value(&second, 2).is_none());
    }

    #[test]
    fn enclosing_answers_below_the_keep_threshold_stay_exact() {
        let nodes = one_line_nodes("small", KEEP_FROM_NODES - 1);
        assert_eq!(enclosing_fn(&nodes, 1).unwrap().id, "small-fn-62");
        assert_eq!(enclosing_value(&nodes, 1).unwrap().id, "small-value");
    }
}
