//! Ruby scope rules: a bare call reaches a method of the enclosing class, its superclasses and
//! the modules it mixes in.

use super::lang_shape::RefShape;
use super::util::*;
use crate::ctx::Ctx;
use crate::types::{NodeRef, UnresolvedRef};
use codegraph_jsre::re;
use codegraph_types::{Language, Node, NodeKind};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

memo_map!(RubyAncestryMemo, String, Rc<indexmap::IndexSet<String>>);
memo_map!(RubyMixinsMemo, String, Rc<RubyMixins>);
memo_map!(RubyMethodOwnersMemo, String, Rc<HashMap<String, Vec<NodeRef>>>);
memo_map!(RubyFileScopesMemo, String, Rc<Vec<NodeRef>>);
memo_map!(RubyTestSuitesMemo, String, Option<Rc<str>>);
memo_map!(RubyClassMethodsMemo, String, Option<NodeRef>);
memo_map!(RubyConstantNamesMemo, (), Rc<HashMap<String, indexmap::IndexSet<String>>>);
memo_map!(RubyConstantsEndingMemo, String, Rc<RubyConstantsEnding>);

/// The test suite a Ruby file runs in: its path up to the first `test`, `tests`, `spec` or `specs`
/// folder, or None for a file in none (production code, and the test helpers a library ships, like
/// `lib/…/testing/`). A folder of that name inside `lib/` or `app/` is code: railties'
/// `lib/rails/commands/test/` is the `rails test` command.
fn ruby_test_suite(file_path: &str, ctx: &Ctx) -> Option<Rc<str>> {
    memoized::<RubyTestSuitesMemo>(ctx, file_path.to_string(), || {
        let m = re!(r"(?:^|/)(?:tests?|specs?)/").find(file_path)?;
        if re!(r"(?:^|/)(?:lib|app)/").is_match(&file_path[..m.start() + 1]) {
            return None;
        }
        Some(Rc::from(&file_path[..m.end() - 1]))
    })
}

/// Whether a Ruby declaration is one that code in `file_path` runs with. What a test suite declares
/// exists only in that suite's runs: rails' activemodel tests load their own `Topic`, never
/// activerecord's `Topic < ActiveRecord::Base`, and production code none of them. The test helpers
/// a library ships (`ActiveSupport::Testing::Assertions`) are no suite's.
pub fn is_ruby_declaration_visible(decl: &Node, file_path: &str, ctx: &Ctx) -> bool {
    match ruby_test_suite(&decl.file_path, ctx) {
        None => true,
        Some(suite) => ruby_test_suite(file_path, ctx).is_some_and(|here| here == suite),
    }
}

/// Which declarations code in `file_path` runs with ([`is_ruby_declaration_visible`]), as a memo key.
fn ruby_run_of(file_path: &str, ctx: &Ctx) -> String {
    ruby_test_suite(file_path, ctx).map(|s| s.to_string()).unwrap_or_default()
}

/// Whether `decl` counts when read `from` a file (every declaration counts when no file is given).
fn ruby_visible_from(decl: &Node, from: Option<&str>, ctx: &Ctx) -> bool {
    from.is_none_or(|from| is_ruby_declaration_visible(decl, from, ctx))
}

/// The Ruby classes and modules of the qualified name `qn`. One written from the top level,
/// `class ::ApplicationController`, is indexed with its `::` (`::ApplicationController`), and is the
/// top-level constant all the same.
fn ruby_namespaces_named(qn: &str, ctx: &Ctx) -> Vec<NodeRef> {
    let mut found: Vec<NodeRef> = ctx.get_nodes_by_qualified_name(qn).iter().filter(|n| is_ruby_namespace(n)).cloned().collect();
    if !qn.contains("::") {
        found.extend(ctx.get_nodes_by_name(&format!("::{qn}")).iter().filter(|n| is_ruby_namespace(n)).cloned());
    }
    found
}

/// What one Ruby class or module declaration mixes in, found by constant lookup from its own body.
#[derive(Clone)]
pub struct RubyMixins {
    pub prepended: Vec<String>,
    pub included: Vec<String>,
    pub extended: Vec<String>,
    /// What a concern's `included do … end` extends the class that includes it with.
    pub extended_when_included: Vec<String>,
    pub superclass: Option<String>,
}

/// Is the method `method` one a bare call inside the class around the reference can reach?
pub fn is_ruby_method_in_scope(method: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(cut) = method.qualified_name.rfind("::") else { return true };
    let Some(here) = ruby_innermost_scope(r, ctx) else { return true };
    if here.kind != NodeKind::Class {
        return true;
    }
    is_ruby_declaration_visible(method, &r.file_path, ctx)
        && ruby_ancestry(&here.qualified_name, ctx, false, Some(&r.file_path)).contains(&method.qualified_name[..cut])
}

/// Of the methods a bare Ruby call in an instance method can mean, the one Ruby runs: a bare call
/// is a call on `self`, and Ruby takes the method from the first of the class's ancestors that
/// declares it. rails' `render` in an `ActionView::TestCase` is `TestCase::Behavior`'s, which comes
/// before the `RenderingHelper` that `Behavior` includes. Only when that order holds whatever order
/// the files load in: the first owner has every other one among its own ancestors. None when the
/// call is in no instance method of a class, or no candidate is a method of its ancestry.
pub fn ruby_first_in_ancestry(candidates: &[NodeRef], r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    if candidates.len() < 2 {
        return None;
    }
    let caller = ctx.node_by_id(&r.from_node_id)?;
    if caller.kind != NodeKind::Method || caller.language != Language::Ruby || caller.is_static == Some(true) {
        return None;
    }
    let here = ruby_innermost_scope(r, ctx)?;
    if here.kind != NodeKind::Class {
        return None;
    }
    // One the reference may not link to (production code to a test helper's `test_case.rb`, a
    // test to another suite's) is out of the running.
    let mut by_owner: indexmap::IndexMap<String, Vec<NodeRef>> = indexmap::IndexMap::new();
    for c in candidates {
        let cut = c.qualified_name.rfind("::")?;
        if c.kind != NodeKind::Method || c.is_static == Some(true) {
            return None;
        }
        if !super::visibility::is_visible_across_files(c, r, ctx) || !is_ruby_declaration_visible(c, &r.file_path, ctx) {
            continue;
        }
        by_owner.entry(c.qualified_name[..cut].to_string()).or_default().push(Rc::clone(c));
    }
    for owner in ruby_ancestry(&here.qualified_name, ctx, true, Some(&r.file_path)).iter() {
        let Some(methods) = by_owner.get(owner) else { continue };
        let below = ruby_ancestry(owner, ctx, true, Some(&r.file_path));
        return if by_owner.keys().all(|other| below.contains(other)) {
            methods.iter().find(|m| m.file_path == r.file_path).or_else(|| methods.first()).cloned()
        } else {
            None
        };
    }
    None
}

fn is_ruby_namespace(n: &Node) -> bool {
    n.language == Language::Ruby && matches!(n.kind, NodeKind::Class | NodeKind::Module)
}

fn unshift(list: &mut Vec<String>, names: Vec<String>) {
    if names.is_empty() {
        return;
    }
    let mut combined = names;
    combined.append(list);
    *list = combined;
}

/// Mixins of one declaration, from its own body only. A nested class keeps its own. The module
/// mixed in last is first in the list.
fn ruby_mixins_of(decl: &Node, ctx: &Ctx) -> Rc<RubyMixins> {
    memoized::<RubyMixinsMemo>(ctx, decl.id.clone(), || {
        let q = decl.qualified_name.as_str();
        let mut found = RubyMixins { prepended: Vec::new(), included: Vec::new(), extended: Vec::new(), extended_when_included: Vec::new(), superclass: None };
        let lines = lines_of(ctx, &decl.file_path);
        let head = lines.get((decl.start_line as usize).wrapping_sub(1)).cloned().unwrap_or_default();
        if let Some(sup) = re!(r"^\s*class\s+[\w:]+\s*<\s*(::)?([A-Z][\w:]*)").captures(&head) {
            let scope = if sup.text(1).is_some() || !q.contains("::") { "" } else { q.rfind("::").map(|i| &q[..i]).unwrap_or("") };
            found.superclass = Some(ruby_constant_qn(sup.text(2).unwrap_or(""), scope, ctx));
        }
        let nested: Vec<NodeRef> = ctx
            .get_nodes_in_file(&decl.file_path)
            .iter()
            .filter(|n| {
                matches!(n.kind, NodeKind::Class | NodeKind::Module)
                    && n.id != decl.id
                    && n.start_line > decl.start_line
                    && n.end_line < decl.end_line
            })
            .cloned()
            .collect();
        let in_nested = |i: usize| {
            let line_no = (i + 1) as u32;
            nested.iter().any(|n| n.start_line <= line_no && n.end_line >= line_no)
        };
        let start = decl.start_line as usize;
        let end = (decl.end_line as usize).min(lines.len());
        // The index of the `end` of the `included do` block the loop is in, None outside one: a
        // concern's block runs in the class that includes it, so what it `extend`s there gives
        // that class class methods (ActiveModel's `Validations` brings `validates_length_of` from
        // `HelperMethods` so).
        let mut included_end: Option<usize> = None;
        if start < end {
            for i in start..end {
                let line = &lines[i];
                if included_end == Some(i) {
                    included_end = None;
                }
                if included_end.is_none() && !in_nested(i) {
                    if let Some(opener) = re!(r"^(\s*)included\s+do\b").captures(line) {
                        let indent = opener.text(1).unwrap_or("");
                        let last = (decl.end_line as usize).saturating_sub(1).min(lines.len());
                        // Its `end` at the opener's own indent (`^<indent>end\b`).
                        included_end = (i + 1..last).find(|&j| {
                            lines[j].strip_prefix(indent).and_then(|rest| rest.strip_prefix("end")).is_some_and(|after| {
                                !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                            })
                        });
                        continue;
                    }
                }
                // A module a call returns (`include RouteSet.new.tap { … }.url_helpers`)
                // is not a mixin of the constant the call starts at.
                let Some(mix) = re!(r"^\s*(include|extend|prepend)\s+([A-Z:][\w:]*(?:\s*,\s*[A-Z:][\w:]*)*)(?![\w:]|\s*[.(])").captures(line) else {
                    continue;
                };
                if in_nested(i) {
                    continue;
                }
                let mut names = Vec::new();
                for name in re!(r"\s*,\s*").split(mix.text(2).unwrap_or("")) {
                    if name.is_empty() {
                        continue;
                    }
                    names.push(match name.strip_prefix("::") {
                        Some(rest) => ruby_constant_qn(rest, "", ctx),
                        None => ruby_constant_qn(name, q, ctx),
                    });
                }
                match mix.text(1).unwrap_or("") {
                    "include" => unshift(&mut found.included, names),
                    "prepend" => unshift(&mut found.prepended, names),
                    _ => {
                        if included_end.is_some_and(|e| e > i) {
                            unshift(&mut found.extended_when_included, names.clone());
                        }
                        unshift(&mut found.extended, names)
                    }
                }
            }
        }
        Rc::new(found)
    })
}

/// A class's qualified name, its superclasses, and every module mixed into them, in the order
/// Ruby looks a method up. For an instance, a module the class `extend`s is left out. Read `from` a
/// file, only the declarations that file runs with count ([`is_ruby_declaration_visible`]).
pub fn ruby_ancestry(qn: &str, ctx: &Ctx, instance: bool, from: Option<&str>) -> Rc<indexmap::IndexSet<String>> {
    let run = from.map(|f| format!("{}\0", ruby_run_of(f, ctx))).unwrap_or_default();
    let key = format!("{}{run}{qn}", if instance { "instance " } else { "" });
    memoized::<RubyAncestryMemo>(ctx, key, || {
        let mut seen: HashSet<String> = HashSet::new();
        let mut order: indexmap::IndexSet<String> = indexmap::IndexSet::new();
        fn visit(q: &str, instance: bool, from: Option<&str>, seen: &mut HashSet<String>, order: &mut indexmap::IndexSet<String>, ctx: &Ctx) {
            if seen.contains(q) || seen.len() >= 250 {
                return;
            }
            seen.insert(q.to_string());
            let mixins: Vec<Rc<RubyMixins>> = ruby_namespaces_named(q, ctx)
                .iter()
                .filter(|decl| ruby_visible_from(decl, from, ctx))
                .map(|decl| ruby_mixins_of(decl, ctx))
                .collect();
            for mixin in &mixins {
                for name in &mixin.prepended {
                    visit(name, instance, from, seen, order, ctx);
                }
            }
            order.insert(q.to_string());
            for mixin in &mixins {
                for name in &mixin.included {
                    visit(name, instance, from, seen, order, ctx);
                }
                if !instance {
                    for name in &mixin.extended {
                        visit(name, instance, from, seen, order, ctx);
                    }
                }
            }
            for mixin in &mixins {
                if let Some(sup) = &mixin.superclass {
                    visit(sup, instance, from, seen, order, ctx);
                }
            }
        }
        visit(qn, instance, from, &mut seen, &mut order, ctx);
        Rc::new(order)
    })
}

/// The Ruby methods `name` whose owner is exactly `owner`, only those code in `from` runs with
/// when given. A walk up a class's ancestors asks this of each one, for each method name.
pub fn ruby_methods_of(owner: &str, name: &str, ctx: &Ctx, from: Option<&str>) -> Vec<NodeRef> {
    let owners = memoized::<RubyMethodOwnersMemo>(ctx, name.to_string(), || {
        let mut by_owner: HashMap<String, Vec<NodeRef>> = HashMap::new();
        for n in ctx.get_nodes_by_name(name).iter() {
            if n.kind != NodeKind::Method || n.language != Language::Ruby {
                continue;
            }
            let Some(at) = n.qualified_name.rfind("::") else { continue };
            by_owner.entry(n.qualified_name[..at].to_string()).or_default().push(Rc::clone(n));
        }
        Rc::new(by_owner)
    });
    let methods = owners.get(owner).cloned().unwrap_or_default();
    match from {
        Some(from) if !methods.is_empty() => methods.into_iter().filter(|n| is_ruby_declaration_visible(n, from, ctx)).collect(),
        _ => methods,
    }
}

/// The qualified name of the innermost class or module around `r`, or "" at the top of the file.
pub fn ruby_scope_at(r: &UnresolvedRef, ctx: &Ctx) -> String {
    ruby_innermost_scope(r, ctx).map(|n| n.qualified_name.clone()).unwrap_or_default()
}

/// The classes and modules of `r`'s file, smallest first (a file's are read once).
fn ruby_file_scopes(r: &UnresolvedRef, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    memoized::<RubyFileScopesMemo>(ctx, r.file_path.clone(), || {
        let mut scopes: Vec<NodeRef> = ctx
            .get_nodes_in_file(&r.file_path)
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Class | NodeKind::Module))
            .cloned()
            .collect();
        scopes.sort_by_key(|n| n.end_line.saturating_sub(n.start_line));
        Rc::new(scopes)
    })
}

/// The innermost class or module around `r`, if any.
fn ruby_innermost_scope(r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    ruby_file_scopes(r, ctx).iter().find(|n| n.start_line <= r.line && n.end_line >= r.line).cloned()
}

/// The classes and modules written around `r`, innermost first: Ruby's `Module.nesting` there. A
/// compact `class ActivityPub::Activity::Create` opens that class alone, not `ActivityPub` around it.
fn ruby_nesting_at(r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    ruby_file_scopes(r, ctx).iter().filter(|n| n.start_line <= r.line && n.end_line >= r.line).cloned().collect()
}

/// The instance method a value of the class written `type_name` answers from its real ancestors.
pub fn ruby_instance_method_of(type_name: &str, name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let looked = ruby_constant_qn(type_name, &ruby_scope_at(r, ctx), ctx);
    let classes: Vec<String> = if ctx.get_nodes_by_qualified_name(&looked).iter().any(|n| is_ruby_namespace(n)) {
        vec![looked]
    } else {
        let short = type_name.rsplit("::").next().unwrap_or(type_name);
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for n in ctx.get_nodes_by_name(short).iter() {
            if is_ruby_namespace(n) && seen.insert(n.qualified_name.clone()) {
                out.push(n.qualified_name.clone());
            }
        }
        out
    };
    for qn in classes {
        for owner in ruby_ancestry(&qn, ctx, true, Some(&r.file_path)).iter() {
            let methods = ruby_methods_of(owner, name, ctx, Some(&r.file_path));
            if !methods.is_empty() {
                return ruby_methods_of_kind_first(methods, Some(RubyMethodKind::Instance)).into_iter().next();
            }
        }
    }
    None
}

/// The class method `name` a Ruby class answers past its own `def self`. Read `from` a file, only
/// the declarations that file runs with count ([`is_ruby_declaration_visible`]).
pub fn ruby_class_method_of(qn: &str, name: &str, ctx: &Ctx, from: Option<&str>) -> Option<NodeRef> {
    // Of the file it's asked from, only the run it's in changes the answer.
    let run = from.map(|f| format!("{}\0", ruby_run_of(f, ctx))).unwrap_or_default();
    memoized::<RubyClassMethodsMemo>(ctx, format!("{run}{qn}\0{name}"), || find_ruby_class_method(qn, name, ctx, from))
}

fn find_ruby_class_method(qn: &str, name: &str, ctx: &Ctx, from: Option<&str>) -> Option<NodeRef> {
    let named = |owner: &str, is_static: bool| -> Option<NodeRef> {
        ruby_methods_of(owner, name, ctx, from).into_iter().find(|n| (n.is_static == Some(true)) == is_static)
    };
    let mut seen: HashSet<String> = HashSet::new();
    let mut cls = Some(qn.to_string());
    while let Some(current) = cls {
        if !seen.insert(current.clone()) {
            break;
        }
        let decls: Vec<NodeRef> = ruby_namespaces_named(&current, ctx).into_iter().filter(|d| ruby_visible_from(d, from, ctx)).collect();
        if current != qn {
            if let Some(own) = named(&current, true) {
                return Some(own);
            }
        }
        for decl in &decls {
            let mixins = ruby_mixins_of(decl, ctx);
            for module in &mixins.extended {
                for owner in ruby_ancestry(module, ctx, true, from).iter() {
                    if let Some(method) = named(owner, false) {
                        return Some(method);
                    }
                }
            }
            for module in &mixins.included {
                for owner in ruby_ancestry(module, ctx, true, from).iter() {
                    // A concern extends the class with its `included do` block's modules after its
                    // `ClassMethods`, so they are asked first.
                    for extra in ctx.get_nodes_by_qualified_name(owner).iter() {
                        if !is_ruby_namespace(extra) || !ruby_visible_from(extra, from, ctx) {
                            continue;
                        }
                        for extension in &ruby_mixins_of(extra, ctx).extended_when_included {
                            for up in ruby_ancestry(extension, ctx, true, from).iter() {
                                if let Some(method) = named(up, false) {
                                    return Some(method);
                                }
                            }
                        }
                    }
                    if let Some(method) = named(&format!("{owner}::ClassMethods"), false) {
                        return Some(method);
                    }
                }
            }
        }
        cls = decls.iter().find_map(|decl| ruby_mixins_of(decl, ctx).superclass.clone());
    }
    None
}

/// The method the first ancestor of `qn` declares, past `qn` itself. A class-method call walks
/// `def self`, extended modules, and included `ClassMethods` modules.
pub fn ruby_ancestor_method(qn: &str, name: &str, ctx: &Ctx, kind: Option<RubyMethodKind>, from: Option<&str>) -> Option<NodeRef> {
    if kind == Some(RubyMethodKind::Class) {
        return ruby_class_method_of(qn, name, ctx, from);
    }
    for owner in ruby_ancestry(qn, ctx, false, from).iter() {
        if owner == qn {
            continue;
        }
        let methods = ruby_methods_of(owner, name, ctx, from);
        let class_owner = ctx.get_nodes_by_qualified_name(owner).iter().any(|d| d.kind == NodeKind::Class);
        let reached = methods.iter().find(|n| n.is_static != Some(true)).cloned().or_else(|| if class_owner { methods.first().cloned() } else { None });
        if reached.is_some() {
            return reached;
        }
    }
    None
}

/// The qualified name a constant written in `scope` names: the innermost enclosing scope that declares it.
pub fn ruby_constant_qn(name: &str, scope: &str, ctx: &Ctx) -> String {
    let mut prefix = scope.to_string();
    loop {
        let qn = if prefix.is_empty() { name.to_string() } else { format!("{prefix}::{name}") };
        if ctx.get_nodes_by_qualified_name(&qn).iter().any(|n| n.language == Language::Ruby && matches!(n.kind, NodeKind::Class | NodeKind::Module)) {
            return qn;
        }
        if prefix.is_empty() {
            return name.to_string();
        }
        prefix = prefix.rfind("::").map(|i| prefix[..i].to_string()).unwrap_or_default();
    }
}

/// The declarations of the class or module a bare Ruby constant names where `r` is written, found
/// the way Ruby's lookup finds it: in the namespaces around the reference, innermost first, then in
/// the ancestors of the innermost one (a constant of a module its class includes), then at the top
/// level; at each place, only the declarations the file runs with ([`is_ruby_declaration_visible`]).
/// None when what the lookup finds first is a value (`Key = ActiveRecord::Key`), or nothing the
/// project declares; an empty list when the project declares the constant only where that run never
/// looks: rails' railties tests load none of the other gems' `Topic`. `others_hidden` is set to
/// whether the place the declarations were found at also holds ones another run declares.
pub fn ruby_bare_constant_declarations(name: &str, r: &UnresolvedRef, ctx: &Ctx, others_hidden: Option<&mut bool>) -> Option<Vec<NodeRef>> {
    let pool = ruby_constants_ending(name, ctx);
    // No class, module or value of the name anywhere: no place has it.
    if pool.by_qn.is_empty() {
        return None;
    }
    let mut hidden = false;
    let mut place_hidden = false;
    enum Found {
        Decls(Vec<NodeRef>),
        Value,
    }
    let at = |qn: &str, hidden: &mut bool, place_hidden: &mut bool| -> Option<Found> {
        let exact: &[NodeRef] = pool.by_qn.get(qn).map(Vec::as_slice).unwrap_or(&[]);
        let found: Vec<NodeRef> = if qn.contains("::") {
            exact.to_vec()
        } else {
            exact.iter().filter(|n| is_ruby_namespace(n)).cloned()
                .chain(pool.top_level.iter().cloned())
                .chain(exact.iter().filter(|n| !is_ruby_namespace(n)).cloned())
                .collect()
        };
        if found.is_empty() {
            return None;
        }
        let seen: Vec<NodeRef> = found
            .iter()
            .filter(|n| is_ruby_declaration_visible(n, &r.file_path, ctx) && super::reach::is_lexically_reachable(n, r, ctx))
            .cloned()
            .collect();
        if seen.is_empty() {
            *hidden = true;
            return None;
        }
        *place_hidden = found.iter().any(|n| !is_ruby_declaration_visible(n, &r.file_path, ctx));
        Some(if seen.iter().any(|n| is_ruby_namespace(n)) {
            Found::Decls(seen.into_iter().filter(|n| is_ruby_namespace(n)).collect())
        } else {
            Found::Value
        })
    };
    let answer = |found: Found| match found {
        Found::Value => None,
        Found::Decls(decls) => Some(decls),
    };
    let nesting = ruby_nesting_at(r, ctx);
    let scope = nesting.first().map(|n| n.qualified_name.clone()).unwrap_or_default();
    // The constant in the class or module `owner`; none where nothing of the name is declared.
    let mut result: Option<Option<Vec<NodeRef>>> = None;
    for n in &nesting {
        if !pool.owners.contains(&n.qualified_name) {
            continue;
        }
        if let Some(found) = at(&format!("{}::{name}", n.qualified_name), &mut hidden, &mut place_hidden) {
            result = Some(answer(found));
            break;
        }
    }
    if result.is_none() && !scope.is_empty() {
        for owner in ruby_ancestry(&scope, ctx, true, Some(&r.file_path)).iter() {
            if *owner == scope || !pool.owners.contains(owner) {
                continue;
            }
            if let Some(found) = at(&format!("{owner}::{name}"), &mut hidden, &mut place_hidden) {
                result = Some(answer(found));
                break;
            }
        }
    }
    if result.is_none() {
        if let Some(found) = at(name, &mut hidden, &mut place_hidden) {
            result = Some(answer(found));
        }
    }
    if let Some(out) = others_hidden {
        *out = place_hidden;
    }
    match result {
        Some(answer) => answer,
        None => hidden.then(Vec::new),
    }
}

/// The kinds of node a Ruby constant names: a class or module, or a value (`Key = ActiveRecord::Key`).
const RUBY_CONSTANT_KINDS: [NodeKind; 4] = [NodeKind::Class, NodeKind::Module, NodeKind::Variable, NodeKind::Constant];

/// The Ruby classes, modules and values whose qualified names end in one constant's name.
pub struct RubyConstantsEnding {
    /// By qualified name: its classes and modules, then its values, each in the order a lookup by
    /// qualified name returns them.
    by_qn: indexmap::IndexMap<String, Vec<NodeRef>>,
    /// The classes and modules written from the top level (`class ::B`), as
    /// [`ruby_namespaces_named`] adds them to `B`.
    top_level: Vec<NodeRef>,
    /// The qualified names of the classes and modules that declare one, `A` for `A::B`.
    owners: HashSet<String>,
}

/// Every Ruby class, module and value whose qualified name ends in the constant `name`: the nodes
/// named `name`, and those a compact `class A::B` or a `class ::B` names whole. A constant lookup
/// tries a place for each class and module around the reference and for each ancestor of the
/// innermost one, dozens for a reference in a rails model; read once, these answer every place
/// without a query.
fn ruby_constants_ending(name: &str, ctx: &Ctx) -> Rc<RubyConstantsEnding> {
    let names = memoized::<RubyConstantNamesMemo>(ctx, (), || {
        let mut by_last: HashMap<String, indexmap::IndexSet<String>> = HashMap::new();
        for n in ctx.get_node_names_of_kinds(Language::Ruby, &RUBY_CONSTANT_KINDS) {
            let Some(cut) = n.rfind("::") else { continue };
            by_last.entry(n[cut + 2..].to_string()).or_default().insert(n);
        }
        Rc::new(by_last)
    });
    memoized::<RubyConstantsEndingMemo>(ctx, name.to_string(), || {
        let mut by_qn: indexmap::IndexMap<String, Vec<NodeRef>> = indexmap::IndexMap::new();
        let mut top_level: Vec<NodeRef> = Vec::new();
        // Qualified names two lookups by name contribute to, to put back in the order one lookup
        // by qualified name returns.
        let mut merged: HashSet<String> = HashSet::new();
        let sources = std::iter::once(name.to_string()).chain(names.get(name).into_iter().flatten().cloned());
        for source in sources {
            let mut here: HashSet<String> = HashSet::new();
            for n in ctx.get_nodes_by_name(&source).iter() {
                if n.language != Language::Ruby || !RUBY_CONSTANT_KINDS.contains(&n.kind) {
                    continue;
                }
                if is_ruby_namespace(n) && n.name == format!("::{name}") {
                    top_level.push(Rc::clone(n));
                }
                match by_qn.get_mut(&n.qualified_name) {
                    None => {
                        by_qn.insert(n.qualified_name.clone(), vec![Rc::clone(n)]);
                    }
                    Some(group) => {
                        if !here.contains(&n.qualified_name) {
                            merged.insert(n.qualified_name.clone());
                        }
                        group.push(Rc::clone(n));
                    }
                }
                here.insert(n.qualified_name.clone());
            }
        }
        let mut owners: HashSet<String> = HashSet::new();
        let suffix = format!("::{name}");
        for (qn, group) in by_qn.iter_mut() {
            if merged.contains(qn) {
                group.sort_by(|a, b| a.file_path.cmp(&b.file_path).then(a.start_line.cmp(&b.start_line)).then(a.id.cmp(&b.id)));
            }
            let (spaces, values): (Vec<NodeRef>, Vec<NodeRef>) = group.drain(..).partition(|n| is_ruby_namespace(n));
            group.extend(spaces);
            group.extend(values);
            if let Some(owner) = qn.strip_suffix(&suffix) {
                owners.insert(owner.to_string());
            }
        }
        Rc::new(RubyConstantsEnding { by_qn, top_level, owners })
    })
}

/// What a bare Ruby constant can name, of the candidates for a reference to it: the declarations
/// of the class or module Ruby's lookup finds where it is written
/// ([`ruby_bare_constant_declarations`]), the ones a call on it reaches. Of rails' `Topic`s an
/// activerecord test means its suite's top-level one, not the `SerializedAttributeTest::Topic` a
/// folder nearer declares, and a railties test none. The candidates as they are when the nearest of
/// them is already one of those, for any other reference, or for a constant the lookup doesn't
/// find. Nor when the nearest is another run's, beside this run's at the place the lookup finds, and
/// this run's are only scripts (no suite's, outside `lib/` and `app/`): what decides then is which
/// program the reference is part of, which no folder says, so the nearest is refused as before.
pub fn ruby_constant_pool(candidates: Vec<NodeRef>, r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    if !is_kind(r, codegraph_types::EdgeKind::References)
        || !re!(r"^[A-Z]\w*$").is_match(&r.reference_name)
        || !candidates.iter().any(|c| is_ruby_namespace(c))
    {
        return candidates;
    }
    let mut others_hidden = false;
    let Some(decls) = ruby_bare_constant_declarations(&r.reference_name, r, ctx, Some(&mut others_hidden)) else {
        return candidates;
    };
    let ids: HashSet<&str> = decls.iter().map(|d| d.id.as_str()).collect();
    let named: Vec<NodeRef> = candidates.iter().filter(|c| ids.contains(c.id.as_str())).cloned().collect();
    if named.len() == candidates.len() {
        return candidates;
    }
    let nearest = if candidates.len() > 1 && candidates.len() <= super::ambiguous_name_ceiling() { find_best_match(r, &candidates, ctx) } else { None };
    if let Some(nearest) = &nearest {
        if ids.contains(nearest.id.as_str()) {
            return candidates;
        }
        if others_hidden
            && !is_ruby_declaration_visible(nearest, &r.file_path, ctx)
            && decls.iter().all(|d| ruby_test_suite(&d.file_path, ctx).is_none() && !re!(r"(?:^|/)(?:lib|app)/").is_match(&d.file_path))
        {
            return candidates;
        }
    }
    // One the name doesn't find (`class ::ApplicationController`, indexed as
    // `::ApplicationController`) is no less the class.
    if named.is_empty() { decls } else { named }
}

/// The method a call on a Ruby class reaches, the class being `decls`, the declarations of it the
/// calling file runs with: a class method of its own (`def self.`, or in `class << self`), from the
/// calling file's declaration first, then the nearest, else one its ancestry gives it
/// ([`ruby_class_method_of`]), before an instance method of its own: rails' `Relation.create(…)` is
/// the `create` its `Delegation` concern's `ClassMethods` declares, not the `def create` of a
/// relation. An instance method answers only when nothing else does.
pub fn ruby_class_call_target(decls: &[NodeRef], name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let mut classes: Vec<&NodeRef> = decls.iter().filter(|d| d.kind == NodeKind::Class).collect();
    classes.sort_by(|a, b| {
        (b.file_path == r.file_path)
            .cmp(&(a.file_path == r.file_path))
            .then_with(|| shared_dir_depth(&r.file_path, &b.file_path).cmp(&shared_dir_depth(&r.file_path, &a.file_path)))
    });
    let first = classes.first()?;
    let mut instance: Option<NodeRef> = None;
    for decl in &classes {
        let own = super::members::find_own_method(&ctx.get_nodes_in_file(&decl.file_path), decl, name, Some(RubyMethodKind::Class));
        if let Some(own) = own {
            if own.is_static == Some(true) {
                return Some(own);
            }
            instance.get_or_insert(own);
        }
    }
    ruby_class_method_of(&first.qualified_name, name, ctx, Some(&r.file_path)).or(instance)
}

/// The Ruby contribution to [`super::lang_shape::LangShape`]: a bare call.
pub struct RubyShape;

impl RubyShape {
    pub fn of(r: &UnresolvedRef) -> Option<RubyShape> {
        (r.language == Language::Ruby && is_calls(r) && re!(r"^[A-Za-z_]\w*[?!]?$").is_match(&r.reference_name)).then_some(RubyShape)
    }
}

impl RefShape for RubyShape {
    fn excludes(&self, n: &NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
        n.kind == NodeKind::Method && !is_ruby_method_in_scope(n, r, ctx)
    }

    fn rank_exact(&self, pool: &[NodeRef], r: &UnresolvedRef, ctx: &Ctx) -> Option<Vec<NodeRef>> {
        Some(ruby_methods_of_caller_kind(pool, r, ctx))
    }
}

/// Which of a Ruby class's two methods of one name a call reaches: a call on the class
/// (`Widget.build`) its class method, `def self.build` or one in `class << self`; a call on an
/// instance (`widget.build`) its instance method, `def build`. Both share one qualified name,
/// `Widget::build`, and only `is_static` tells them apart (#2834).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RubyMethodKind {
    Class,
    Instance,
}

impl RubyMethodKind {
    pub fn key(kind: Option<RubyMethodKind>) -> &'static str {
        match kind {
            None => "",
            Some(RubyMethodKind::Class) => "class",
            Some(RubyMethodKind::Instance) => "instance",
        }
    }
}

/// `methods` with the ones of `kind` first, in their own order: a pick of the first then takes one
/// of the kind wherever there is one, and still the first otherwise. Methods of other languages
/// are never static-split.
pub fn ruby_methods_of_kind_first(methods: Vec<NodeRef>, kind: Option<RubyMethodKind>) -> Vec<NodeRef> {
    let Some(kind) = kind else { return methods };
    if methods.len() < 2 {
        return methods;
    }
    let fits = |m: &NodeRef| m.language == Language::Ruby && (m.is_static == Some(true)) == (kind == RubyMethodKind::Class);
    let first: Vec<NodeRef> = methods.iter().filter(|m| fits(m)).cloned().collect();
    if first.is_empty() || first.len() == methods.len() {
        return methods;
    }
    let mut out = first;
    out.extend(methods.into_iter().filter(|m| !fits(m)));
    out
}

/// Of a Ruby class's two methods of one name, `def build` and `def self.build` (both
/// `Widget::build`), the one a bare call means: a bare call is a call on `self`, so in an instance
/// method the instance method, and in a class method the class method. Only such pairs are split,
/// and only when the call is written in a method.
fn ruby_methods_of_caller_kind(candidates: &[NodeRef], r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    if candidates.len() < 2 {
        return candidates.to_vec();
    }
    let Some(caller) = ctx.node_by_id(&r.from_node_id) else { return candidates.to_vec() };
    if caller.kind != NodeKind::Method || caller.language != Language::Ruby {
        return candidates.to_vec();
    }
    let want_class = caller.is_static == Some(true);
    let is_ruby_method = |n: &Node| n.kind == NodeKind::Method && n.language == Language::Ruby;
    // Per qualified name, which kinds the candidates declare: 1 class, 2 instance.
    let mut kinds: std::collections::HashMap<&str, u8> = std::collections::HashMap::new();
    for n in candidates {
        if is_ruby_method(n) {
            *kinds.entry(n.qualified_name.as_str()).or_insert(0) |= if n.is_static == Some(true) { 1 } else { 2 };
        }
    }
    let twin_of_other_kind =
        |n: &Node| is_ruby_method(n) && kinds.get(n.qualified_name.as_str()) == Some(&3) && (n.is_static == Some(true)) != want_class;
    if candidates.iter().any(|n| twin_of_other_kind(n)) {
        candidates.iter().filter(|n| !twin_of_other_kind(n)).cloned().collect()
    } else {
        candidates.to_vec()
    }
}
