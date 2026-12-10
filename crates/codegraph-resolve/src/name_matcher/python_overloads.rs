//! Python's `typing.overload` (upstream #2963). A name declared with overloads is a run of `def`s
//! of one name in one scope: `@overload` stubs, whose bodies are `...` and never run, and below
//! them the `def` without the decorator, which every call runs. Each `def` is its own node, so a
//! reference resolved by name landed on the first stub: click's `command` has four stubs above
//! it, and its callers all stopped there, while the implementation looked unreferenced.
//!
//! A resolved reference whose target is a stub moves to the implementation below it, at the one
//! place every strategy's answer passes through, so a call, an import and a function handed on as
//! a value agree. A stub with no implementation below it (a `Protocol`, a `.pyi` stub file) stays
//! the target.
//!
//! Python nodes keep no decorators, so they are read from the lines above each `def`. Only
//! typing's `overload` declares stubs: plum's or multipledispatch's overloads are real
//! implementations, which the decorator dispatches between.

use crate::ctx::Ctx;
use crate::name_matcher::util::*;
use crate::types::{NodeRef, ResolvedRef, UnresolvedRef};
use codegraph_jsre::re;
use codegraph_types::{Language, NodeKind};
use std::collections::HashSet;

memo_map!(RunsInsteadMemo, String, Option<String>);

/// The modules whose `overload` marks a stub.
const TYPING: [&str; 2] = ["typing", "typing_extensions"];

/// How many lines above a `def` its decorators may reach (a decorator's arguments can span lines).
const DECORATOR_REACH: usize = 24;

/// `resolved`, moved to the implementation when its target is a Python `@overload` stub that has
/// one below it in its scope.
pub fn prefer_python_implementation(resolved: Option<ResolvedRef>, r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let mut resolved = resolved?;
    if r.language != Language::Python {
        return Some(resolved);
    }
    let runs = memoized::<RunsInsteadMemo>(ctx, resolved.target_node_id.clone(), || {
        ctx.node_by_id(&resolved.target_node_id).and_then(|target| implementation_of(&target, ctx))
    });
    if let Some(id) = runs {
        resolved.target_node_id = id;
    }
    Some(resolved)
}

/// The implementation a stub stands for: the first `def` of its scope and name below it that is
/// no stub.
fn implementation_of(def: &NodeRef, ctx: &Ctx) -> Option<String> {
    if def.language != Language::Python || !matches!(def.kind, NodeKind::Function | NodeKind::Method) {
        return None;
    }
    let scope: Vec<NodeRef> = ctx
        .get_nodes_in_file_named(&def.file_path, &def.name)
        .into_iter()
        .filter(|n| n.kind == def.kind && n.qualified_name == def.qualified_name)
        .collect();
    // The one def of its name in its scope: the common case, decided without reading the file.
    if scope.len() < 2 {
        return None;
    }
    let overload = overload_spellings(&def.file_path, ctx);
    let lines = ctx.get_file_lines(&def.file_path)?;
    if !is_overload_stub(def, &lines, &overload) {
        return None;
    }
    let mut below: Vec<&NodeRef> = scope.iter().filter(|n| n.start_line > def.start_line).collect();
    below.sort_by_key(|n| n.start_line);
    below.into_iter().find(|n| !is_overload_stub(n, &lines, &overload)).map(|n| n.id.clone())
}

/// How a file can write typing's `overload` as a decorator.
struct OverloadSpellings {
    /// Bare names: `overload`, or the alias of `from typing import overload as ov`.
    bare: HashSet<String>,
    /// The names a typing module goes by: `typing`, or `t` after `import typing as t`.
    modules: HashSet<String>,
}

/// A bare `overload` the file imports from another module is that module's.
fn overload_spellings(file_path: &str, ctx: &Ctx) -> OverloadSpellings {
    let imports = ctx.get_import_mappings(file_path, Language::Python);
    let mut bare = HashSet::new();
    let mut modules: HashSet<String> = TYPING.iter().map(|m| m.to_string()).collect();
    for m in imports.iter() {
        if !TYPING.contains(&m.source.as_str()) {
            continue;
        }
        if m.is_namespace {
            modules.insert(m.local_name.clone());
        } else if m.exported_name == "overload" {
            bare.insert(m.local_name.clone());
        }
    }
    // Not imported by name at all (`from typing import *`): the bare name is typing's.
    if !imports.iter().any(|m| m.local_name == "overload") {
        bare.insert("overload".to_string());
    }
    OverloadSpellings { bare, modules }
}

/// Whether the decorators above a `def` hold typing's `overload`.
fn is_overload_stub(def: &NodeRef, lines: &[String], overload: &OverloadSpellings) -> bool {
    // Upward from the line above the `def`: decorators, and inside a decorator's parentheses the
    // lines of its arguments. A `)` read going up opens such a span, which its `(` closes.
    let start = def.start_line as usize;
    if start < 2 {
        return false;
    }
    let lowest = (start - 1).saturating_sub(DECORATOR_REACH);
    let mut open = 0i64;
    for i in (lowest..=start - 2).rev() {
        let text = lines.get(i).map_or("", |l| l.trim());
        open += text.matches(')').count() as i64 - text.matches('(').count() as i64;
        if open > 0 {
            continue;
        }
        open = 0;
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        if !text.starts_with('@') {
            return false;
        }
        let Some(m) = re!(r"^@\s*((?:\w+\s*\.\s*)*)(\w+)").captures(text) else { continue };
        let via: String = m.text(1).unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
        let via = via.strip_suffix('.').unwrap_or(&via);
        let name = m.text(2).unwrap_or("");
        let hit = if via.is_empty() { overload.bare.contains(name) } else { name == "overload" && overload.modules.contains(via) };
        if hit {
            return true;
        }
    }
    false
}
