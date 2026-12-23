//! Rust items written inside a declarative macro's braces.
//!
//! `pin_project! { pub struct Timeout<T> { .. } }` and tokio's `cfg_rt! { .. }` reach the
//! grammar as a `macro_invocation` whose body is an opaque `token_tree`, so the walker never
//! sees the `struct_item` inside it and the declaration never reaches the index. Measured on
//! tokio 1.52.3: 464 type names indexed, 97 missing, and all 97 sit inside a macro body.
//!
//! The grammar decides what a body holds; no macro-name list is involved. An invocation is
//! unwrapped when its body — comments, attributes and whitespace skipped — starts with an
//! item keyword and parses, standalone and error-free, as a run of items that declares at
//! least one type or function. `macro_rules! make { ($n:ident) => { pub struct $n; } }` is
//! refused (a pattern and a template are not items), and so is a macro inside a function
//! body: only item position (the file, a module body, an impl body) is considered.
//!
//! A body may also hold its items in groups of its own, each behind a condition or a label
//! (`cfg_if! { if #[cfg(unix)] { .. } else { .. } }`), or end in something that is no item.
//!
//! Unwrapping blanks the invocation's name, its two braces and what is no item to spaces, which
//! keeps every byte offset, line and column, and makes each body item a file-level item of the
//! tree the walker reads. The walker keeps slicing the source as written, so a recovered item's
//! signature and docstring are the text the file actually holds.
//!
//! Recovery is a heuristic: a `static` inside `lazy_static!`/`thread_local!` is not a type or
//! function declaration and is left alone, and a file whose blanked form does not parse
//! cleanly is walked as written.

use crate::rust::lex::{tokens, Tok, Tokens};
use crate::rust::parse::{part_end, Part};
use crate::ts::{self, Node};
use std::sync::Arc;

/// Bytes of the file.
pub(crate) type Span = std::ops::Range<usize>;

/// Words that begin an item. A body starting with any other word is an expression
/// (`vec![]`, `format!`, `x! { .. }`), so it is refused without a parse.
const ITEM_WORDS: &[&str] = &[
    "pub", "struct", "enum", "union", "trait", "type", "fn", "impl", "const", "static", "mod", "use", "extern",
    "unsafe", "async", "macro_rules", "macro",
];

/// Item kinds a body may contain once unwrapped. A comment and an attribute are allowed
/// because they are siblings of the item they document or decorate.
fn is_item(kind: &str) -> bool {
    matches!(
        kind,
        "struct_item"
            | "enum_item"
            | "union_item"
            | "trait_item"
            | "type_item"
            | "function_item"
            | "function_signature_item"
            | "impl_item"
            | "const_item"
            | "static_item"
            | "mod_item"
            | "use_declaration"
            | "extern_crate_declaration"
            | "foreign_mod_item"
            | "attribute_item"
            // `feature! { #![any(..)] .. }` — an inner attribute is a crate-level decorator, not
            // an expression, so it does not stop the body being a run of items.
            | "inner_attribute_item"
            | "line_comment"
            | "block_comment"
            // A `macro_rules!` written beside the items a body also holds is part of the run;
            // tokio's `cfg_io_util!` bodies open with one.
            | "macro_definition"
            // A nested `cfg_*!` is part of the run too: it is blanked in the same pass, so the
            // outer body must not be refused for holding it.
            | "macro_invocation"
    )
}

/// Item kinds that declare a name code is looked up by. A body holding none of them — a
/// `lazy_static!` body of `static ref`s, say — is not unwrapped: those items are written in
/// a macro's own dialect and are not Rust declarations as they stand. A function without a body is one only in a trait. @param kind: the item's kind; @param is_in_trait: whether the body stands in a trait.
fn declares_a_name(kind: &str, is_in_trait: bool) -> bool {
    match kind {
        "struct_item" | "enum_item" | "union_item" | "trait_item" | "type_item" | "function_item" | "impl_item" => true,
        "function_signature_item" => is_in_trait,
        _ => false,
    }
}

/// Every item-position macro invocation in `tree` that the grammar reads as holding items,
/// including the ones a nested body only shows once its parent is unwrapped.
pub(crate) fn item_macro_spans(tree: &ts::Tree, src: &str, grammar: &ts::Language) -> Vec<Span> {
    let mut out = Vec::new();
    scan_items(&tree.root_node(), src, 0, false, grammar, &mut out);
    out
}

/// Takes in what to blank of the macros among some items. `offset` is the absolute start of the slice the tree was parsed from; the tree's own byte offsets are relative to it.
/// @param root: what holds the items; @param slice: the text its tree was read from; @param offset: where that begins in the file; @param is_in_trait: whether they stand in a trait; @param grammar: Rust's grammar; @param out: takes the parts.
fn scan_items<'t>(root: &Node<'t>, slice: &str, offset: usize, is_in_trait: bool, grammar: &ts::Language, out: &mut Vec<Span>) {
    for i in 0..root.named_child_count() {
        let Some(child) = root.named_child(i) else { continue };
        match child.kind() {
            "macro_invocation" => scan_invocation(&child, slice, offset, is_in_trait, grammar, out),
            // `pin_project! { .. };` lands inside a statement wrapper instead of the file.
            "expression_statement" => {
                if let Some(inner) = child.named_child(0) {
                    if inner.kind() == "macro_invocation" && child.named_child_count() == 1 {
                        scan_invocation(&inner, slice, offset, is_in_trait, grammar, out);
                    }
                }
            }
            // A module's body holds items, so a macro there is in item position too.
            "mod_item" => {
                for j in 0..child.named_child_count() {
                    if let Some(list) = child.named_child(j) {
                        if list.kind() == "declaration_list" {
                            scan_items(&list, slice, offset, false, grammar, out);
                        }
                    }
                }
            }
            // So does an impl's: tokio writes `impl TcpListener { cfg_not_wasip1! { pub async fn
            // bind .. } }`. Its items become the impl's methods once the braces are blanked.
            // And a trait's: tokio's `read_impl! { fn read_u8(&mut self) -> ReadU8; .. }`.
            "impl_item" | "trait_item" => {
                if let Some(body) = child.child_by_field_name("body") {
                    if body.kind() == "declaration_list" {
                        scan_items(&body, slice, offset, child.kind() == "trait_item", grammar, out);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Takes in the parts of an invocation to blank: all of it but the runs of items it holds, and the same for the macros in those. @param invocation: the invocation; @param slice: the text its tree was read from; @param offset: where that begins in the file; @param is_in_trait: whether it stands in a trait; @param grammar: Rust's grammar; @param out: takes the parts.
fn scan_invocation<'t>(invocation: &Node<'t>, slice: &str, offset: usize, is_in_trait: bool, grammar: &ts::Language, out: &mut Vec<Span>) {
    let (Some(name), Some(body)) = (invocation.child_by_field_name("macro"), token_tree(invocation)) else { return };
    let text = &slice[body.byte_range()];
    if !(text.starts_with('{') && text.ends_with('}')) || text.len() < 2 {
        return;
    }
    let start = offset + body.start_byte() + 1;
    let inner = &text[1..text.len() - 1];
    let mut held = Vec::new();
    items_held(inner, 0, is_in_trait, grammar, &mut held);
    if held.is_empty() {
        // Not items as written, but a body can still hold a run of items below its first
        // non-item (a `cfg_*!` body that also carries a statement): look inside it.
        if let Some(tree) = parse_body(grammar, inner) {
            scan_items(&tree.root_node(), inner, start, is_in_trait, grammar, out);
        }
        return;
    }
    // The body's own macros are nodes only after this one is blanked; collect them now,
    // so one pass covers a nested `cfg_rt! { cfg_net! { .. } }`.
    let mut from = offset + name.start_byte();
    for run in held {
        out.push(from..start + run.start);
        from = start + run.end;
        if let Some(tree) = parse_body(grammar, &inner[run.clone()]) {
            scan_items(&tree.root_node(), &inner[run.clone()], start + run.start, is_in_trait, grammar, out);
        }
    }
    out.push(from..offset + body.end_byte());
}

/// The runs of items in a macro's body: all of it, or its items up to what follows the last of them (hyper's `ffi_fn! { fn f() { .. } ?= null() }`), or those of the groups that a condition or a label stands before (`if #[cfg(unix)] { .. } else { .. }`, `unix => { .. }`, `stable: { .. }`). @param body: the text between the braces; @param at: where it begins in the whole body; @param is_in_trait: whether the macro stands in a trait; @param grammar: Rust's grammar; @param out: takes the runs.
fn items_held(body: &str, at: usize, is_in_trait: bool, grammar: &ts::Language, out: &mut Vec<Span>) {
    if starts_with_item_word(body) {
        if holds_items(body, is_in_trait, grammar) {
            out.push(at..at + body.len());
        } else if let Some(end) = items_end(body).filter(|end| holds_items(&body[..*end], is_in_trait, grammar)) {
            out.push(at..at + end);
        }
        return;
    }
    let Some(tokens) = paired(body) else { return };
    let mut next = 0;
    while (next as usize) < tokens.all.len() {
        let token = tokens.all[next as usize];
        let Some(mate) = tokens.mate(next) else {
            next += 1;
            continue;
        };
        if tokens.text(next) == "{" && is_led(&tokens, next) {
            let inner = token.end as usize..tokens.all[mate as usize].start as usize;
            items_held(&body[inner.clone()], at + inner.start, is_in_trait, grammar, out);
        }
        next = mate + 1;
    }
}

/// Whether a condition or a label stands before a group: `:`, `=>`, `else` or an attribute. @param tokens: the tokens; @param group: the group's first.
fn is_led(tokens: &Tokens, group: Tok) -> bool {
    // @param back: how far before the group.
    let before = |back: Tok| group.checked_sub(back).map_or("", |at| tokens.text(at));
    match before(1) {
        ":" | "else" => true,
        ">" => before(2) == "=",
        "]" => tokens.mate(group - 1).is_some_and(|open| open > 0 && tokens.text(open - 1) == "#"),
        _ => false,
    }
}

/// Whether the grammar reads a text as items, at least one of them with a name. @param text: the text; @param is_in_trait: whether it stands in a trait; @param grammar: Rust's grammar.
fn holds_items(text: &str, is_in_trait: bool, grammar: &ts::Language) -> bool {
    parse_body(grammar, text).is_some_and(|tree| !tree.root_node().has_error() && reads_as_items(&tree.root_node(), is_in_trait))
}

/// Where the items a text begins with end; nothing if it begins with none. @param text: the text.
fn items_end(text: &str) -> Option<usize> {
    let tokens = paired(text)?;
    let (mut at, end) = tokens.run();
    let mut last = None;
    while let Some(next) = part_end(&tokens, (at, end), Part::Item).filter(|next| *next > at) {
        last = Some(tokens.all[next as usize - 1].end as usize);
        at = next;
    }
    last
}

/// The tokens of a text, if every bracket of it has its other one. @param text: the text.
fn paired(text: &str) -> Option<Tokens> {
    let mut tokens = tokens(&Arc::from(text), 0)?;
    tokens.pair().then_some(tokens)
}

fn token_tree<'t>(invocation: &Node<'t>) -> Option<Node<'t>> {
    (0..invocation.named_child_count())
        .filter_map(|i| invocation.named_child(i))
        .find(|c| c.kind() == "token_tree")
}

fn parse_body(grammar: &ts::Language, body: &str) -> Option<ts::Tree> {
    ts::parse(grammar, "rust", body).ok()
}

/// Every named child is an item, and at least one of them declares a name. @param root: the text's tree; @param is_in_trait: whether it stands in a trait.
fn reads_as_items<'t>(root: &Node<'t>, is_in_trait: bool) -> bool {
    let mut declares = false;
    for i in 0..root.named_child_count() {
        let Some(child) = root.named_child(i) else { continue };
        if !is_item(child.kind()) {
            return false;
        }
        declares |= declares_a_name(child.kind(), is_in_trait);
    }
    declares
}

/// The body's first word is an item keyword, after any comments and attributes.
fn starts_with_item_word(mut rest: &str) -> bool {
    loop {
        let trimmed = rest.trim_start();
        let skipped = if let Some(after) = trimmed.strip_prefix("//") {
            after.find('\n').map_or("", |i| &after[i + 1..])
        } else if let Some(after) = trimmed.strip_prefix("/*") {
            after.find("*/").map_or("", |i| &after[i + 2..])
        } else if trimmed.starts_with('#') && trimmed[1..].trim_start().starts_with('[') {
            after_attribute(trimmed).unwrap_or("")
        } else if let Some(after) = trimmed.strip_prefix("#!").filter(|a| a.trim_start().starts_with('[')) {
            // `#![any(..)]`: a crate-level inner attribute, as `feature!` bodies carry.
            after_attribute(after).unwrap_or("")
        } else {
            let word: &str = trimmed
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
                .unwrap_or("");
            return ITEM_WORDS.contains(&word);
        };
        if skipped.is_empty() {
            return false;
        }
        rest = skipped;
    }
}

/// The text after an attribute's closing `]`, counting nested `[` `]`.
fn after_attribute(text: &str) -> Option<&str> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '[' => depth += 1,
            ']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(&text[i + 1..]);
                }
            }
            _ => {}
        }
    }
    None
}

/// `source` with every span made spaces, but for its line ends: the source keeps its length, its
/// lines and every other byte. @param source: the text; @param spans: what is blanked.
pub(crate) fn blank_spans(source: &str, spans: &[Span]) -> String {
    let mut bytes = source.as_bytes().to_vec();
    for span in spans {
        for byte in bytes.get_mut(span.clone()).into_iter().flatten() {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
