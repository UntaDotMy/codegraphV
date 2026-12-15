//! A function handed on as a value: `apply_fn(helper)`, `let f = helper`,
//! `return helper`, `[helper, other]`.
//!
//! The resolver already pinned such a reference to one identity — import
//! alias, scope and shadowing are decided there, and a shadowed local of
//! the same name produces no reference to the outer function at all. What
//! was missing is the flow edge: only `references` was recorded, so
//! callers/impact/multi-hop stopped at the passer. This pass upgrades a
//! value reference to a synthesized `calls` edge from the enclosing
//! function when the site hands the value on (call argument, assignment,
//! return, array/object element, ternary arm). A mere mention —
//! `helper.name`, `helper === other`, `typeof helper`, a string or a
//! comment — hands nothing on and links nothing. Nothing here looks a
//! name up: the target is the node the reference already resolved to.

use super::common::{calls_edge, each_method_and_function, node, outgoing, MAX_CALLBACKS_PER_CHANNEL};
use crate::ctx::Ctx;
use crate::import_resolver::resolve_import;
use crate::meta;
use crate::types::{NodeRef, UnresolvedRef};
use codegraph_jsre::{escape_regex, Re};
use codegraph_text::strip_comments_for_regex;
use codegraph_types::{Edge, EdgeKind, Language, NodeKind};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

fn fn_value_lang(l: Language) -> bool {
    matches!(
        l,
        Language::TypeScript
            | Language::JavaScript
            | Language::Tsx
            | Language::Jsx
            | Language::Python
            | Language::Rust
            | Language::Go
    )
}

/// The text of one line with comments stripped for the language, so a
/// name mentioned in a comment is never read as a value site. Strings
/// stay: the site classifier rejects a name inside quotes by its
/// neighbours.
fn clean_line(ctx: &Ctx, file: &str, language: Language, line: u32) -> Option<String> {
    let content = ctx.read_file(file)?;
    let raw = content.split('\n').nth(line as usize - 1)?;
    let lang = match language {
        Language::Python => "python",
        Language::Rust => "rust",
        Language::Go => "go",
        _ => "typescript",
    };
    Some(strip_comments_for_regex(raw, lang))
}

/// Does this line hand the named value on at some occurrence?
/// `ref_name` is the name as written (`util`, `mod.helper`); the last
/// segment is what appears at the site for a member path.
fn hands_value_on(line: &str, ref_name: &str) -> bool {
    // A member path is searched whole (`apply_fn(mod.helper)`), so the
    // neighbours judged are the path's, not the last segment's.
    let name = if ref_name.contains('.')
        && ref_name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
    {
        ref_name
    } else {
        ref_name.rsplit(['.', ':']).next().unwrap_or(ref_name)
    };
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
    {
        return false;
    }
    let mut from = 0usize;
    while let Some(rel) = line[from..].find(name) {
        let start = from + rel;
        let end = start + name.len();
        from = end;
        // Word boundaries on both sides.
        let before_ok = start == 0 || {
            let c = line[..start].chars().next_back().unwrap();
            !(c.is_alphanumeric() || c == '_' || c == '$')
        };
        let after_ok = end >= line.len() || {
            let c = line[end..].chars().next().unwrap();
            !(c.is_alphanumeric() || c == '_' || c == '$')
        };
        if !before_ok || !after_ok {
            continue;
        }
        let before: String = line[..start].trim_end().to_string();
        let after: &str = line[end..].trim_start();
        // A direct call is already a calls edge; a member base
        // (`helper.name`) and a quoted mention hand nothing on.
        if after.starts_with('(') || after.starts_with('.') {
            continue;
        }
        if before.ends_with('"') || before.ends_with('\'') || before.ends_with('`') {
            continue;
        }
        // Comparison / type query / negation mention the value.
        if after.starts_with("==") || after.starts_with("!=") || after.starts_with(">=")
            || after.starts_with("<=") || after.starts_with("&&") || after.starts_with("||")
        {
            continue;
        }
        let prev_word = before
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .next()
            .unwrap_or("");
        if matches!(prev_word, "typeof" | "instanceof" | "in" | "of" | "case") {
            continue;
        }
        // A condition `if (helper)` / `while (helper)` mentions it.
        if before.ends_with('(')
            && matches!(
                before
                    .trim_end_matches('(')
                    .trim_end()
                    .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .next()
                    .unwrap_or(""),
                "if" | "while" | "for" | "switch" | "catch" | "match"
            )
        {
            continue;
        }
        if before.ends_with('!') && !before.ends_with("!=") {
            continue;
        }
        // The right side of a comparison (`x === helper`) is mentioned,
        // not handed on; its neighbour `=` is the operator's, not an
        // assignment's.
        if before.ends_with("==")
            || before.ends_with("!=")
            || before.ends_with(">=")
            || before.ends_with("<=")
            || before.ends_with("&&")
            || before.ends_with("||")
        {
            continue;
        }
        // A key (`{helper: 1}`, `arr[helper:]`) names a slot, not a value.
        let prev_char = before.chars().next_back();
        if after.starts_with(':') && matches!(prev_char, Some('{' | ',' | '[')) {
            continue;
        }
        // Handing on: argument `(x, name)`, assignment `= name`,
        // return/yield, array/object element `[name,` / `{k: name}`,
        // ternary arm `? name :` / `: name`, keyword argument
        // `cb=name` / `cb: name` (the `=`/`:` neighbours cover both).
        let prev = before.chars().next_back();
        let next = after.chars().next();
        // `&helper` hands a reference on; `a & helper` is arithmetic.
        let amp_hands = prev == Some('&') && {
            let head = before.trim_end_matches('&').trim_end();
            matches!(
                head.chars().next_back(),
                Some('(' | ',' | '=' | '[' | '{' | '?' | ':')
            ) || matches!(
                head.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                    .next()
                    .unwrap_or(""),
                "return" | "yield"
            )
        };
        // A bare element on its own line (`  helper,` in a multi-line
        // argument or array list) hands the value on too.
        let bare_element = prev.is_none() && matches!(next, Some(',' | ')'));
        let prev_hands = matches!(prev, Some('(' | ',' | '=' | '[' | '{' | '?' | ':'))
            || amp_hands
            || bare_element
            || matches!(prev_word, "return" | "yield" | "await");
        let next_hands = matches!(next, Some(',' | ')' | ']' | '}' | ';' | ':' | '?'))
            || next.is_none();
        // `= name` at end of line and `return name` count; a bare
        // expression statement `name;` does not.
        if prev_hands && next_hands {
            return true;
        }
    }
    false
}

/// A JS-family local binding of the same name shadows the outer
/// function, but the resolver still records a reference to the outer
/// identity for `const util = () => 3; apply_fn(util)`. The value at
/// the site is the local, so the edge must not be made. Bounded scan
/// of the enclosing function's own lines up to the site: declarations,
/// destructuring, catch binding, and parameters on the declaration
/// line. A false positive only skips an edge.
fn bound_locally_js(
    ctx: &Ctx,
    source: &codegraph_types::Node,
    ref_name: &str,
    site_line: u32,
) -> bool {
    if ref_name.contains('.') {
        return false;
    }
    let Some(content) = ctx.read_file(&source.file_path) else {
        return false;
    };
    let name = escape_regex(ref_name);
    let decl = Re::cached(
        &format!(r"\b(?:const|let|var|function|class)\s+{name}\b"),
        "",
    );
    let destructure = Re::cached(
        &format!(r"\b(?:const|let|var)\s*[\{{\[][^}}\]]*\b{name}\b"),
        "",
    );
    let catch = Re::cached(&format!(r"\bcatch\s*\(\s*{name}\b"), "");
    let param = Re::cached(&format!(r"[(,]\s*(?:\.\.\.)?{name}\s*(?:[,):=]|$)"), "");
    for (i, raw) in content.split('\n').enumerate() {
        let line_no = i as u32 + 1;
        if line_no < source.start_line {
            continue;
        }
        if line_no > site_line {
            break;
        }
        let line = strip_comments_for_regex(raw, "typescript");
        if decl.is_match(&line) || destructure.is_match(&line) || catch.is_match(&line) {
            return true;
        }
        // Parameters only in the declaration segment, never a call
        // site later on a one-line body (`run_it() { apply_fn(util) }`).
        if line_no <= source.start_line + 2 {
            let segment = declaration_segment(&line, &source.name);
            if let Some(segment) = segment {
                if param.is_match(segment) {
                    return true;
                }
            }
        }
    }
    false
}

/// The parameter list of a declaration line: between `name(` and its
/// matching `)`, or before `=>` for an arrow. None when the line holds
/// no declaration of `name`.
fn declaration_segment<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    if let Some(at) = line.find(&format!("{name}(")) {
        let open = at + name.len();
        let mut depth = 0i32;
        for (i, c) in line[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(&line[open..=open + i]);
                    }
                }
                _ => {}
            }
        }
        return Some(&line[open..]);
    }
    line.find("=>").map(|at| &line[..at])
}

pub fn fn_value_edges(ctx: &Ctx) -> Vec<Edge> {
    let mut edges = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut per_source: HashMap<String, usize> = HashMap::new();
    let mut line_cache: HashMap<(String, u32), Rc<Option<String>>> = HashMap::new();
    each_method_and_function(ctx, |source| {
        if !fn_value_lang(source.language) {
            return;
        }
        let refs = outgoing(ctx, &source.id, &[EdgeKind::References]);
        // Pairs already linked by a real calls edge keep that edge.
        let called: HashSet<String> = outgoing(ctx, &source.id, &[EdgeKind::Calls])
            .into_iter()
            .map(|e| e.target)
            .collect();
        for r in refs {
            if r.target == source.id || called.contains(&r.target) {
                continue;
            }
            let Some(target) = node(ctx, &r.target) else { continue };
            if !matches!(target.kind, NodeKind::Function | NodeKind::Method) {
                continue;
            }
            if target.language != source.language
                && !(matches!(source.language, Language::TypeScript | Language::Tsx)
                    && matches!(target.language, Language::JavaScript | Language::Jsx))
                && !(matches!(source.language, Language::JavaScript | Language::Jsx)
                    && matches!(target.language, Language::TypeScript | Language::Tsx))
            {
                continue;
            }
            let Some(line_no) = r.line.filter(|l| *l != 0) else { continue };
            let ref_name = r
                .metadata
                .as_ref()
                .and_then(|m| m.get("refName"))
                .and_then(|v| v.as_str())
                .unwrap_or(&target.name)
                .to_string();
            let key = (source.file_path.clone(), line_no);
            let line = line_cache
                .entry(key)
                .or_insert_with(|| Rc::new(clean_line(ctx, &source.file_path, source.language, line_no)))
                .clone();
            let Some(line) = line.as_ref() else { continue };
            if !hands_value_on(line, &ref_name) {
                continue;
            }
            if matches!(
                source.language,
                Language::TypeScript | Language::JavaScript | Language::Tsx | Language::Jsx
            ) && bound_locally_js(ctx, &source, &ref_name, line_no)
            {
                continue;
            }
            if !seen.insert(format!("{}>{}", source.id, target.id)) {
                continue;
            }
            let count = per_source.entry(source.id.clone()).or_insert(0);
            if *count >= MAX_CALLBACKS_PER_CHANNEL {
                continue;
            }
            *count += 1;
            edges.push(calls_edge(
                &source.id,
                &target.id,
                Some(line_no),
                meta! {
                    "synthesizedBy" => "fn-value", "via" => ref_name.as_str(),
                    "registeredAt" => format!("{}:{}", source.file_path, line_no),
                },
            ));
        }
        // `return helper;` hands the value on too, but no reference is
        // recorded for it. Resolve the name through the file's imports
        // or its own top level, never by name alone across files.
        for (line_no, name) in returned_names(ctx, &source) {
            let Some(target) = returned_target(ctx, &source, &name, line_no) else {
                continue;
            };
            if target.id == source.id || called.contains(&target.id) {
                continue;
            }
            if matches!(
                source.language,
                Language::TypeScript | Language::JavaScript | Language::Tsx | Language::Jsx
            ) && bound_locally_js(ctx, &source, &name, line_no)
            {
                continue;
            }
            if bound_locally_other(ctx, &source, &name, line_no) {
                continue;
            }
            if !seen.insert(format!("{}>{}", source.id, target.id)) {
                continue;
            }
            let count = per_source.entry(source.id.clone()).or_insert(0);
            if *count >= MAX_CALLBACKS_PER_CHANNEL {
                continue;
            }
            *count += 1;
            edges.push(calls_edge(
                &source.id,
                &target.id,
                Some(line_no),
                meta! {
                    "synthesizedBy" => "fn-value", "via" => name.as_str(),
                    "registeredAt" => format!("{}:{}", source.file_path, line_no),
                },
            ));
        }
    });
    edges
}

/// Bare names a function returns as values: `return helper;` lines in
/// its own body. Nested functions' returns belong to them; the scan is
/// bounded to the node's line span and a name returned from a nested
/// body still resolves to the same identity, only the source edge may
/// be the outer function — accepted, as with other passes' body scans.
fn returned_names(ctx: &Ctx, source: &codegraph_types::Node) -> Vec<(u32, String)> {
    let Some(content) = ctx.read_file(&source.file_path) else {
        return Vec::new();
    };
    let pat = Re::cached(r"\breturn\s+([A-Za-z_$][\w$]*)\s*;?\s*\}*\s*$", "");
    let lang = match source.language {
        Language::Python => "python",
        Language::Rust => "rust",
        Language::Go => "go",
        _ => "typescript",
    };
    let mut out = Vec::new();
    for (i, raw) in content.split('\n').enumerate() {
        let line_no = i as u32 + 1;
        if line_no < source.start_line {
            continue;
        }
        if line_no > source.end_line {
            break;
        }
        let line = strip_comments_for_regex(raw, lang);
        let trimmed = line.trim_end().to_string();
        let found = pat
            .captures(&trimmed)
            .and_then(|m| m.text(1).map(|t| t.to_string()));
        if let Some(name) = found {
            out.push((line_no, name));
        }
    }
    out
}

/// The function a returned bare name denotes: the file's import binding
/// for it, else a same-file top-level function of that name.
fn returned_target(
    ctx: &Ctx,
    source: &codegraph_types::Node,
    name: &str,
    line_no: u32,
) -> Option<NodeRef> {
    let imported = ctx
        .get_import_mappings(&source.file_path, source.language)
        .iter()
        .any(|m| m.local_name == name && !m.is_namespace);
    if imported {
        let at = UnresolvedRef::new(
            source.id.clone(),
            name,
            EdgeKind::Calls,
            line_no,
            0,
            source.file_path.clone(),
            source.language,
        );
        let target = resolve_import(&at, ctx).and_then(|hit| ctx.node_by_id(&hit.target_node_id))?;
        return matches!(target.kind, NodeKind::Function | NodeKind::Method).then_some(target);
    }
    let mut same: Vec<NodeRef> = ctx
        .get_nodes_in_file_named(&source.file_path, name)
        .into_iter()
        .filter(|n| {
            n.qualified_name == name
                && matches!(n.kind, NodeKind::Function | NodeKind::Method)
                && n.id != source.id
        })
        .collect();
    if same.len() == 1 {
        same.pop()
    } else {
        None
    }
}

/// A Python/Rust/Go local binding of the returned name shadows the
/// outer function: `helper = ...`, `let helper`, `helper :=`.
fn bound_locally_other(
    ctx: &Ctx,
    source: &codegraph_types::Node,
    name: &str,
    site_line: u32,
) -> bool {
    if matches!(
        source.language,
        Language::TypeScript | Language::JavaScript | Language::Tsx | Language::Jsx
    ) {
        return false;
    }
    let Some(content) = ctx.read_file(&source.file_path) else {
        return false;
    };
    let esc = escape_regex(name);
    let pat = Re::cached(
        &format!(r"(?:\blet\s+(?:mut\s+)?{esc}\b|\b{esc}\s*:=|^\s*{esc}\s*=(?!=)|\bdef\s+{esc}\b|\bfor\s+{esc}\b)"),
        "",
    );
    for (i, raw) in content.split('\n').enumerate() {
        let line_no = i as u32 + 1;
        if line_no < source.start_line {
            continue;
        }
        if line_no > site_line {
            break;
        }
        if pat.is_match(raw) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::hands_value_on;

    #[test]
    fn sites_that_hand_a_value_on() {
        for (line, name) in [
            ("return apply_fn(util);", "util"),
            ("apply_fn(helper, other)", "other"),
            ("const f = helper;", "helper"),
            ("let f = helper;", "helper"),
            ("return helper;", "helper"),
            ("return helper", "helper"),
            ("const fns = [util, other];", "util"),
            ("const fns = [util, other];", "other"),
            ("register({ cb: helper })", "helper"),
            ("pick(cond ? helper : other)", "helper"),
            ("pick(cond ? helper : other)", "other"),
            ("apply_fn(cb=helper)", "helper"),
            ("return mod.helper;", "mod.helper"),
            ("apply_fn(mod.helper);", "mod.helper"),
            ("apply_fn(this.helper);", "this.helper"),
            ("  helper,", "helper"),
        ] {
            assert!(hands_value_on(line, name), "{line} / {name}");
        }
    }

    #[test]
    fn mentions_that_hand_nothing_on() {
        for (line, name) in [
            ("return helper.name;", "helper"),
            ("return helper === other;", "helper"),
            ("return helper === other;", "other"),
            ("return typeof helper;", "helper"),
            ("return !helper;", "helper"),
            ("helper();", "helper"),
            ("helper;", "helper"),
            ("const s = \"helper\";", "helper"),
            ("if (helper) { run(); }", "helper"),
            ("return helper + other;", "helper"),
            ("return {helper: 1};", "helper"),
            ("return arr[helper:];", "helper"),
            ("return x !== helper;", "helper"),
        ] {
            assert!(!hands_value_on(line, name), "{line} / {name}");
        }
    }
}
