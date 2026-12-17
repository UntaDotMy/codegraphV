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
use super::js_imports::is_out_of_repo_binding;
use super::js_scope::is_locally_bound_js_name;
use super::js_store::enclosing_scope_start_line;
use super::members::declared_supertypes;
use super::method::resolve_method_on_type;
use super::object_literal::this_scope_caller;
use super::same_language_family;
use super::ts_fields::ts_known_type_call;
use super::util::lines_of;
use crate::ctx::Ctx;
use crate::js_builtins::{JS_ARRAY_METHODS, JS_BUILT_INS, TS_PRIMITIVE_TYPES};
use crate::types::{NodeRef, ResolvedBy, ResolvedRef, Tri, UnresolvedRef};
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::{Language, Node, NodeKind};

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
struct Typed {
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

/// Return type of a function-typed member (`make: () => Shape`,
/// `() => Shape make`); generic or function returns abstain.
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
fn import_alias_original(alias: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<(String, String)> {
    let file = ts_imported_type_file(alias, r, ctx)?;
    let lines = lines_of(ctx, &r.file_path);
    let pat = Re::cached(
        &format!(
            r"\bimport\b[^;]*\{{[^}}]*\b([A-Za-z_$][\w$]*)\s+as\s+{}\b",
            escape_regex(alias)
        ),
        "",
    );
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

/// The declared type of a plain receiver variable, with the written form
/// (generic arguments) read from its declaration line when the inference
/// only kept the head name.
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

/// Substitute a type-parameter return (`E`, `V`, `T`) from the receiver's
/// written generic arguments. One argument is unambiguous; for a
/// two-argument container `get` produces the value (second) argument.
fn substitute_type_parameter(ret: &str, receiver: &Typed, inner_method: &str) -> Option<Typed> {
    // Only a container accessor hands out its element type parameter;
    // any other member returning `T` says no one type (upstream 5c902e3e).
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

/// The type an inner call `receiver_expr.inner()` produces, from the
/// inner method's declared return type on the receiver's propagated
/// type, or generic element substitution for a container accessor the
/// project does not declare (`list.get(0)`, `map.get(k)`).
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
    // A static member is only called on the type itself, not an instance.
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
        0.9,
        ResolvedBy::InstanceMethod,
        Some(&receiver.file),
        0,
    )
    .and_then(|hit| ctx.node_by_id(&hit.target_node_id));
    if let Some(node) = inner_node {
        // Overloads, generic members, accessors and instance-called
        // statics say no one return type: abstain, never pick one.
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
        let sig = node.signature.as_deref().unwrap_or_default().trim();
        if overload_returns.len() > 1
            || node.type_parameters.as_ref().is_some_and(|t| !t.is_empty())
            || sig.starts_with("get ")
            || sig.starts_with("set ")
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
    // A function-typed property member (`make: () => Shape` on an
    // interface or type alias) is callable; its return types the local.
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

/// Resolve `method` on a propagated type, validated against it.
/// `Tri::Null` when the type is known and provably lacks the method (or
/// is a library type), so callers do not fall through to name guessing.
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
        // An array value has no element method; a type no project file
        // declares is an outside value, not a namesake guess.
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
            0.9,
            ResolvedBy::InstanceMethod,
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

/// TS: the type of a local set from a call result (`const a = m.make()`),
/// a for-of element (`for (const a of list)`), or an array-callback
/// element (`list.map(a => a.run())`), read from its declaration in the
/// enclosing scope. The nearest declaration above the call wins.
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
    // A DI lookup handed a project class may return that class.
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
    let depth_at = |idx: usize| -> i32 {
        lines[start_idx..idx]
            .iter()
            .map(|l| l.matches('{').count() as i32 - l.matches('}').count() as i32)
            .sum()
    };
    // Depth at a byte position within a line: a same-line block
    // (`if (a) { const a = m.make(); }`) is deeper than the call
    // after it even though both share the line's starting depth.
    let depth_at_pos = |idx: usize, pos: usize| -> i32 {
        let line = &lines[idx];
        // The recorded column may count characters, not bytes; never
        // slice inside a multi-byte character.
        let mut pos = pos.min(line.len());
        while pos > 0 && !line.is_char_boundary(pos) {
            pos -= 1;
        }
        let upto = &line[..pos];
        depth_at(idx) + upto.matches('{').count() as i32 - upto.matches('}').count() as i32
    };
    let call_depth = depth_at_pos(call_idx, r.column as usize);
    let var = escape_regex(name);
    // `const a = [await] recv.factory(` / `const a = [await] factory(`
    // (not `x.a = ...`: a property assignment binds no local)
    let from_call = Re::cached(
        &format!(
            r"(?<![\w$.]){var}\b\s*=\s*(await\s+)?((?:[A-Za-z_$][\w$]*(?:\.[A-Za-z_$#][\w$]*)*\.)?)([A-Za-z_$][\w$]*)\s*(?:<[^;=(){{}}]*>)?\s*\("
        ),
        "",
    );
    // Any other binding of the name (`a = other()`, `a = betaThing`,
    // `a += x`, a parameter or destructuring): the nearest binding
    // wins, so an untyped reassignment invalidates an older typed one.
    let rebind = Re::cached(
        &format!(r"(?<![\w$.]){var}\b\s*(?:[+\-*/%&|^]?=(?![=>])|\+\+|--)"),
        "",
    );
    // `for (const a of list)` / `for (const a of this.items)` /
    // `for (const a of m.values())`
    let for_of = Re::cached(
        &format!(
            r"\bfor\s*\(\s*(?:const|let|var)\s+{var}\b[^)]*?\bof\s+([A-Za-z_$][\w$]*(?:\.[A-Za-z_$#][\w$]*)*)(\s*\(\s*\))?"
        ),
        "",
    );
    // `list.map(a =>` / `list.forEach((a) =>` / `this.items.filter(a =>`
    let callback = Re::cached(
        &format!(
            r"([A-Za-z_$][\w$]*(?:\.[A-Za-z_$#][\w$]*)*)\s*\.\s*(?:map|forEach|filter|find|findIndex|some|every|flatMap)\s*\(\s*\(?\s*{var}\b"
        ),
        "",
    );
    let mut i = call_idx as i64;
    while i >= start_idx as i64 {
        let idx = i as usize;
        let line = &lines[idx];
        let trimmed = line.trim_start();
        let comment = trimmed.starts_with("//") || trimmed.starts_with('*');
        if line.len() <= 10_000 && line.contains(name) && !comment {
            let decl_depth = depth_at(idx);
            // A for-of / callback binding only reaches calls in its
            // body: same line, or a deeper block. After the loop or
            // callback it must not leak to an outer namesake.
            let body_reaches = idx == call_idx || decl_depth < call_depth;
            if let Some(m) = for_of.captures(line) {
                if body_reaches {
                    let iterable = m.text(1).unwrap_or("");
                    if m.text(2).is_some() {
                        // `m.values()` / `m.keys()`: the call result is
                        // the element sequence itself.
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
            if let Some(m) = callback.captures(line) {
                if body_reaches {
                    if let Some(t) = expr_type(m.text(1).unwrap_or(""), r, ctx) {
                        if let Some(elem) = element_typed(&t) {
                            return Tri::Value(elem);
                        }
                    }
                }
            }
            if let Some(m) = from_call.captures(line) {
                let match_depth = depth_at_pos(idx, m.get(0).map(|g| g.start()).unwrap_or(0));
                if match_depth <= call_depth {
                    let awaited = m.text(1).is_some();
                    let recv = m.text(2).unwrap_or("").trim_end_matches('.');
                    let inner = m.text(3).unwrap_or("");
                    if inner != "new" {
                        if let Some(t) = call_result_type(recv, inner, r, ctx) {
                            // `const a = await getAlpha()` unwraps
                            // Promise<Alpha>; a bare Promise value does
                            // not hand out its element.
                            if awaited {
                                if let Some(elem) = promise_element(&t) {
                                    return Tri::Value(elem);
                                }
                            }
                            return Tri::Value(t);
                        }
                    }
                    // The nearest binding is a call whose result type
                    // is unknown: older bindings do not apply. A proven
                    // outside result abstains instead of guessing.
                    if idx != call_idx {
                        if outside_call(recv, inner, line, r, ctx) {
                            return Tri::Null;
                        }
                        return Tri::Undefined;
                    }
                }
            } else if decl_depth <= call_depth && idx != call_idx && rebind.is_match(line) {
                // A multi-line chain rooted outside (`const c = document`
                // then `.createElement(...)`) is an outside value too.
                if let Some(m) = Re::cached(
                    &format!(r"(?<![\w$.]){var}\b\s*=\s*([A-Za-z_$][\w$]*)\s*\.?\s*$"),
                    "",
                )
                .captures(line.trim())
                {
                    let head = m.text(1).unwrap_or("");
                    if outside_call(head, "", line, r, ctx) {
                        return Tri::Null;
                    }
                }
                return Tri::Undefined;
            }
        }
        i -= 1;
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

/// TS: `a.run()` where `a` is a local set from a call result, a for-of
/// element, or an array-callback element.
pub fn match_ts_local_propagated_call(
    receiver: &str,
    method: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Tri<ResolvedRef> {
    if !is_ts_family(r.language) || !re!(r"^[A-Za-z_$][\w$]*$").is_match(receiver) {
        return Tri::Undefined;
    }
    match ts_local_propagated_type(receiver, r, ctx) {
        Tri::Value(typed) => resolve_on_typed(&typed, method, r, ctx),
        // A proven outside value (library/DOM) calls no project method.
        Tri::Null => Tri::Null,
        Tri::Undefined => Tri::Undefined,
    }
}
