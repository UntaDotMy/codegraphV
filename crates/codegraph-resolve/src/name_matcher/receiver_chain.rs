//! Receiver type propagation (bounded, declared types only) for TypeScript/Java (0.0.17 accuracy).
//!
//! A call whose receiver's type is only known through another hop —
//! `m.make().run()` (call result), `h.alpha.run()` / `this.h.alpha.run()`
//! (property or getter), `list.get(0).run()` / `list[0].run()` /
//! `map.get(k)?.run()` (container element), `((Alpha) o).run()` (cast) —
//! is typed by propagating declared types hop by hop: the receiver
//! variable's declared type, then each property's declared type or each
//! inner call's declared return type, with generic element substitution
//! for containers (`List<Alpha>`, `Map<string, Alpha>`, `Alpha[]`).
//!
//! The outer method is then resolved on the propagated type and validated
//! against it (`ts_known_type_call` / `resolve_on_java_type` /
//! `resolve_method_on_type` require the method to exist on the type or a
//! supertype). A propagated type that provably lacks the method yields
//! `Tri::Null` — no edge, and no fall-through to name-only guessing. An
//! untyped receiver yields `Tri::Undefined` and the existing strategies
//! decide as before. Nothing here guesses from a method name alone.

use super::calls::bare_call_receiver;
use super::infer::{
    infer_local_receiver_type, normalize_inferred_type_name, ts_imported_type_file, GoReceiverDecl,
};
use super::java_receiver::{
    java_receiver_declared_type, java_type_name, java_type_ref, resolve_on_java_type, JavaDeclared,
};
use super::js_binding::js_receiver_called_require;
use super::js_imports::is_out_of_repo_binding;
use super::js_scope::{blanked_code_units, is_locally_bound_js_name, js_name_reassigned_at, JS_ASSIGN_OP, JS_GAP, JS_TEMPLATE_SPECIFIER};
use super::js_store::enclosing_scope_start_line;
use super::members::declared_supertypes;
use super::method::resolve_method_on_type;
use super::object_literal::this_scope_caller;
use super::same_language_family;
use super::ts_fields::ts_known_type_call;
use super::util::{lines_of, memo_map, memoized};
use crate::ctx::Ctx;
use crate::js_builtins::{JS_ARRAY_METHODS, JS_BUILT_INS, TS_PRIMITIVE_TYPES};
use crate::types::{NodeRef, ResolvedBy, ResolvedRef, Tri, UnresolvedRef};
use codegraph_jsre::{escape_regex, named_re, re, NamedRe, Re, NAME, WORD};
use codegraph_types::{Language, Node, NodeKind};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

/// A binding given a value, by any assignment or update.
static JS_REBOUND: LazyLock<NamedRe> = LazyLock::new(|| NamedRe::new(&format!(r"(?<![\w$.]){WORD}\b{JS_GAP}{JS_ASSIGN_OP}"), ""));

fn is_ts_family(language: Language) -> bool {
    matches!(
        language,
        Language::TypeScript | Language::JavaScript | Language::Tsx | Language::Jsx
    )
}

/// A propagated receiver type: the simple type name, the type as written
/// (generic arguments kept, for element substitution), and the file the
/// type was written in (for import pinning).
#[derive(Clone)]
pub struct Typed {
    ty: String,
    raw: String,
    file: String,
}

impl Typed {
    fn new(raw: &str, file: &str) -> Option<Typed> {
        let raw = clean_type_text(raw)?;
        let ty = normalize_inferred_type_name(&raw)?;
        Some(Typed {
            ty,
            raw,
            file: file.to_string(),
        })
    }
}

/// A declared type as written, cleaned for propagation: `readonly` and
/// null/undefined union members dropped, `Promise<T>` kept whole (its
/// methods are Promise's). A union of two real types is ambiguous: none.
fn clean_type_text(raw: &str) -> Option<String> {
    let mut text = raw.trim().trim_end_matches(';').trim().to_string();
    if let Some(rest) = text.strip_prefix("readonly ") {
        text = rest.trim().to_string();
    }
    if text.contains('|') {
        let parts: Vec<String> = split_top_level(&text, '|')
            .into_iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !matches!(p.as_str(), "null" | "undefined" | "void" | ""))
            .collect();
        if parts.len() != 1 {
            return None;
        }
        text = parts.into_iter().next().unwrap();
    }
    // Intersection: the method may live on any member; picking the
    // first could both miss it and block the others with a Null.
    if text.contains('&') {
        return None;
    }
    if text.is_empty()
        || matches!(
            text.as_str(),
            "void" | "any" | "unknown" | "never" | "object" | "this"
        )
    {
        return None;
    }
    Some(text)
}

/// Split on `sep` at bracket depth zero.
fn split_top_level(text: &str, sep: char) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            _ if c == sep && depth == 0 => {
                parts.push(text[start..i].to_string());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text[start..].to_string());
    parts
}

/// The generic arguments of a written type (`Map<string, Alpha>` →
/// `[string, Alpha]`), or none.
fn generic_args(raw: &str) -> Vec<String> {
    let Some(open) = raw.find('<') else {
        return Vec::new();
    };
    let Some(close) = raw.rfind('>') else {
        return Vec::new();
    };
    if close <= open {
        return Vec::new();
    }
    split_top_level(&raw[open + 1..close], ',')
        .into_iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect()
}

/// The element type a container type hands out: `Alpha[]` → `Alpha`,
/// `Array<Alpha>` / `List<Alpha>` / `Set<Alpha>` → `Alpha`,
/// `Map<K, V>` → `V` (the value `get`/`values` produce).
fn element_type_text(raw: &str) -> Option<String> {
    let text = raw.trim();
    if let Some(elem) = text.strip_suffix("[]") {
        return Some(elem.trim().to_string());
    }
    let head = normalize_inferred_type_name(text)?;
    let args = generic_args(text);
    match head.as_str() {
        "Array" | "ReadonlyArray" | "List" | "Collection" | "Set" | "Iterable" | "Iterator"
        | "Stream" => args.into_iter().next(),
        "Map" | "ReadonlyMap" | "HashMap" => args.into_iter().nth(1),
        _ => None,
    }
}

/// The declared return/property type text of a member node: the captured
/// `return_type`, else read off the signature (`(): Alpha`,
/// `Alpha alpha`, `Alpha ()`, `alpha: Alpha`).
fn member_type_text(node: &Node) -> Option<String> {
    if let Some(ret) = node.return_type.as_deref().filter(|t| !t.is_empty()) {
        // A bare container head (`List`) lost its generic arguments in
        // extraction; the signature may still carry them
        // (`List<Alpha> items`, `List<Alpha> ()`).
        if matches!(
            ret.trim(),
            "List" | "Map" | "Set" | "Collection" | "Iterable" | "Stream" | "Array"
        ) {
            if let Some(sig) = node.signature.as_deref() {
                let pat = Re::cached(
                    &format!(r"\b{}\s*<[^;=(){{}}]*>", escape_regex(ret.trim())),
                    "",
                );
                if let Some(m) = pat.find(sig) {
                    return Some(sig[m.start()..m.end()].replace(char::is_whitespace, ""));
                }
            }
        }
        return Some(ret.to_string());
    }
    let sig = node.signature.as_deref()?.trim();
    if sig.is_empty() {
        return None;
    }
    // TS method/getter: `(args): Ret`.
    if let Some(idx) = sig.rfind("):") {
        let ret = sig[idx + 2..].trim();
        if !ret.is_empty() {
            return Some(ret.to_string());
        }
    }
    // TS interface property: `alpha: Alpha`.
    if let Some(rest) = sig.strip_prefix(&node.name) {
        let rest = rest.trim_start_matches(['?', '!']).trim();
        if let Some(ty) = rest.strip_prefix(':') {
            let ty = ty.trim();
            if !ty.is_empty() {
                return Some(ty.to_string());
            }
        }
    }
    // Java/TS field or Java method: `Alpha alpha`, `Alpha ()`.
    let first = sig.split_whitespace().next()?;
    if first != node.name && re!(r"^[A-Za-z_$][\w$.]*(<.*>)?(\[\])*$").is_match(first) {
        return Some(first.to_string());
    }
    None
}

/// Return type of a function-typed member; generic/function returns abstain.
/// @param node: member declaration being read.
fn callable_member_return(node: &Node) -> Option<String> {
    if node.is_static == Some(true) {
        return None;
    }
    let sig = node.signature.as_deref()?.trim().trim_end_matches(';').trim();
    if sig.starts_with("get ") || sig.starts_with("set ") {
        return None;
    }
    let mut text = sig;
    if let Some(rest) = text.strip_prefix(&node.name) {
        let rest = rest.trim_start_matches(['?', '!']).trim();
        if let Some(ty) = rest.strip_prefix(':') {
            text = ty.trim();
        }
    }
    if let Some(rest) = text.strip_suffix(&node.name) {
        let rest = rest.trim();
        if rest.contains("=>") {
            text = rest;
        }
    }
    if !text.starts_with('(') {
        return None;
    }
    let mut depth = 0i32;
    let mut close = None;
    for (i, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let rest = text[close?..].trim();
    let ret = rest.strip_prefix("=>")?.trim();
    if ret.is_empty() || ret.starts_with('(') || ret.starts_with('<') {
        return None;
    }
    Some(ret.to_string())
}

/// Expand a plain type alias (`type Api = Maker`) to the type it names.
/// @param typed: receiver type; @param r: reference; @param ctx: graph context.
fn expand_alias(typed: &Typed, r: &UnresolvedRef, ctx: &Ctx) -> Typed {
    let mut current = typed.clone();
    for _ in 0..4 {
        let aliases: Vec<NodeRef> = ctx
            .get_nodes_by_name(&current.ty)
            .iter()
            .filter(|n| {
                n.kind == NodeKind::TypeAlias && same_language_family(n.language, r.language)
            })
            .cloned()
            .collect();
        let pinned: Vec<&NodeRef> = aliases
            .iter()
            .filter(|n| n.file_path == current.file)
            .collect();
        let alias = if pinned.len() == 1 {
            pinned[0].clone()
        } else if pinned.is_empty() && aliases.len() == 1 {
            aliases[0].clone()
        } else {
            break;
        };
        let lines = lines_of(ctx, &alias.file_path);
        let from = (alias.start_line as usize).saturating_sub(1);
        let to = (alias.end_line as usize).min(lines.len());
        if from >= to {
            break;
        }
        let joined = lines[from..to].join(" ");
        let pat = Re::cached(
            &format!(
                r"\btype\s+{}\s*(?:<[^=]*>)?\s*=\s*([A-Za-z_$][\w$.]*(?:\s*<[^;=]*>)?)\s*;?\s*$",
                escape_regex(&alias.name)
            ),
            "",
        );
        let Some(rhs) = pat.captures(joined.trim()).and_then(|m| m.text(1).map(str::to_string))
        else {
            break;
        };
        let head = rhs.split(['.', '<']).next().unwrap_or("");
        if head == current.ty || head.is_empty() {
            break;
        }
        let mut probe = r.clone();
        probe.file_path = alias.file_path.clone();
        let file = ts_imported_type_file(head, &probe, ctx).unwrap_or_else(|| alias.file_path.clone());
        let Some(next) = Typed::new(rhs.trim(), &file) else { break };
        current = next;
    }
    current
}

fn is_type_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Class
            | NodeKind::Interface
            | NodeKind::Enum
            | NodeKind::Struct
            | NodeKind::Trait
            | NodeKind::TypeAlias
            | NodeKind::Component
    )
}

/// Type declarations named `ty` in the reference's language family,
/// the file the type was written in / imported from first.
fn type_decls(typed: &Typed, r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    let mut decls: Vec<NodeRef> = ctx
        .get_nodes_by_name(&typed.ty)
        .iter()
        .filter(|n| is_type_kind(n.kind) && same_language_family(n.language, r.language))
        .cloned()
        .collect();
    decls.sort_by_key(|n| {
        (
            n.file_path != typed.file,
            n.file_path != r.file_path,
            n.file_path.clone(),
            n.start_line,
        )
    });
    decls
}

/// The declared type of property/getter `member` on `typed`, walking
/// supertypes. Distinct member types from same-named owners are
/// ambiguous and yield none.
fn property_type(typed: &Typed, member: &str, r: &UnresolvedRef, ctx: &Ctx, depth: u32) -> Option<Typed> {
    if depth > 4 {
        return None;
    }
    let mut found: Vec<Typed> = Vec::new();
    for node in ctx.get_nodes_by_name(member).iter() {
        if !matches!(
            node.kind,
            NodeKind::Property | NodeKind::Field | NodeKind::Constant | NodeKind::Method
        ) || !same_language_family(node.language, r.language)
        {
            continue;
        }
        let owner = node
            .qualified_name
            .rsplit_once("::")
            .map(|(head, _)| head.rsplit("::").next().unwrap_or(head));
        if owner != Some(typed.ty.as_str()) {
            continue;
        }
        if let Some(text) = member_type_text(node) {
            if let Some(t) = Typed::new(&text, &node.file_path) {
                // Identity: a member on a same-named owner in another
                // file is a different declaration; keep file-distinct
                // candidates so the pin below can choose, not dedup.
                if !found
                    .iter()
                    .any(|f| f.ty == t.ty && f.raw == t.raw && f.file == t.file)
                {
                    found.push(t);
                }
            }
        }
    }
    // Prefer a member declared in the file the type was written in, then
    // the call's file; only a single distinct type is unambiguous.
    if found.len() > 1 {
        // The file the owner type was written in pins the declaration;
        // the call's own file is the next best pin.
        for pin in [&typed.file, &r.file_path] {
            let pinned: Vec<Typed> = found.iter().filter(|t| &t.file == pin).cloned().collect();
            if pinned.len() == 1 {
                return pinned.into_iter().next();
            }
            if pinned.len() > 1 {
                let tys: Vec<&str> = pinned.iter().map(|t| t.ty.as_str()).collect();
                if tys.iter().all(|t| *t == tys[0]) {
                    return pinned.into_iter().next();
                }
                return None;
            }
        }
        let tys: Vec<&str> = found.iter().map(|t| t.ty.as_str()).collect();
        if tys.iter().all(|t| *t == tys[0]) {
            return found.into_iter().next();
        }
        return None;
    }
    if let Some(t) = found.into_iter().next() {
        return Some(t);
    }
    // Inherited property: walk declared supertypes of the type's decls.
    for decl in type_decls(typed, r, ctx) {
        for sup in declared_supertypes(&decl, ctx).iter() {
            if let Some(sup_typed) = Typed::new(sup, &decl.file_path) {
                if sup_typed.ty != typed.ty {
                    if let Some(t) = property_type(&sup_typed, member, r, ctx, depth + 1) {
                        return Some(t);
                    }
                }
            }
        }
    }
    None
}

/// The type of the enclosing class (`this`), from the calling node.
fn enclosing_type(r: &UnresolvedRef, ctx: &Ctx) -> Option<Typed> {
    let written = ctx.node_by_id(&r.from_node_id)?;
    let caller = this_scope_caller(&written, ctx);
    if is_type_kind(caller.kind) {
        return Typed::new(&caller.name, &caller.file_path);
    }
    let owner = caller.qualified_name.rsplit_once("::")?.0;
    let name = owner.rsplit("::").next().unwrap_or(owner);
    Typed::new(name, &caller.file_path)
}

/// `import { Maker as M } from './a'` → (`Maker`, resolved file of M).
/// @param alias: `M`. @param r: the reference. @param ctx: the resolver's context.
fn import_alias_original(alias: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<(String, String)> {
    let file = ts_imported_type_file(alias, r, ctx)?;
    let lines = lines_of(ctx, &r.file_path);
    let pat = named_re!(alias, format!(r"\bimport\b[^;]*\{{[^}}]*\b([A-Za-z_$][\w$]*)\s+as\s+{WORD}\b"));
    for line in lines.iter().take(200) {
        if let Some(m) = pat.captures(line) {
            if let Some(orig) = m.text(1) {
                if orig != alias {
                    return Some((orig.to_string(), file));
                }
            }
        }
    }
    None
}

/// Declared type of a plain receiver variable, generic arguments kept.
/// @param name: variable; @param r: reference; @param ctx: graph context.
fn variable_type(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Typed> {
    if name == "this" {
        return enclosing_type(r, ctx);
    }
    let mut decl = GoReceiverDecl::default();
    if let Some(ty) = infer_local_receiver_type(name, r, ctx, Some(&mut decl)) {
        // Import alias: `import { Maker as M }`, `m: M` — the declared
        // type's identity is Maker in the imported file.
        if is_ts_family(r.language) {
            if let Some((orig, file)) = import_alias_original(&ty, r, ctx) {
                return Typed::new(&orig, &file);
            }
            // Same-name import: the type's identity file is the file
            // it was imported from, not the call's file — otherwise a
            // same-named type elsewhere can claim the hop.
            if let Some(file) = ts_imported_type_file(&ty, r, ctx) {
                let raw = decl
                    .raw
                    .clone()
                    .filter(|raw| raw.contains('<') || raw.contains('['))
                    .unwrap_or_else(|| ty.clone());
                return Typed::new(&raw, &file);
            }
        }
        let raw = decl
            .raw
            .clone()
            .filter(|raw| raw.contains('<') || raw.contains('['))
            .or_else(|| written_type_at(name, &ty, decl.line, r, ctx))
            .unwrap_or_else(|| ty.clone());
        return Typed::new(&raw, &r.file_path);
    }
    if r.language == Language::Java {
        if let Some(JavaDeclared::Type(ty)) = java_receiver_declared_type(name, r, ctx) {
            let simple = ty.name.rsplit("::").next().unwrap_or(&ty.name).to_string();
            return Typed::new(&simple, &r.file_path);
        }
    }
    if is_ts_family(r.language) {
        if let Tri::Value(t) = ts_local_propagated_type(name, r, ctx) {
            return Some(t);
        }
        if let Tri::Value(t) = declared_function_param_type(name, r, ctx) {
            return Some(t);
        }
    }
    // A capitalized name that is a declared type: a static receiver.
    if re!(r"^[A-Z]").is_match(name)
        && ctx
            .get_nodes_by_name(name)
            .iter()
            .any(|n| is_type_kind(n.kind) && same_language_family(n.language, r.language))
    {
        return Typed::new(name, &r.file_path);
    }
    None
}

/// The type as written on the declaration line (`List<Alpha> list`,
/// `list: Alpha[]`), so generic arguments survive for element
/// substitution. Only the line the inference read is consulted.
fn written_type_at(
    name: &str,
    ty: &str,
    line: Option<u32>,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<String> {
    let line_no = line?;
    let lines = lines_of(ctx, &r.file_path);
    let text = lines.get((line_no as usize).saturating_sub(1))?;
    let head = escape_regex(ty);
    let var = escape_regex(name);
    // Java: `List<Alpha> list`; TS: `list: Map<string, Alpha>`.
    let java = Re::cached(
        &format!(r"\b{head}\s*(<[^;=(){{}}]*>)?\s*(\[\s*\])?\s+{var}\b"),
        "",
    );
    if let Some(m) = java.captures(text) {
        let args = m.text(1).unwrap_or("");
        let array = m.text(2).map_or("", |_| "[]");
        return Some(format!("{ty}{args}{array}"));
    }
    let ts = Re::cached(
        &format!(r"\b{var}\b\s*[?!]?\s*:\s*({head}(?:\s*<[^;=(){{}}]*>)?(?:\s*\[\s*\])*)"),
        "",
    );
    ts.captures(text)
        .and_then(|m| m.text(1).map(|t| t.replace(char::is_whitespace, "")))
}

/// The type of a receiver expression: `ident`, `this.field`,
/// `ident.field.sub`, `ident[]` (element), `this.field[]`.
fn expr_type(expr: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Typed> {
    let segments: Vec<&str> = expr.split('.').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() || segments.len() > 5 {
        return None;
    }
    let (head, element) = match segments[0].strip_suffix("[]") {
        Some(h) => (h, true),
        None => (segments[0], false),
    };
    if !re!(r"^[A-Za-z_$][\w$]*$").is_match(head) {
        return None;
    }
    let mut typed = variable_type(head, r, ctx)?;
    if element {
        typed = element_typed(&typed)?;
    }
    for segment in &segments[1..] {
        let (member, elem) = match segment.strip_suffix("[]") {
            Some(m) => (m, true),
            None => (*segment, false),
        };
        if !re!(r"^[A-Za-z_$#][\w$]*$").is_match(member) {
            return None;
        }
        typed = property_type(&typed, member, r, ctx, 0)?;
        if elem {
            typed = element_typed(&typed)?;
        }
    }
    Some(typed)
}

fn element_typed(typed: &Typed) -> Option<Typed> {
    let elem = element_type_text(&typed.raw)?;
    Typed::new(&elem, &typed.file)
}

/// Substitute a container accessor's type-parameter return from generic arguments.
/// @param ret: return text; @param receiver: receiver type; @param inner_method: called name.
fn substitute_type_parameter(ret: &str, receiver: &Typed, inner_method: &str) -> Option<Typed> {
    let container = matches!(inner_method, "get" | "at" | "item" | "first" | "last")
        || matches!(
            receiver.ty.as_str(),
            "Array" | "ReadonlyArray" | "List" | "Collection" | "Set" | "Iterable"
                | "Iterator" | "Stream" | "Map" | "ReadonlyMap" | "HashMap"
        );
    if !container || !re!(r"^(?:[A-Z]|T[A-Z][a-z]+)$").is_match(ret.trim()) {
        return None;
    }
    let args = generic_args(&receiver.raw);
    let chosen = match args.len() {
        1 => args.into_iter().next(),
        2 if inner_method == "get" => args.into_iter().nth(1),
        _ => None,
    }?;
    Typed::new(&chosen, &receiver.file)
}

/// Return type of a function-typed property member, own or inherited.
/// @param receiver: receiver type; @param inner: member name; @param r: reference; @param ctx: graph context; @param depth: supertype depth.
fn callable_property_result(
    receiver: &Typed,
    inner: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    depth: u32,
) -> Option<Typed> {
    if depth > 4 {
        return None;
    }
    let mut found: Vec<Typed> = Vec::new();
    for node in ctx.get_nodes_by_name(inner).iter() {
        if !matches!(node.kind, NodeKind::Property | NodeKind::Field)
            || !same_language_family(node.language, r.language)
        {
            continue;
        }
        let owner = node
            .qualified_name
            .rsplit_once("::")
            .map(|(head, _)| head.rsplit("::").next().unwrap_or(head));
        if owner != Some(receiver.ty.as_str()) {
            continue;
        }
        if let Some(text) = callable_member_return(node) {
            if let Some(t) = Typed::new(&text, &node.file_path) {
                if !found
                    .iter()
                    .any(|f| f.ty == t.ty && f.raw == t.raw && f.file == t.file)
                {
                    found.push(t);
                }
            }
        }
    }
    if found.len() > 1 {
        for pin in [&receiver.file, &r.file_path] {
            let pinned: Vec<Typed> = found.iter().filter(|t| &t.file == pin).cloned().collect();
            if pinned.len() == 1 {
                return pinned.into_iter().next();
            }
            if pinned.len() > 1 {
                return None;
            }
        }
        let tys: Vec<&str> = found.iter().map(|t| t.ty.as_str()).collect();
        if tys.iter().all(|t| *t == tys[0]) {
            return found.into_iter().next();
        }
        return None;
    }
    if let Some(t) = found.into_iter().next() {
        return Some(t);
    }
    for decl in type_decls(receiver, r, ctx) {
        for sup in declared_supertypes(&decl, ctx).iter() {
            if let Some(sup_typed) = Typed::new(sup, &decl.file_path) {
                let sup_typed = expand_alias(&sup_typed, r, ctx);
                if sup_typed.ty != receiver.ty {
                    if let Some(t) = callable_property_result(&sup_typed, inner, r, ctx, depth + 1)
                    {
                        return Some(t);
                    }
                }
            }
        }
    }
    None
}

/// Whether a TS member declaration is a getter or setter, read from source.
/// @param node: member node; @param ctx: graph context.
fn is_accessor_member(node: &Node, ctx: &Ctx) -> bool {
    let Some(source) = ctx.read_file(&node.file_path) else {
        return false;
    };
    let Some(line) = source.lines().nth(node.start_line.saturating_sub(1) as usize) else {
        return false;
    };
    let head = line.split('(').next().unwrap_or_default();
    let words: Vec<&str> = head
        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$' || c == '#'))
        .filter(|w| !w.is_empty())
        .collect();
    words
        .windows(2)
        .any(|pair| matches!(pair[0], "get" | "set") && pair[1].trim_start_matches('#') == node.name)
}

/// Type an inner call produces, from its declared return or container element.
/// @param receiver_expr: receiver text; @param inner: called name; @param r: reference; @param ctx: graph context.
fn call_result_type(receiver_expr: &str, inner: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Typed> {
    // Bare factory: `make().run()` — a free function's declared return.
    if receiver_expr.is_empty() {
        let mut found: Vec<Typed> = Vec::new();
        for node in ctx.get_nodes_by_name(inner).iter() {
            if node.kind != NodeKind::Function
                || !same_language_family(node.language, r.language)
            {
                continue;
            }
            if node.file_path != r.file_path
                && ts_imported_type_file(inner, r, ctx).as_deref() != Some(node.file_path.as_str())
            {
                continue;
            }
            if let Some(text) = member_type_text(node) {
                if let Some(t) = Typed::new(&text, &node.file_path) {
                    if !found.iter().any(|f| f.ty == t.ty) {
                        found.push(t);
                    }
                }
            }
        }
        return (found.len() == 1).then(|| found.into_iter().next()).flatten();
    }
    // Multi-hop: `m.make().build().run()` — the receiver is itself a
    // call result; its type propagates recursively (the expression
    // shrinks each hop, so this terminates).
    let receiver = if receiver_expr.ends_with("()") {
        call_expr_type(receiver_expr, r, ctx)?
    } else {
        expr_type(receiver_expr, r, ctx)?
    };
    let receiver = if is_ts_family(r.language) {
        expand_alias(&receiver, r, ctx)
    } else {
        receiver
    };
    let static_receiver = receiver_expr
        .split('.')
        .next()
        .is_some_and(|head| head == receiver.ty);
    // The inner method on the receiver's type (own or inherited),
    // pinned to the file the receiver type was written in so a
    // same-named type elsewhere cannot claim the hop.
    let inner_node = resolve_method_on_type(
        &receiver.ty,
        inner,
        r,
        ctx,
        (0.9, ResolvedBy::InstanceMethod),
        Some(&receiver.file),
        0,
    )
    .and_then(|hit| ctx.node_by_id(&hit.target_node_id));
    if let Some(node) = inner_node {
        let owner = node
            .qualified_name
            .rsplit_once("::")
            .map(|(head, _)| head.rsplit("::").next().unwrap_or(head));
        let overload_returns: std::collections::HashSet<String> = ctx
            .get_nodes_by_name(inner)
            .iter()
            .filter(|n| {
                n.kind == NodeKind::Method
                    && same_language_family(n.language, r.language)
                    && n.file_path == node.file_path
                    && n.qualified_name
                        .rsplit_once("::")
                        .map(|(head, _)| head.rsplit("::").next().unwrap_or(head))
                        == owner
            })
            .filter_map(|n| callable_member_return(n).or_else(|| member_type_text(n)))
            .collect();
        if overload_returns.len() > 1
            || node.type_parameters.as_ref().is_some_and(|t| !t.is_empty())
            || is_accessor_member(&node, ctx)
            || (node.is_static == Some(true) && !static_receiver)
        {
            return None;
        }
        let text = callable_member_return(&node).or_else(|| member_type_text(&node))?;
        if let Some(t) = substitute_type_parameter(&text, &receiver, inner) {
            return Some(t);
        }
        // A fluent `this`/`Self` return is the receiver's own type.
        if matches!(text.trim(), "this" | "Self" | "self") {
            return Some(receiver);
        }
        return Typed::new(&text, &node.file_path);
    }
    if is_ts_family(r.language) {
        if let Some(t) = callable_property_result(&receiver, inner, r, ctx, 0) {
            return Some(t);
        }
    }
    // No project method: a container accessor hands out its element.
    // `values()`/`keys()` hand out a sequence of elements, not an
    // element: `map.values().run()` must not resolve on the value
    // type, while `for (a of map.values())` still unwraps.
    if matches!(inner, "values" | "keys") {
        let args = generic_args(&receiver.raw);
        let elem = if inner == "keys" {
            args.into_iter().next()?
        } else {
            element_type_text(&receiver.raw)?
        };
        return Typed::new(&format!("Iterable<{elem}>"), &receiver.file);
    }
    if matches!(inner, "get" | "at" | "item" | "first" | "last") {
        return element_typed(&receiver);
    }
    None
}

/// The type of a whole call expression `m.make()` / `m.make().build()`
/// / `make()`, for multi-hop receiver propagation.
fn call_expr_type(expr: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Typed> {
    let inner = expr.strip_suffix("()")?;
    let (receiver_expr, inner_method) = match inner.rfind('.') {
        Some(dot) => (&inner[..dot], &inner[dot + 1..]),
        None => ("", inner),
    };
    if !re!(r"^[A-Za-z_$][\w$]*$").is_match(inner_method) {
        return None;
    }
    call_result_type(receiver_expr, inner_method, r, ctx)
}

/// Whether a type name is declared in the project.
/// @param name: type name; @param r: reference; @param ctx: graph context.
fn declared_project_type(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    ctx.get_nodes_by_name(name)
        .iter()
        .any(|n| is_type_kind(n.kind) && same_language_family(n.language, r.language))
}

/// Whether a written type's generic arguments name a project type.
/// @param raw: written type; @param r: reference; @param ctx: graph context.
fn generic_arg_is_project_type(raw: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    generic_args(raw).iter().any(|arg| {
        let head = arg
            .trim()
            .trim_end_matches("[]")
            .split(['.', '<'])
            .next()
            .unwrap_or("")
            .trim();
        declared_project_type(head, r, ctx)
    })
}

/// Resolve a method on a propagated type; proven absence abstains.
/// @param typed: receiver type; @param method: called name; @param r: reference; @param ctx: graph context.
fn resolve_on_typed(typed: &Typed, method: &str, r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if r.language == Language::Java {
        // A type the index cannot name (library / unindexed) proves
        // nothing: fall through to the existing strategies. A known
        // type that lacks the method is a proven Null.
        let Some(written) = java_type_name(&typed.raw) else {
            return Tri::Undefined;
        };
        return match java_type_ref(&written, &typed.file, ctx) {
            Some(ty) => match resolve_on_java_type(&ty, method, r, ctx) {
                Some(hit) => Tri::Value(hit),
                None => Tri::Null,
            },
            None => Tri::Undefined,
        };
    }
    if is_ts_family(r.language) {
        let expanded = expand_alias(typed, r, ctx);
        let typed = &expanded;
        if typed.raw.trim().ends_with("[]") && !JS_ARRAY_METHODS.contains(method) {
            return Tri::Null;
        }
        if type_decls(typed, r, ctx).is_empty()
            && re!(r"^[A-Z]").is_match(&typed.ty)
            && !JS_BUILT_INS.contains(typed.ty.as_str())
            && !TS_PRIMITIVE_TYPES.contains(typed.ty.as_str())
            && !generic_arg_is_project_type(&typed.raw, r, ctx)
        {
            return Tri::Null;
        }
        let file = ts_imported_type_file(&typed.ty, r, ctx)
            .unwrap_or_else(|| typed.file.clone());
        match ts_known_type_call(&typed.ty, &file, method, r, r, ctx, 0.9) {
            Tri::Undefined => {}
            decided => return decided,
        }
        // Duplicate identity: same-named type declarations in several
        // files and none pinned by the written/imported file — a
        // name-only pick would be a guess, so decide nothing.
        let decl_files: Vec<String> = type_decls(typed, r, ctx)
            .iter()
            .map(|d| d.file_path.clone())
            .collect();
        let distinct: std::collections::HashSet<&String> = decl_files.iter().collect();
        if distinct.len() > 1
            && !decl_files.contains(&typed.file)
            && !decl_files.contains(&file)
            && !decl_files.contains(&r.file_path)
        {
            return Tri::Undefined;
        }
        // The type is not declared where the call can see it; a method
        // validated on the type name is still evidence, its absence is
        // not proof (the declaration may be outside the index).
        return match resolve_method_on_type(
            &typed.ty,
            method,
            r,
            ctx,
            (0.9, ResolvedBy::InstanceMethod),
            Some(&file),
            0,
        ) {
            Some(hit) => Tri::Value(hit),
            None => Tri::Undefined,
        };
    }
    Tri::Undefined
}

/// `inner().method` where the inner call's receiver is a typed value:
/// `m.make().run()`, `Maker.create().run()`, `list.get(0).run()`,
/// `h.alpha.make().run()`, bare `make().run()`.
pub fn match_receiver_call_chain(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if !(is_ts_family(r.language) || r.language == Language::Java) {
        return Tri::Undefined;
    }
    let Some(m) = re!(r"^(.+)\(\)\.([A-Za-z_$][\w$]*)$").captures(&r.reference_name) else {
        return Tri::Undefined;
    };
    let inner = m.text(1).unwrap_or("");
    let method = m.text(2).unwrap_or("");
    if inner.starts_with("new ") {
        return Tri::Undefined;
    }
    let (receiver_expr, inner_method) = match inner.rfind('.') {
        Some(dot) => (&inner[..dot], &inner[dot + 1..]),
        None => ("", inner),
    };
    if !re!(r"^[A-Za-z_$][\w$]*$").is_match(inner_method) {
        return Tri::Undefined;
    }
    let Some(typed) = call_result_type(receiver_expr, inner_method, r, ctx) else {
        return Tri::Undefined;
    };
    resolve_on_typed(&typed, method, r, ctx)
}

/// A property/getter chain call: `h.alpha.run()`, `this.h.alpha.run()`,
/// `list[].run()` (element), `h.items[].run()`.
pub fn match_property_chain_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if !(is_ts_family(r.language) || r.language == Language::Java) {
        return Tri::Undefined;
    }
    // A TS chain rooted at `this` collapses to the bare method name at
    // extraction (`this.h.alpha.run()` → `run`); the written links are
    // read back from the call site. One link (`this.field.run()`) keeps
    // the dedicated this-field reader with its injection handling.
    if is_ts_family(r.language) && re!(r"^[A-Za-z_$][\w$]*$").is_match(&r.reference_name) {
        let Some(written) = bare_call_receiver(r, ctx) else {
            return Tri::Undefined;
        };
        if written.links.len() < 2 || !written.receiver.contains("this") {
            return Tri::Undefined;
        }
        let expr = format!("this.{}", written.links.join("."));
        let Some(typed) = expr_type(&expr, r, ctx) else {
            return Tri::Undefined;
        };
        return resolve_on_typed(&typed, &r.reference_name.clone(), r, ctx);
    }
    let Some(m) = re!(r"^([\w$.\[\]#]+)\.([A-Za-z_$][\w$]*)$").captures(&r.reference_name) else {
        return Tri::Undefined;
    };
    let receiver_expr = m.text(1).unwrap_or("");
    let method = m.text(2).unwrap_or("");
    if !receiver_expr.contains('.') && !receiver_expr.contains("[]") {
        return Tri::Undefined;
    }
    // Java: a chain headed by a type (`Consts.HELPER.go()`) is a static
    // field receiver, whose reader knows subtype initializers and
    // anonymous classes; do not preempt it.
    if r.language == Language::Java {
        let head = receiver_expr.split('.').next().unwrap_or("");
        if re!(r"^[A-Z]").is_match(head) {
            return Tri::Undefined;
        }
    }
    let Some(typed) = expr_type(receiver_expr, r, ctx) else {
        return Tri::Undefined;
    };
    resolve_on_typed(&typed, method, r, ctx)
}

/// A cast receiver: Java `((Alpha) o).run()`, TS `(x as Alpha).run()`
/// (the extractor keeps only `x.run`, so the cast is read from the
/// call's own line).
pub fn match_cast_receiver_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if r.language == Language::Java {
        let Some(m) = re!(r"^\(\(\s*([A-Za-z_$][\w$.]*)\s*\)\s*[A-Za-z_$][\w$]*\)\.([A-Za-z_$][\w$]*)$")
            .captures(&r.reference_name)
        else {
            return Tri::Undefined;
        };
        let Some(typed) = Typed::new(m.text(1).unwrap_or(""), &r.file_path) else {
            return Tri::Undefined;
        };
        return resolve_on_typed(&typed, m.text(2).unwrap_or(""), r, ctx);
    }
    if is_ts_family(r.language) {
        let Some(m) = re!(r"^([A-Za-z_$][\w$]*)\.([A-Za-z_$][\w$]*)$").captures(&r.reference_name)
        else {
            return Tri::Undefined;
        };
        let (var, method) = (m.text(1).unwrap_or(""), m.text(2).unwrap_or(""));
        let lines = lines_of(ctx, &r.file_path);
        let Some(line) = lines.get((r.line as usize).saturating_sub(1)) else {
            return Tri::Undefined;
        };
        let cast = Re::cached(
            &format!(
                r"\(\s*{}\s+as\s+([A-Za-z_$][\w$.]*(?:\s*<[^;=(){{}}]*>)?(?:\s*\[\s*\])?)\s*\)\s*\??\.\s*{}\b",
                escape_regex(var),
                escape_regex(method)
            ),
            "",
        );
        // Several casts may share the line; the one at this call's
        // column is the receiver's, not the first on the line.
        let mut chosen: Option<String> = None;
        for caps in cast.captures_iter(line) {
            let start = caps.get(0).map(|m| m.start()).unwrap_or(0);
            if (start as u32) <= r.column.saturating_add(2) || chosen.is_none() {
                chosen = caps.text(1).map(|t| t.to_string());
            }
        }
        let Some(cast_ty) = chosen else {
            return Tri::Undefined;
        };
        let Some(typed) = Typed::new(&cast_ty, &r.file_path) else {
            return Tri::Undefined;
        };
        return resolve_on_typed(&typed, method, r, ctx);
    }
    Tri::Undefined
}

/// A Java element receiver `list[0].run()`: the element type of the
/// receiver's declared container/array type.
pub fn match_java_element_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if r.language != Language::Java {
        return Tri::Undefined;
    }
    let Some(m) = re!(r"^([A-Za-z_$][\w$]*)\[[^\]]*\]\.([A-Za-z_$][\w$]*)$")
        .captures(&r.reference_name)
    else {
        return Tri::Undefined;
    };
    let Some(receiver) = variable_type(m.text(1).unwrap_or(""), r, ctx) else {
        return Tri::Undefined;
    };
    let Some(typed) = element_typed(&receiver) else {
        return Tri::Undefined;
    };
    resolve_on_typed(&typed, m.text(2).unwrap_or(""), r, ctx)
}

thread_local! {
    /// Locals whose propagated type is being read on this thread. A
    /// self-referential assignment (`source = source.toJSON()`) or a
    /// mutual cycle (`a = b.make(); b = a.make()`) re-enters the same
    /// local through `call_result_type` → `expr_type` → `variable_type`;
    /// the re-entry yields no type instead of recursing forever.
    static PROPAGATING: std::cell::RefCell<Vec<(String, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

struct PropagatingGuard;

impl Drop for PropagatingGuard {
    fn drop(&mut self) {
        PROPAGATING.with(|stack| {
            stack.borrow_mut().pop();
        });
    }
}

/// Whether a call's result is proven outside the project (library/DOM).
/// @param recv: receiver expression; @param inner: called name; @param line: binding line; @param r: reference; @param ctx: graph context.
fn outside_call(recv: &str, inner: &str, line: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if let Some(m) = re!(r"\.(?:get|resolve|scope)\s*\(\s*([A-Z][\w$]*)").captures(line) {
        if m.text(1).is_some_and(|name| declared_project_type(name, r, ctx)) {
            return false;
        }
    }
    if recv.is_empty() {
        return is_out_of_repo_binding(inner, r, ctx);
    }
    let head = recv.split('.').next().unwrap_or("");
    if head == "document" && !is_locally_bound_js_name(head, &r.file_path, ctx) {
        return true;
    }
    let mappings = ctx.get_import_mappings(&r.file_path, r.language);
    if let Some(binding) = mappings.iter().find(|m| m.local_name == head) {
        if (binding.is_namespace
            || ctx.is_out_of_repo_import(&binding.source, &r.file_path, r.language))
            && !is_locally_bound_js_name(head, &r.file_path, ctx)
        {
            return true;
        }
    }
    if !recv.contains('.') {
        if matches!(ts_local_propagated_type(recv, r, ctx), Tri::Null) {
            return true;
        }
        if let Some(typed) = variable_type(recv, r, ctx) {
            let typed = expand_alias(&typed, r, ctx);
            return type_decls(&typed, r, ctx).is_empty()
                && re!(r"^[A-Z]").is_match(&typed.ty)
                && !JS_BUILT_INS.contains(typed.ty.as_str())
                && !TS_PRIMITIVE_TYPES.contains(typed.ty.as_str())
                && !generic_arg_is_project_type(&typed.raw, r, ctx);
        }
    }
    false
}

/// Per context, the brace depths of the file brace_depths read last: references come file by file.
#[derive(Default)]
struct BraceDepths(RefCell<Option<(String, Rc<Vec<i32>>)>>);

/// The brace depth each line of a file starts at, counted from the file's start.
/// @param path: file path; @param lines: the file's lines; @param ctx: graph context.
fn brace_depths(path: &str, lines: &[String], ctx: &Ctx) -> Rc<Vec<i32>> {
    let memo = ctx.memo::<BraceDepths>();
    if let Some((_, depths)) = memo.0.borrow().as_ref().filter(|(read, _)| read == path) {
        return Rc::clone(depths);
    }
    let mut depths = Vec::with_capacity(lines.len() + 1);
    let mut depth = 0i32;
    depths.push(depth);
    for line in lines {
        depth += line.bytes().map(brace).sum::<i32>();
        depths.push(depth);
    }
    let depths = Rc::new(depths);
    *memo.0.borrow_mut() = Some((path.to_string(), Rc::clone(&depths)));
    depths
}

/// The patterns that say in one line what a name is set to or bound by.
struct Bindings {
    /// `a = m.make(`: whether it is awaited, the receiver and the function called.
    from_call: Arc<Re>,
    /// Any other binding of the name (`a = other()`, `a = betaThing`, `a += x`): the nearest binding wins, so an untyped reassignment invalidates an older typed one.
    rebound: Arc<Re>,
    /// `for (const a of list)`, `for (const a of this.items)` and `for (const a of m.values())`.
    for_of: Arc<Re>,
    /// `list.map(a =>`, `list.forEach((a) =>` and `this.items.filter(a =>`.
    callback: Arc<Re>,
}

impl Bindings {
    /// @param name: the name.
    fn of(name: &str) -> Bindings {
        Bindings {
            from_call: named_re!(
                name,
                format!(
                    r"(?<![\w$.]){WORD}\b\s*=\s*(await\s+)?((?:[A-Za-z_$][\w$]*(?:\.[A-Za-z_$#][\w$]*)*\.)?)([A-Za-z_$][\w$]*)\s*(?:<[^;=(){{}}]*>)?\s*\("
                )
            ),
            rebound: JS_REBOUND.with(name),
            for_of: named_re!(
                name,
                format!(
                    r"\bfor\s*\(\s*(?:const|let|var)\s+{WORD}\b[^)]*?\bof\s+([A-Za-z_$][\w$]*(?:\.[A-Za-z_$#][\w$]*)*)(\s*\(\s*\))?"
                )
            ),
            callback: named_re!(
                name,
                format!(
                    r"([A-Za-z_$][\w$]*(?:\.[A-Za-z_$#][\w$]*)*)\s*\.\s*(?:map|forEach|filter|find|findIndex|some|every|flatMap)\s*\(\s*\(?\s*{WORD}\b"
                )
            ),
        }
    }

    /// Whether a line binds the name. @param line: the line.
    fn is_in(&self, line: &str) -> bool {
        self.rebound.is_match(line) || self.callback.is_match(line) || self.for_of.is_match(line) || self.from_call.is_match(line)
    }
}

/// A file, and the lines that bind each name asked about in it.
type FileBindings = (String, HashMap<String, Rc<Vec<usize>>>);

/// Per context, the lines that bind each name asked about in the file asked about last: references come file by file, and most of a file's calls go to a few names.
#[derive(Default)]
struct BindingLines(RefCell<Option<FileBindings>>);

/// The lines of a file that bind a name, in order. @param name: the name; @param bindings: its patterns; @param path: the file; @param lines: the file's lines; @param ctx: graph context.
fn binding_lines(name: &str, bindings: &Bindings, path: &str, lines: &[String], ctx: &Ctx) -> Rc<Vec<usize>> {
    let memo = ctx.memo::<BindingLines>();
    if let Some(known) = memo.0.borrow().as_ref().filter(|(read, _)| read == path).and_then(|(_, names)| names.get(name)) {
        return Rc::clone(known);
    }
    // @param line: a line of the file.
    let binds = |line: &String| {
        let trimmed = line.trim_start();
        let is_comment = trimmed.starts_with("//") || trimmed.starts_with('*');
        line.len() <= 10_000 && line.contains(name) && !is_comment && bindings.is_in(line)
    };
    let found: Rc<Vec<usize>> = Rc::new((0..lines.len()).filter(|&at| binds(&lines[at])).collect());
    let mut slot = memo.0.borrow_mut();
    if slot.as_ref().is_none_or(|(read, _)| read != path) {
        *slot = Some((path.to_string(), HashMap::new()));
    }
    if let Some((_, names)) = slot.as_mut() {
        names.insert(name.to_string(), Rc::clone(&found));
    }
    found
}

/// Lines longer than this are generated: what is asked of one at every call in it is read once.
const LONG_LINE: usize = 1_000;

/// A line of a file, and by byte offset how much deeper the text behind each brace is than the line's start.
type BracedLine = (String, usize, Vec<(usize, i32)>);

/// Per context, the braces of the long line asked about last.
#[derive(Default)]
struct LineBraces(RefCell<Option<BracedLine>>);

/// How much deeper in braces a place in a line is than the line's start. @param path: file path; @param at: the line's index; @param line: the line; @param pos: a byte offset on a character boundary; @param ctx: graph context.
fn depth_in_line(path: &str, at: usize, line: &str, pos: usize, ctx: &Ctx) -> i32 {
    if line.len() <= LONG_LINE {
        return line[..pos].bytes().map(brace).sum();
    }
    let memo = ctx.memo::<LineBraces>();
    let mut slot = memo.0.borrow_mut();
    if slot.as_ref().is_none_or(|(file, read, _)| *read != at || file != path) {
        let mut depth = 0;
        let braces = line.bytes().enumerate().filter(|(_, b)| brace(*b) != 0).map(|(i, b)| {
            depth += brace(b);
            (i, depth)
        });
        *slot = Some((path.to_string(), at, braces.collect()));
    }
    slot.as_ref().and_then(|(_, _, braces)| braces[..braces.partition_point(|(i, _)| *i < pos)].last()).map_or(0, |(_, depth)| *depth)
}

/// What a byte adds to the depth in braces. @param byte: the byte.
fn brace(byte: u8) -> i32 {
    i32::from(byte == b'{') - i32::from(byte == b'}')
}

/// The type of a TS/JS local set from a call result (`const a = m.make()`), a for-of element (`for (const a of list)`) or an array-callback element (`list.map(a => a.run())`), read from the nearest declaration above the call in its scope; proven outside values abstain.
/// @param name: local name; @param r: reference; @param ctx: graph context.
fn ts_local_propagated_type(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Tri<Typed> {
    let key = (r.file_path.clone(), name.to_string());
    let entered = PROPAGATING.with(|stack| {
        let mut stack = stack.borrow_mut();
        if stack.contains(&key) || stack.len() >= 8 {
            false
        } else {
            stack.push(key);
            true
        }
    });
    if !entered {
        return Tri::Undefined;
    }
    let _guard = PropagatingGuard;
    let lines = lines_of(ctx, &r.file_path);
    if lines.is_empty() {
        return Tri::Undefined;
    }
    let call_idx = (r.line as usize).saturating_sub(1).min(lines.len() - 1);
    // A local's declaration sits near its use; cap the scan so a long
    // function with many untyped receivers stays cheap.
    let start_idx = ((enclosing_scope_start_line(r, ctx) as usize).saturating_sub(1))
        .max(call_idx.saturating_sub(160));
    // Brace depth at each scanned line (naive: strings/comments can
    // skew it, so it only ever rejects a declaration, never invents
    // one). A declaration deeper than the call sits in a block the
    // call is outside of: its binding does not reach the call.
    let depths = brace_depths(&r.file_path, &lines, ctx);
    let start_depth = depths[start_idx];
    // @param idx: a line of the file. @param pos: a byte offset in that line; a same-line block (`if (a) { const a = m.make(); }`) is deeper than the call after it.
    let depth_at_pos = |idx: usize, pos: usize| -> i32 {
        let line = &lines[idx];
        // The recorded column may count characters, not bytes; never
        // slice inside a multi-byte character.
        let mut pos = pos.min(line.len());
        while pos > 0 && !line.is_char_boundary(pos) {
            pos -= 1;
        }
        depths[idx] - start_depth + depth_in_line(&r.file_path, idx, line, pos, ctx)
    };
    let call_depth = depth_at_pos(call_idx, r.column as usize);
    let bindings = Bindings::of(name);
    let bound = binding_lines(name, &bindings, &r.file_path, &lines, ctx);
    for &idx in bound.iter().rev().filter(|&&idx| idx <= call_idx).take_while(|&&idx| idx >= start_idx) {
        let line = &lines[idx];
        let decl_depth = depths[idx] - start_depth;
        let body_reaches = idx == call_idx || decl_depth < call_depth;
        if let Some(m) = bindings.for_of.captures(line) {
            if body_reaches {
                let iterable = m.text(1).unwrap_or("");
                if m.text(2).is_some() {
                    let (recv, inner) = match iterable.rfind('.') {
                        Some(dot) => (&iterable[..dot], &iterable[dot + 1..]),
                        None => ("", iterable),
                    };
                    if let Some(t) = call_result_type(recv, inner, r, ctx) {
                        return Tri::Value(element_typed(&t).unwrap_or(t));
                    }
                } else if let Some(t) = expr_type(iterable, r, ctx) {
                    if let Some(elem) = element_typed(&t) {
                        return Tri::Value(elem);
                    }
                }
            }
        }
        if let Some(m) = bindings.callback.captures(line) {
            if body_reaches {
                if let Some(t) = expr_type(m.text(1).unwrap_or(""), r, ctx) {
                    if let Some(elem) = element_typed(&t) {
                        return Tri::Value(elem);
                    }
                }
            }
        }
        if let Some(m) = bindings.from_call.captures(line) {
            let match_depth = depth_at_pos(idx, m.get(0).map(|g| g.start()).unwrap_or(0));
            if match_depth <= call_depth {
                let awaited = m.text(1).is_some();
                let recv = m.text(2).unwrap_or("").trim_end_matches('.');
                let inner = m.text(3).unwrap_or("");
                if inner != "new" {
                    if let Some(t) = call_result_type(recv, inner, r, ctx) {
                        if awaited {
                            if let Some(elem) = promise_element(&t) {
                                return Tri::Value(elem);
                            }
                        }
                        return Tri::Value(t);
                    }
                }
                let binding_before_call = idx != call_idx
                    || m.get(0).map(|g| g.start()).unwrap_or(usize::MAX)
                        < r.column as usize;
                if binding_before_call {
                    if outside_call(recv, inner, line, r, ctx) {
                        return Tri::Null;
                    }
                    return Tri::Undefined;
                }
            }
        } else if decl_depth <= call_depth && idx != call_idx && bindings.rebound.is_match(line) {
            if let Some(m) = named_re!(name, format!(r"(?<![\w$.]){WORD}\b\s*=\s*([A-Za-z_$][\w$]*)\s*\.?\s*$")).captures(line.trim()) {
                let head = m.text(1).unwrap_or("");
                if outside_call(head, "", line, r, ctx) {
                    return Tri::Null;
                }
            }
            return Tri::Undefined;
        }
    }
    Tri::Undefined
}

/// `Promise<Alpha>` → `Alpha`, for an awaited local only.
fn promise_element(typed: &Typed) -> Option<Typed> {
    if normalize_inferred_type_name(&typed.raw).as_deref() != Some("Promise") {
        return None;
    }
    let elem = generic_args(&typed.raw).into_iter().next()?;
    Typed::new(&elem, &typed.file)
}

/// End index just past the bracket matching the one at `start`.
/// @param text: source text; @param start: opening bracket index.
fn bracket_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let open = *bytes.get(start)? as char;
    let close = match open {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '<' => '>',
        _ => return None,
    };
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (i, c) in text[start..].char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            _ if c == open => depth += 1,
            _ if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + i + c.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

/// Split on any of `seps` at bracket depth zero, `=>` never a bracket.
/// @param text: source text; @param seps: separator characters.
fn split_declared(text: &str, seps: &[char]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (k, &(i, c)) in chars.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '>' => {
                if !(k > 0 && chars[k - 1].1 == '=') {
                    depth -= 1;
                }
            }
            _ if depth == 0 && seps.contains(&c) => {
                parts.push(text[start..i].to_string());
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(text[start..].to_string());
    parts
}

/// Index of `want` at bracket depth zero, or none.
/// @param text: source text; @param want: character sought.
fn top_level_at(text: &str, want: char) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (k, &(i, c)) in chars.iter().enumerate() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' | '`' => quote = Some(c),
            '(' | '[' | '{' | '<' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            '>' => {
                if !(k > 0 && chars[k - 1].1 == '=') {
                    depth -= 1;
                }
            }
            _ if depth == 0 && c == want => {
                if want == '=' {
                    let prev = if k > 0 { chars[k - 1].1 } else { ' ' };
                    let next = chars.get(k + 1).map(|&(_, c)| c).unwrap_or(' ');
                    if prev == '=' || prev == '!' || prev == '<' || prev == '>'
                        || next == '=' || next == '>'
                    {
                        continue;
                    }
                }
                return Some(i);
            }
            _ => {}
        }
    }
    None
}

/// The identifier at the start of `text`, and the rest after it.
/// @param text: source text.
fn leading_ident(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        .unwrap_or(text.len());
    if end == 0 || text[..end].chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((&text[..end], &text[end..]))
}

/// Type-parameter names in a `<...>` list body.
/// @param text: list body without the angle brackets.
fn type_param_names(text: &str) -> Vec<String> {
    split_declared(text, &[','])
        .iter()
        .filter_map(|part| {
            let mut rest = part.trim();
            for kw in ["const ", "in ", "out "] {
                if let Some(r) = rest.strip_prefix(kw) {
                    rest = r.trim_start();
                }
            }
            leading_ident(rest).map(|(name, _)| name.to_string())
        })
        .collect()
}

/// Parameters of a function type, its file, and its type parameters.
/// @param text: declared type; @param file: file it is written in; @param r: reference; @param ctx: graph context; @param depth: alias hops.
fn function_type_params(
    text: &str,
    file: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    depth: u32,
) -> Option<(Vec<String>, String, Vec<String>)> {
    if depth > 3 {
        return None;
    }
    let mut text = text.trim().trim_end_matches(';').trim();
    let union: Vec<String> = split_declared(text, &['|'])
        .into_iter()
        .map(|p| p.trim().to_string())
        .filter(|p| !matches!(p.as_str(), "null" | "undefined" | "void" | ""))
        .collect();
    if union.len() != 1 {
        return None;
    }
    let owned = union.into_iter().next().unwrap();
    text = &owned;
    if split_declared(text, &['&']).len() > 1 {
        return None;
    }
    if let Some(rest) = text.strip_prefix('<') {
        let end = bracket_end(text, 0)?;
        let names = type_param_names(&text[1..end - 1]);
        let (params, file, mut inner) =
            function_type_params(rest[end - 1..].trim_start(), file, r, ctx, depth)?;
        inner.extend(names);
        return Some((params, file, inner));
    }
    if text.starts_with('(') {
        let end = bracket_end(text, 0)?;
        let rest = text[end..].trim_start();
        if let Some(ret) = rest.strip_prefix("=>") {
            if ret.trim().is_empty() {
                return None;
            }
            let mut params = split_declared(&text[1..end - 1], &[',']);
            if params.len() == 1 && params[0].trim().is_empty() {
                params.clear();
            }
            if params
                .first()
                .is_some_and(|p| leading_ident(p).is_some_and(|(n, _)| n == "this"))
            {
                params.remove(0);
            }
            return Some((params, file.to_string(), Vec::new()));
        }
        if rest.is_empty() {
            return function_type_params(&text[1..end - 1], file, r, ctx, depth);
        }
        return None;
    }
    let (alias, rest) = leading_ident(text)?;
    let rest = rest.trim();
    if !rest.is_empty() && !(rest.starts_with('<') && bracket_end(rest, 0) == Some(rest.len())) {
        return None;
    }
    let mut probe = r.clone();
    probe.file_path = file.to_string();
    let pinned = ts_imported_type_file(alias, &probe, ctx);
    let (mut alias_name, mut alias_file) = match import_alias_original(alias, &probe, ctx) {
        Some((original, imported)) => (original, imported),
        None => (alias.to_string(), pinned.unwrap_or_else(|| file.to_string())),
    };
    let mut decl = None;
    for _ in 0..4 {
        let candidates: Vec<NodeRef> = ctx
            .get_nodes_by_name(&alias_name)
            .iter()
            .filter(|n| {
                n.kind == NodeKind::TypeAlias
                    && same_language_family(n.language, r.language)
                    && n.file_path == alias_file
            })
            .cloned()
            .collect();
        if candidates.len() == 1 {
            decl = candidates.into_iter().next();
            break;
        }
        if candidates.len() > 1 {
            return None;
        }
        let lines = lines_of(ctx, &alias_file);
        let mut next = None;
        for line in lines.iter().take(400) {
            let Some(m) = re!(
                r#"^\s*export\s+(?:type\s+)?(\*|\{[^}]*\})\s+from\s+['"]([^'"]+)['"]"#
            )
            .captures(line)
            else {
                continue;
            };
            let list = m.text(1).unwrap_or("");
            let original = if list == "*" {
                Some(alias_name.clone())
            } else {
                list.trim_matches(|c| c == '{' || c == '}')
                    .split(',')
                    .filter_map(|item| {
                        let item = item.trim().strip_prefix("type ").map_or(item.trim(), |i| i.trim());
                        match item.split_once(" as ") {
                            Some((orig, exported)) if exported.trim() == alias_name => {
                                Some(orig.trim().to_string())
                            }
                            None if item == alias_name => Some(item.to_string()),
                            _ => None,
                        }
                    })
                    .next()
            };
            if let Some(original) = original {
                if let Some(resolved) =
                    ctx.resolve_module_file(m.text(2).unwrap_or(""), &alias_file, r.language)
                {
                    next = Some((original, resolved));
                    break;
                }
            }
        }
        let (original, resolved) = next?;
        alias_name = original;
        alias_file = resolved;
    }
    let decl = &decl?;
    let lines = lines_of(ctx, &decl.file_path);
    let from = (decl.start_line as usize).saturating_sub(1);
    let to = (decl.end_line as usize).min(lines.len());
    if from >= to || to - from > 80 {
        return None;
    }
    let joined = lines[from..to].join("\n");
    let head = Re::cached(
        &format!(r"\btype\s+{}\b", escape_regex(&alias_name)),
        "",
    )
    .find(&joined)?;
    let after = &joined[head.end()..];
    let eq = top_level_at(after, '=')?;
    let mut names = Vec::new();
    let generics = after[..eq].trim();
    if generics.starts_with('<') {
        let end = bracket_end(generics, 0)?;
        names = type_param_names(&generics[1..end - 1]);
    } else if !generics.is_empty() {
        return None;
    }
    let (params, file, mut inner) =
        function_type_params(&after[eq + 1..], &decl.file_path, r, ctx, depth + 1)?;
    inner.extend(names);
    Some((params, file, inner))
}

/// Whether a later binding shadows or reassigns the parameter.
/// @param name: parameter; @param lines: file lines; @param from: body line and column; @param call_idx: call line; @param r: reference.
fn declared_param_shadowed(
    name: &str,
    lines: &[String],
    from: (usize, usize),
    call_idx: usize,
    r: &UnresolvedRef,
) -> bool {
    let (from, from_col) = from;
    let reassign = JS_REBOUND.with(name);
    let declare = named_re!(name, format!(r"\b(?:const|let|var)\s+(?:{WORD}\b|\{{[^}}]*\b{WORD}\b|\[[^\]]*\b{WORD}\b)"));
    let nested = named_re!(
        name,
        format!(
            r"(?:\({JS_GAP}(?:\.\.\.{JS_GAP})?{WORD}\b[^)]*\)|\b{WORD}\b|[(,]{JS_GAP}(?:\.\.\.{JS_GAP})?{WORD}\b[^)]*\))\s*(?::[^=,(){{}}]*)?=>|\bcatch\s*\(\s*{WORD}\b|\bfor\s*\(\s*(?:const|let|var)\s+{WORD}\b"
        )
    );
    // @param idx: line index; @param upto: byte column.
    let depth_at = |idx: usize, upto: usize| -> i32 {
        let mut depth = 0i32;
        for (n, line) in lines[from..idx].iter().enumerate() {
            let text = if n == 0 {
                &line[from_col.min(line.len())..]
            } else {
                line
            };
            depth += text.matches('{').count() as i32 - text.matches('}').count() as i32;
        }
        let line = &lines[idx];
        let mut pos = upto.min(line.len());
        while pos > 0 && !line.is_char_boundary(pos) {
            pos -= 1;
        }
        depth + line[..pos].matches('{').count() as i32
            - line[..pos].matches('}').count() as i32
    };
    let call_depth = depth_at(call_idx, r.column as usize);
    for (idx, line) in lines.iter().enumerate().take(call_idx + 1).skip(from) {
        if line.len() > 10_000 || !line.contains(name) {
            continue;
        }
        let limit = if idx == call_idx {
            (r.column as usize).min(line.len())
        } else {
            line.len()
        };
        let mut end = limit;
        while end > 0 && !line.is_char_boundary(end) {
            end -= 1;
        }
        let begin = if idx == from { from_col.min(end) } else { 0 };
        let text = &line[begin..end];
        if reassign.is_match(text) || nested.is_match(text) {
            return true;
        }
        if let Some(m) = declare.find(text) {
            if depth_at(idx, begin + m.start()) <= call_depth {
                return true;
            }
        }
    }
    false
}

/// Type a declared function type gives one of its parameters.
/// @param name: receiver; @param r: reference; @param ctx: graph context.
fn declared_function_param_type(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Tri<Typed> {
    if !matches!(r.language, Language::TypeScript | Language::Tsx) {
        return Tri::Undefined;
    }
    let Some(caller) = ctx.node_by_id(&r.from_node_id) else {
        return Tri::Undefined;
    };
    if caller.kind != NodeKind::Function || caller.file_path != r.file_path {
        return Tri::Undefined;
    }
    let lines = lines_of(ctx, &r.file_path);
    if lines.is_empty() {
        return Tri::Undefined;
    }
    let start = (caller.start_line as usize).saturating_sub(1);
    let call_idx = (r.line as usize).saturating_sub(1).min(lines.len() - 1);
    if start > call_idx || call_idx - start > 600 {
        return Tri::Undefined;
    }
    let decl_start = start.saturating_sub(12);
    let decl_end = (start + 60).min(call_idx + 1);
    let joined = lines[decl_start..decl_end].join("\n");
    let head = named_re!(&caller.name, format!(r"\b(?:const|let|var)\s+{WORD}\b"));
    let mut chosen = None;
    for m in head.captures_iter(&joined) {
        let Some(m) = m.get(0) else { continue };
        if decl_start + joined[..m.start()].matches('\n').count() <= start {
            chosen = Some(m);
        }
    }
    let Some(head) = chosen else {
        return Tri::Undefined;
    };
    let after_name = &joined[head.end()..];
    let Some(eq) = top_level_at(after_name, '=') else {
        return Tri::Undefined;
    };
    let annotation = after_name[..eq].trim();
    let Some(declared) = annotation.strip_prefix(':') else {
        return Tri::Undefined;
    };
    let value = after_name[eq + 1..].trim_start();
    let value = value.strip_prefix("async ").map_or(value, |v| v.trim_start());
    let value = if let Some(rest) = value.strip_prefix("function") {
        let rest = rest.trim_start().strip_prefix('*').map_or(rest.trim_start(), |v| v.trim_start());
        match leading_ident(rest) {
            Some((_, tail)) => tail.trim_start(),
            None => rest,
        }
    } else {
        value
    };
    let (params_text, params_end) = if value.starts_with('(') {
        let Some(end) = bracket_end(value, 0) else {
            return Tri::Undefined;
        };
        let consumed = (joined.len() - value.len() + end).min(joined.len());
        let before = &joined[..consumed];
        let line = decl_start + before.matches('\n').count();
        let col = consumed - before.rfind('\n').map_or(0, |i| i + 1);
        (value[1..end - 1].to_string(), (line, col))
    } else {
        match leading_ident(value) {
            Some((ident, tail)) if tail.trim_start().starts_with("=>") => {
                let consumed = joined.len() - value.len() + ident.len();
                let before = &joined[..consumed.min(joined.len())];
                let line = decl_start + before.matches('\n').count();
                let col = consumed - before.rfind('\n').map_or(0, |i| i + 1);
                (ident.to_string(), (line, col))
            }
            _ => return Tri::Undefined,
        }
    };
    let mut binding: Option<(usize, Option<String>)> = None;
    for (index, param) in split_declared(&params_text, &[',']).iter().enumerate() {
        let param = param.trim();
        if param.is_empty() {
            continue;
        }
        if let Some(rest) = param.strip_prefix("...") {
            if rest.contains(name) {
                return Tri::Undefined;
            }
            continue;
        }
        if param.starts_with('{') {
            let Some(end) = bracket_end(param, 0) else {
                return Tri::Undefined;
            };
            if param[end..].trim_start().starts_with(':') {
                return Tri::Undefined;
            }
            for member in split_declared(&param[1..end - 1], &[',']) {
                let member = member.trim();
                if member.starts_with("...") {
                    if member.contains(name) {
                        return Tri::Undefined;
                    }
                    continue;
                }
                let Some((key, rest)) = leading_ident(member) else {
                    continue;
                };
                let rest = rest.trim_start();
                let local = if let Some(renamed) = rest.strip_prefix(':') {
                    match leading_ident(renamed) {
                        Some((local, _)) => local,
                        None => continue,
                    }
                } else {
                    key
                };
                if local == name {
                    binding = Some((index, Some(key.to_string())));
                }
            }
        } else if param.starts_with('[') {
            if param.contains(name) {
                return Tri::Undefined;
            }
        } else if let Some((ident, rest)) = leading_ident(param) {
            if ident == name {
                if rest.trim_start().starts_with(':') {
                    return Tri::Undefined;
                }
                binding = Some((index, None));
            }
        }
    }
    if params_end.0 + 2 < start {
        return Tri::Undefined;
    }
    let Some((index, property)) = binding else {
        return Tri::Undefined;
    };
    if declared_param_shadowed(name, &lines, params_end, call_idx, r) {
        return Tri::Undefined;
    }
    let Some((fn_params, fn_file, type_params)) =
        function_type_params(declared, &r.file_path, r, ctx, 0)
    else {
        return Tri::Undefined;
    };
    let Some(fn_param) = fn_params.get(index) else {
        return Tri::Undefined;
    };
    let fn_param = fn_param.trim();
    if fn_param.starts_with("...") {
        return Tri::Undefined;
    }
    let Some(colon) = top_level_at(fn_param, ':') else {
        return Tri::Undefined;
    };
    let mut type_text = fn_param[colon + 1..].trim().to_string();
    if let Some(key) = &property {
        let object = type_text.trim();
        if !object.starts_with('{') || bracket_end(object, 0) != Some(object.len()) {
            return Tri::Undefined;
        }
        let mut found = None;
        for member in split_declared(&object[1..object.len() - 1], &[';', ',']) {
            let member = member.trim().strip_prefix("readonly ").map_or(member.trim(), |m| m.trim_start());
            let Some((member_key, rest)) = leading_ident(member) else {
                continue;
            };
            if member_key != key {
                continue;
            }
            let rest = rest.trim_start().strip_prefix('?').map_or(rest.trim_start(), |m| m.trim_start());
            let Some(prop) = rest.strip_prefix(':') else {
                return Tri::Undefined;
            };
            found = Some(prop.trim().to_string());
        }
        let Some(prop) = found else {
            return Tri::Undefined;
        };
        type_text = prop;
    }
    let cleaned = match clean_type_text(&type_text) {
        Some(c) => c,
        None => return Tri::Undefined,
    };
    if type_params.iter().any(|tp| {
        Re::cached(&format!(r"\b{}\b", escape_regex(tp)), "").is_match(&cleaned)
    }) {
        return Tri::Undefined;
    }
    let Some((head, tail)) = leading_ident(&cleaned) else {
        return Tri::Undefined;
    };
    if tail.trim_start().starts_with('.') {
        return Tri::Undefined;
    }
    let mut probe = r.clone();
    probe.file_path = fn_file.clone();
    if let Some((original, file)) = import_alias_original(head, &probe, ctx) {
        return match Typed::new(&format!("{original}{tail}"), &file) {
            Some(t) => Tri::Value(t),
            None => Tri::Undefined,
        };
    }
    let file = ts_imported_type_file(head, &probe, ctx).unwrap_or(fn_file);
    match Typed::new(&cleaned, &file) {
        Some(t) => Tri::Value(t),
        None => Tri::Undefined,
    }
}

/// Unit offset of a byte offset in blanked code. @param code: blanked code; @param byte: offset.
fn factory_unit_offset(code: &str, byte: usize) -> usize {
    code[..byte.min(code.len())].encode_utf16().count()
}

/// Byte offset of a unit offset in blanked code. @param code: blanked code; @param unit: offset.
fn factory_byte_offset(code: &str, unit: usize) -> usize {
    let mut seen = 0usize;
    for (byte, c) in code.char_indices() {
        if seen >= unit {
            return byte;
        }
        seen += c.len_utf16();
    }
    code.len()
}

/// The original source between two unit offsets, where blanked code hid a specifier.
/// @param source: original source; @param from: start unit; @param to: end unit.
fn factory_original_slice(source: &str, from: usize, to: usize) -> String {
    let units: Vec<u16> = source.encode_utf16().collect();
    let (a, b) = (from.min(units.len()), to.min(units.len()));
    if a >= b {
        String::new()
    } else {
        String::from_utf16_lossy(&units[a..b])
    }
}

/// Matching close bracket for the open bracket at `open`, on blanked code.
/// @param code: blanked code; @param open: open byte offset; @param open_c: open bracket; @param close_c: close bracket.
fn factory_matching_close(code: &str, open: usize, open_c: char, close_c: char) -> Option<usize> {
    let mut depth = 0i32;
    for (at, c) in code[open..].char_indices() {
        if c == open_c {
            depth += 1;
        } else if c == close_c {
            depth -= 1;
            if depth == 0 {
                return Some(open + at);
            }
        }
    }
    None
}

/// Brace depth just before `at` in blanked code. @param code: blanked code; @param at: byte offset.
fn factory_brace_depth(code: &str, at: usize) -> i32 {
    code[..at.min(code.len())].chars().fold(0i32, |depth, c| match c {
        '{' => depth + 1,
        '}' => depth - 1,
        _ => depth,
    })
}

/// End of the statement expression at `start`: semicolon, enclosing close brace, or ASI newline before a non-continuing token.
/// @param code: blanked code; @param start: byte offset; @param limit: byte offset limit.
fn factory_statement_end(code: &str, start: usize, limit: usize) -> usize {
    let limit = limit.min(code.len());
    let mut depth = 0i32;
    for (rel, c) in code[start..limit].char_indices() {
        let at = start + rel;
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' => depth -= 1,
            '}' => {
                if depth == 0 {
                    return at;
                }
                depth -= 1;
            }
            ';' if depth == 0 => return at,
            '\n' if depth == 0 => {
                let rest = code[at..limit].trim_start();
                let word: String =
                    rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$').collect();
                if word != "instanceof"
                    && word != "in"
                    && !rest.starts_with(['.', '(', '[', '?', ':', '+', '-', '*', '/', '%', '&', '|', '^', '<', '>', '=', '!', '`'])
                {
                    return at;
                }
            }
            _ => {}
        }
    }
    limit
}

/// The type an expression makes with `new`, when that is the whole expression.
/// @param expr: blanked expression text.
fn factory_exact_new_type(expr: &str) -> Option<String> {
    let mut text = expr.trim();
    while text.starts_with('(') {
        let close = factory_matching_close(text, 0, '(', ')')?;
        if text[close + 1..].trim().is_empty() {
            text = text[1..close].trim();
        } else {
            break;
        }
    }
    let made = re!(r"^new\s+([A-Za-z_$][\w$.]*)\s*(\()?").captures(text)?;
    let ty = made.text(1)?.to_string();
    let whole = made.get(0)?;
    if made.text(2).is_some() {
        let open = whole.end() - 1;
        let close = factory_matching_close(text, open, '(', ')')?;
        if !text[close + 1..].trim().is_empty() {
            return None;
        }
    } else if !text[whole.end()..].trim().is_empty() {
        return None;
    }
    Some(ty)
}

/// Type from a factory body: every factory return must be a top-level, unconditional `return new T()` for one `T`; any other factory return abstains.
/// @param code: blanked code; @param body_open: body brace byte; @param body_close: close byte; @param nested: nested spans; @param module: module file.
fn factory_body_type(code: &str, body_open: usize, body_close: usize, nested: &[(usize, usize)], module: &str) -> Tri<Typed> {
    let mut made: Option<String> = None;
    for m in re!(r"\breturn\b", "g").captures_iter(&code[body_open..body_close]) {
        let at = body_open + m.get(0).map_or(0, |g| g.start());
        if nested.iter().any(|(from, to)| at > body_open && *from > body_open && *to <= body_close + 2 && at >= *from && at < *to) {
            continue;
        }
        if factory_brace_depth(&code[body_open..], at - body_open) != 1 {
            return Tri::Null;
        }
        let before = code[body_open..at].trim_end();
        if !before.ends_with(['{', ';', '}']) {
            return Tri::Null;
        }
        let after = at + "return".len();
        let rest = &code[after..body_close];
        let gap: String = rest.chars().take_while(|c| c.is_whitespace()).collect();
        if gap.contains('\n') || rest.trim_start().starts_with([';', '}']) {
            return Tri::Null;
        }
        let end = factory_statement_end(code, after, body_close);
        let Some(ty) = factory_exact_new_type(&code[after..end]) else {
            return Tri::Null;
        };
        if made.as_deref().is_some_and(|known| known != ty) {
            return Tri::Null;
        }
        made = Some(ty);
    }
    match made.and_then(|ty| Typed::new(&ty, module)) {
        Some(typed) => Tri::Value(typed),
        None => Tri::Null,
    }
}

/// Nested callable spans of a module in blanked-code bytes.
/// @param code: blanked module code; @param nodes: module nodes.
fn factory_nested_spans(code: &str, nodes: &[NodeRef]) -> Vec<(usize, usize)> {
    let mut line_starts = vec![0usize];
    let mut unit = 0usize;
    for c in code.chars() {
        unit += c.len_utf16();
        if c == '\n' {
            line_starts.push(unit);
        }
    }
    nodes
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method))
        .map(|n| {
            let from = line_starts.get((n.start_line as usize).saturating_sub(1)).copied().unwrap_or(unit);
            let to = line_starts.get((n.end_line as usize).saturating_sub(1)).copied().unwrap_or(unit);
            (
                factory_byte_offset(code, from + n.start_column as usize),
                factory_byte_offset(code, to + n.end_column as usize),
            )
        })
        .collect()
}

/// Whether a named factory is assigned besides its declaration, or is async or a generator.
/// @param code: blanked module code; @param name: factory name.
fn factory_name_unstable(code: &str, name: &str) -> bool {
    let unstable = named_re!(
        name,
        format!(
            r"\basync\s+function\s*\*?\s*{WORD}\b|\bfunction\s*\*\s*{WORD}\b|\b(?:const|let|var)\s+{WORD}\s*(?::[^=;]*)?=\s*(?:async\b|function\s*\*)"
        )
    );
    if unstable.is_match(code) {
        return true;
    }
    js_name_reassigned_at(code, name).iter().any(|&at| {
        let before = code[..at].trim_end();
        !["const", "let", "var"].iter().any(|kw| {
            before.ends_with(kw)
                && before[..before.len() - kw.len()].chars().last().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
        })
    })
}

/// Whether the class binding a factory makes with `new T()` is shadowed in the factory span or assigned anywhere in the module, so `T` no longer names that class.
/// @param code: blanked module code; @param ty: made type; @param from: factory span start byte; @param to: factory span end byte.
fn factory_type_name_unstable(code: &str, ty: &str, from: usize, to: usize) -> bool {
    let name = ty.split('.').next().unwrap_or(ty);
    if !js_name_reassigned_at(code, name).is_empty() {
        return true;
    }
    let span = &code[from.min(code.len())..to.min(code.len())];
    let shadow = named_re!(
        name,
        format!(
            r"\b(?:const|let|var|class|function)\s+{NAME}(?![\w$])|\b(?:const|let|var)\s*[{{\[][^;=]*\b{NAME}(?![\w$])|\bcatch\s*\(\s*(?:{NAME}(?![\w$])|[{{\[][^;=]*\b{NAME}(?![\w$]))"
        )
    );
    if shadow.is_match(span) {
        return true;
    }
    let params = if let Some(arrow) = factory_top_level_arrow(span) {
        span[..arrow].rsplit('=').next().unwrap_or("").trim().trim_start_matches('(').trim_end_matches(')').to_string()
    } else if let Some(open) = span.find('(') {
        match factory_matching_close(span, open, '(', ')') {
            Some(close) => span[open + 1..close].to_string(),
            None => String::new(),
        }
    } else {
        String::new()
    };
    params.split(',').any(|param| {
        let bound = param.split([':', '=']).next().unwrap_or("");
        named_re!(name, format!(r"(?:(?<![\w$.])|\.\.\.{JS_GAP}){NAME}(?![\w$])")).is_match(bound)
    })
}

/// Type from a named factory: its declared return, or its body's consistent top-level `return new T()`.
/// @param name: factory name; @param module: module file; @param code: blanked code; @param nodes: module nodes.
fn named_factory_type(name: &str, module: &str, code: &str, nodes: &[NodeRef]) -> Tri<Typed> {
    if factory_name_unstable(code, name) {
        return Tri::Null;
    }
    let fns: Vec<&NodeRef> = nodes.iter().filter(|n| n.kind == NodeKind::Function && n.name == name).collect();
    if fns.len() != 1 {
        return Tri::Null;
    }
    let factory = fns[0];
    let declared = factory.return_type.clone().filter(|t| !t.is_empty()).or_else(|| {
        factory
            .signature
            .as_deref()
            .and_then(|sig| sig.rfind("):").map(|at| sig[at + 2..].trim().to_string()))
            .filter(|t| !t.is_empty())
    });
    if let Some(text) = declared {
        if let Some(typed) = Typed::new(&text, module) {
            if re!(r"^[A-Z]").is_match(&typed.ty) {
                return Tri::Value(typed);
            }
        }
        return Tri::Null;
    }
    let nested = factory_nested_spans(code, nodes);
    let mut line_starts = vec![0usize];
    let mut unit = 0usize;
    for c in code.chars() {
        unit += c.len_utf16();
        if c == '\n' {
            line_starts.push(unit);
        }
    }
    let start_unit = line_starts.get((factory.start_line as usize).saturating_sub(1)).copied().unwrap_or(unit)
        + factory.start_column as usize;
    let end_unit =
        line_starts.get((factory.end_line as usize).saturating_sub(1)).copied().unwrap_or(unit) + factory.end_column as usize;
    let (from, to) = (factory_byte_offset(code, start_unit), factory_byte_offset(code, end_unit));
    match factory_span_type(code, from, to, &nested, module) {
        Tri::Value(typed) if factory_type_name_unstable(code, &typed.ty, from, to) => Tri::Null,
        other => other,
    }
}

/// Type from a factory span: an arrow body, or a function body brace and its returns.
/// @param code: blanked code; @param from: span start byte; @param to: span end byte; @param nested: nested spans; @param module: module file.
fn factory_span_type(code: &str, from: usize, to: usize, nested: &[(usize, usize)], module: &str) -> Tri<Typed> {
    let text = &code[from..to.min(code.len())];
    if let Some(arrow) = factory_top_level_arrow(text) {
        let head = text[..arrow].trim();
        if !head.contains("function") {
            if head.starts_with("async") && head != "async" {
                return Tri::Null;
            }
            let body_at = from + arrow + 2;
            let body = code[body_at..to.min(code.len())].trim_start();
            let body_start = to.min(code.len()) - body.len();
            if body.starts_with('{') {
                if let Some(close) = factory_matching_close(code, body_start, '{', '}') {
                    if code[close + 1..to.min(code.len())].trim().trim_end_matches(';').trim().is_empty() {
                        return factory_body_type(code, body_start, close, nested, module);
                    }
                }
                return Tri::Null;
            }
            return match factory_exact_new_type(body.trim_end_matches(';')) {
                Some(ty) => match Typed::new(&ty, module) {
                    Some(typed) => Tri::Value(typed),
                    None => Tri::Null,
                },
                None => Tri::Null,
            };
        }
    }
    let mut depth = 0i32;
    for (rel, c) in text.char_indices() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            '{' if depth == 0 => {
                let open = from + rel;
                return match factory_matching_close(code, open, '{', '}') {
                    Some(close) => factory_body_type(code, open, close, nested, module),
                    None => Tri::Null,
                };
            }
            ';' if depth == 0 => return Tri::Null,
            _ => {}
        }
    }
    Tri::Null
}

/// Byte offset of a top-level `=>` in a factory span, if any. @param text: blanked span text.
fn factory_top_level_arrow(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0i32;
    let mut at = 0usize;
    while at < bytes.len() {
        match bytes[at] {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' if depth == 0 && bytes.get(at + 1) == Some(&b'>') => return Some(at),
            _ => {}
        }
        at += 1;
    }
    None
}

/// Type from an exported factory expression: a name, a function expression, or an arrow; anything else abstains.
/// @param code: blanked code; @param from: expression start byte; @param to: end byte; @param module: module file; @param nodes: module nodes.
fn factory_expr_type(code: &str, from: usize, to: usize, module: &str, nodes: &[NodeRef]) -> Tri<Typed> {
    let raw = &code[from..to.min(code.len())];
    let text = raw.trim();
    let start = from + (raw.len() - raw.trim_start().len());
    let end = start + text.len();
    if text.starts_with('(') {
        if let Some(close) = factory_matching_close(code, start, '(', ')') {
            if code[close + 1..end].trim().is_empty() {
                return factory_expr_type(code, start + 1, close, module, nodes);
            }
        }
    }
    if re!(r"^[A-Za-z_$][\w$]*$").is_match(text) {
        return named_factory_type(text, module, code, nodes);
    }
    if re!(r"^(?:async\s+)?function\b").is_match(text) {
        if text.starts_with("async") || re!(r"^function\s*\*").is_match(text) {
            return Tri::Null;
        }
        let nested = factory_nested_spans(code, nodes);
        return match factory_span_type(code, start, end, &nested, module) {
            Tri::Value(typed) if factory_type_name_unstable(code, &typed.ty, start, end) => Tri::Null,
            other => other,
        };
    }
    if factory_top_level_arrow(text).is_some() {
        let nested = factory_nested_spans(code, nodes);
        return match factory_span_type(code, start, end, &nested, module) {
            Tri::Value(typed) if factory_type_name_unstable(code, &typed.ty, start, end) => Tri::Null,
            other => other,
        };
    }
    Tri::Null
}

/// Type of a module's default export call result: exactly one top-level default export, or a direct relative re-export followed at most four hops.
/// @param module: module file; @param r: reference; @param ctx: context; @param depth: hop count; @param visited: modules followed.
fn module_factory_type(module: &str, r: &UnresolvedRef, ctx: &Ctx, depth: usize, visited: &mut Vec<String>) -> Tri<Typed> {
    if depth > 4 || visited.iter().any(|seen| seen == module) {
        return Tri::Null;
    }
    visited.push(module.to_string());
    let Some(source) = ctx.read_file(module) else {
        return Tri::Null;
    };
    let units = blanked_code_units(&source, Some("javascript"));
    let code = String::from_utf16_lossy(&units);
    let nodes = ctx.get_nodes_in_file(module);
    let mut exports: Vec<(usize, usize, bool)> = Vec::new();
    for (pattern, is_default) in [
        (Re::cached(&format!(r"(?<![\w$.])module{JS_GAP}\.{JS_GAP}exports{JS_GAP}=(?![=>])"), "g"), false),
        (Re::cached(r"(?<![\w$.])export\s+default\b", "g"), true),
    ] {
        for m in pattern.captures_iter(&code) {
            let whole = m.get(0).unwrap();
            if factory_brace_depth(&code, whole.start()) != 0 {
                return Tri::Null;
            }
            if !is_default {
                let before = code[..whole.start()].trim_end();
                let conditional_head =
                    re!(r"\b(?:if|for|while|with)\s*\([^()]*\)$|\b(?:else|do)$").is_match(before);
                let statement_start = before.is_empty()
                    || before.ends_with([';', '}', '\'', '"', ')', ']', '`'])
                    || before.chars().last().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
                if conditional_head || !statement_start {
                    return Tri::Null;
                }
            }
            exports.push((whole.start(), whole.end(), is_default));
        }
    }
    let re_export = re!(r#"(?<![\w$.])export\s*\{\s*default(?:\s+as\s+default)?\s*\}\s*from\s*['"][^'"]*['"]"#, "g");
    let mut re_exports: Vec<(usize, usize)> = Vec::new();
    for m in re_export.captures_iter(&code) {
        let whole = m.get(0).unwrap();
        re_exports.push((whole.start(), whole.end()));
    }
    if exports.len() + re_exports.len() != 1 {
        return Tri::Null;
    }
    if let Some((from, to)) = re_exports.first() {
        let original = factory_original_slice(&source, factory_unit_offset(&code, *from), factory_unit_offset(&code, *to));
        let Some(specifier) = re!(r#"from\s*['"]([^'"]+)['"]"#).captures(&original).and_then(|m| m.text(1).map(String::from))
        else {
            return Tri::Null;
        };
        if !specifier.starts_with('.') {
            return Tri::Null;
        }
        let Some(target) = ctx.resolve_module_file(&specifier, module, r.language) else {
            return Tri::Null;
        };
        return module_factory_type(&target, r, ctx, depth + 1, visited);
    }
    let (_, expr_at, is_default) = exports[0];
    let end = factory_statement_end(&code, expr_at, code.len());
    let original = factory_original_slice(&source, factory_unit_offset(&code, expr_at), factory_unit_offset(&code, end));
    let trimmed = original.trim();
    let require_re = Re::cached(
        &format!(r#"^\(?\s*require{JS_GAP}\({JS_GAP}(?:(['"])([^'"\n]*)\1|{JS_TEMPLATE_SPECIFIER}){JS_GAP}\)\s*\)?$"#,),
        "",
    );
    if let Some(m) = require_re.captures(trimmed) {
        let specifier = m.text(2).or_else(|| m.text(3)).unwrap_or("");
        if !specifier.starts_with('.') {
            return Tri::Null;
        }
        let Some(target) = ctx.resolve_module_file(specifier, module, r.language) else {
            return Tri::Null;
        };
        return module_factory_type(&target, r, ctx, depth + 1, visited);
    }
    if is_default {
        let expr = code[expr_at..end].trim_start();
        if let Some(name) = re!(r"^function\s*\*?\s*([A-Za-z_$][\w$]*)\s*\(")
            .captures(expr)
            .and_then(|m| m.text(1).map(String::from))
        {
            return named_factory_type(&name, module, &code, &nodes);
        }
    }
    factory_expr_type(&code, expr_at, end, module, &nodes)
}

memo_map!(
    /// What calling a module's default export makes, per module and importing language.
    ModuleFactoryMemo, (String, Language), Tri<Typed>
);

/// Type of a called-require local (upstream 19f906a7); a non-whole, member-called, package, or unknown result abstains, never name-guesses.
/// @param receiver: local name; @param method: called member; @param r: reference; @param ctx: context.
fn called_require_type(receiver: &str, method: &str, r: &UnresolvedRef, ctx: &Ctx) -> Tri<Typed> {
    let Some(called) = js_receiver_called_require(receiver, method, r, ctx) else {
        return Tri::Undefined;
    };
    if !called.whole || called.member.is_some() || !called.specifier.starts_with('.') {
        return Tri::Null;
    }
    let Some(module) = ctx.resolve_module_file(&called.specifier, &r.file_path, r.language) else {
        return Tri::Null;
    };
    memoized::<ModuleFactoryMemo>(ctx, (module.clone(), r.language), || module_factory_type(&module, r, ctx, 0, &mut Vec::new()))
}

/// Resolve a call on a TS/JS local set from a call or element value.
/// @param receiver: local name; @param method: called name; @param r: reference; @param ctx: graph context.
pub fn match_ts_local_propagated_call(
    receiver: &str,
    method: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Tri<ResolvedRef> {
    if !is_ts_family(r.language) || !re!(r"^[A-Za-z_$][\w$]*$").is_match(receiver) {
        return Tri::Undefined;
    }
    match called_require_type(receiver, method, r, ctx) {
        Tri::Value(typed) => return resolve_on_typed(&typed, method, r, ctx),
        Tri::Null => return Tri::Null,
        Tri::Undefined => {}
    }
    match ts_local_propagated_type(receiver, r, ctx) {
        Tri::Value(typed) => resolve_on_typed(&typed, method, r, ctx),
        Tri::Null => Tri::Null,
        Tri::Undefined => match declared_function_param_type(receiver, r, ctx) {
            Tri::Value(typed) => resolve_on_typed(&typed, method, r, ctx),
            Tri::Null => Tri::Null,
            Tri::Undefined => Tri::Undefined,
        },
    }
}
