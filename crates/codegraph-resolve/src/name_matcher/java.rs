//! Java scope rules: which type a bare name can mean from where it is written (the package,
//! the imports, the enclosing and inherited nested types), and which method a bare call reaches.

use super::util::*;
use crate::ctx::Ctx;
use super::lang_shape::RefShape;
use crate::types::{NodeRef, UnresolvedRef};
use codegraph_extract::strip_comments::strip_comments_for_regex;
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::jscompat::utf16_byte_index;
use codegraph_types::{Language, Node, NodeKind, ReferenceKind};
use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

/// Whether a resolution lands on a Java record's implicit accessor from outside the record. One is
/// reached through what types its receiver (a typed receiver, `Record::x`, `Record.x`) or from
/// inside the record; a name-only guess bound `result.content()` on a library type to any record
/// with a `content` component. Applied by the resolver to name-only results.
pub fn is_guessed_record_accessor(resolved: &crate::types::ResolvedRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(target) = ctx.node_by_id(&resolved.target_node_id) else { return false };
    if target.kind != NodeKind::Method || target.docstring.as_deref() != Some(codegraph_types::IMPLICIT_RECORD_ACCESSOR_DOC) {
        return false;
    }
    let record = target.qualified_name.rfind("::").map_or("", |i| &target.qualified_name[..i]);
    r.file_path != target.file_path
        || !ctx.get_nodes_in_file(&target.file_path).iter().any(|n| {
            n.kind == NodeKind::Class && n.qualified_name == record && n.start_line <= r.line && n.end_line.max(n.start_line) >= r.line
        })
}

fn is_visible_type_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Class | NodeKind::Interface | NodeKind::Enum)
}

fn is_scope_type_kind(kind: NodeKind) -> bool {
    matches!(kind, NodeKind::Class | NodeKind::Interface | NodeKind::Enum | NodeKind::Struct | NodeKind::Trait)
}

/// A file's package and the imports that bring other types into scope.
pub struct JavaFileScope {
    pub pkg: String,
    pub single: HashSet<String>,
    pub demand: HashSet<String>,
}

memo_map!(JavaFileScopeMemo, String, Rc<JavaFileScope>);
memo_map!(JavaAncestorsMemo, String, Rc<RefCell<HashSet<String>>>);
memo_map!(JavaSupersMemo, String, Rc<Vec<String>>);
memo_map!(JavaStaticImportsMemo, String, Rc<JavaStaticImports>);

pub fn java_file_scope(file: &str, ctx: &Ctx) -> Rc<JavaFileScope> {
    memoized::<JavaFileScopeMemo>(ctx, file.to_string(), || {
        let source = ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default();
        let text = strip_comments_for_regex(&source, "java");
        let pkg = re!(r"^\s*package\s+([\w.]+)\s*;", "m").captures(&text).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
        let (mut single, mut demand) = (HashSet::new(), HashSet::new());
        for m in re!(r"^\s*import\s+(?:static\s+)?([\w.]+?)(\.\*)?\s*;", "gm").captures_iter(&text) {
            let name = m.text(1).unwrap_or("").to_string();
            if m.text(2).is_some_and(|s| !s.is_empty()) {
                demand.insert(name);
            } else {
                single.insert(name);
            }
        }
        Rc::new(JavaFileScope { pkg, single, demand })
    })
}

/// The simple names a Java type's own header extends or implements.
fn java_header_supertypes(decl: &Node, ctx: &Ctx) -> Vec<String> {
    let lines = lines_of(ctx, &decl.file_path);
    let mut header = String::new();
    let mut i = (decl.start_line as usize).saturating_sub(1);
    while i < lines.len().min(decl.start_line as usize + 6) && !header.contains('{') {
        header.push_str(&lines[i]);
        header.push(' ');
        i += 1;
    }
    let before_brace = header.split('{').next().unwrap_or("");
    let list = re!(r"\b(?:extends|implements)\b([^{]*)").captures(before_brace).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
    let flat = re!(r"<[^<>]*(?:<[^<>]*>[^<>]*)*>", "g").replace_all_str(&list, "");
    let mut names = Vec::new();
    for m in re!(r"([A-Za-z_]\w*)\s*(?=,|$|\bimplements\b|\s*$)", "g").captures_iter(&flat) {
        let name = m.text(1).unwrap_or("");
        if name != "implements" && name != "extends" {
            names.push(name.to_string());
        }
    }
    names
}

/// The Java types a supertype `name` in `from`'s header can mean: those its file has in reach (its
/// own, its package's, imported) when it has any, else every type of the name. elasticsearch's
/// `InternalGeoGrid implements GeoGrid` is its package's interface, not a record nested elsewhere.
fn java_supertype_decls(name: &str, from: &Node, ctx: &Ctx) -> Vec<NodeRef> {
    let all: Vec<NodeRef> = ctx.get_nodes_by_name(name).iter().filter(|t| t.language == Language::Java && is_visible_type_kind(t.kind)).cloned().collect();
    if all.len() < 2 {
        return all;
    }
    let here = java_file_scope(&from.file_path, ctx);
    let in_reach: Vec<NodeRef> = all
        .iter()
        .filter(|t| {
            if t.file_path == from.file_path {
                return true;
            }
            let pkg = java_file_scope(&t.file_path, ctx).pkg.clone();
            if pkg == here.pkg {
                return true;
            }
            let segs: Vec<&str> = t.qualified_name.split("::").collect();
            let path: &[&str] = if !pkg.is_empty() && segs[0] == pkg { &segs[1..] } else { &segs[..] };
            let join = |parts: &[&str]| parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(".");
            let mut all_parts = vec![pkg.as_str()];
            all_parts.extend(path.iter().copied());
            let fqn = join(&all_parts);
            let parent = &fqn[..fqn.rfind('.').unwrap_or(0)];
            here.single.contains(&fqn) || here.demand.contains(parent) || (path.len() > 1 && here.single.contains(&join(&[pkg.as_str(), path[0]])))
        })
        .cloned()
        .collect();
    if in_reach.is_empty() { all } else { in_reach }
}

/// The simple names of the Java types `qn` extends or implements, all the way up (upstream
/// fab65e9d). Only a finished answer is memoized, so the answer is the index's alone and not the
/// order references were resolved in.
pub(crate) fn java_ancestor_names(qn: &str, ctx: &Ctx) -> Rc<RefCell<HashSet<String>>> {
    let memo = ctx.memo::<JavaAncestorsMemo>();
    if let Some(hit) = memo.lookup(&qn.to_string()) {
        return hit;
    }
    let mut names: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::from([qn.to_string()]);
    let mut level = vec![qn.to_string()];
    while !level.is_empty() {
        let mut next: Vec<String> = Vec::new();
        for name in &level {
            for decl in ctx.get_nodes_by_qualified_name(name).iter() {
                if decl.language != Language::Java || !is_visible_type_kind(decl.kind) {
                    continue;
                }
                for base in java_header_supertypes(decl, ctx) {
                    for t in java_supertype_decls(&base, decl, ctx) {
                        if !seen.insert(t.qualified_name.clone()) {
                            continue;
                        }
                        match memo.lookup(&t.qualified_name) {
                            Some(finished) => names.extend(finished.borrow().iter().cloned()),
                            None => next.push(t.qualified_name.clone()),
                        }
                    }
                    names.insert(base);
                }
            }
        }
        level = next;
    }
    let names = Rc::new(RefCell::new(names));
    memo.store(qn.to_string(), Rc::clone(&names));
    names
}

/// Whether a type of `r`'s name is nested in the type `qualifier` ends in.
fn java_nested_in_qualifier(r: &UnresolvedRef, qualifier: &str, ctx: &Ctx) -> bool {
    let owner = qualifier.rsplit('.').next().unwrap_or(qualifier);
    ctx.get_nodes_by_name(&r.reference_name).iter().any(|n| {
        if n.language != Language::Java || !is_visible_type_kind(n.kind) {
            return false;
        }
        let segs: Vec<&str> = n.qualified_name.split("::").collect();
        segs.len() > 1 && segs[segs.len() - 2] == owner
    })
}

/// The project's Java class a simple type name means in `file_path`, the way javac looks it up: a
/// top-level type the file declares, a single-type import, the file's own package, then the
/// packages its on-demand (`.*`) imports name (upstream #2976, #3291). Null when two on-demand
/// packages each supply one: javac rejects such a name as ambiguous. Undefined when this decides
/// nothing — no project class of the name is in reach that way, a nested type has the name
/// ([`is_java_type_visible`]'s to judge), or one step holds two classes of one fully qualified name
/// (copies in two modules).
pub fn java_class_in_scope(name: &str, file_path: &str, ctx: &Ctx) -> crate::types::Tri<NodeRef> {
    use crate::types::Tri;
    let all: Vec<NodeRef> = ctx
        .get_nodes_by_name(name)
        .iter()
        .filter(|n| n.language == Language::Java && is_visible_type_kind(n.kind))
        .cloned()
        .collect();
    if all.is_empty() {
        return Tri::Undefined;
    }
    let pkg_of = |n: &Node| java_file_scope(&n.file_path, ctx).pkg.clone();
    let top_level_qn = |n: &Node| {
        let pkg = pkg_of(n);
        if pkg.is_empty() { name.to_string() } else { format!("{pkg}::{name}") }
    };
    if all.iter().any(|n| n.qualified_name != top_level_qn(n)) {
        return Tri::Undefined;
    }
    let one = |found: Vec<NodeRef>| if found.len() == 1 { Tri::Value(found.into_iter().next().unwrap()) } else { Tri::Undefined };
    let own: Vec<NodeRef> = all.iter().filter(|n| n.file_path == file_path).cloned().collect();
    if !own.is_empty() {
        return one(own);
    }
    let here = java_file_scope(file_path, ctx);
    let imported: Vec<NodeRef> = all
        .iter()
        .filter(|n| {
            let pkg = pkg_of(n);
            here.single.contains(&if pkg.is_empty() { name.to_string() } else { format!("{pkg}.{name}") })
        })
        .cloned()
        .collect();
    if !imported.is_empty() {
        return one(imported);
    }
    let local: Vec<NodeRef> = all.iter().filter(|n| pkg_of(n) == here.pkg).cloned().collect();
    if !local.is_empty() {
        return one(local);
    }
    let on_demand: Vec<NodeRef> = all.iter().filter(|n| here.demand.contains(&pkg_of(n))).cloned().collect();
    if on_demand.is_empty() {
        return Tri::Undefined;
    }
    let packages: HashSet<String> = on_demand.iter().map(|n| pkg_of(n)).collect();
    if packages.len() > 1 { Tri::Null } else { one(on_demand) }
}

/// A Java type's fully qualified name, `com.x.b.Util` for `com.x.b::Util`.
pub fn java_type_fqn(n: &Node) -> String {
    n.qualified_name.replace("::", ".")
}

/// The project's Java type a receiver written with its package names, `com.x.b.Util` or
/// `com.x.c.Outer.Inner` (upstream #3290): the package is the lowercase segments before the first
/// capitalized one. None when the text isn't written that way, or the project declares no such type.
pub fn java_qualified_receiver_type(written: &str, ctx: &Ctx) -> Option<NodeRef> {
    let segs: Vec<&str> = written.split('.').collect();
    let first = segs.iter().position(|s| s.starts_with(|c: char| c.is_ascii_uppercase()))?;
    if first < 1
        || !segs[..first].iter().all(|s| re!(r"^[a-z_][\w]*$").is_match(s))
        || !segs[first..].iter().all(|s| re!(r"^[A-Z][\w$]*$").is_match(s))
    {
        return None;
    }
    let qn = format!("{}::{}", segs[..first].join("."), segs[first..].join("::"));
    let types: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(&qn)
        .iter()
        .filter(|n| n.language == Language::Java && is_visible_type_kind(n.kind))
        .cloned()
        .collect();
    (types.len() == 1).then(|| types[0].clone())
}

/// Whether Java lets the reference's file name the candidate type: its own package's, one an
/// import names, a nested type in reach of the enclosing types, or a static enum member in scope.
pub fn is_java_type_visible(candidate: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Java || candidate.language != Language::Java {
        return true;
    }
    if !re!(r"^[A-Za-z_$][\w$]*$").is_match(&r.reference_name) {
        return true;
    }
    if candidate.kind == NodeKind::Method {
        let segs: Vec<&str> = candidate.qualified_name.split("::").collect();
        if segs.len() < 2 || segs[segs.len() - 2] != candidate.name || r.reference_kind == ReferenceKind::Edge(codegraph_types::EdgeKind::Calls) {
            return true;
        }
        let owner_qn = segs[..segs.len() - 1].join("::");
        let owner = ctx.get_nodes_in_file(&candidate.file_path).iter().find(|n| n.qualified_name == owner_qn && is_visible_type_kind(n.kind)).cloned();
        return owner.is_none_or(|o| is_java_type_visible(&o, r, ctx));
    }
    if candidate.kind == NodeKind::EnumMember {
        if candidate.file_path == r.file_path {
            return true;
        }
        let segs: Vec<&str> = candidate.qualified_name.split("::").collect();
        let enum_name = if segs.len() >= 2 { segs[segs.len() - 2] } else { "" };
        let line = line_at(ctx, &r.file_path, r.line).unwrap_or_default();
        let name = escape_regex(&r.reference_name);
        if Re::cached(&format!(r"\bcase\b[^:;]*\b{name}\b"), "").is_match(&line)
            || Re::cached(&format!(r"\b{}\s*\.\s*{name}\b", escape_regex(enum_name)), "").is_match(&line)
        {
            return true;
        }
        let here = java_file_scope(&r.file_path, ctx);
        let candidate_pkg = java_file_scope(&candidate.file_path, ctx).pkg.clone();
        let mut parts: Vec<&str> = vec![candidate_pkg.as_str()];
        parts.extend(js_slice(&segs, 1, -1));
        let enum_fqn = parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(".");
        return here.single.contains(&format!("{enum_fqn}.{}", r.reference_name)) || here.demand.contains(&enum_fqn);
    }
    if !is_visible_type_kind(candidate.kind) {
        return true;
    }
    let segs: Vec<&str> = candidate.qualified_name.split("::").collect();
    let candidate_scope = java_file_scope(&candidate.file_path, ctx);
    let type_path: Vec<&str> = if !candidate_scope.pkg.is_empty() && segs[0] == candidate_scope.pkg { segs[1..].to_vec() } else { segs.clone() };
    let mut fqn_parts: Vec<&str> = vec![candidate_scope.pkg.as_str()];
    fqn_parts.extend(&type_path);
    let fqn = fqn_parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(".");
    let here = java_file_scope(&r.file_path, ctx);
    let line = line_at(ctx, &r.file_path, r.line).unwrap_or_default();
    let name = escape_regex(&r.reference_name);
    if Re::cached(&format!(r"\.\s*new\s+{name}\b"), "").is_match(&line) {
        return true;
    }
    let qualifiers: Vec<String> = Re::cached(&format!(r"([A-Za-z_$][\w$.]*)\s*\.\s*(?:@[\w.]+(?:\([^)]*\))?\s+)*{name}\b"), "g")
        .captures_iter(&line)
        .filter_map(|m| m.text(1).map(String::from))
        .collect();
    let owner_qn = segs[..segs.len() - 1].join("::");
    let owner_node = if segs.len() > 1 {
        ctx.get_nodes_in_file(&candidate.file_path).iter().find(|n| n.qualified_name == owner_qn && n.kind != NodeKind::Namespace && n.kind != NodeKind::File).cloned()
    } else {
        None
    };
    if owner_node.as_ref().is_some_and(|o| !is_visible_type_kind(o.kind)) {
        return true;
    }
    let nested = owner_node.is_some();
    let owner_name = owner_node.as_ref().map_or("", |o| o.name.as_str());
    if qualifiers.iter().any(|q| (nested && (q == owner_name || q.ends_with(&format!(".{owner_name}")))) || (!nested && *q == candidate_scope.pkg)) {
        return true;
    }
    // Through a package it is that package's: `java.io.Reader` is no `Writeable.Reader` the class
    // inherits. And through a type that declares one of the name it is that one: `Bucket.Reader`.
    let written: Option<String> = {
        let at = utf16_byte_index(&line, r.column as usize);
        if line[at..].starts_with(r.reference_name.as_str()) {
            let from = line[..at].char_indices().rev().nth(239).map_or(0, |(i, _)| i);
            re!(r"([A-Za-z_$][\w$.]*)\s*\.\s*(?:@[\w.]+(?:\([^)]*\))?\s+)*$").captures(&line[from..at]).and_then(|c| c.text(1).map(String::from))
        } else {
            None
        }
    };
    if let Some(w) = &written {
        if re!(r"^[a-z_$]").is_match(w) || (nested && java_nested_in_qualifier(r, w, ctx)) {
            return false;
        }
    }
    if !nested {
        if candidate.file_path == r.file_path || candidate_scope.pkg == here.pkg {
            return true;
        }
        return here.single.contains(&fqn) || here.demand.contains(&candidate_scope.pkg);
    }
    let enclosing: Vec<_> = ctx
        .get_nodes_in_file(&r.file_path)
        .iter()
        .filter(|p| is_visible_type_kind(p.kind) && p.start_line <= r.line && p.end_line >= r.line)
        .cloned()
        .collect();
    let owner_prefix = format!("{owner_qn}::");
    if enclosing.iter().any(|p| p.qualified_name == owner_qn || p.qualified_name.starts_with(&owner_prefix)) {
        return true;
    }
    let supertypes_around = |p: &Node| -> Vec<String> {
        let anon = re!(r"<([A-Za-z_$][\w$]*)\$anon@\d+>$")
            .captures(&p.name)
            .and_then(|c| c.text(1).map(String::from))
            .or_else(|| re!(r"<([A-Za-z_$][\w$]*)\$anon@\d+>").captures(p.qualified_name.split("::").last().unwrap_or("")).and_then(|c| c.text(1).map(String::from)));
        let Some(anon) = anon else {
            return java_ancestor_names(&p.qualified_name, ctx).borrow().iter().cloned().collect();
        };
        let mut ups = vec![anon.clone()];
        for t in ctx.get_nodes_by_name(&anon).iter() {
            if t.language == Language::Java && is_visible_type_kind(t.kind) {
                ups.extend(java_ancestor_names(&t.qualified_name, ctx).borrow().iter().cloned());
            }
        }
        ups
    };
    if enclosing.iter().any(|p| supertypes_around(p).iter().any(|s| s == owner_name)) {
        return true;
    }
    let owner_fqn = &fqn[..fqn.rfind('.').unwrap_or(0)];
    here.single.contains(&fqn) || here.demand.contains(owner_fqn)
}

// -- Bare calls -------------------------------------------------------------------------------------

/// The owners a file statically imports from, and the individual members it imports.
pub struct JavaStaticImports {
    pub owners: HashSet<String>,
    pub members: HashSet<String>,
}

fn java_static_imports_of(file: &str, ctx: &Ctx) -> Rc<JavaStaticImports> {
    memoized::<JavaStaticImportsMemo>(ctx, file.to_string(), || {
        let mut found = JavaStaticImports { owners: HashSet::new(), members: HashSet::new() };
        let text = ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default();
        for m in re!(r"^\s*import\s+static\s+([\w.$]+)\s*\.\s*(\*|[\w$]+)\s*;", "gm").captures_iter(&text) {
            let owner = m.text(1).unwrap_or("").rsplit('.').next().unwrap_or("").to_string();
            let member = m.text(2).unwrap_or("");
            if member == "*" {
                found.owners.insert(owner);
            } else {
                found.members.insert(format!("{owner}.{member}"));
            }
        }
        Rc::new(found)
    })
}

fn java_supertypes_of(type_name: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    memoized::<JavaSupersMemo>(ctx, type_name.to_string(), || {
        let mut names = Vec::new();
        for decl in ctx.get_nodes_by_name(type_name).iter() {
            if decl.language != Language::Java || !is_scope_type_kind(decl.kind) {
                continue;
            }
            let lines = lines_of(ctx, &decl.file_path);
            let head = js_slice(&lines, decl.start_line as i64 - 1, decl.start_line as i64 + 5).join(" ");
            let clause = re!(r"\b(?:extends|implements)\b([^{]*)\{").captures(&head).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
            let flat = re!(r"<[^<>]*(?:<[^<>]*>[^<>]*)*>", "g").replace_all_str(&clause, "");
            for m in re!(r"([A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*)", "g").captures_iter(&flat) {
                let simple = m.text(1).unwrap_or("").rsplit('.').next().unwrap_or("");
                if simple != "extends" && simple != "implements" {
                    names.push(simple.to_string());
                }
            }
        }
        Rc::new(names)
    })
}

/// Whether the method a bare call named is one the enclosing types, their supertypes or a static
/// import put in scope.
pub fn is_java_method_in_scope(method: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(cut) = method.qualified_name.rfind("::") else { return true };
    let owner = method.qualified_name[..cut].rsplit("::").next().unwrap_or("").to_string();
    let imports = java_static_imports_of(&r.file_path, ctx);
    if imports.owners.contains(&owner) || imports.members.contains(&format!("{owner}.{}", r.reference_name)) {
        return true;
    }
    let mut queue: VecDeque<String> = ctx
        .get_nodes_in_file(&r.file_path)
        .iter()
        .filter(|n| is_scope_type_kind(n.kind) && n.start_line <= r.line && n.end_line >= r.line)
        .map(|n| n.name.clone())
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    while let Some(name) = queue.pop_front() {
        if seen.len() >= 40 {
            break;
        }
        if !seen.insert(name.clone()) {
            continue;
        }
        if name == owner {
            return true;
        }
        queue.extend(java_supertypes_of(&name, ctx).iter().cloned());
    }
    false
}

/// The Java contribution to [`super::lang_shape::LangShape`]: a bare call.
pub struct JavaShape;

impl JavaShape {
    pub fn of(r: &UnresolvedRef) -> Option<JavaShape> {
        (r.language == Language::Java && is_calls(r) && re!(r"^[A-Za-z_$][\w$]*$").is_match(&r.reference_name)).then_some(JavaShape)
    }
}

impl RefShape for JavaShape {
    fn excludes(&self, n: &NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
        n.kind == NodeKind::Method && !is_java_method_in_scope(n, r, ctx)
    }
}
