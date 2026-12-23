//! Questions about the tree alone.

use crate::ts_types::names::{is_class, is_function, name_text, SourceFile, Space};
use codegraph_extract::tsast::{Ast, Field, Id, K};

/// The name a member is written under. @param ast: the tree; @param node: the member.
pub fn member_name(ast: &Ast, node: Id) -> Option<&str> {
    match ast.kind(node) {
        K::ShorthandProperty => Some(ast.text(node)),
        K::Pair => ast.child(node, Field::Key).map(|k| name_text(ast, k)),
        K::Field | K::MethodDefinition | K::MethodSignature | K::AbstractMethod | K::PropertySignature => ast.child(node, Field::Name).map(|n| name_text(ast, n)),
        K::JsField => ast.child(node, Field::Property).map(|n| name_text(ast, n)),
        _ => None,
    }
}

/// Whether a node is inside another. @param ast: the tree; @param outer: the outer node; @param inner: the inner one.
pub(super) fn contains(ast: &Ast, outer: Id, inner: Id) -> bool {
    let (from, to) = ast.range(outer);
    let (start, end) = ast.range(inner);
    from <= start && end <= to
}

/// The nodes of a function's body that are not in a function inside it. @param ast: the tree; @param body: the body.
pub(super) fn own_nodes(ast: &Ast, body: Id) -> Vec<Id> {
    let mut out = Vec::new();
    let mut left = vec![body];
    while let Some(node) = left.pop() {
        for child in ast.children(node) {
            out.push(child);
            if !is_function(ast.kind(child)) && !is_class(ast.kind(child)) {
                left.push(child);
            }
        }
    }
    out
}

/// Whether a statement never reaches the one after it. @param ast: the tree; @param node: the statement.
pub(super) fn always_leaves(ast: &Ast, node: Id) -> bool {
    match ast.kind(node) {
        K::ReturnStatement | K::ThrowStatement | K::ContinueStatement | K::BreakStatement => true,
        K::StatementBlock => ast.children(node).last().is_some_and(|last| always_leaves(ast, last)),
        _ => false,
    }
}

/// Whether a function gives one of its names, or a member of what the name holds, something else: `x = y`, `x.go = y`, `delete x.go`, `[x] = y`.
/// @param file: the file; @param name: the node that declares the name.
pub(super) fn is_given_anew(file: &SourceFile, name: Id) -> bool {
    let ast = &file.ast;
    let text = ast.text(name);
    let Some(function) = ast.ancestors(name).find(|a| is_function(ast.kind(*a))) else { return false };
    let end = ast.range(function).1;
    (name + 1..ast.len() as Id).take_while(|n| ast.range(*n).0 < end).any(|n| {
        matches!(ast.kind(n), K::Identifier | K::ShorthandPattern) && ast.text(n) == text && is_written(ast, n) && file.lookup(text, n, Space::Value).contains(&name)
    })
}

/// Which place of a list or of an array pattern a node stands at, those left empty counted: `b` in `[, b]` is the second. @param ast: the tree; @param list: the list; @param node: the node in it.
pub(super) fn place_in(ast: &Ast, list: Id, node: Id) -> usize {
    let mut place = 0;
    let mut from = ast.range(list).0;
    for child in ast.children(list) {
        let (start, end) = ast.range(child);
        let mut between = ast.source.get(from..start).unwrap_or("");
        while let Some(at) = between.find([',', '/']) {
            if between[at..].starts_with(',') {
                place += 1;
                between = &between[at + 1..];
                continue;
            }
            let close = if between[at..].starts_with("/*") { "*/" } else { "\n" };
            between = between[at..].split_once(close).map_or("", |(_, rest)| rest);
        }
        if child == node {
            return place;
        }
        from = end;
    }
    0
}

/// Whether what a name holds, or a member of it, is written where the name stands. @param ast: the tree; @param name: the name.
pub(super) fn is_written(ast: &Ast, name: Id) -> bool {
    let mut at = name;
    let mut around = ast.parent(at);
    if matches!(ast.kind(around), K::Member | K::Subscript) && ast.child(around, Field::Object) == Some(at) {
        (at, around) = (around, ast.parent(around));
    }
    while matches!(ast.kind(around), K::ObjectPattern | K::ArrayPattern | K::PairPattern | K::RestPattern) || matches!(ast.kind(around), K::AssignmentPattern | K::ObjectAssignmentPattern) && ast.child(around, Field::Left) == Some(at) {
        (at, around) = (around, ast.parent(around));
    }
    match ast.kind(around) {
        K::Assignment | K::AugmentedAssignment | K::ForInStatement => ast.child(around, Field::Left) == Some(at),
        K::Update => true,
        K::Unary => ast.child(around, Field::Operator).is_some_and(|o| ast.text(o) == "delete"),
        _ => false,
    }
}
