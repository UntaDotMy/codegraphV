//! `resolveViaImport` and its per-language binders — the import resolver's reference
//! resolution: a name (or `Receiver.member`) the file imports is followed to the module it
//! comes from and the symbol that module exports.

use super::exports::is_stated_default_export;
use super::{
    find_exported_symbol, is_cobol_copybook_ref, is_dart_import_ref, is_esm_import_language, is_external_import,
    is_nix_path_import_ref, is_php_include_path_ref, lua_basename_index, names_own_config_module, resolve_import_path,
    resolve_php_include_path, resolve_static_member, ExternalOpts, Want, REEXPORT_MAX_DEPTH,
};
use crate::ambient_modules::{
    ambient_module_declares, declaring_file_answers, find_ambient_module_export, find_ambient_module_file, in_block, is_declaration_file, is_in_module_block,
    namespace_blocks, AmbientWant, NamespaceBlock,
};
use crate::ctx::Ctx;
use crate::dart_libraries::dart_directive_file;
use crate::import_resolver::python::python_module_file_node;
use crate::name_matcher::infer::{array_element_type, infer_local_receiver_type, local_receiver_type_patterns, normalize_inferred_type_name, ts_imported_type_file, GoReceiverDecl};
use crate::name_matcher::js_imports::re_export_source;
use crate::name_matcher::match_by_file_path;
use crate::name_matcher::object_literal::{resolve_object_literal_binding, resolve_object_literal_member};
use crate::name_matcher::{go_ref_qualifier, is_rust_name_from_std, rust_path_target};
use crate::name_matcher::python::python_function_module_alias;
use crate::name_matcher::reach::{is_ts_js_file, ts_global_scope};
use crate::name_matcher::resolve_method_on_type;
use crate::types::{ImportMapping, NodeRef, ResolvedBy, ResolvedRef, Tri, UnresolvedRef};
use crate::workspace_packages::workspace_import_targets;
use codegraph_db::reference_tail::{module_reference_keys, module_tail};
use codegraph_jsre::re;
use codegraph_search::is_test_file;
use codegraph_types::{nodepath::posix, EdgeKind, Language, Node, NodeKind};
use std::collections::HashSet;

fn imported(r: &UnresolvedRef, target: &str, confidence: f64) -> ResolvedRef {
    ResolvedRef::new(r, target, confidence, ResolvedBy::Import)
}

fn want(is_default: bool, is_namespace: bool, exported_name: &str, member_name: Option<&str>) -> Want {
    Want { is_default, is_namespace, exported_name: exported_name.to_string(), member_name: member_name.map(|s| s.to_string()) }
}

fn exported(file: &str, w: &Want, language: Language, ctx: &Ctx) -> Option<NodeRef> {
    find_exported_symbol(file, w, language, ctx, &mut HashSet::new(), 0)
}

fn file_node_of(file: &str, ctx: &Ctx) -> Option<NodeRef> {
    ctx.get_nodes_in_file(file).iter().find(|n| n.kind == NodeKind::File).cloned()
}

fn file_node_by_path(resolved_path: &str, ctx: &Ctx) -> Option<NodeRef> {
    let basename = resolved_path.rsplit('/').next().unwrap_or("");
    ctx.get_nodes_by_name(basename).iter().find(|n| n.kind == NodeKind::File && n.file_path == resolved_path).cloned()
}

pub fn is_bare_module_specifier(source: &str, language: Language) -> bool {
    is_esm_import_language(language) && !source.starts_with('.') && !source.starts_with('/')
}

/// Whether `specifier`, resolving to `file`, names a module of a package this repository holds, which a `declare module` of that name only describes. A declaration file is not one: the checker takes the declared module first.
/// @param specifier: the module's name; @param file: what it resolves to; @param from_file: the file that names it; @param ctx: resolution context.
pub(crate) fn is_repository_module(specifier: &str, file: Option<&str>, from_file: &str, ctx: &Ctx) -> bool {
    if file.is_none_or(is_declaration_file) {
        return false;
    }
    let Some(ws) = ctx.get_workspace_packages() else { return false };
    workspace_import_targets(specifier, &ws, Some(from_file)).is_some()
}

/// The export an import of `source` names: a module this repository implements, then its own
/// `declare module`, then any other file.
fn find_imported_export(source: &str, file: Option<&str>, want: &Want, amb: &AmbientWant, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let in_file = || file.and_then(|f| exported(f, want, r.language, ctx));
    let declared = if is_bare_module_specifier(source, r.language) { find_ambient_module_export(source, amb, r, ctx) } else { None };
    match declared {
        None => in_file(),
        Some(node) => {
            if is_repository_module(source, file, &r.file_path, ctx) {
                in_file().or(Some(node))
            } else {
                Some(node)
            }
        }
    }
}

/// The file that declares `specifier`, unless a module of this repository implements it.
fn declared_module_file(specifier: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    if !is_bare_module_specifier(specifier, r.language) {
        return None;
    }
    let declaring = find_ambient_module_file(specifier, &r.file_path, ctx)?;
    let resolved = resolve_import_path(specifier, &r.file_path, r.language, ctx);
    if is_repository_module(specifier, resolved.as_deref(), &r.file_path, ctx) {
        None
    } else {
        Some(declaring)
    }
}

// -- JS path / bare module imports -------------------------------------------------------------

fn is_js_path_specifier(name: &str) -> bool {
    name.starts_with("./") || name.starts_with("../") || name == "." || name == ".." || (name.contains('/') && !re!(r"\s").is_match(name))
}

/// Is this a JS/TS reference naming a file path (`./x`, `../y`)?
pub fn is_js_path_import_ref(r: &UnresolvedRef) -> bool {
    r.is_kind(EdgeKind::Imports) && is_esm_import_language(r.language) && is_js_path_specifier(&r.reference_name)
}

fn is_js_bare_module_ref(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if !r.is_kind(EdgeKind::Imports) || !is_esm_import_language(r.language) || is_js_path_specifier(&r.reference_name) {
        return false;
    }
    let imports = ctx.get_import_mappings(&r.file_path, r.language);
    imports.iter().any(|m| m.source == r.reference_name) && !imports.iter().any(|m| m.local_name == r.reference_name)
}

/// The file an `imports` reference names, when it is a JS/TS module import.
pub fn js_module_file(r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if !is_js_path_import_ref(r) && !is_js_bare_module_ref(r, ctx) {
        return None;
    }
    if let Some(declaring) = declared_module_file(&r.reference_name, r, ctx) {
        return Some(declaring.file_path.clone());
    }
    let file = resolve_import_path(&r.reference_name, &r.file_path, r.language, ctx)?;
    if file != r.file_path {
        Some(file)
    } else {
        None
    }
}

// -- JVM -----------------------------------------------------------------------------------------

fn pick_closest_jvm_candidate(candidates: &[NodeRef], from_path: &str) -> NodeRef {
    let from_dirs: Vec<&str> = {
        let mut p: Vec<&str> = from_path.split('/').collect();
        p.pop();
        p
    };
    let shared_prefix = |p: &str| -> usize {
        let mut d: Vec<&str> = p.split('/').collect();
        d.pop();
        let mut shared = 0;
        for i in 0..from_dirs.len().min(d.len()) {
            if from_dirs[i] == d[i] {
                shared += 1;
            } else {
                break;
            }
        }
        shared
    };
    let is_expect = |n: &Node| n.decorators.as_ref().is_some_and(|d| d.iter().any(|x| x == "expect"));
    let mut best = candidates[0].clone();
    let mut best_prox = shared_prefix(&best.file_path);
    for c in &candidates[1..] {
        let prox = shared_prefix(&c.file_path);
        if prox > best_prox || (prox == best_prox && is_expect(c) && !is_expect(&best)) {
            best = c.clone();
            best_prox = prox;
        }
    }
    best
}

/// The source set a file is in: `androidMain` of `lib/src/androidMain/kotlin/a/Util.kt`.
fn kmp_source_set(file_path: &str) -> Option<String> {
    re!(r"(?:^|/)src/([^/]+)/").captures(file_path).and_then(|c| c.text(1).map(String::from))
}

/// What a source set builds for: `android` of `androidMain` and `androidUnitTest`.
fn kmp_build_target(set: &str) -> String {
    re!(r"(?:Main|(?:Unit|Instrumented|Device|Host)?Test)$").replace_first(set, |_| String::new())
}

/// `pickJvmDeclaration` (upstream 59bfe6d7): which of a declaration's same-named Kotlin
/// Multiplatform declarations a JVM reference reaches. Common code sees the `expect` (nearest,
/// `expect` on a tie); a platform's source sets see their target's `actual`, or that of a target they
/// build on; Java and a plain Kotlin module see the JVM `actual` their path names, Android's only by
/// name; an intermediate source set the `expect`.
fn pick_jvm_declaration(declarations: &[NodeRef], r: &UnresolvedRef) -> NodeRef {
    let is_actual = |n: &NodeRef| n.decorators.as_ref().is_some_and(|d| d.iter().any(|x| x == "actual"));
    let actuals: Vec<NodeRef> = declarations.iter().filter(|n| is_actual(n)).cloned().collect();
    if actuals.is_empty() || actuals.len() == declarations.len() {
        return pick_closest_jvm_candidate(declarations, &r.file_path);
    }
    let target = kmp_source_set(&r.file_path).map(|s| kmp_build_target(&s));
    let target_of = |n: &NodeRef| kmp_build_target(&kmp_source_set(&n.file_path).unwrap_or_default());
    let java = r.language == Language::Java;
    if target.as_deref().is_some_and(|t| t.starts_with("common")) || (target.is_none() && !java) {
        return pick_closest_jvm_candidate(declarations, &r.file_path);
    }
    let own: Vec<NodeRef> = actuals.iter().filter(|n| Some(target_of(n)) == target).cloned().collect();
    if !own.is_empty() {
        return pick_closest_jvm_candidate(&own, &r.file_path);
    }
    if java || matches!(target.as_deref(), Some("main") | Some("test")) {
        let jvm: Vec<NodeRef> = actuals.iter().filter(|n| re!(r"^(?:android|jvm|desktop)").is_match(&target_of(n))).cloned().collect();
        let android = re!(r"android", "i").is_match(&r.file_path);
        let named: Vec<NodeRef> = jvm.iter().filter(|n| target_of(n).starts_with("android") == android).cloned().collect();
        let pool = if !named.is_empty() { named } else if !jvm.is_empty() { jvm } else { actuals };
        return pick_closest_jvm_candidate(&pool, &r.file_path);
    }
    let t = target.unwrap_or_default();
    let above: Vec<NodeRef> = actuals.iter().filter(|n| { let o = target_of(n); !o.is_empty() && t.starts_with(&o) }).cloned().collect();
    pick_closest_jvm_candidate(if above.is_empty() { declarations } else { &above }, &r.file_path)
}

/// A Java/Kotlin `import a.b.C` resolved by qualified name.
pub fn resolve_jvm_import(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    if !r.is_kind(EdgeKind::Imports) || !matches!(r.language, Language::Java | Language::Kotlin) {
        return None;
    }
    let fqn = &r.reference_name;
    let last_dot = fqn.rfind('.').filter(|d| *d > 0)?;
    let pkg = &fqn[..last_dot];
    let sym = &fqn[last_dot + 1..];
    if sym == "*" {
        return None;
    }
    let candidates = ctx.get_nodes_by_qualified_name(&format!("{pkg}::{sym}"));
    if candidates.is_empty() {
        // A Kotlin file facade: `p.UtilsKt` names the top-level declarations in `p/Utils.kt`.
        if let Some(file) = jvm_file_facade(fqn, ctx) {
            return Some(imported(r, &file.id, 0.9));
        }
        // A Kotlin top-level declaration imported by name (`import p.extOther`).
        if let Some(node) = jvm_package_member(fqn, ctx) {
            return Some(imported(r, &node.id, 0.85));
        }
        return None;
    }
    let best = if candidates.len() == 1 { candidates[0].clone() } else { pick_jvm_declaration(&candidates, r) };
    Some(imported(r, &best.id, 0.95))
}

/// A top-level Java/Kotlin declaration named by the last segment of `fqn`, declared in its package.
fn jvm_package_member(fqn: &str, ctx: &Ctx) -> Option<NodeRef> {
    let mut parts: Vec<&str> = fqn.split('.').collect();
    let name = parts.pop()?;
    let dir = parts.join("/");
    ctx.get_nodes_by_name(name)
        .iter()
        .find(|n| matches!(n.language, Language::Java | Language::Kotlin)
            && (dir.is_empty() || n.file_path.starts_with(&format!("{dir}/"))))
        .cloned()
}

/// `p.UtilsKt` → the node for `p/Utils.kt`, the file a JVM file-facade class stands for.
fn jvm_file_facade(fqn: &str, ctx: &Ctx) -> Option<NodeRef> {
    let mut parts: Vec<&str> = fqn.split('.').collect();
    let last = parts.pop()?;
    let base = last.strip_suffix("Kt").filter(|b| !b.is_empty())?;
    let path = if parts.is_empty() { format!("{base}.kt") } else { format!("{}/{base}.kt", parts.join("/")) };
    file_node_by_path(&path, ctx)
}

/// One step down a JVM declaration's members: a nested class/object, a method, or a top-level
/// declaration when the parent is the file its facade names.
fn jvm_child(parent: &NodeRef, name: &str, ctx: &Ctx) -> Option<NodeRef> {
    let members = ctx.get_nodes_by_qualified_name(&format!("{}::{name}", parent.qualified_name));
    // The member the parent's own declaration holds: a Multiplatform `expect` and each `actual`
    // share a qualified name, and the parent was already picked for the caller (upstream 59bfe6d7).
    members
        .iter()
        .find(|n| n.id != parent.id && n.file_path == parent.file_path)
        .or_else(|| members.iter().find(|n| n.id != parent.id))
        .cloned()
        .or_else(|| {
            if parent.kind == NodeKind::File {
                ctx.get_nodes_in_file(&parent.file_path).iter().find(|n| n.name == name && n.kind != NodeKind::File).cloned()
            } else {
                None
            }
        })
}

/// The declaration a Java/Kotlin `import` names, whichever JVM language declares it.
fn jvm_import_node(imp: &ImportMapping, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let qualified = imp.source.split('.').collect::<Vec<_>>().join("::");
    let found: Vec<NodeRef> = ctx.get_nodes_by_qualified_name(&qualified).iter().filter(|n| n.kind != NodeKind::File).cloned().collect();
    if !found.is_empty() {
        return Some(if found.len() == 1 { found[0].clone() } else { pick_jvm_declaration(&found, r) });
    }
    if let Some(file) = jvm_file_facade(&imp.source, ctx) {
        return Some(file);
    }
    jvm_package_member(&imp.source, ctx)
}

pub fn resolve_java_imported_reference(r: &UnresolvedRef, imports: &[ImportMapping], ctx: &Ctx) -> Option<ResolvedRef> {
    if imports.is_empty() {
        return None;
    }
    for imp in imports {
        let matches_bare = imp.local_name == r.reference_name;
        let matches_qualified = r.reference_name.starts_with(&format!("{}.", imp.local_name));
        if !matches_bare && !matches_qualified {
            continue;
        }
        let Some(target) = jvm_import_node(imp, r, ctx) else { continue };
        let member_path: Vec<&str> = if matches_bare {
            Vec::new()
        } else {
            r.reference_name[imp.local_name.len() + 1..].split('.').collect()
        };
        if member_path.is_empty() {
            return Some(imported(r, &target.id, 0.9));
        }
        // Walk the path the call spells (`JUtil.Nested.deep`, `KUtil.INSTANCE.kmake`,
        // `KCompanion.Companion.make`, `UtilsKt.helper`), across languages (#3023).
        let mut current = target;
        let mut failed = false;
        for (i, segment) in member_path.iter().enumerate() {
            if *segment == "INSTANCE" {
                continue;
            }
            if *segment == "Companion" {
                let next = member_path.get(i + 1).copied();
                match jvm_child(&current, segment, ctx) {
                    Some(child) if next.is_none() || jvm_child(&child, next.unwrap_or(""), ctx).is_some() => {
                        current = child;
                    }
                    // Kotlin may place a companion's members on the class itself.
                    _ => {}
                }
                continue;
            }
            match jvm_child(&current, segment, ctx) {
                Some(child) => current = child,
                None => {
                    failed = true;
                    break;
                }
            }
        }
        if !failed {
            return Some(imported(r, &current.id, 0.9));
        }
    }
    None
}

fn resolve_jvm_alias(r: &UnresolvedRef, imports: &[ImportMapping], ctx: &Ctx) -> Option<ResolvedRef> {
    let dot = r.reference_name.find('.');
    let root = dot.map_or(r.reference_name.as_str(), |d| &r.reference_name[..d]);
    let imp = imports.iter().find(|m| m.local_name == root && m.local_name != m.exported_name)?;
    let parts: Vec<&str> = imp.source.split('.').collect();
    for i in (1..parts.len()).rev() {
        let qn = format!("{}::{}", parts[..i].join("."), parts[i..].join("::"));
        let Some(target) = ctx.get_nodes_by_qualified_name(&qn).first().cloned() else { continue };
        let member = dot.map(|d| &r.reference_name[d + 1..]);
        return match member {
            None => Some(imported(r, &target.id, 0.9)),
            Some(m) if m.contains('.') => None,
            Some(m) => ctx.get_nodes_by_qualified_name(&format!("{}::{m}", target.qualified_name)).first().map(|f| imported(r, &f.id, 0.9)),
        };
    }
    None
}

// -- PHP -----------------------------------------------------------------------------------------

fn is_static_member_container_kind(k: NodeKind) -> bool {
    super::is_static_member_container(k)
}

/// The methods a PHP class declares as `member`: spelled exactly so, else in any letter case,
/// since PHP reads method names without regard to it (upstream 7e57aa16, their #3297).
fn php_own_methods(owner: &Node, member: &str, ctx: &Ctx) -> Vec<NodeRef> {
    let exact: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(&format!("{}::{member}", owner.qualified_name))
        .iter()
        .filter(|n| n.language == Language::Php && n.kind == NodeKind::Method && n.file_path == owner.file_path)
        .cloned()
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    let want = format!("{}::{member}", owner.qualified_name).to_lowercase();
    ctx.get_nodes_in_file(&owner.file_path)
        .iter()
        .filter(|n| n.language == Language::Php && n.kind == NodeKind::Method && n.qualified_name.to_lowercase() == want)
        .cloned()
        .collect()
}

/// `Imported::member()` — a static call through a `use`d class.
pub fn resolve_php_imported_static_call(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if r.language != Language::Php || !r.is_kind(EdgeKind::Calls) {
        return Tri::Undefined;
    }
    let Some(call) = re!(r"^(\w+)\.(\w+)$").captures(&r.reference_name) else { return Tri::Undefined };
    let (receiver, member) = (call.text(1).unwrap_or(""), call.text(2).unwrap_or(""));
    let imports = ctx.get_import_mappings(&r.file_path, r.language);
    let Some(imp) = imports.iter().find(|i| i.local_name == receiver) else { return Tri::Undefined };
    let line = ctx.get_file_lines(&r.file_path).and_then(|l| l.get((r.line as usize).wrapping_sub(1)).cloned());
    if line.is_some_and(|l| crate::name_matcher::util::after_col(&l, r.column).starts_with('$')) {
        return Tri::Undefined;
    }
    let fqn = imp.source.strip_prefix('\\').unwrap_or(&imp.source);
    let type_name = match fqn.rfind('\\') {
        None => fqn.to_string(),
        Some(sep) => format!("{}::{}", &fqn[..sep], &fqn[sep + 1..]),
    };
    let owners: Vec<NodeRef> =
        ctx.get_nodes_by_qualified_name(&type_name).iter().filter(|n| n.language == Language::Php && is_static_member_container_kind(n.kind)).cloned().collect();
    if owners.len() != 1 {
        return Tri::Null;
    }
    let owner = &owners[0];
    let methods = php_own_methods(owner, member, ctx);
    if methods.len() != 1 {
        return Tri::Null;
    }
    Tri::Value(imported(r, &methods[0].id, 0.95))
}

/// A PHP fully-qualified class name (`\App\Foo`, `Models\User`) resolved to its declaration.
/// @param r: the reference; @param ctx: the resolver's context.
pub fn resolve_php_qualified_class_ref(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if r.language != Language::Php {
        return Tri::Undefined;
    }
    let mut name = r.reference_name.clone();
    let mut member: Option<String> = None;
    if r.is_kind(EdgeKind::Calls) {
        // `(new Ns\Foo())->bar()` calls the object built, which the name matcher reads
        // (match_php_new_receiver_call), not a static method of a class.
        if re!(r"^\(\s*new\s", "i").is_match(&name) {
            return Tri::Undefined;
        }
        let parsed = re!(r"^(.*\\[^\\.:]+)(?:\.|::)(\w+)$")
            .captures(&name)
            .map(|call| (call.text(1).unwrap_or("").to_string(), call.text(2).unwrap_or("").to_string()));
        let Some((n, m)) = parsed else { return Tri::Undefined };
        name = n;
        member = Some(m);
    } else if !matches!(
        r.reference_kind,
        codegraph_types::ReferenceKind::Edge(EdgeKind::Instantiates | EdgeKind::Extends | EdgeKind::Implements | EdgeKind::References)
    ) {
        return Tri::Undefined;
    }
    let Some(separator) = name.find('\\') else { return Tri::Undefined };
    let fqn = if separator == 0 {
        name[1..].to_string()
    } else {
        // PHP matches a namespace alias without regard to case.
        let head = name[..separator].to_lowercase();
        let imports = ctx.get_import_mappings(&r.file_path, r.language);
        if let Some(imp) = imports.iter().find(|i| i.local_name.to_lowercase() == head) {
            format!("{}{}", imp.source.strip_prefix('\\').unwrap_or(&imp.source), &name[separator..])
        } else {
            let mut namespaces: Vec<NodeRef> =
                ctx.get_nodes_in_file(&r.file_path).iter().filter(|n| n.kind == NodeKind::Namespace && n.start_line <= r.line).cloned().collect();
            namespaces.sort_by_key(|n| std::cmp::Reverse(n.start_line));
            match namespaces.first() {
                Some(ns) => format!("{}\\{name}", ns.qualified_name),
                None => name.clone(),
            }
        }
    };
    let qualified_name = match fqn.rfind('\\') {
        None => fqn.clone(),
        Some(cut) => format!("{}::{}", &fqn[..cut], &fqn[cut + 1..]),
    };
    let classes: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(&qualified_name)
        .iter()
        .filter(|n| n.language == Language::Php && is_static_member_container_kind(n.kind))
        .cloned()
        .collect();
    if classes.len() != 1 {
        return if r.is_kind(EdgeKind::References) { Tri::Undefined } else { Tri::Null };
    }
    let owner = &classes[0];
    let Some(member) = member.filter(|m| !m.is_empty()) else { return Tri::Value(imported(r, &owner.id, 0.95)) };
    let methods = php_own_methods(owner, &member, ctx);
    // A method the class inherits is left to the strategies that walk supertypes.
    if methods.len() != 1 {
        return Tri::Undefined;
    }
    Tri::Value(imported(r, &methods[0].id, 0.95))
}

// -- TypeScript qualified type references (`Ns.Inner.Type`) --------------------------------------

const MEMBER_DECLARATION_KINDS: [NodeKind; 9] = [
    NodeKind::Class,
    NodeKind::Interface,
    NodeKind::TypeAlias,
    NodeKind::Enum,
    NodeKind::Struct,
    NodeKind::Function,
    NodeKind::Component,
    NodeKind::Constant,
    NodeKind::Variable,
];

fn is_type_declaration_kind(k: NodeKind) -> bool {
    matches!(k, NodeKind::Class | NodeKind::Interface | NodeKind::TypeAlias | NodeKind::Enum | NodeKind::EnumMember | NodeKind::Struct)
}

fn types_first_key(n: &Node) -> u8 {
    (!is_type_declaration_kind(n.kind)) as u8
}

/// @param line: the 1-based line; @param column: the column; @param blocks: the file's namespaces.
fn innermost_block(line: u32, column: u32, blocks: &[NamespaceBlock]) -> Option<&NamespaceBlock> {
    let mut inner: Option<&NamespaceBlock> = None;
    for block in blocks {
        if !in_block(line, column, block) {
            continue;
        }
        if inner.is_none_or(|i| block.start_line > i.start_line || (block.start_line == i.start_line && block.start_column > i.start_column)) {
            inner = Some(block);
        }
    }
    inner
}

fn has_namespace(file: &str, path: &str, ctx: &Ctx) -> bool {
    namespace_blocks(file, ctx).iter().any(|b| b.path == path || b.path.starts_with(&format!("{path}.")))
}

fn declarations_in(file: &str, scope: &[String], name: &str, ctx: &Ctx) -> Vec<NodeRef> {
    let blocks = namespace_blocks(file, ctx);
    let want = scope.join(".");
    let mut found: Vec<NodeRef> = ctx
        .get_nodes_in_file_named(file, name)
        .into_iter()
        .filter(|n| {
            n.qualified_name == name
                && MEMBER_DECLARATION_KINDS.contains(&n.kind)
                && innermost_block(n.start_line, n.start_column, &blocks).map_or("", |b| b.path.as_str()) == want
        })
        .collect();
    found.sort_by_key(|n| types_first_key(n));
    found
}

fn container_member(container: &Node, path: &[String], ctx: &Ctx) -> Option<NodeRef> {
    if path.is_empty() {
        return None;
    }
    let mut found: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(&format!("{}::{}", container.qualified_name, path.join("::")))
        .iter()
        .filter(|n| n.file_path == container.file_path)
        .cloned()
        .collect();
    found.sort_by_key(|n| types_first_key(n));
    found.into_iter().next()
}

fn type_member_in(file: &str, scope: &[String], path: &[String], ctx: &Ctx) -> Option<NodeRef> {
    let (name, rest) = path.split_first()?;
    if !rest.is_empty() {
        let mut deeper = scope.to_vec();
        deeper.push(name.clone());
        if has_namespace(file, &deeper.join("."), ctx) {
            return type_member_in(file, &deeper, rest, ctx);
        }
    }
    let declared = declarations_in(file, scope, name, ctx);
    if rest.is_empty() {
        return declared.into_iter().next();
    }
    let container = declared.iter().find(|n| is_static_member_container_kind(n.kind))?;
    container_member(container, rest, ctx)
}

fn namespace_declaring_file(file: &str, name: &str, language: Language, ctx: &Ctx, depth: usize) -> Option<(String, String)> {
    if depth > REEXPORT_MAX_DEPTH {
        return None;
    }
    if namespace_blocks(file, ctx).iter().any(|b| b.path == name || b.path.starts_with(&format!("{name}."))) {
        return Some((file.to_string(), name.to_string()));
    }
    for rex in ctx.get_re_exports(file, language).iter() {
        let next_name = match rex {
            crate::types::ReExport::Wildcard { .. } => name.to_string(),
            crate::types::ReExport::Named { exported_name, original_name, .. } if exported_name == name => original_name.clone(),
            _ => continue,
        };
        let next = resolve_import_path(rex.source(), file, language, ctx);
        if let Some(found) = next.and_then(|n| namespace_declaring_file(&n, &next_name, language, ctx, depth + 1)) {
            return Some(found);
        }
    }
    None
}

/// The module whose namespace object `file` exports as `name`, when that export is one (upstream
/// bff60e89, their #2951): `export * as name from './m'`, or a namespace import the file exports
/// by clause, zod's `import * as z from './external.js'; export { z }`, through named re-exports
/// and `export *` lines, as the barrels that pass the name on write them. None when the file
/// declares the name itself, or exports no namespace by it.
fn namespace_export_module(file: &str, name: &str, language: Language, ctx: &Ctx, depth: usize, seen: &mut HashSet<String>) -> Option<String> {
    if depth > REEXPORT_MAX_DEPTH || !seen.insert(file.to_string()) {
        return None;
    }
    let index = super::exports::get_file_export_index(file, ctx);
    if super::exports::exported_by_name(file, &index, name, ctx).is_some() {
        return None;
    }
    let re_exports = ctx.get_re_exports(file, language);
    let namespaced = re_exports.iter().find_map(|rex| match rex {
        crate::types::ReExport::Namespace { exported_name, source } if exported_name == name => Some(source.clone()),
        _ => None,
    });
    if let Some(source) = namespaced {
        return resolve_import_path(&source, file, language, ctx);
    }
    if let Some(source) = ctx.read_file(file).filter(|s| s.contains("export")) {
        for alias in crate::alias_binding::extract_local_export_aliases(&source) {
            if alias.exported_name != name {
                continue;
            }
            let mappings = ctx.get_import_mappings(file, language);
            if let Some(imported) = mappings.iter().find(|m| m.is_namespace && m.local_name == alias.local_name) {
                return resolve_import_path(&imported.source, file, language, ctx);
            }
        }
    }
    for rex in re_exports.iter() {
        let next_name = match rex {
            crate::types::ReExport::Wildcard { .. } => name,
            crate::types::ReExport::Named { exported_name, original_name, .. } if exported_name == name => original_name.as_str(),
            _ => continue,
        };
        let Some(next) = resolve_import_path(rex.source(), file, language, ctx) else { continue };
        if let Some(found) = namespace_export_module(&next, next_name, language, ctx, depth + 1, seen) {
            return Some(found);
        }
    }
    None
}

fn type_qualifier(r: &UnresolvedRef, ctx: &Ctx) -> Option<Vec<String>> {
    let line = ctx.get_file_lines(&r.file_path)?.get((r.line as usize).wrapping_sub(1))?.clone();
    let units: Vec<u16> = line.encode_utf16().collect();
    let name_units: Vec<u16> = r.reference_name.encode_utf16().collect();
    let col = r.column as usize;
    if units.len() < col + name_units.len() || units[col..col + name_units.len()] != name_units[..] {
        return None;
    }
    let is_blank = |u: u16| u == b' ' as u16 || u == b'\t' as u16;
    let is_word = |u: u16| u < 128 && ((u as u8).is_ascii_alphanumeric() || u == b'_' as u16 || u == b'$' as u16);
    let mut names: Vec<String> = Vec::new();
    let mut i = col as isize - 1;
    loop {
        while i >= 0 && is_blank(units[i as usize]) {
            i -= 1;
        }
        if i < 0 || units[i as usize] != b'.' as u16 {
            break;
        }
        i -= 1;
        while i >= 0 && is_blank(units[i as usize]) {
            i -= 1;
        }
        let end = (i + 1) as usize;
        while i >= 0 && is_word(units[i as usize]) {
            i -= 1;
        }
        let name = String::from_utf16_lossy(&units[(i + 1) as usize..end]);
        if !re!(r"^[A-Za-z_$][\w$]*$").is_match(&name) {
            return None;
        }
        names.insert(0, name);
    }
    if names.is_empty() {
        None
    } else {
        Some(names)
    }
}

/// @param imp: the import of the first name; @param path: the names after it; @param r: the reference; @param ctx: the resolver's context.
fn imported_type_member(imp: &ImportMapping, path: &[String], r: &UnresolvedRef, ctx: &Ctx) -> Tri<NodeRef> {
    let file = resolve_import_path(&imp.source, &r.file_path, r.language, ctx);
    let found: Option<NodeRef>;
    let rest: Vec<String>;
    if imp.is_namespace {
        let w = want(false, true, &path[0], Some(&path[0]));
        let amb = AmbientWant { is_default: false, is_namespace: true, exported_name: &path[0], member_name: Some(&path[0]) };
        found = find_imported_export(&imp.source, file.as_deref(), &w, &amb, r, ctx);
        if let (1, Some(found)) = (path.len(), &found) {
            return Tri::Value(found.clone());
        }
        rest = path[1..].to_vec();
    } else {
        let exported_name = if imp.is_default { "default" } else { imp.exported_name.as_str() };
        let w = want(imp.is_default, false, exported_name, None);
        let amb = AmbientWant { is_default: imp.is_default, is_namespace: false, exported_name, member_name: None };
        found = find_imported_export(&imp.source, file.as_deref(), &w, &amb, r, ctx);
        rest = path.to_vec();
    }
    if let Some(found) = found {
        let member = if is_static_member_container_kind(found.kind) { container_member(&found, &rest, ctx) } else { None };
        let mut tail = vec![found.name.clone()];
        tail.extend(rest.iter().cloned());
        return match member.or_else(|| type_member_in(&found.file_path, &[], &tail, ctx)) {
            Some(m) => Tri::Value(m),
            None => Tri::Null,
        };
    }
    let namespace: Option<&str> = if imp.is_namespace {
        Some(path[0].as_str())
    } else if imp.is_default {
        None
    } else {
        Some(imp.exported_name.as_str())
    };
    let declaring = match (&file, namespace) {
        (Some(f), Some(ns)) => namespace_declaring_file(f, ns, r.language, ctx, 0),
        _ => None,
    };
    if let Some((dfile, dname)) = declaring {
        let mut tail = vec![dname];
        tail.extend(rest.iter().cloned());
        return match type_member_in(&dfile, &[], &tail, ctx) {
            Some(m) => Tri::Value(m),
            None => Tri::Null,
        };
    }
    let outside = file.is_none() && find_ambient_module_file(&imp.source, &r.file_path, ctx).is_none() && ctx.is_out_of_repo_import(&imp.source, &r.file_path, r.language);
    if outside {
        Tri::Null
    } else {
        Tri::Undefined
    }
}

/// @param head: the first name; @param path: the names after it; @param r: the reference; @param ctx: the resolver's context.
fn own_type_member(head: &str, path: &[String], r: &UnresolvedRef, ctx: &Ctx) -> Tri<NodeRef> {
    let blocks = namespace_blocks(&r.file_path, ctx);
    let mut scopes: Vec<Vec<String>> =
        blocks.iter().filter(|b| in_block(r.line, r.column, *b)).map(|b| b.path.split('.').map(|s| s.to_string()).collect()).collect();
    scopes.sort_by_key(|scope| std::cmp::Reverse(scope.len()));
    scopes.push(Vec::new());
    for scope in scopes {
        let mut qualified = scope.clone();
        qualified.push(head.to_string());
        if !has_namespace(&r.file_path, &qualified.join("."), ctx) && declarations_in(&r.file_path, &scope, head, ctx).is_empty() {
            continue;
        }
        let mut full = vec![head.to_string()];
        full.extend(path.iter().cloned());
        return match type_member_in(&r.file_path, &scope, &full, ctx) {
            Some(m) => Tri::Value(m),
            None => Tri::Null,
        };
    }
    Tri::Undefined
}

fn global_type_member(namespace: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let from_test = is_test_file(&r.file_path);
    let mut found: Vec<NodeRef> = ctx
        .get_nodes_by_name(&r.reference_name)
        .iter()
        .filter(|n| {
            if !is_ts_js_file(&n.file_path) || n.qualified_name != n.name || !MEMBER_DECLARATION_KINDS.contains(&n.kind) {
                return false;
            }
            if !from_test && is_test_file(&n.file_path) {
                return false;
            }
            let blocks = namespace_blocks(&n.file_path, ctx);
            innermost_block(n.start_line, n.start_column, &blocks).is_some_and(|b| b.global && b.path == namespace)
        })
        .cloned()
        .collect();
    found.sort_by_key(|n| types_first_key(n));
    found.into_iter().next()
}

/// `Ns.Inner.Type` written as a type reference, resolved through the namespace it names.
pub fn resolve_ts_qualified_type_ref(r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    if !r.is_kind(EdgeKind::References) || !is_esm_import_language(r.language) || !is_ts_js_file(&r.file_path) {
        return Tri::Undefined;
    }
    let Some(qualifier) = type_qualifier(r, ctx) else { return Tri::Undefined };
    let head = qualifier[0].clone();
    let mut path: Vec<String> = qualifier[1..].to_vec();
    path.push(r.reference_name.clone());
    let imports = ctx.get_import_mappings(&r.file_path, r.language);
    let imp = imports.iter().find(|m| m.local_name == head);
    let target: Tri<NodeRef> = if let Some(imp) = imp {
        imported_type_member(imp, &path, r, ctx)
    } else {
        if ts_global_scope(&r.file_path, ctx).is_some_and(|s| s.import_aliases.contains(&head)) {
            return Tri::Undefined;
        }
        match own_type_member(&head, &path, r, ctx) {
            Tri::Undefined => match global_type_member(&qualifier.join("."), r, ctx) {
                Some(m) => Tri::Value(m),
                None => Tri::Null,
            },
            other => other,
        }
    };
    match target {
        Tri::Undefined => Tri::Undefined,
        Tri::Null => Tri::Null,
        Tri::Value(t) => Tri::Value(ResolvedRef::new(r, t.id.clone(), 0.9, if imp.is_some() { ResolvedBy::Import } else { ResolvedBy::QualifiedName })),
    }
}

// -- Python --------------------------------------------------------------------------------------

fn python_package_binds(imp: &ImportMapping, from_file: &str, ctx: &Ctx) -> bool {
    if imp.is_namespace || imp.exported_name == "*" {
        return false;
    }
    let Some(package_file) = resolve_import_path(&imp.source, from_file, Language::Python, ctx) else { return false };
    if !re!(r"(?:^|/)__init__\.py$").is_match(&package_file) {
        return false;
    }
    exported(&package_file, &want(false, false, &imp.exported_name, None), Language::Python, ctx).is_some()
}

fn resolve_python_module_member(r: &UnresolvedRef, imports: &[ImportMapping], ctx: &Ctx) -> Option<ResolvedRef> {
    let dot_idx = r.reference_name.find('.').filter(|d| *d > 0)?;
    let receiver = &r.reference_name[..dot_idx];
    let member = r.reference_name[dot_idx + 1..].split('.').next().unwrap_or("");
    if member.is_empty() {
        return None;
    }
    let local_alias = python_function_module_alias(receiver, r, ctx);
    if let Some(local) = &local_alias {
        let local_path = resolve_import_path(local, &r.file_path, r.language, ctx);
        let target = match local_path {
            Some(p) if p != r.file_path => exported(&p, &want(false, false, member, None), Language::Python, ctx),
            _ => None,
        };
        return target.map(|t| imported(r, &t.id, 0.85));
    }
    // A from-import written inside a function binds the name only there; only a module-scope
    // from-import may answer a call from another function (upstream b700a3ee).
    let module_level = crate::name_matcher::python::python_module_import_keys(receiver, &r.file_path, ctx);
    for imp in imports {
        if !imp.is_namespace && !module_level.contains(&format!("{}:{}", imp.source, imp.exported_name)) {
            continue;
        }
        let spelled_out = imp.is_namespace
            && Some(imp.local_name.as_str()) == imp.source.rsplit('.').next()
            && imp.source.contains('.')
            && r.reference_name.starts_with(&format!("{}.", imp.source));
        if imp.local_name != receiver && !spelled_out {
            continue;
        }
        let module_name = if imp.exported_name == "*" { imp.local_name.as_str() } else { imp.exported_name.as_str() };
        let mut module_path = if imp.is_namespace {
            imp.source.clone()
        } else if imp.source.ends_with('.') {
            format!("{}{module_name}", imp.source)
        } else {
            format!("{}.{module_name}", imp.source)
        };
        let from = if spelled_out { imp.source.len() + 1 } else { dot_idx + 1 };
        let mut rest: Vec<String> = r.reference_name[from..].split('.').map(|s| s.to_string()).collect();
        if !imp.is_namespace && python_package_binds(imp, &r.file_path, ctx) {
            continue;
        }
        let Some(mut resolved_path) = resolve_import_path(&module_path, &r.file_path, r.language, ctx) else { continue };
        if resolved_path == r.file_path {
            continue;
        }
        let bound = |file: &str, name: &str| -> Option<NodeRef> { exported(file, &want(false, false, name, None), Language::Python, ctx) };
        if r.is_kind(EdgeKind::Calls) && rest.len() > 1 {
            while rest.len() > 1 {
                let Some(sub) = resolve_import_path(&format!("{module_path}.{}", rest[0]), &r.file_path, r.language, ctx) else { break };
                module_path = format!("{module_path}.{}", rest.remove(0));
                resolved_path = sub;
            }
            let head = bound(&resolved_path, &rest[0]);
            let mut target: Option<NodeRef> = None;
            if rest.len() == 1 {
                target = head.filter(|h| matches!(h.kind, NodeKind::Function | NodeKind::Class));
            } else if rest.len() == 2 {
                if let Some(h) = head.filter(|h| h.kind == NodeKind::Class) {
                    target = ctx
                        .get_nodes_in_file(&h.file_path)
                        .iter()
                        .find(|n| n.kind == NodeKind::Method && n.name == rest[1] && n.qualified_name == format!("{}::{}", h.qualified_name, rest[1]))
                        .cloned();
                }
            }
            if let Some(t) = target {
                return Some(imported(r, &t.id, 0.85));
            }
            continue;
        }
        if let Some(t) = bound(&resolved_path, &rest[0]) {
            return Some(imported(r, &t.id, 0.85));
        }
    }
    None
}

/// The file a plain module import names. @param r: the import; @param imports: the bindings of its file; @param ctx: the resolver's context.
fn resolve_module_import_to_file(r: &UnresolvedRef, imports: &[ImportMapping], ctx: &Ctx) -> Option<ResolvedRef> {
    if !r.is_kind(EdgeKind::Imports) || r.reference_name.contains('.') {
        return None;
    }
    for imp in imports {
        if imp.local_name != r.reference_name {
            continue;
        }
        let module_path = if imp.is_namespace || imp.is_default {
            imp.source.clone()
        } else if r.language == Language::Python {
            if python_package_binds(imp, &r.file_path, ctx) {
                continue;
            }
            let module_name = if imp.exported_name == "*" { imp.local_name.as_str() } else { imp.exported_name.as_str() };
            let dot = if imp.source.ends_with('.') { "" } else { "." };
            format!("{}{dot}{module_name}", imp.source)
        } else {
            continue;
        };
        if let Some(declaring) = declared_module_file(&module_path, r, ctx) {
            return Some(imported(r, &declaring.id, 0.9));
        }
        if let Some(resolved) = resolve_import_path(&module_path, &r.file_path, r.language, ctx).filter(|p| *p != r.file_path) {
            if let Some(file_node) = file_node_of(&resolved, ctx) {
                return Some(imported(r, &file_node.id, 0.9));
            }
        }
    }
    None
}

fn resolve_python_absolute_module(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    // A dotted `import a.b.c` names its module's full path, and so does the module a
    // from-import names, dotted or not (`from loader import X`, 23a80a84).
    if !r.is_kind(EdgeKind::Imports) {
        return None;
    }
    if !r.reference_name.contains('.') && !crate::name_matcher::is_python_from_import_module(r, ctx) {
        return None;
    }
    python_module_file_node(&r.reference_name, &r.file_path, ctx).map(|hit| imported(r, &hit.id, 0.9))
}

// -- Lua -----------------------------------------------------------------------------------------

/// @param r: the reference; @param ctx: the resolver's context.
fn resolve_lua_require(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let name = &r.reference_name;
    if name.is_empty() {
        return None;
    }
    let base = if name.contains('.') { name.replace('.', "/") } else { name.clone() };
    let suffixes = [format!("{base}.lua"), format!("{base}.luau"), format!("{base}/init.lua"), format!("{base}/init.luau")];
    let by_basename = lua_basename_index(ctx);
    let shared = |a: &str, b: &str| a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
    for suffix in &suffixes {
        let key = suffix.rsplit('/').next().unwrap_or("");
        let candidates = by_basename.get(key).cloned().unwrap_or_default();
        let mut matches: Vec<String> = candidates.into_iter().filter(|f| f == suffix || f.ends_with(&format!("/{suffix}"))).collect();
        if matches.is_empty() {
            continue;
        }
        matches.sort_by_key(|file| std::cmp::Reverse(shared(file, &r.file_path)));
        let best = &matches[0];
        if *best == r.file_path {
            continue;
        }
        if let Some(file_node) = file_node_of(best, ctx) {
            return Some(imported(r, &file_node.id, 0.9));
        }
    }
    None
}

// -- Object literals -----------------------------------------------------------------------------

fn resolve_object_literal_alias(container: &Node, member: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    if !matches!(container.kind, NodeKind::Constant | NodeKind::Variable) || !super::exports::is_js_family_path(&container.file_path) {
        return None;
    }
    resolve_object_literal_binding(container, member, r, ctx).map(|mut resolved| {
        resolved.confidence = 0.9;
        resolved.resolved_by = ResolvedBy::Import;
        resolved
    })
}

/// @param value: the imported variable. @param r: the call. @param local_name: its name in this file. @param ctx: the resolver's context.
fn resolve_imported_instance_member(value: &Node, r: &UnresolvedRef, local_name: &str, ctx: &Ctx) -> Option<ResolvedRef> {
    if !r.is_kind(EdgeKind::Calls) || !matches!(value.kind, NodeKind::Constant | NodeKind::Variable) {
        return None;
    }
    let member = &r.reference_name[local_name.len() + 1..];
    if member.is_empty() || member.contains('.') {
        return None;
    }
    let source = ctx.read_file(&value.file_path)?;
    if source.is_empty() {
        return None;
    }
    let lines: Vec<&str> = source.split('\n').collect();
    let from = (value.start_line as usize).saturating_sub(1).min(lines.len());
    let to = (value.end_line as usize).min(lines.len());
    let decl_slice = if from < to { lines[from..to].join("\n") } else { String::new() };
    for pattern in local_receiver_type_patterns(value.language, &value.name).iter() {
        let Some(m) = pattern.captures(&decl_slice) else { continue };
        let Some(raw) = m.text(1).filter(|s| !s.is_empty()) else { continue };
        // A Python value's class, read in the value's own file, must hold as the local scan's does
        // (upstream 5969542c): an outside module's `requests.Session()` types nothing.
        if value.language == Language::Python {
            let mut at = r.clone();
            at.file_path = value.file_path.clone();
            at.language = value.language;
            if !crate::name_matcher::python::python_pattern_type_holds(m.text(0).unwrap_or(""), raw, &at, ctx) {
                continue;
            }
        }
        let Some(type_name) = normalize_inferred_type_name(raw) else { continue };
        let declaring = if is_esm_import_language(value.language) {
            let mut at = r.clone();
            at.file_path = value.file_path.clone();
            at.language = value.language;
            Some(ts_imported_type_file(raw, &at, ctx).unwrap_or_else(|| value.file_path.clone()))
        } else {
            None
        };
        if let Some(resolved) = resolve_method_on_type(&type_name, member, r, ctx, (0.85, ResolvedBy::InstanceMethod), declaring.as_deref(), 0) {
            return Some(resolved);
        }
    }
    None
}

// -- Rust ------------------------------------------------------------------------------------

/// Resolve a Rust qualified reference `A::B::C` to the item module `A::B` holds by the name `C`
/// (`rust_path_target` walks the modules as Rust does). This is the Rust analog of
/// `resolve_python_module_member` / `resolve_go_cross_package_reference` and the precise answer to
/// common-name re-exports (`pub use self::read::read`) that name-matching can't disambiguate.
/// `None` when the prefix isn't a module path the project holds (e.g. `Widget::new` — `Widget` is
/// a struct, not a module), so associated-function calls and enum-variant paths fall through
/// untouched.
fn resolve_rust_path_reference(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let target = rust_path_target(r, ctx)?;
    Some(imported(r, &target.id, 0.9))
}

// -- Go --------------------------------------------------------------------------------------

fn find_go_package_member(member_name: &str, imp: &ImportMapping, r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let pkg_dir = ctx.get_go_package_dir(&imp.source, Some(&r.file_path))?;
    for node in ctx.get_nodes_by_name(member_name).iter() {
        // A method is no member of its package: `pkg.Infof` is the package's function, never a
        // method `(*Logger).Infof` declared beside it.
        if node.language != Language::Go || node.is_exported != Some(true) || node.kind == NodeKind::Method {
            continue;
        }
        if posix::dirname(&node.file_path.replace('\\', "/")) == pkg_dir {
            return Some(imported(r, &node.id, 0.9));
        }
    }
    None
}

fn resolve_go_cross_package_reference(r: &UnresolvedRef, imports: &[ImportMapping], ctx: &Ctx) -> Option<ResolvedRef> {
    let Some(dot_idx) = r.reference_name.find('.').filter(|d| *d > 0) else {
        let imp = go_ref_qualifier(r, ctx)?;
        return find_go_package_member(&r.reference_name, &imp, r, ctx);
    };
    let receiver = &r.reference_name[..dot_idx];
    let member_name = &r.reference_name[dot_idx + 1..];
    if member_name.is_empty() {
        return None;
    }
    go_ref_qualifier(r, ctx)?;
    for imp in imports {
        if imp.local_name != receiver {
            continue;
        }
        if let Some(found) = find_go_package_member(member_name, imp, r, ctx) {
            return Some(found);
        }
    }
    None
}

// -- Reachability of ambient modules ---------------------------------------------------------

/// Can a reference written in its file reach the ambient module `specifier` declared in
/// `declaring_file`?
pub fn reaches_ambient_module(r: &UnresolvedRef, specifier: &str, declaring_file: &str, ctx: &Ctx) -> bool {
    let answers = declaring_file_answers(declaring_file, &r.file_path, ctx);
    if answers && is_in_module_block(&r.file_path, r.line, r.column, specifier, ctx) {
        return true;
    }
    let mappings = ctx.get_import_mappings(&r.file_path, r.language);
    let relative = |source: &str| source.starts_with('.') || source.starts_with('/');
    let leads_to = |source: &str, through: &dyn Fn(&str) -> bool| -> bool {
        if source == specifier {
            return answers;
        }
        if !relative(source) {
            return false;
        }
        match resolve_import_path(source, &r.file_path, r.language, ctx) {
            Some(file) => file == declaring_file || through(&file),
            None => false,
        }
    };
    let head = r.reference_name.split('.').next().unwrap_or("");
    if let Some(binding) = mappings.iter().find(|m| m.local_name == head) {
        return leads_to(&binding.source, &|file| ctx.get_import_mappings(file, r.language).iter().any(|m| m.source == specifier));
    }
    let last_name_kind = matches!(
        r.reference_kind,
        codegraph_types::ReferenceKind::Edge(
            EdgeKind::References | EdgeKind::Extends | EdgeKind::Implements | EdgeKind::TypeOf | EdgeKind::Returns | EdgeKind::Instantiates
        )
    );
    last_name_kind && mappings.iter().any(|m| leads_to(&m.source, &|_| false))
}

// -- The resolver --------------------------------------------------------------------------------

/// Resolve a reference through the file's imports.
pub fn resolve_via_import(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    if let Some(module_file) = js_module_file(r, ctx) {
        if let Some(file_node) = file_node_of(&module_file, ctx) {
            return Some(imported(r, &file_node.id, 0.9));
        }
    }
    if is_dart_import_ref(r) {
        let file = dart_directive_file(&r.file_path, &r.reference_name, ctx);
        let file_node = file.filter(|f| *f != r.file_path).and_then(|f| file_node_of(&f, ctx));
        return file_node.map(|n| imported(r, &n.id, 0.9));
    }
    if matches!(r.language, Language::C | Language::Cpp) && r.is_kind(EdgeKind::Imports) {
        let slash = r.file_path.rfind('/');
        let from_dir = slash.map_or("", |s| &r.file_path[..s]);
        let sibling_path = posix::normalize(&if from_dir.is_empty() { r.reference_name.clone() } else { format!("{from_dir}/{}", r.reference_name) });
        let sibling_base = sibling_path.rsplit('/').next().unwrap_or("").to_string();
        if let Some(sibling) = ctx.get_nodes_by_name(&sibling_base).iter().find(|n| n.kind == NodeKind::File && n.file_path == sibling_path) {
            return Some(imported(r, &sibling.id, 0.92));
        }
        let resolved_path = resolve_import_path(&r.reference_name, &r.file_path, r.language, ctx)?;
        return file_node_by_path(&resolved_path, ctx).map(|n| imported(r, &n.id, 0.9));
    }
    if is_cobol_copybook_ref(r) {
        let resolved_path = resolve_import_path(&r.reference_name, &r.file_path, r.language, ctx)?;
        return file_node_by_path(&resolved_path, ctx).map(|n| imported(r, &n.id, 0.9));
    }
    if is_php_include_path_ref(r) {
        if let Some(resolved_path) = resolve_php_include_path(&r.reference_name, &r.file_path, ctx) {
            if let Some(n) = file_node_by_path(&resolved_path, ctx) {
                return Some(imported(r, &n.id, 0.9));
            }
        }
        return None;
    }
    if is_nix_path_import_ref(r) {
        let resolved_path = resolve_import_path(&r.reference_name, &r.file_path, r.language, ctx)?;
        return file_node_by_path(&resolved_path, ctx).map(|n| imported(r, &n.id, 0.9));
    }
    let imports = ctx.get_import_mappings(&r.file_path, r.language);
    if imports.is_empty() && ctx.read_file(&r.file_path).is_none() {
        return None;
    }
    // A bare Python name reads only the imports that bind it where it is: a from-import inside
    // another function doesn't (upstream d2f3f07e).
    let imports = crate::name_matcher::python::python_bare_imports_in_scope(r, imports, ctx);
    if r.language == Language::Go {
        if let Some(go) = resolve_go_cross_package_reference(r, &imports, ctx) {
            return Some(go);
        }
    }
    if matches!(r.language, Language::Java | Language::Kotlin) {
        if let Some(java) = resolve_java_imported_reference(r, &imports, ctx) {
            return Some(java);
        }
    }
    if r.language == Language::Python {
        if let Some(py) = resolve_python_module_member(r, &imports, ctx) {
            return Some(py);
        }
        if let Some(py) = resolve_python_absolute_module(r, ctx) {
            return Some(py);
        }
    }
    if r.language == Language::Rust && r.reference_name.contains("::") {
        if let Some(rs) = resolve_rust_path_reference(r, ctx) {
            return Some(rs);
        }
    }
    if matches!(r.language, Language::Lua | Language::Luau) && r.is_kind(EdgeKind::Imports) {
        if let Some(lua) = resolve_lua_require(r, ctx) {
            return Some(lua);
        }
    }
    if matches!(r.language, Language::Python | Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Jsx | Language::ArkTs) {
        if let Some(module_file) = resolve_module_import_to_file(r, &imports, ctx) {
            return Some(module_file);
        }
    }
    if r.language == Language::Kotlin && !r.is_kind(EdgeKind::Imports) {
        if let Some(aliased) = resolve_jvm_alias(r, &imports, ctx) {
            return Some(aliased);
        }
    }
    for imp in imports.iter() {
        if imp.local_name == r.reference_name || r.reference_name.starts_with(&format!("{}.", imp.local_name)) {
            let resolved_path = resolve_import_path(&imp.source, &r.file_path, r.language, ctx);
            let bare = is_bare_module_specifier(&imp.source, r.language);
            if resolved_path.is_some() || bare {
                let exported_name = if imp.is_default { "default" } else { imp.exported_name.as_str() };
                let member_read = !imp.is_namespace && r.reference_name.starts_with(&format!("{}.", imp.local_name));
                let member_name = if imp.is_namespace { Some(r.reference_name.replacen(&format!("{}.", imp.local_name), "", 1)) } else { None };
                let w = want(imp.is_default, imp.is_namespace, exported_name, member_name.as_deref());
                let amb = AmbientWant { is_default: imp.is_default, is_namespace: imp.is_namespace, exported_name, member_name: member_name.as_deref() };
                let target = find_imported_export(&imp.source, resolved_path.as_deref(), &w, &amb, r, ctx);
                // A name the module exports as a module namespace (`export * as ns from './m'`, or
                // zod's `import * as z from './external.js'; export { z }`) is that module, as
                // `import * as` of it is (upstream bff60e89, their #2951): `z.ipv4()` is what the
                // module exports as `ipv4` and nothing else, and the import links the module's file.
                let namespace = if target.is_none() && !imp.is_namespace && !imp.is_default && is_esm_import_language(r.language) {
                    resolved_path.as_deref().and_then(|path| namespace_export_module(path, exported_name, r.language, ctx, 0, &mut HashSet::new()))
                } else {
                    None
                };
                if let Some(namespace) = namespace {
                    if member_read {
                        let member = &r.reference_name[imp.local_name.len() + 1..];
                        let w = want(false, true, member.split('.').next().unwrap_or(""), Some(member));
                        if let Some(found) = find_exported_symbol(&namespace, &w, r.language, ctx, &mut HashSet::new(), 0) {
                            return Some(imported(r, &found.id, 0.9));
                        }
                    } else if r.is_kind(EdgeKind::Imports) {
                        if let Some(file_node) = ctx.get_nodes_in_file(&namespace).iter().find(|n| n.kind == NodeKind::File) {
                            return Some(imported(r, &file_node.id, 0.9));
                        }
                    }
                    continue;
                }
                // `named.second()` through a default binding is the export named `second`.
                // Where the module states no default, that name comes first: the binding found
                // so far is only the guess at the first export.
                let through_default = member_read && imp.is_default && is_esm_import_language(r.language);
                let exported = if through_default {
                    let member = &r.reference_name[imp.local_name.len() + 1..];
                    let w = want(false, true, exported_name, Some(member));
                    let amb = AmbientWant { is_default: false, is_namespace: true, exported_name, member_name: Some(member) };
                    find_imported_export(&imp.source, resolved_path.as_deref(), &w, &amb, r, ctx)
                } else {
                    None
                };
                let guessed = through_default && target.as_ref().is_none_or(|t| !is_stated_default_export(t, ctx));
                if guessed {
                    if let Some(exported) = &exported {
                        return Some(imported(r, &exported.id, 0.9));
                    }
                }
                if let Some(target) = target {
                    if member_read {
                        if let Some(member) = resolve_static_member(&target, r, &imp.local_name, ctx) {
                            return Some(imported(r, &member.id, 0.9));
                        }
                        if matches!(target.kind, NodeKind::Constant | NodeKind::Variable) {
                            let member = r.reference_name[imp.local_name.len() + 1..].split('.').next().unwrap_or("");
                            if !member.is_empty() {
                                if let Some(literal) = resolve_object_literal_member(&target, member, r, ctx, 0.9, ResolvedBy::Import) {
                                    return Some(literal);
                                }
                                if let Some(alias) = resolve_object_literal_alias(&target, member, r, ctx) {
                                    return Some(alias);
                                }
                            }
                        }
                        if let Some(instance) = resolve_imported_instance_member(&target, r, &imp.local_name, ctx) {
                            return Some(instance);
                        }
                        // `module.exports = main; module.exports.extra = …`, then `named.extra()`.
                        if let Some(exported) = &exported {
                            return Some(imported(r, &exported.id, 0.9));
                        }
                        if r.language == Language::Python {
                            return None;
                        }
                        // A member of the guess at the module's first export is no member of the module.
                        if guessed {
                            continue;
                        }
                        // Nor is a member of a FUNCTION imported by name a call of the function:
                        // `stream.onAbort()` after `import { stream } from './streaming'` reads a
                        // property of the function object (upstream 34ce0f49, their #2953), which a
                        // namespace merged with the function may declare (vscode's
                        // `observableFromEvent.batchEventsGlobally()`). `fn.call(…)` and
                        // `fn.apply(…)` run it, and `fn.bind(…)` hands it on.
                        let member = &r.reference_name[imp.local_name.len() + 1..];
                        if target.kind == NodeKind::Function
                            && !imp.is_default
                            && is_esm_import_language(r.language)
                            && !re!(r"^(?:call|apply|bind)$").is_match(member)
                        {
                            let merged = if has_namespace(&target.file_path, &target.name, ctx) {
                                let path: Vec<String> = member.split('.').map(str::to_string).collect();
                                type_member_in(&target.file_path, std::slice::from_ref(&target.name), &path, ctx)
                            } else {
                                None
                            };
                            if let Some(merged) = merged {
                                return Some(imported(r, &merged.id, 0.9));
                            }
                            continue;
                        }
                    }
                    return Some(imported(r, &target.id, 0.9));
                }
            }
        }
    }
    if r.is_kind(EdgeKind::Imports) && is_esm_import_language(r.language) {
        let source = re_export_source(&r.reference_name, r, ctx);
        let resolved_path = source.and_then(|s| resolve_import_path(&s, &r.file_path, r.language, ctx));
        let target = resolved_path.and_then(|p| exported(&p, &want(false, false, &r.reference_name, None), r.language, ctx));
        if let Some(target) = target {
            return Some(imported(r, &target.id, 0.9));
        }
    }
    None
}

/// `context.resolveImport`: the import resolution a reference's own edge gets, falling back to
/// the file-path matcher for a C/C++ `#include` the import resolver cannot place — linked by
/// the end of its path, as name matching does. A standard header is never the project's.
pub fn resolve_import(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    resolve_via_import(r, ctx).or_else(|| {
        if matches!(r.language, Language::C | Language::Cpp)
            && r.is_kind(EdgeKind::Imports)
            && !is_external_import(&r.reference_name, r.language, ctx, ExternalOpts::default())
        {
            match_by_file_path(r, ctx)
        } else {
            None
        }
    })
}

// -- Out-of-repo bindings and binding tails ----------------------------------------------------

/// Does the file bind this reference's name to an import from outside the repo?
pub fn is_bound_to_out_of_repo_import(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let name = &r.reference_name;
    if name.contains("::") || name.contains('.') {
        return false;
    }
    // (A 2015-edition crate-relative path can shadow a stdlib root with a local module of the
    // same name: a `use core::…` with a `mod core;` is the crate's.)
    if r.language == Language::Rust {
        return is_rust_name_from_std(r, ctx);
    }
    if !is_esm_import_language(r.language) {
        return false;
    }
    for imp in ctx.get_import_mappings(&r.file_path, r.language).iter() {
        if &imp.local_name != name {
            continue;
        }
        return is_external_import(&imp.source, r.language, ctx, ExternalOpts { from_file: Some(&r.file_path), ..ExternalOpts::default() })
            && resolve_import_path(&imp.source, &r.file_path, r.language, ctx).is_none()
            && !ambient_module_declares(&imp.source, &imp.exported_name, imp.is_default, r, ctx);
    }
    false
}

fn is_identifier(s: &str) -> bool {
    re!(r"^[A-Za-z_$][\w$]*$").is_match(s)
}

crate::name_matcher::util::memo_map!(ProjectFolderSuffixMemo, String, std::rc::Rc<HashSet<String>>);

fn project_folder_suffixes(ctx: &Ctx) -> std::rc::Rc<HashSet<String>> {
    crate::name_matcher::util::memoized::<ProjectFolderSuffixMemo>(ctx, String::new(), || {
        let mut folders: HashSet<String> = HashSet::new();
        for file in ctx.get_all_files() {
            let mut i = file.rfind('/');
            while let Some(at) = i.filter(|a| *a > 0) {
                let folder = &file[..at];
                if folders.contains(folder) {
                    break;
                }
                folders.insert(folder.to_string());
                i = file[..at].rfind('/');
            }
        }
        let mut suffixes: HashSet<String> = HashSet::new();
        for folder in &folders {
            let mut start = 0usize;
            loop {
                suffixes.insert(folder[start..].to_string());
                match folder[start..].find('/') {
                    Some(p) => start += p + 1,
                    None => break,
                }
            }
        }
        std::rc::Rc::new(suffixes)
    })
}

fn is_project_python_module(source: &str, ctx: &Ctx) -> bool {
    if source.starts_with('.') {
        return true;
    }
    let folders = project_folder_suffixes(ctx);
    let module_path = source.replace('.', "/");
    let slash = module_path.rfind('/');
    folders.contains(&module_path) || slash.is_some_and(|s| s > 0 && folders.contains(&module_path[..s]))
}

/// A Python import source as a project-relative module path (`.sibling` → `dir/sibling`).
pub fn python_module_path(source: &str, from_file: &str) -> Option<String> {
    let name = source.trim_start_matches('.');
    let dots = source.len() - name.len();
    if dots == 0 {
        return Some(name.replace('.', "/"));
    }
    let up = "../".repeat(dots - 1);
    let module_path = posix::join(&[&posix::dirname(from_file), &up, &name.replace('.', "/")]);
    if module_path == ".." || module_path.starts_with("../") {
        None
    } else {
        Some(module_path)
    }
}

fn python_import_binding_tail(r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if !is_identifier(&r.reference_name) {
        return None;
    }
    let imports = ctx.get_import_mappings(&r.file_path, Language::Python);
    let binding = imports.iter().find(|m| m.local_name == r.reference_name)?;
    if is_external_import(&binding.source, Language::Python, ctx, ExternalOpts::default()) {
        return None;
    }
    let declared = if binding.is_namespace { binding.source.rsplit('.').next().unwrap_or("").to_string() } else { binding.exported_name.clone() };
    if declared == binding.local_name && (binding.is_namespace || !is_project_python_module(&binding.source, ctx)) {
        return None;
    }
    let module_path = python_module_path(&binding.source, &r.file_path)?;
    let tail = module_tail(&module_path);
    if tail.is_empty() {
        None
    } else {
        Some(tail)
    }
}

fn local_type_binding(receiver: &str, r: &UnresolvedRef, ctx: &Ctx, mappings: &[ImportMapping]) -> Option<ImportMapping> {
    if mappings.is_empty() {
        return None;
    }
    let mut decl = GoReceiverDecl::default();
    let ty = infer_local_receiver_type(receiver, r, ctx, Some(&mut decl))?;
    let raw = decl.raw.filter(|s| !s.is_empty())?;
    if array_element_type(&ty).is_some()
        && crate::js_builtins::JS_ARRAY_METHODS.contains(r.reference_name.get(receiver.len() + 1..).unwrap_or(""))
    {
        return None;
    }
    let head = re!(r"[.<\[\s]").split(&raw).into_iter().next().unwrap_or("").to_string();
    mappings.iter().find(|m| m.local_name == head).cloned()
}

/// The tail a reference that failed to resolve is parked under, when not the one its name gives.
pub fn import_binding_tail(r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if r.language == Language::Python {
        return python_import_binding_tail(r, ctx);
    }
    if !is_esm_import_language(r.language) {
        return None;
    }
    let receiver: Option<String> = if r.is_kind(EdgeKind::Imports) {
        None
    } else {
        re!(r"^([A-Za-z_$][\w$]*)\.[A-Za-z_$][\w$]*$").captures(&r.reference_name).and_then(|c| c.text(1).map(|s| s.to_string()))
    };
    let name = receiver.clone().unwrap_or_else(|| r.reference_name.clone());
    if receiver.is_none() && !is_identifier(&name) {
        return None;
    }
    let mappings = ctx.get_import_mappings(&r.file_path, r.language);
    let binding = mappings.iter().find(|m| m.local_name == name).cloned().or_else(|| match &receiver {
        Some(rc) if r.is_kind(EdgeKind::Calls) => local_type_binding(rc, r, ctx, &mappings),
        _ => None,
    })?;
    if is_external_import(&binding.source, r.language, ctx, ExternalOpts { from_file: Some(&r.file_path), ..ExternalOpts::default() })
        && !ctx.get_nearest_aliases(&r.file_path).is_some_and(|a| a.patterns.iter().any(|p| !p.prefix.is_empty() && binding.source.starts_with(&p.prefix)))
        && !names_own_config_module(&binding.source, &r.file_path, r.language, ctx)
    {
        return None;
    }
    let module_path = if binding.source.starts_with('.') { posix::join(&[&posix::dirname(&r.file_path), &binding.source]) } else { binding.source.clone() };
    let tail = module_tail(&module_path);
    if tail.is_empty() {
        return None;
    }
    if receiver.is_none() && !binding.is_default && !binding.is_namespace && binding.exported_name == binding.local_name {
        let module_file = resolve_import_path(&binding.source, &r.file_path, r.language, ctx)?;
        if !ctx.is_indexed_file(&module_file) || !module_reference_keys(&module_file).contains(&tail) {
            return None;
        }
        if exported(&module_file, &want(false, false, &binding.exported_name, None), r.language, ctx).is_some() {
            return None;
        }
    }
    Some(tail)
}

/// The module's default export.
pub fn module_default_export(file_path: &str, language: Language, ctx: &Ctx) -> Option<NodeRef> {
    exported(file_path, &want(true, false, "default", None), language, ctx)
}

pub fn is_js_family_file(file_path: &str) -> bool {
    super::exports::is_js_family_path(file_path)
}

pub fn is_module_binding_name(name: &str) -> bool {
    is_identifier(name)
}
