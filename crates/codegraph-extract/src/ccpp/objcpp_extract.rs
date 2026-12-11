//! An Objective-C++ file (`.mm`), read by two grammars — a port of upstream's
//! `src/extraction/objcpp-extractor.ts` (#3505).
//!
//! objcpp.rs says which of the file's top-level declarations are C++. Those are
//! extracted with the C++ grammar and everything else with the Objective-C
//! grammar, each from the file with the other's parts blanked, and the two
//! results are one file's: the Objective-C pass's file node holds what both
//! found. A C++ item's symbols and references are C++'s (`language: cpp`), so
//! `c->increment()` is resolved as C++ resolves it; the file is still an
//! Objective-C file.
//!
//! What a message send inside a C++ item calls is read by the Objective-C
//! grammar from the sends alone, and given to the C++ symbol each is written in.
//! Nothing else of that third pass is kept.
//!
//! The C++ pass is checked against the text before it is trusted. A function the
//! scan saw end at one `}` must be a function that ends there, and no symbol may
//! run past the item it starts in: an item that fails is one the C++ grammar
//! misread, usually for Objective-C syntax the rewrite didn't cover, and it is
//! handed back to the Objective-C grammar, which read it before. If the second
//! reading fails too the file is read as it always was.

use super::brace_scopes::NestedIntervals;
use super::objcpp::{split_objcpp, without_objcpp_items, ObjcppParts, Utf16Bytes};
use codegraph_types::{ExtractionResult, Language, NodeKind, Severity};
use std::collections::HashSet;

/// The index of the last of `starts` (ascending) at or before `offset`.
fn last_starting_before(starts: &[usize], offset: usize) -> Option<usize> {
    starts.partition_point(|&s| s <= offset).checked_sub(1)
}

/// What the C++ pass made of each C++ item.
struct Checked {
    /// The items the grammar misread, by their start: one whose symbols run past
    /// its end, and a function body's item with no function that ends at its `}`.
    misread: HashSet<usize>,
    /// How many symbols each item gave.
    found: Vec<u32>,
}

/// None when the pass can't be used at all.
fn check_cpp_pass(cpp: &ExtractionResult, parts: &ObjcppParts, offset_of: &impl Fn(u32, u32) -> usize) -> Option<Checked> {
    if cpp.errors.iter().any(|e| matches!(e.severity, Severity::Error)) {
        return None;
    }
    let items = &parts.items;
    let starts: Vec<usize> = items.iter().map(|item| item.start).collect();
    let mut has_function = vec![false; items.len()];
    let mut found = vec![0u32; items.len()];
    let mut misread = HashSet::new();
    for node in &cpp.nodes {
        if node.kind == NodeKind::File {
            continue;
        }
        let start = offset_of(node.start_line, node.start_column);
        let end = offset_of(node.end_line, node.end_column);
        let k = last_starting_before(&starts, start)?;
        let item = &items[k];
        if start >= item.end {
            return None;
        }
        found[k] += 1;
        if end > item.end {
            misread.insert(item.start);
        }
        if item.body_end.is_some() && !has_function[k] && matches!(node.kind, NodeKind::Function | NodeKind::Method) {
            has_function[k] = true;
            if Some(end) != item.body_end {
                misread.insert(item.start);
            }
        }
    }
    for (k, item) in items.iter().enumerate() {
        if item.body_end.is_some() && !has_function[k] {
            misread.insert(item.start);
        }
    }
    Some(Checked { misread, found })
}

/// Extract an Objective-C++ file. `run` extracts a source with one grammar, as
/// any file of that language is extracted. None when the file has no C++ in it
/// or can't be split: the caller reads it as Objective-C.
pub(crate) fn extract_objcpp(
    file_path: &str,
    source: &str,
    run: impl Fn(&str, Language) -> Result<ExtractionResult, String>,
) -> Option<ExtractionResult> {
    let started = std::time::Instant::now();
    let text = Utf16Bytes::of(source);
    let n = text.bytes.len();
    let mut parts = split_objcpp(&text, None)?;
    let line_starts: Vec<usize> =
        std::iter::once(0).chain(text.bytes.iter().enumerate().filter(|(_, &b)| b == b'\n').map(|(k, _)| k + 1)).collect();
    // Lines are 1-based, columns UTF-16 units, as the walkers write them.
    let offset_of = |line: u32, column: u32| -> usize {
        (line as usize).checked_sub(1).and_then(|row| line_starts.get(row)).copied().unwrap_or(n) + column as usize
    };
    // A C++ pass that fails to run is one with an error: the file is read as before.
    let run_cpp = |parts: &ObjcppParts| -> Option<ExtractionResult> {
        // Every part is the file's length, or nothing in it is where the file has it.
        if parts.cpp.len() != n {
            return None;
        }
        run(&text.restore(&parts.cpp), Language::Cpp).ok()
    };

    let mut cpp = run_cpp(&parts)?;
    let mut checked = check_cpp_pass(&cpp, &parts, &offset_of)?;
    if !checked.misread.is_empty() {
        parts = split_objcpp(&text, Some(&checked.misread))?;
        cpp = run_cpp(&parts)?;
        checked = check_cpp_pass(&cpp, &parts, &offset_of)?;
        if !checked.misread.is_empty() {
            return None;
        }
    }
    // An item the C++ pass found nothing in is one it has no symbol for, as a
    // file-scope constant: it stays with the Objective-C grammar, which may.
    let kept: Vec<_> = parts.items.iter().zip(&checked.found).filter(|(item, &found)| item.bare || found > 0).map(|(item, _)| *item).collect();
    let kept_starts: Vec<usize> = kept.iter().map(|item| item.start).collect();
    let in_kept = |offset: usize| last_starting_before(&kept_starts, offset).is_some_and(|k| offset < kept[k].end);

    let mut cpp_nodes = Vec::new();
    // The C++ functions and methods by their extent, to find the one a message
    // send is written in. Upstream opens each a unit before its start; here every
    // offset is one on, so a function at the file's start needs no -1.
    let mut owners: NestedIntervals<String> = NestedIntervals::new();
    for node in std::mem::take(&mut cpp.nodes) {
        if node.kind == NodeKind::File {
            continue;
        }
        if matches!(node.kind, NodeKind::Function | NodeKind::Method) {
            owners.add(offset_of(node.start_line, node.start_column), offset_of(node.end_line, node.end_column) + 1, node.id.clone());
        }
        cpp_nodes.push(node);
    }
    // Nothing C++ to keep (a `using` declaration, a forward declaration): the file is read as before.
    if cpp_nodes.is_empty() {
        return None;
    }

    let objc_text = without_objcpp_items(&text.bytes, &kept);
    if objc_text.len() != n {
        return None;
    }
    let mut objc = run(&text.restore(&objc_text), Language::ObjC).ok()?;
    let file_id = format!("file:{file_path}");

    let mut references = std::mem::take(&mut objc.unresolved_references);
    for mut reference in std::mem::take(&mut cpp.unresolved_references) {
        if !in_kept(offset_of(reference.line, reference.column)) {
            continue;
        }
        reference.language = Some(Language::Cpp);
        reference.file_path = Some(file_path.to_string());
        references.push(reference);
    }
    if let Some(sends) = parts.sends.as_deref().filter(|sends| sends.len() == n) {
        // Only what is written inside a rewritten expression: the C++ pass saw `(0 …)` there.
        let span_starts: Vec<usize> = parts.spans.iter().map(|span| span.0).collect();
        let sent = run(&text.restore(sends), Language::ObjC).map(|result| result.unresolved_references).unwrap_or_default();
        for mut reference in sent {
            let offset = offset_of(reference.line, reference.column);
            let Some(k) = last_starting_before(&span_starts, offset) else { continue };
            if offset >= parts.spans[k].1 || !in_kept(offset) {
                continue;
            }
            reference.from_node_id = owners.at(offset + 1).pop().unwrap_or_else(|| file_id.clone());
            reference.language = Some(Language::ObjC);
            reference.file_path = Some(file_path.to_string());
            references.push(reference);
        }
    }

    objc.nodes.extend(cpp_nodes);
    objc.edges.extend(std::mem::take(&mut cpp.edges));
    objc.unresolved_references = references;
    // "No symbols" is said of the Objective-C pass alone, and the C++ pass found some.
    objc.errors.retain(|e| e.code.as_deref() != Some("parse_error") || matches!(e.severity, Severity::Error));
    objc.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    Some(objc)
}
