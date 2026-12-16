//! Python receiver, module-global and local-binding analysis — the Python region of
//! `src/resolution/name-matcher.ts` (`pythonRefClass` … `pythonFieldType`).

use super::same_language_family;
use super::util::{memo_map, memoized};
use crate::ctx::Ctx;
use crate::import_resolver::{resolve_import, resolve_import_path};
use crate::types::{ImportMapping, NodeRef, Tri, UnresolvedRef};
use codegraph_extract::strip_comments::strip_comments_for_regex;
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_search::query_utils::is_test_path;
use super::python_attr::{python_target_binds, python_top_level_parts};
use codegraph_types::jscompat::{js_trim, utf16_len};
use codegraph_types::{Language, Node, NodeKind, ReferenceKind};
use indexmap::{IndexMap, IndexSet};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

// -- Memos ---------------------------------------------------------------------

#[derive(Default)]
struct MemberLinesMemo(RefCell<HashMap<String, Rc<Vec<String>>>>);
#[derive(Default)]
struct StatementStartsMemo(RefCell<HashMap<String, Rc<Vec<bool>>>>);
#[derive(Default)]
struct ImportKeysMemo(RefCell<HashMap<String, Rc<HashSet<String>>>>);
#[derive(Default)]
struct FunctionImportLinesMemo(RefCell<HashMap<String, Rc<Vec<usize>>>>);
#[derive(Default)]
struct GlobalBindingsMemo(RefCell<HashMap<String, Rc<Vec<PythonBinding>>>>);
#[derive(Default)]
struct OwnWritesMemo(RefCell<HashMap<String, Option<Rc<Vec<PythonWrite>>>>>);
#[derive(Default)]
struct ExternalWritesMemo(RefCell<HashMap<String, Rc<ExternalWrites>>>);
#[derive(Default)]
struct MainBlockMemo(RefCell<HashMap<String, Rc<HashSet<usize>>>>);
#[derive(Default)]
struct GlobalNodeMemo(RefCell<HashMap<String, Option<NodeRef>>>);
#[derive(Default)]
struct GlobalClassesMemo(RefCell<HashMap<String, Option<Rc<Vec<NodeRef>>>>>);
#[derive(Default)]
struct ImportedFilesMemo(RefCell<HashMap<String, Rc<Vec<String>>>>);
#[derive(Default)]
struct WriteCandidatesMemo(RefCell<Option<Rc<WriteIndex>>>);

struct WriteIndex {
    files: Vec<String>,
    spelled: HashMap<String, Vec<usize>>,
    dict: Vec<(usize, String)>,
}

/// What a `for` or `with` target takes its value from, where the statement gives one plain name
/// one value (upstream `PythonTargetSource`): the iterable of `for name in <iterable>` (a loop
/// statement or a comprehension clause), or the context manager of `with <manager> as name` /
/// `as (a, name)` and the name's place in that tuple.
#[derive(Debug, Clone, PartialEq)]
pub enum PythonTargetSource {
    Loop { iterable: String },
    With { manager: String, index: Option<usize> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum PythonBinding {
    Global,
    Nonlocal,
    Assign { ty: Option<String>, value: String, line: usize },
    Import { key: String },
    /// Any other binding. A loop or `with` target says what it is bound from when that can be
    /// read (`from`, on the statement's first line, `line`); `repeated` marks one read again on a
    /// continuation line of its statement, whose first line has already reported it.
    Other { from: Option<PythonTargetSource>, line: Option<usize>, repeated: bool },
}

impl PythonBinding {
    /// A binding that says nothing of what it is bound from.
    pub const OTHER: PythonBinding = PythonBinding::Other { from: None, line: None, repeated: false };
}

#[derive(Debug, Clone, PartialEq)]
struct PythonWrite {
    ty: String,
    file: String,
}

#[derive(Debug, Default)]
struct ExternalWrites {
    writes: Vec<PythonWrite>,
    unknown: bool,
    writers: HashSet<String>,
}

fn with_file(r: &UnresolvedRef, file_path: &str) -> UnresolvedRef {
    let mut c = r.clone();
    c.file_path = file_path.to_string();
    c
}

fn js_char_at(chars: &[char], i: isize) -> Option<char> {
    if i < 0 {
        None
    } else {
        chars.get(i as usize).copied()
    }
}

/// `str.slice(start, end)` over a char vector.
fn char_slice(chars: &[char], start: usize, end: usize) -> String {
    let end = end.min(chars.len());
    if start >= end {
        String::new()
    } else {
        chars[start..end].iter().collect()
    }
}

// -- Classes and members --------------------------------------------------------

/// Absolute imports absent from the project cannot denote arbitrary project namesakes.
/// Keep same-file rebinding, relative/fallback imports and custom-root module paths.
pub fn is_python_name_from_outside(name: &str, file: &str, target: Option<&Node>, ctx: &Ctx) -> bool {
    if target.is_some_and(|n| n.file_path == file) { return false; }
    let imports = ctx.get_import_mappings(file, Language::Python);
    let bindings: Vec<_> = imports.iter().filter(|i| i.local_name == name
        || (i.is_namespace && i.source.split('.').next() == Some(name))).collect();
    !bindings.is_empty() && bindings.iter().all(|i| {
        let tail = format!("/{}", i.source.replace('.', "/"));
        !i.source.starts_with('.')
            && ctx.resolve_module_file(&i.source, file, Language::Python).is_none()
            && !target.is_some_and(|n| {
                let path = format!("/{}", n.file_path);
                path.contains(&format!("{tail}/")) || path.ends_with(&format!("{tail}.py"))
                    || path.ends_with(&format!("{tail}.pyi"))
            })
    })
}

pub(super) fn is_python_base_from_outside(cls: &Node, name: &str, target: &Node, ctx: &Ctx) -> bool {
    let bases = python_base_list(cls, ctx).unwrap_or_default();
    let pattern = Re::cached(&format!(r"(?<![\w.])([\w.]*\.)?{}\b", escape_regex(name)), "");
    let captures = pattern.captures(&bases);
    let head = captures.as_ref().and_then(|c| c.text(1))
        .and_then(|s| s.split('.').next()).unwrap_or(name);
    is_python_name_from_outside(head, &cls.file_path, Some(target), ctx)
}

/// The class a (possibly module-qualified) name written in `r`'s file denotes.
pub fn python_ref_class(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let imports = ctx.get_import_mappings(&r.file_path, Language::Python);
    let mut name = name.to_string();
    let module = imports.iter().find(|i| {
        i.is_namespace
            && name.starts_with(&format!("{}.", i.source))
            && re!(r"^\w+$").is_match(&name[i.source.len() + 1..])
    });
    if let Some(module) = module {
        if imports.iter().filter(|i| i.local_name == module.local_name).count() != 1 {
            return None;
        }
        name = format!("{}.{}", module.local_name, &name[module.source.len() + 1..]);
    }
    let head = name.split('.').next().unwrap_or("");
    if imports.iter().any(|i| i.local_name == head) {
        let mut probe = r.clone();
        probe.reference_name = name.clone();
        probe.reference_kind = ReferenceKind::Edge(codegraph_types::EdgeKind::References);
        let hit = resolve_import(&probe, ctx);
        let node = hit.and_then(|h| ctx.node_by_id(&h.target_node_id))?;
        if is_python_name_from_outside(head, &r.file_path, Some(&node), ctx) { return None; }
        if node.kind == NodeKind::Class
            && ctx
                .get_nodes_by_qualified_name(&node.qualified_name)
                .iter()
                .filter(|n| n.kind == NodeKind::Class && n.file_path == node.file_path)
                .count()
                == 1
        {
            return Some(node);
        }
        return None;
    }
    let classes: Vec<NodeRef> = ctx
        .get_nodes_by_name(&name)
        .iter()
        .filter(|n| n.kind == NodeKind::Class && n.file_path == r.file_path)
        .cloned()
        .collect();
    if classes.len() == 1 {
        Some(classes[0].clone())
    } else {
        None
    }
}

/// Whether a Python local the receiver patterns typed holds an instance of the class they read
/// (upstream 5969542c, their #2957). Built through its module, `client = pkg.AsyncClient()`, the
/// path must name a project class: an outside module's class says nothing of a project class
/// sharing its last name. Bound by `with … as client` (or `async with`), the local holds what the
/// class's `__enter__` (`__aenter__`) returns: the instance, unless the project's own method, the
/// class's or a base's, returns anything but `self` (`with Pool() as conn` hands out a
/// connection). An outside class's `with` says nothing either. `matched` is the whole pattern
/// match, `raw` the class as written.
pub fn python_pattern_type_holds(matched: &str, raw: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let with_item = re!(r"(?:^|[\s;:])(async\s+)?with\s[\s\S]*\sas\s+\w+$").captures(matched);
    let through_module = re!(r"^[a-z_]\w*\.").is_match(raw);
    if with_item.is_none() && !through_module {
        return true;
    }
    let Some(cls) = python_ref_class(raw, r, ctx) else { return false };
    let Some(with_item) = with_item else { return true };
    let enter = if with_item.text(1).is_some_and(|a| !a.is_empty()) { "__aenter__" } else { "__enter__" };
    python_class_method(&cls, enter, r, ctx).is_none_or(|method| python_returns_only_self(&method, ctx))
}

/// A Python class's own method of that name, or else the nearest project base's (breadth first,
/// at most sixteen classes).
pub fn python_class_method(cls: &Node, name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let own = |c: &Node| -> Option<NodeRef> {
        ctx.get_nodes_by_qualified_name(&format!("{}::{name}", c.qualified_name))
            .iter()
            .find(|n| n.kind == NodeKind::Method && n.file_path == c.file_path)
            .cloned()
    };
    let mut seen: HashSet<String> = HashSet::from([cls.id.clone()]);
    if let Some(found) = own(cls) {
        return Some(found);
    }
    let mut queue: std::collections::VecDeque<NodeRef> = python_bases(cls, r, ctx).into();
    while let Some(c) = queue.pop_front() {
        if seen.len() >= 16 {
            break;
        }
        if !seen.insert(c.id.clone()) {
            continue;
        }
        if let Some(found) = own(&*c) {
            return Some(found);
        }
        queue.extend(python_bases(&c, r, ctx));
    }
    None
}

/// Whether a Python method returns, and every `return` in it gives `self` (a body on the `def`
/// line too). `\s*$` rather than `.*$` ends the value, so a CRLF line's `\r` is no part of it.
fn python_returns_only_self(method: &Node, ctx: &Ctx) -> bool {
    let lines = python_member_lines(&method.file_path, ctx);
    let from = (method.start_line as usize).saturating_sub(1).min(lines.len());
    let to = (method.end_line as usize).min(lines.len());
    let values: Vec<String> = lines[from..to.max(from)]
        .iter()
        .filter_map(|l| {
            re!(r"(?:^|[:;])\s*return\b(.*?)\s*$").captures(&mask_python_strings(l)).map(|m| js_trim(m.text(1).unwrap_or("")).to_string())
        })
        .collect();
    !values.is_empty() && values.iter().all(|v| v == "self")
}

/// Read only the class header, including wrapped bases and PEP 695 parameters.
/// Quotes and comments cannot close a list; the class extent bounds malformed input.
pub(super) fn python_base_list(cls: &Node, ctx: &Ctx) -> Option<String> {
    let lines = ctx.get_file_lines(&cls.file_path)?;
    let start = cls.start_line.saturating_sub(1) as usize;
    let first = lines.get(start)?;
    let head = re!(r"^\s*class\s+\w+").captures(first)?.text(0)?.len();
    let mut params = 0usize;
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    let mut list = String::new();
    for (index, line) in lines.iter().enumerate().take(cls.end_line.max(cls.start_line) as usize).skip(start) {
        let text = if index == start { &line[head..] } else { line.as_str() };
        for ch in text.chars() {
            if let Some(q) = quote {
                if escaped { escaped = false; }
                else if ch == '\\' { escaped = true; }
                else if ch == q { quote = None; }
                if depth > 0 { list.push(ch); }
                continue;
            }
            if ch == '#' { break; }
            if ch == '\'' || ch == '"' {
                quote = Some(ch);
                if depth > 0 { list.push(ch); }
                continue;
            }
            if depth == 0 {
                match ch {
                    '[' => params += 1,
                    ']' => params = params.checked_sub(1)?,
                    '(' if params == 0 => depth = 1,
                    c if params == 0 && !c.is_whitespace() => return None,
                    _ => {},
                }
            } else {
                if ch == '(' { depth += 1; }
                if ch == ')' {
                    depth -= 1;
                    if depth == 0 { return Some(list); }
                }
                list.push(ch);
            }
        }
        if depth > 0 { list.push('\n'); }
    }
    None
}

/// The base classes a class statement lists, as far as they resolve.
pub fn python_bases(cls: &Node, r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    let Some(bases) = python_base_list(cls, ctx) else { return Vec::new(); };
    let at = with_file(r, &cls.file_path);
    split_base_list(&bases)
        .into_iter()
        .filter_map(|raw| {
            let base = js_trim(raw);
            if base.is_empty() || base.contains('=') {
                return None; // metaclass=type / keyword argument, not a base
            }
            // `Base[User]` extends Base; its type argument is not a supertype (upstream cd04b21a).
            let head = base.split('[').next().unwrap_or(base).trim();
            python_ref_class(head, &at, ctx)
        })
        .collect()
}

/// Split a class base list on top-level commas, respecting brackets and quotes.
fn split_base_list(bases: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut start = 0usize;
    for (i, c) in bases.char_indices() {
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
            '"' | '\'' => quote = Some(c),
            '[' | '(' | '{' => depth += 1,
            ']' | ')' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(bases[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(bases[start..].trim());
    out
}

pub fn python_derives_from(cls: &Node, base: &Node, r: &UnresolvedRef, ctx: &Ctx, seen: &mut HashSet<String>) -> bool {
    if seen.contains(&cls.id) || seen.len() >= 16 {
        return false;
    }
    seen.insert(cls.id.clone());
    python_bases(cls, r, ctx).iter().any(|p| p.id == base.id || python_derives_from(p, base, r, ctx, seen))
}

/// The declarations of `member` a class has or inherits.
pub fn python_members(cls: &NodeRef, member: &str, r: &UnresolvedRef, ctx: &Ctx, seen: &mut HashSet<String>) -> Vec<NodeRef> {
    if seen.contains(&cls.id) || seen.len() >= 16 {
        return Vec::new();
    }
    seen.insert(cls.id.clone());
    let lines = python_member_lines(&cls.file_path, ctx);
    let from = (cls.start_line as usize).saturating_sub(1).min(lines.len());
    let to = (cls.end_line as usize).min(lines.len());
    let body = if from < to { lines[from..to].join("\n") } else { String::new() };
    if Re::cached(&format!(r"^\s*(?:(?:self|cls)\.)?{}\s*(?:=|:)", escape_regex(member)), "m").is_match(&body) {
        return vec![cls.clone()];
    }
    let own: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(&format!("{}::{member}", cls.qualified_name))
        .iter()
        .filter(|n| n.file_path == cls.file_path)
        .cloned()
        .collect();
    if !own.is_empty() {
        return own;
    }
    let mut unique: IndexMap<String, NodeRef> = IndexMap::new();
    let mut parents = python_bases(cls, r, ctx);
    // A base the import path names even when no Python search root finds it already has a
    // resolved extends edge; use it rather than dropping the inherited member.
    for parent in ctx.get_superclass_nodes(&cls.id).iter() {
        if !parents.iter().any(|p| p.id == parent.id) {
            parents.push(parent.clone());
        }
    }
    for p in parents {
        for n in python_members(&p, member, r, ctx, seen) {
            unique.insert(n.id.clone(), n);
        }
    }
    unique.into_values().collect()
}

pub fn is_python_property(node: &Node, ctx: &Ctx) -> bool {
    if node.language != Language::Python || node.kind != NodeKind::Method {
        return false;
    }
    let lines: Vec<String> = match ctx.get_file_lines(&node.file_path) {
        Some(l) => l.as_ref().clone(),
        None => ctx.read_file(&node.file_path).map(|c| c.split('\n').map(|s| s.to_string()).collect()).unwrap_or_default(),
    };
    let mut i = node.start_line as isize - 2;
    while i >= 0 {
        let Some(line) = lines.get(i as usize) else { break };
        if !js_trim(line).starts_with('@') {
            break;
        }
        if re!(r"^\s*@(?:property|(?:functools\.)?cached_property)\s*$").is_match(line) {
            return true;
        }
        i -= 1;
    }
    false
}

/// The file's lines with comments blanked (Python), memoized.
pub fn python_member_lines(file_path: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let memo = ctx.memo::<MemberLinesMemo>();
    if let Some(l) = memo.0.borrow().get(file_path) {
        return l.clone();
    }
    let source = ctx.read_file(file_path).map(|s| s.to_string()).unwrap_or_default();
    let lines: Rc<Vec<String>> = Rc::new(strip_comments_for_regex(&source, "python").split('\n').map(|s| s.to_string()).collect());
    memo.0.borrow_mut().insert(file_path.to_string(), lines.clone());
    lines
}

/// The type a local name is bound to by annotation or construction, searching up from the reference.
pub fn python_local_type(receiver: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if !re!(r"^\w+$").is_match(receiver) {
        return None;
    }
    let caller = ctx.node_by_id(&r.from_node_id);
    let lines = python_member_lines(&r.file_path, ctx);
    let declaration = Re::cached(&format!(r#"^\s*{receiver}\s*(?::\s*["']?([\w.]+)["']?)?\s*=\s*(.*)$"#), "");
    let annotation = Re::cached(&format!(r#"^\s*{receiver}\s*:\s*["']?([\w.]+)"#), "");
    let floor = caller.as_ref().map_or(1, |c| c.start_line) as isize - 1;
    let mut i = r.line as isize - 1;
    while i >= floor {
        let line = lines.get(i as usize).map(|s| s.as_str()).unwrap_or("");
        if let Some(assigned) = declaration.captures(line) {
            if let Some(t) = assigned.text(1) {
                return Some(t.to_string());
            }
            let rhs = assigned.text(2).unwrap_or("");
            return Some(
                re!(r"^([A-Z][\w.]*)\s*\(")
                    .captures(rhs)
                    .and_then(|c| c.text(1).map(|s| s.to_string()))
                    .unwrap_or_else(|| "<unknown>".to_string()),
            );
        }
        if let Some(declared) = annotation.captures(line).and_then(|c| c.text(1)) {
            return Some(declared.to_string());
        }
        i -= 1;
    }
    caller
        .and_then(|c| c.signature.clone())
        .and_then(|sig| {
            Re::cached(&format!(r#"\b{receiver}\s*:\s*["']?([\w.]+)"#), "").captures(&sig).and_then(|c| c.text(1).map(|s| s.to_string()))
        })
}

pub fn is_python_module_global(node: &Node, ctx: &Ctx) -> bool {
    node.language == Language::Python
        && matches!(node.kind, NodeKind::Variable | NodeKind::Constant)
        && !ctx.get_nodes_in_file(&node.file_path).iter().any(|n| {
            matches!(n.kind, NodeKind::Class | NodeKind::Function | NodeKind::Method)
                && n.start_line <= node.start_line
                && n.end_line >= node.start_line
        })
}

// -- Statement structure ----------------------------------------------------------

/// Which lines begin a statement (not inside brackets or a continuation).
pub fn python_statement_starts(file_path: &str, ctx: &Ctx) -> Rc<Vec<bool>> {
    let memo = ctx.memo::<StatementStartsMemo>();
    if let Some(s) = memo.0.borrow().get(file_path) {
        return s.clone();
    }
    let mut starts: Vec<bool> = Vec::new();
    let mut depth: i64 = 0;
    let mut continued = false;
    for line in python_member_lines(file_path, ctx).iter() {
        starts.push(depth == 0 && !continued);
        let chars: Vec<char> = line.chars().collect();
        let mut quote: Option<char> = None;
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if let Some(q) = quote {
                if c == '\\' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
                i += 1;
                continue;
            }
            if c == '"' || c == '\'' {
                quote = Some(c);
            } else if matches!(c, '(' | '[' | '{') {
                depth += 1;
            } else if matches!(c, ')' | ']' | '}') {
                depth = (depth - 1).max(0);
            }
            i += 1;
        }
        continued = re!(r"\\\s*$").is_match(line);
    }
    let starts = Rc::new(starts);
    memo.0.borrow_mut().insert(file_path.to_string(), starts.clone());
    starts
}

memo_map!(PythonOwnLinesMemo, String, Rc<Vec<usize>>);

/// Zero-based line indexes in `scope` (or the module) not inside a nested function or class. Read
/// once per scope: every name a def's calls are typed by asks it again (python_scope_bindings).
pub fn python_own_lines(scope: Option<&Node>, file_path: &str, ctx: &Ctx) -> Rc<Vec<usize>> {
    let key = format!("{file_path}\0{}", scope.map_or("", |s| s.id.as_str()));
    memoized::<PythonOwnLinesMemo>(ctx, key, || Rc::new(python_own_lines_uncached(scope, file_path, ctx)))
}

fn python_own_lines_uncached(scope: Option<&Node>, file_path: &str, ctx: &Ctx) -> Vec<usize> {
    let count = python_member_lines(file_path, ctx).len() as i64;
    let from = scope.map_or(1, |s| s.start_line as i64);
    let to = scope.map_or(count, |s| (s.end_line as i64).min(count));
    let size = (to - from + 1).max(0) as usize;
    let mut nested = vec![false; size];
    for n in ctx.get_nodes_in_file(file_path).iter() {
        if !matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class) || Some(&n.id) == scope.map(|s| &s.id) {
            continue;
        }
        let (ns, ne) = (n.start_line as i64, n.end_line as i64);
        if ns < from || ne > to || scope.is_some_and(|s| ns <= s.start_line as i64) {
            continue;
        }
        let a = (ns - from).max(0) as usize;
        let b = ((ne - from + 1).max(0) as usize).min(size);
        for slot in nested.iter_mut().take(b).skip(a) {
            *slot = true;
        }
    }
    let mut own = Vec::new();
    let mut l = from;
    while l <= to {
        if !nested[(l - from) as usize] {
            own.push((l - 1) as usize);
        }
        l += 1;
    }
    own
}

pub struct PythonAssignment {
    pub targets: Vec<String>,
    pub value: String,
    pub augmented: bool,
}

/// Split `a = b = value` (and augmented forms) at the top-level `=` signs.
pub fn python_assignment(line: &str) -> Option<PythonAssignment> {
    let chars: Vec<char> = line.chars().collect();
    let mut targets: Vec<String> = Vec::new();
    let mut depth: i64 = 0;
    let mut quote: Option<char> = None;
    let mut start = 0usize;
    let mut augmented = false;
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 1;
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
            i += 1;
            continue;
        }
        if matches!(c, '(' | '[' | '{') {
            depth += 1;
            i += 1;
            continue;
        }
        if matches!(c, ')' | ']' | '}') {
            depth -= 1;
            i += 1;
            continue;
        }
        if c != '=' || depth != 0 {
            i += 1;
            continue;
        }
        let prev = js_char_at(&chars, i as isize - 1).unwrap_or('\0');
        let has_prev = i > 0;
        if chars.get(i + 1) == Some(&'=') {
            i += 2;
            continue;
        }
        if has_prev && (prev == '!' || prev == ':') {
            i += 1;
            continue;
        }
        if has_prev && (prev == '<' || prev == '>') && js_char_at(&chars, i as isize - 2) != Some(prev) {
            i += 1;
            continue;
        }
        let before = char_slice(&chars, start, i);
        let op = re!(r"(?:\/\/|\*\*|>>|<<|[-+*/%&|^@])$").find(&before).map(|m| m.as_str().chars().count());
        if op.is_some() {
            augmented = true;
        }
        let keep = before.chars().count() - op.unwrap_or(0);
        targets.push(before.chars().take(keep).collect());
        start = i + 1;
        i += 1;
    }
    if targets.is_empty() {
        None
    } else {
        Some(PythonAssignment { targets, value: char_slice(&chars, start, chars.len()), augmented })
    }
}

/// Replace Python string literals with spaces (newlines kept), so text inside a string is never
/// read as a binding. Comments are already blanked by `python_member_lines`.
fn mask_python_strings(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let mut i = 0usize;
    while i < bytes.len() {
        let quote = bytes[i];
        if quote != b'\'' && quote != b'"' {
            i += 1;
            continue;
        }
        let triple = i + 2 < bytes.len() && bytes[i + 1] == quote && bytes[i + 2] == quote;
        let start = i;
        let mut j = if triple { i + 3 } else { i + 1 };
        while j < bytes.len() {
            if bytes[j] == b'\\' {
                j = (j + 2).min(bytes.len());
                continue;
            }
            if triple {
                if j + 2 < bytes.len() && bytes[j] == quote && bytes[j + 1] == quote && bytes[j + 2] == quote {
                    j += 3;
                    break;
                }
            } else if bytes[j] == quote {
                j += 1;
                break;
            } else if bytes[j] == b'\n' {
                break;
            }
            j += 1;
        }
        for byte in out.iter_mut().take(j).skip(start) {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
        i = j;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// How a statement binds `name`: `import`, assignment, `global`, or some other way.
pub fn python_line_bindings(lines: &[String], index: usize, statements: &[bool], name: &str) -> Vec<PythonBinding> {
    python_line_bindings_with(lines, index, statements, name, false)
}

/// @param lines: source lines; @param index: line index; @param statements: statement starts.
/// @param name: local name; @param sources: also read what a loop or `with` target binds from.
pub fn python_line_bindings_with(lines: &[String], index: usize, statements: &[bool], name: &str, sources: bool) -> Vec<PythonBinding> {
    let mut line = lines[index].clone();
    if statements[index] {
        let mut j = index + 1;
        while j < lines.len() && !statements[j] {
            line.push('\n');
            line.push_str(&lines[j]);
            j += 1;
        }
    }
    // Strings blanked byte for byte: an offset into `line` is one into `raw`.
    let raw = line;
    let line = mask_python_strings(&raw);
    let mut out: Vec<PythonBinding> = Vec::new();

    let imported = if statements[index] { re!(r"^\s*(?:from\s+([\w.]+)\s+)?import\s+([\s\S]*)$").captures(&line) } else { None };
    if let Some(imported) = imported {
        let from = imported.text(1);
        let names = imported.text(2).unwrap_or("");
        if from.is_some() && js_trim(names) == "*" {
            return vec![PythonBinding::OTHER];
        }
        if !names.contains(name) {
            return out;
        }
        let cleaned = re!(r"[()\\]").replace_all_str(names, " ");
        for part in cleaned.split(',') {
            let Some(m) = re!(r"^([\w.]+)(?:\s+as\s+(\w+))?$").captures(js_trim(part)) else { continue };
            let m1 = m.text(1).unwrap_or("");
            let m2 = m.text(2);
            let local: String = match m2 {
                Some(a) => a.to_string(),
                None => {
                    if from.is_some() {
                        m1.to_string()
                    } else {
                        m1.split('.').next().unwrap_or("").to_string()
                    }
                }
            };
            if local != name {
                continue;
            }
            let key = match from {
                Some(f) => format!("{f}:{m1}"),
                None => format!("{}:*", if m2.is_some() { m1 } else { local.as_str() }),
            };
            out.push(PythonBinding::Import { key });
        }
        return out;
    }
    if !line.contains(name) {
        return out;
    }
    let esc = escape_regex(name);
    let word = Re::cached(&format!(r"(?<![\w.]){esc}\b(?!\s*[.\[])"), "");
    if !word.is_match(&line) {
        return out;
    }
    let declared_re = re!(r"(?:^|[;:])\s*(global|nonlocal)\s+([\w]+(?:\s*,\s*[\w]+)*)\s*(?:;|$)");
    if let Some(declared) = declared_re.captures(&line) {
        let names = declared.text(2).unwrap_or("");
        let mut declared_name = false;
        for part in names.split(',') {
            if js_trim(part) == name {
                declared_name = true;
            }
        }
        if declared_name {
            let kind = if declared.text(1) == Some("global") {
                PythonBinding::Global
            } else {
                PythonBinding::Nonlocal
            };
            let mut declared_out = vec![kind];
            let assigned = Re::cached(
                &format!(r"(?:^|;)\s*{}\s*(?::[^=;]+)?=(?!=)", escape_regex(name)),
                "",
            );
            if assigned.is_match(&line) {
                declared_out.push(PythonBinding::OTHER);
            }
            return declared_out;
        }
    }
    if statements[index] {
        if re!(r"^\s*case\b").is_match(&line) {
            // A bare/sequence capture or `as other` binds; a keyword argument inside a class
            // pattern (`case Point(other=1)`) does not.
            let pattern = line.trim_start().trim_start_matches("case").trim_start().split(':').next().unwrap_or("");
            let capture = Re::cached(&format!(r"(?<![\w.]){esc}\b(?!\s*[.=])"), "").is_match(pattern)
                || re!(r"\bas\s+[\w]+\b").is_match(pattern) && word.is_match(pattern);
            return if capture { vec![PythonBinding::OTHER] } else { Vec::new() };
        }
        if let Some(assignment) = python_assignment(&line) {
            let target = if assignment.targets.len() == 1 && !assignment.augmented { js_trim(&assignment.targets[0]).to_string() } else { String::new() };
            let annotated = Re::cached(&format!(r#"^{esc}\s*:\s*["']?([\w.]+)["']?$"#), "").captures(&target).and_then(|c| c.text(1).map(|s| s.to_string()));
            if target == name || annotated.is_some() {
                out.push(PythonBinding::Assign { ty: annotated, value: js_trim(&assignment.value).to_string(), line: index });
            } else if assignment.targets.iter().any(|t| word.is_match(t)) {
                out.push(PythonBinding::OTHER);
            }
        } else {
            let annotated = Re::cached(&format!(r#"^\s*{esc}\s*:\s*["']?([\w.]+)["']?\s*$"#), "")
                .captures(&line)
                .and_then(|c| c.text(1).map(|s| s.to_string()));
            if let Some(a) = annotated {
                out.push(PythonBinding::Assign { ty: Some(a), value: String::new(), line: index });
            } else if re!(r"^\s*del\b").is_match(&line) {
                out.push(PythonBinding::OTHER);
            }
        }
    }
    // A target read from its statement's first line says what it is bound from; on a continuation
    // line it is that same binding, read a second time.
    let first = statements[index];
    let target = |from: Option<PythonTargetSource>| {
        if first {
            PythonBinding::Other { line: from.as_ref().map(|_| index), from, repeated: false }
        } else {
            PythonBinding::Other { from: None, line: None, repeated: true }
        }
    };
    if Re::cached(&format!(r"\b{esc}[ \t]*:="), "").is_match(&line) {
        out.push(PythonBinding::OTHER);
    }
    // `as name`, and `as (a, name)` / `as [a, name]`, which a `with` gives one value each.
    if Re::cached(&format!(r"\bas[ \t]+{esc}\b|\bas\s*[(\[][^)\]]*(?<![\w.]){esc}\b"), "").is_match(&line) {
        out.push(target(if sources && first { python_with_source(&raw, &line, name) } else { None }));
    }
    // (Only a statement's first few loops over the name are read for what they bind it from.)
    let mut read = 0;
    for loop_ in re!(r"\bfor\s+([^:]+?)\s+in\b", "g").captures_iter(&line) {
        let targets = loop_.text(1).unwrap_or("");
        if !word.is_match(targets) {
            continue;
        }
        let plain = sources && first && js_trim(targets) == name && {
            read += 1;
            read <= 4
        };
        let source = match loop_.get(0) {
            Some(whole) if plain => python_loop_source(&raw, &line, whole.start(), whole.end()),
            _ => None,
        };
        out.push(target(source));
    }
    for lambda in re!(r"\blambda\b([^:]*):", "g").captures_iter(&line) {
        if word.is_match(lambda.text(1).unwrap_or("")) {
            out.push(PythonBinding::OTHER);
        }
    }
    out
}

/// Where the bracket opened at `open` closes in `code` (strings blanked), or its length when it
/// never does (upstream `pythonClosingParen`).
pub(crate) fn python_closing_paren(code: &[u8], open: usize) -> usize {
    let mut depth = 0i32;
    for (i, &c) in code.iter().enumerate().skip(open) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    code.len()
}

/// Whether the word `w` starts at byte `i` of `code` and ends at a word boundary.
fn word_at(code: &[u8], i: usize, w: &str) -> bool {
    code[i..].starts_with(w.as_bytes()) && !code.get(i + w.len()).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// The iterable of the `for <name> in` clause at `for_at` of a statement, the text after its `in`
/// (at `after_in`): a loop statement's runs to the `:` that ends its header, a comprehension's to
/// its next `if` / `for` clause or to the bracket that closes it. None when it cannot be cut out
/// whole. `code` is the statement with its strings blanked byte for byte, `raw` the statement.
///
/// Read a line at a time from the clause on: a statement can be a table of ten thousand rows, and
/// each of them a clause.
fn python_loop_source(raw: &str, code: &str, for_at: usize, after_in: usize) -> Option<PythonTargetSource> {
    let b = code.as_bytes();
    let mut base = code[..for_at].rfind('\n').map_or(0, |i| i + 1);
    let mut stop = code[for_at..].find('\n').map_or(code.len(), |i| for_at + i);
    if after_in > stop || !code[for_at..].starts_with("for") {
        return None;
    }
    let is_statement = base == 0 && re!(r"^\s*(?:async\s+)?$").is_match(&code[..for_at]);
    let mut depth = 0i32;
    let mut rows = 0;
    let mut i = after_in;
    let end = loop {
        if i >= stop {
            // The clause goes on, on the next line of the statement.
            rows += 1;
            if stop >= code.len() || rows > 64 {
                return None;
            }
            base = stop + 1;
            stop = code[base..].find('\n').map_or(code.len(), |k| base + k);
            i = base;
            continue;
        }
        let c = b[i];
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    if is_statement {
                        return None;
                    }
                    break i;
                }
                depth -= 1;
            }
            _ if depth == 0 => {
                if is_statement {
                    if c == b':' {
                        break i;
                    }
                } else if (i == base || b[i - 1].is_ascii_whitespace()) && (word_at(b, i, "if") || word_at(b, i, "for") || word_at(b, i, "async")) {
                    break i;
                }
            }
            _ => {}
        }
        i += 1;
    };
    let iterable = js_trim(&raw[after_in..end]);
    (!iterable.is_empty()).then(|| PythonTargetSource::Loop { iterable: iterable.to_string() })
}

/// What a `with` statement binds `name` from: the context manager of the item whose target is the
/// name itself (`with open(p) as name`), or a flat tuple or list of plain names holding it once
/// (`as (out, name)`), with its place there. None for any other statement, and for a target of
/// another shape (a nested or starred one) or a name the statement binds twice. `code` is the
/// statement with its strings blanked byte for byte, `raw` the statement.
fn python_with_source(raw: &str, code: &str, name: &str) -> Option<PythonTargetSource> {
    let head = re!(r"^\s*(?:async\s+)?with\b").find(code)?;
    if utf16_len(raw) > 4000 {
        return None;
    }
    let b = code.as_bytes();
    // The header runs to the `:` at bracket depth 0.
    let mut depth = 0i32;
    let mut end = None;
    for (i, &c) in b.iter().enumerate().skip(head.end()) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b':' if depth == 0 => {
                end = Some(i);
                break;
            }
            _ => {}
        }
    }
    let mut from = head.end();
    let mut to = end?;
    while from < to && b[from].is_ascii_whitespace() {
        from += 1;
    }
    while to > from && b[to - 1].is_ascii_whitespace() {
        to -= 1;
    }
    // `with (a() as x, b() as y):` wraps its items in one pair of parentheses.
    if b.get(from) == Some(&b'(')
        && python_closing_paren(b, from) + 1 == to
        && re!(r"\sas\s").is_match(&code[from + 1..to - 1])
        && python_top_level_as(b, from, to).is_none()
    {
        from += 1;
        to -= 1;
    }
    let mut found: Option<(String, Option<usize>)> = None;
    let mut start = from;
    depth = 0;
    for i in from..=to {
        let c = if i < to { b[i] } else { b',' };
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        if c != b',' || depth != 0 {
            continue;
        }
        if let Some(as_at) = python_top_level_as(b, start, i) {
            let written = js_trim(&code[as_at + 2..i]);
            let mut place: Option<Option<usize>> = None;
            if written == name {
                place = Some(None);
            } else if re!(r"^[(\[][\s\S]*[)\]]$").is_match(written) {
                let mut parts: Vec<&str> = python_top_level_parts(&written[1..written.len() - 1]).into_iter().map(js_trim).collect();
                if parts.last() == Some(&"") {
                    parts.pop();
                }
                if parts.iter().all(|p| re!(r"^[A-Za-z_]\w*$").is_match(p)) && parts.iter().filter(|p| **p == name).count() == 1 {
                    place = Some(parts.iter().position(|p| *p == name));
                }
            }
            if let Some(place) = place {
                if found.is_some() {
                    return None;
                }
                found = Some((js_trim(&raw[start..as_at]).to_string(), place));
            } else if python_target_binds(written, name) {
                return None;
            }
        }
        start = i + 1;
    }
    match found {
        Some((manager, index)) if !manager.is_empty() => Some(PythonTargetSource::With { manager, index }),
        _ => None,
    }
}

/// Where the last ` as ` at bracket depth 0 of `code[from..to]` starts.
fn python_top_level_as(code: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut at = None;
    for (i, &c) in code.iter().enumerate().take(to).skip(from) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'a' if depth == 0
                && code.get(i + 1) == Some(&b's')
                && i > 0
                && code[i - 1].is_ascii_whitespace()
                && code.get(i + 2).is_some_and(|c| c.is_ascii_whitespace() || *c == b'(' || *c == b'[') =>
            {
                at = Some(i)
            }
            _ => {}
        }
    }
    at
}

/// @param name: local name; @param r: reference; @param ctx: resolution context; @param imports_bind: count imports as bindings.
pub fn python_binds_locally(name: &str, r: &UnresolvedRef, ctx: &Ctx, imports_bind: bool) -> bool {
    if python_class_body_binds(name, r, ctx) {
        return true;
    }
    let lines = python_member_lines(&r.file_path, ctx);
    let statements = python_statement_starts(&r.file_path, ctx);
    let param = Re::cached(&format!(r"[(,]\s*\*{{0,2}}{}\s*[:=,)]", escape_regex(name)), "");
    let mut scopes: Vec<NodeRef> = ctx
        .get_nodes_in_file(&r.file_path)
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method) && n.start_line <= r.line && n.end_line >= r.line)
        .cloned()
        .collect();
    scopes.sort_by(|a, b| b.start_line.cmp(&a.start_line));
    for scope in &scopes {
        let own = python_own_lines(Some(scope), &r.file_path, ctx);
        let bindings: Vec<PythonBinding> = own.iter().flat_map(|&i| python_line_bindings(&lines, i, &statements, name)).collect();
        if bindings.iter().any(|b| matches!(b, PythonBinding::Global)) {
            return false;
        }
        let def = own.iter().copied().find(|&i| re!(r"^\s*(?:async\s+)?def\b").is_match(&lines[i]));
        let mut header = scope.signature.clone().unwrap_or_default();
        let mut j = def.unwrap_or(lines.len());
        while j < lines.len() && (Some(j) == def || !statements[j]) {
            header.push_str(&lines[j]);
            j += 1;
        }
        if param.is_match(&header) {
            return true;
        }
        if bindings.iter().any(|b| !matches!(b, PythonBinding::Global) && (!matches!(b, PythonBinding::Import { .. }) || imports_bind)) {
            return true;
        }
    }
    false
}

/// The import keys a file binds at module scope (indentation zero). A from-import written inside
/// a function is not in this set, so it cannot leak into another function's resolution.
pub fn python_module_import_keys(name: &str, file_path: &str, ctx: &Ctx) -> HashSet<String> {
    let lines = python_member_lines(file_path, ctx);
    let statements = python_statement_starts(file_path, ctx);
    let mut keys = HashSet::new();
    for i in 0..lines.len() {
        if !statements[i] || lines[i].is_empty() || lines[i].starts_with(char::is_whitespace) {
            continue;
        }
        for binding in python_line_bindings(&lines, i, &statements, name) {
            if let PythonBinding::Import { key } = binding {
                keys.insert(key);
            }
        }
    }
    keys
}

fn python_lambda_covers_reference(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(lines) = ctx.get_file_lines(&r.file_path) else { return false };
    let Some(line) = r.line.checked_sub(1).and_then(|i| lines.get(i as usize)) else { return false };
    let mut units = 0usize;
    let mut reference = line.len();
    for (i, c) in line.char_indices() {
        if units >= r.column as usize {
            reference = i;
            break;
        }
        units += c.len_utf16();
    }
    for lambda in re!(r"\blambda\b([^:]*):", "g").captures_iter(line) {
        let params = lambda.text(1).unwrap_or("");
        if !Re::cached(&format!(r"(?<![\w$]){}(?![\w$])", escape_regex(name)), "").is_match(params) {
            continue;
        }
        let body = lambda.get(0).map(|m| m.end()).unwrap_or(0);
        let mut depth = 0i32;
        let mut end = line.len();
        for (i, c) in line[body..].char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    if depth == 0 {
                        end = body + i;
                        break;
                    }
                    depth -= 1;
                }
                ',' if depth == 0 => {
                    end = body + i;
                    break;
                }
                _ => {}
            }
        }
        if reference >= body && reference < end {
            return true;
        }
    }
    false
}

fn python_header_binds(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(node) = ctx.node_by_id(&r.from_node_id) else { return false };
    let signature = node.signature.clone().unwrap_or_default();
    Re::cached(&format!(r"[(,]\s*\*{{0,2}}{}\s*[:=,)]", escape_regex(name)), "").is_match(&signature)
}

/// A Python module receiver the surrounding function binds to something else (parameter, local,
/// `with`/`for`/`except` target, walrus, comprehension/lambda/case), so import resolution must
/// not treat it as the module the file imports. A function-local import is not shadowing; it is
/// resolved to its own module separately (upstream b700a3ee).
pub fn python_import_receiver_shadowed(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Python || !r.is_kind(codegraph_types::EdgeKind::Calls) {
        return false;
    }
    let receiver = if let Some((root, _)) = r.reference_name.split_once('.') {
        root.to_string()
    } else {
        let Some(bare) = super::calls::bare_call_receiver(r, ctx) else { return false };
        bare.receiver.split('.').next().unwrap_or("").to_string()
    };
    if receiver.is_empty() {
        return false;
    }
    if !ctx.get_import_mappings(&r.file_path, Language::Python).iter().any(|m| m.local_name == receiver) {
        return false;
    }
    if python_function_module_alias(&receiver, r, ctx).is_some() {
        return false;
    }
    if !python_binds_locally(&receiver, r, ctx, false) {
        return false;
    }
    // A lambda parameter binds only the lambda's own body; `run(lambda other: 1, other.persist())`
    // does not shadow the module for the second argument (upstream b700a3ee).
    let line = ctx
        .get_file_lines(&r.file_path)
        .and_then(|lines| r.line.checked_sub(1).and_then(|i| lines.get(i as usize)).cloned())
        .unwrap_or_default();
    if line.contains("lambda") && line.contains(&receiver) && !python_lambda_covers_reference(&receiver, r, ctx) {
        return python_header_binds(&receiver, r, ctx);
    }
    true
}

/// The module a function-local `import x` / `from m import x` binds `name` to, when it is
/// one dotted module.
pub fn python_function_module_alias(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    if r.language != Language::Python || !re!(r"^\w+$").is_match(name) {
        return None;
    }
    let lines = python_member_lines(&r.file_path, ctx);
    let statements = python_statement_starts(&r.file_path, ctx);
    let mut scopes: Vec<NodeRef> = ctx
        .get_nodes_in_file(&r.file_path)
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method) && n.start_line <= r.line && n.end_line >= r.line)
        .cloned()
        .collect();
    scopes.sort_by(|a, b| b.start_line.cmp(&a.start_line));
    for scope in &scopes {
        let bindings: Vec<PythonBinding> =
            python_own_lines(Some(scope), &r.file_path, ctx).iter().flat_map(|&i| python_line_bindings(&lines, i, &statements, name)).collect();
        if bindings.is_empty() {
            continue;
        }
        let modules: IndexSet<String> = bindings
            .iter()
            .filter_map(|b| match b {
                PythonBinding::Import { key } if key.ends_with(":*") => Some(key[..key.len() - 2].to_string()),
                // `from pkg import third as other` binds the module pkg.third when that names a
                // module file (a class or function of the same name does not).
                PythonBinding::Import { key } => {
                    let (source, name) = key.split_once(':')?;
                    let module = format!("{source}.{name}");
                    resolve_import_path(&module, &r.file_path, Language::Python, ctx).map(|_| module)
                }
                _ => None,
            })
            .collect();
        let module = modules.iter().next().cloned().unwrap_or_default();
        return if modules.len() == 1 && !module.is_empty() && module.contains('.') && !python_binds_locally(name, r, ctx, false) {
            Some(module)
        } else {
            None
        };
    }
    None
}

/// The zero-based statement lines of a Python file that import something inside a function or
/// method, read once per file.
fn python_function_import_lines(file_path: &str, ctx: &Ctx) -> Rc<Vec<usize>> {
    let memo = ctx.memo::<FunctionImportLinesMemo>();
    if let Some(found) = memo.0.borrow().get(file_path) {
        return found.clone();
    }
    let lines = python_member_lines(file_path, ctx);
    let statements = python_statement_starts(file_path, ctx);
    let mut in_def = vec![false; lines.len() + 1];
    for def in ctx.get_nodes_in_file(file_path).iter().filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method)) {
        let (from, to) = (def.start_line as usize, (def.end_line as usize).min(lines.len()));
        for slot in in_def.iter_mut().take(to).skip(from) {
            *slot = true;
        }
    }
    let found: Rc<Vec<usize>> =
        Rc::new((0..lines.len()).filter(|&i| in_def[i] && statements[i] && re!(r"\bimport\b").is_match(&lines[i])).collect());
    memo.0.borrow_mut().insert(file_path.to_string(), found.clone());
    found
}

/// The import keys binding `name` inside a function or method of `file_path`, keyed as
/// `python_line_bindings` keys them: `def reverts(raw): from pkg.core import reverts` gives
/// `pkg.core:reverts`. Such an import binds the name in that function only (upstream d2f3f07e).
pub fn python_function_import_keys(name: &str, file_path: &str, ctx: &Ctx) -> Rc<HashSet<String>> {
    let memo = ctx.memo::<ImportKeysMemo>();
    let key = format!("fn\0{file_path}\0{name}");
    if let Some(k) = memo.0.borrow().get(&key) {
        return k.clone();
    }
    let lines = python_member_lines(file_path, ctx);
    let statements = python_statement_starts(file_path, ctx);
    let mut keys = HashSet::new();
    for &i in python_function_import_lines(file_path, ctx).iter() {
        for b in python_line_bindings(&lines, i, &statements, name) {
            if let PythonBinding::Import { key } = b {
                keys.insert(key);
            }
        }
    }
    let keys = Rc::new(keys);
    memo.0.borrow_mut().insert(key, keys.clone());
    keys
}

/// How the code around a bare Python reference binds `name`, as far as the file's imports go.
enum PythonScopeImport {
    /// Nothing nearer binds it, or the function declares it `global`: the module's imports.
    Module,
    /// A function-local from-import, the one import that binds it there (its key).
    From(String),
    /// A function-local `import module as name` (or `import name`), the one import that binds it
    /// there. The file's mappings stay as they are.
    ModuleImport,
    /// Bound locally (upstream's `'local'`): a parameter, an assignment or other local, a nested
    /// `def` or `class`, two different imports, or the reference's own statement (a lambda
    /// parameter, a comprehension variable, a walrus). The file's mappings stay as they are.
    Local,
}

/// The reference [`is_python_bound_around_call`] last answered (file, line, column, name), and
/// the answer: it is asked of every same-named candidate of one call.
#[derive(Default)]
struct PythonBoundAroundLast(std::cell::RefCell<Option<(String, bool)>>);

/// Whether a bare Python call's name is bound by the code around it rather than by the module
/// (upstream's `pythonReceiverBinding(…) === 'local'`): the calling function or one enclosing it
/// binds it (a parameter, an assignment, a `for`/`with`/`except` target, a nested `def`), or the
/// call sits in a lambda or comprehension that does. Class bodies in between bind nothing a method
/// can see.
pub fn is_python_bound_around_call(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let key = format!("{}\0{}\0{}\0{}", r.file_path, r.line, r.column, r.reference_name);
    let last = ctx.memo::<PythonBoundAroundLast>();
    if let Some((seen, bound)) = last.0.borrow().as_ref() {
        if *seen == key {
            return *bound;
        }
    }
    let bound = r.language == Language::Python
        && re!(r"^[A-Za-z_]\w*$").is_match(&r.reference_name)
        && matches!(python_scope_import(&r.reference_name, r, ctx), PythonScopeImport::Local);
    *last.0.borrow_mut() = Some((key, bound));
    bound
}

/// @param name: local name; @param r: reference; @param ctx: resolution context.
pub fn python_class_body_binds(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let lines = python_member_lines(&r.file_path, ctx);
    let statements = python_statement_starts(&r.file_path, ctx);
    /// @param node: class or method node.
    let header_end = |node: &NodeRef| {
        let mut depth = 0i64;
        for index in node.start_line.saturating_sub(1) as usize..lines.len() {
            for (column, ch) in lines[index].char_indices() {
                match ch {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' => depth -= 1,
                    ':' if depth == 0 => return (index as u32 + 1, column as u32),
                    _ => {}
                }
            }
        }
        (node.end_line, node.end_column)
    };
    let mut classes: Vec<&NodeRef> = nodes
        .iter()
        .filter(|node| {
            node.kind == NodeKind::Class
                && (node.start_line, node.start_column) <= (r.line, r.column)
                && (r.line, r.column) <= (node.end_line, node.end_column)
        })
        .collect();
    classes.sort_by_key(|node| node.end_line.saturating_sub(node.start_line));
    let Some(mut class) = classes.first().copied() else {
        return false;
    };
    if (r.line, r.column) <= header_end(class) {
        let Some(parent) = classes.get(1).copied() else {
            return false;
        };
        class = parent;
    }
    for node in nodes.iter() {
        let in_method = (node.kind == NodeKind::Function || node.kind == NodeKind::Method)
            && node.start_line > class.start_line
            && (node.start_line, node.start_column) <= (r.line, r.column)
            && (r.line, r.column) <= (node.end_line, node.end_column)
            && node.end_line <= class.end_line
            && (r.line, r.column) > header_end(node);
        if in_method {
            return false;
        }
    }
    let own = python_own_lines(Some(class), &r.file_path, ctx);
    let global_decl = Re::cached(
        &format!(r"(?:^|[;:])\s*global\s+(?:[A-Za-z_]\w*\s*,\s*)*{}(?![\w$])", escape_regex(name)),
        "",
    );
    if own.iter().any(|&index| (index as u32 + 1) <= r.line && global_decl.is_match(&lines[index])) {
        return false;
    }
    if let Some(line) = lines.get(r.line.saturating_sub(1) as usize) {
        let prefix: String = line.chars().take(r.column as usize).collect();
        let in_lambda_body = re!(r"\blambda\b[^:]*:[^;,]*$").is_match(&prefix);
        let in_comprehension = re!(r"[\[({][^;]*\bfor\b[^;]*\bin\b[^;]*\b(?:for|if)\b[^;]*$").is_match(&prefix);
        if in_lambda_body || in_comprehension {
            return false;
        }
    }
    for &index in own.iter() {
        if (index as u32 + 1) < r.line
            && !python_line_bindings(&lines, index, &statements, name).is_empty()
        {
            return true;
        }
        if index as u32 + 1 == r.line {
            let mut prefix_lines = (*lines).clone();
            if let Some(line) = prefix_lines.get_mut(index) {
                let cut = (r.column as usize).min(line.len());
                line.truncate(cut);
            }
            if !python_line_bindings(&prefix_lines, index, &statements, name).is_empty() {
                return true;
            }
        }
    }
    for node in nodes.iter() {
        let direct = node.name == name
            && node.id != class.id
            && (node.kind == NodeKind::Function
                || node.kind == NodeKind::Method
                || node.kind == NodeKind::Class)
            && node.start_line > class.start_line
            && (node.start_line, node.start_column) < (r.line, r.column)
            && node.end_line <= class.end_line;
        if !direct {
            continue;
        }
        let mut nested_inside_other = false;
        for other in nodes.iter() {
            let between = other.id != class.id
                && other.id != node.id
                && (other.kind == NodeKind::Function
                    || other.kind == NodeKind::Method
                    || other.kind == NodeKind::Class)
                && other.start_line > class.start_line
                && other.start_line <= node.start_line
                && other.end_line >= node.end_line
                && other.end_line <= class.end_line;
            if between {
                nested_inside_other = true;
                break;
            }
        }
        if !nested_inside_other {
            return true;
        }
    }
    false
}

/// @param r: reference; @param ctx: resolution context.
pub fn python_nested_def_is_nearest_binding(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let name = &r.reference_name;
    if r.language != Language::Python || !re!(r"^[A-Za-z_]\w*$").is_match(name) {
        return false;
    }
    if python_class_body_binds(name, r, ctx) {
        return false;
    }
    let lines = python_member_lines(&r.file_path, ctx);
    let statements = python_statement_starts(&r.file_path, ctx);
    if r.line > 0 && !lines.is_empty() {
        let mut i = (r.line as usize - 1).min(lines.len() - 1);
        while i > 0 && !statements[i] {
            i -= 1;
        }
        if python_line_bindings(&lines, i, &statements, name)
            .iter()
            .any(|b| matches!(b, PythonBinding::Other { .. }))
        {
            return false;
        }
    }
    let param = Re::cached(
        &format!(r"[(,]\s*\*{{0,2}}{}\s*[:=,)]", escape_regex(name)),
        "",
    );
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let mut scopes: Vec<&NodeRef> = nodes
        .iter()
        .filter(|n| {
            matches!(n.kind, NodeKind::Function | NodeKind::Method)
                && n.start_line <= r.line
                && n.end_line >= r.line
        })
        .collect();
    scopes.sort_by(|a, b| b.start_line.cmp(&a.start_line));
    let closure_reference = r.line > 0
        && lines.get(r.line as usize - 1).is_some_and(|line| {
            let before = &line[..(r.column as usize).min(line.len())];
            re!(r"\blambda\b").is_match(before) || re!(r"[\[({][^\])}]*\bfor\b").is_match(before)
        });
    for (scope_index, scope) in scopes.iter().enumerate() {
        let own = python_own_lines(Some(scope), &r.file_path, ctx);
        let all_bindings: Vec<(usize, PythonBinding)> = own
            .iter()
            .flat_map(|&i| {
                python_line_bindings(&lines, i, &statements, name)
                    .into_iter()
                    .map(move |b| (i, b))
            })
            .collect();
        let mut has_nonlocal = false;
        let mut bindings: Vec<(usize, PythonBinding)> = Vec::new();
        for (index, binding) in all_bindings {
            if matches!(binding, PythonBinding::Nonlocal) {
                has_nonlocal = true;
            } else {
                bindings.push((index, binding));
            }
        }
        let has_global = bindings
            .iter()
            .any(|(_, b)| matches!(b, PythonBinding::Global));
        let bindings: Vec<(usize, PythonBinding)> = bindings
            .into_iter()
            .filter(|(_, b)| !matches!(b, PythonBinding::Global))
            .collect();
        let nested: Vec<&NodeRef> = nodes
            .iter()
            .filter(|n| {
                n.name == *name
                    && n.id != scope.id
                    && matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class)
                    && n.start_line > scope.start_line
                    && n.end_line <= scope.end_line
                    && !nodes.iter().any(|other| {
                        other.id != scope.id
                            && other.id != n.id
                            && (other.kind == NodeKind::Function
                    || other.kind == NodeKind::Method
                    || other.kind == NodeKind::Class)
                            && other.start_line > scope.start_line
                            && other.end_line <= scope.end_line
                            && other.start_line <= n.start_line
                            && other.end_line >= n.end_line
                    })
            })
            .collect();
        if nested.len() > 1 {
            return false;
        }
        let nested = nested.first().copied();
        if has_nonlocal && nested.is_none() {
            if !bindings.is_empty() {
                return false;
            }
            continue;
        }
        if has_global && nested.is_none() {
            return false;
        }
        let def = own
            .iter()
            .copied()
            .find(|&i| re!(r"^\s*(?:async\s+)?def\b").is_match(&lines[i]));
        let mut header = scope.signature.clone().unwrap_or_default();
        let mut j = def.unwrap_or(lines.len());
        while j < lines.len() && (Some(j) == def || !statements[j]) {
            header.push_str(&lines[j]);
            j += 1;
        }
        if param.is_match(&header) && nested.is_none() {
            return false;
        }
        let Some(nested) = nested else {
            if !bindings.is_empty() {
                return false;
            }
            continue;
        };
        let sibling_nonlocal_rebind = nodes.iter().any(|child| {
            child.id != scope.id
                && child.id != nested.id
                && matches!(child.kind, NodeKind::Function | NodeKind::Method)
                && child.start_line > scope.start_line
                && child.end_line <= scope.end_line
                && !nodes.iter().any(|other| {
                    other.id != scope.id
                        && other.id != child.id
                        && matches!(
                            other.kind,
                            NodeKind::Function | NodeKind::Method | NodeKind::Class
                        )
                        && other.start_line > scope.start_line
                        && other.end_line <= scope.end_line
                        && other.start_line <= child.start_line
                        && other.end_line >= child.end_line
                })
                && {
                    let own = python_own_lines(Some(child), &r.file_path, ctx);
                    let child_bindings: Vec<PythonBinding> = own
                        .iter()
                        .flat_map(|&i| python_line_bindings(&lines, i, &statements, name))
                        .collect();
                    child_bindings
                        .iter()
                        .any(|b| matches!(b, PythonBinding::Nonlocal))
                        && child_bindings
                            .iter()
                            .any(|b| !matches!(b, PythonBinding::Nonlocal))
                }
        });
        if sibling_nonlocal_rebind {
            return false;
        }
        if scope_index == 0 && !closure_reference {
            if r.line <= nested.start_line {
                return false;
            }
            let replaced = bindings.iter().any(|(i, binding)| {
                let line = *i as u32 + 1;
                if line > nested.start_line && line < r.line {
                    return true;
                }
                if line != r.line {
                    return false;
                }
                let text = lines.get(*i).map_or("", |line| line.as_str());
                let before = &text[..(r.column as usize).min(text.len())];
                match binding {
                    PythonBinding::Assign { .. } => before.contains(';'),
                    _ => before.contains(';') || before.contains(':'),
                }
            });
            return !replaced;
        }
        return !bindings
            .iter()
            .any(|(i, _)| *i as u32 + 1 > nested.start_line);
    }
    false
}

/// @param name: local name; @param r: reference; @param ctx: resolution context.
fn python_scope_import(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> PythonScopeImport {
    if python_class_body_binds(name, r, ctx) {
        return PythonScopeImport::Local;
    }
    let lines = python_member_lines(&r.file_path, ctx);
    let statements = python_statement_starts(&r.file_path, ctx);
    if r.line > 0 && !lines.is_empty() {
        let mut i = (r.line as usize - 1).min(lines.len() - 1);
        while i > 0 && !statements[i] {
            i -= 1;
        }
        // A lambda parameter, a comprehension variable or a walrus in the reference's statement.
        if python_line_bindings(&lines, i, &statements, name).iter().any(|b| matches!(b, PythonBinding::Other { .. })) {
            return PythonScopeImport::Local;
        }
    }
    let param = Re::cached(&format!(r"[(,]\s*\*{{0,2}}{}\s*[:=,)]", escape_regex(name)), "");
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let mut scopes: Vec<&NodeRef> =
        nodes.iter().filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method) && n.start_line <= r.line && n.end_line >= r.line).collect();
    scopes.sort_by(|a, b| b.start_line.cmp(&a.start_line));
    for scope in scopes {
        let own = python_own_lines(Some(scope), &r.file_path, ctx);
        let bindings: Vec<PythonBinding> = own.iter().flat_map(|&i| python_line_bindings(&lines, i, &statements, name)).collect();
        if bindings.iter().any(|b| matches!(b, PythonBinding::Global)) {
            return PythonScopeImport::Module;
        }
        let def = own.iter().copied().find(|&i| re!(r"^\s*(?:async\s+)?def\b").is_match(&lines[i]));
        let mut header = scope.signature.clone().unwrap_or_default();
        let mut j = def.unwrap_or(lines.len());
        while j < lines.len() && (Some(j) == def || !statements[j]) {
            header.push_str(&lines[j]);
            j += 1;
        }
        let nested = nodes.iter().any(|n| {
            n.name == name
                && n.id != scope.id
                && matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class)
                && n.start_line > scope.start_line
                && n.end_line <= scope.end_line
        });
        if param.is_match(&header) || nested {
            return PythonScopeImport::Local;
        }
        // Two imports binding the name differently: which one a reference reads depends on the
        // path the function took, so it is bound locally.
        let mut imported: Option<&String> = None;
        for b in &bindings {
            match b {
                PythonBinding::Import { key } if imported.is_none_or(|k| k == key) => imported = Some(key),
                _ => return PythonScopeImport::Local,
            }
        }
        if let Some(key) = imported {
            return if key.ends_with(":*") { PythonScopeImport::ModuleImport } else { PythonScopeImport::From(key.clone()) };
        }
    }
    PythonScopeImport::Module
}

/// The file's import mappings as a bare Python name reads them (upstream d2f3f07e, their #3229).
/// The mappings read from-imports at any depth, so `from pkg.core import reverts` written inside
/// one function was the whole file's, and every other call of `reverts` linked the import, though
/// the file's own `def reverts` is what those calls run. Where no function around the reference
/// binds the name, the mappings only function-local imports make are dropped; the module's own
/// imports (at the top, under `try:`, or in a function that declares the name `global`, read by
/// `python_global_bindings`) still bind every call. Inside the importing function, that import's
/// mapping is the one read. Any other binding leaves the mappings as they are.
///
/// `python_module_import_keys`, which the dotted-receiver path reads, counts column-zero imports
/// only; this reader needs the `try:` and `global` ones, so it does not use it.
pub fn python_bare_imports_in_scope(r: &UnresolvedRef, imports: Rc<Vec<ImportMapping>>, ctx: &Ctx) -> Rc<Vec<ImportMapping>> {
    let name = r.reference_name.as_str();
    if r.language != Language::Python
        || r.is_kind(codegraph_types::EdgeKind::Imports)
        || !re!(r"^[A-Za-z_]\w*$").is_match(name)
        || !imports.iter().any(|m| m.local_name == name)
    {
        return imports;
    }
    let local = python_function_import_keys(name, &r.file_path, ctx);
    if local.is_empty() {
        return imports;
    }
    let key_of = |m: &ImportMapping| if m.is_namespace { format!("{}:*", m.source) } else { format!("{}:{}", m.source, m.exported_name) };
    let kept: Vec<ImportMapping> = match python_scope_import(name, r, ctx) {
        PythonScopeImport::Local | PythonScopeImport::ModuleImport => return imports,
        PythonScopeImport::Module => {
            let module: HashSet<String> = python_global_bindings(name, &r.file_path, ctx)
                .iter()
                .filter_map(|b| if let PythonBinding::Import { key } = b { Some(key.clone()) } else { None })
                .collect();
            imports.iter().filter(|m| m.local_name != name || module.contains(&key_of(*m)) || !local.contains(&key_of(*m))).cloned().collect()
        }
        PythonScopeImport::From(key) => imports.iter().filter(|m| m.local_name != name || (!m.is_namespace && key_of(*m) == key)).cloned().collect(),
    };
    Rc::new(kept)
}

// -- Module-level scans --------------------------------------------------------------

fn scan_python_import_keys(name: &str, file_path: &str, ctx: &Ctx) -> HashSet<String> {
    let lines = python_member_lines(file_path, ctx);
    let statements = python_statement_starts(file_path, ctx);
    let mut keys = HashSet::new();
    for i in 0..lines.len() {
        if !statements[i] || !re!(r"\bimport\b").is_match(&lines[i]) {
            continue;
        }
        for b in python_line_bindings(&lines, i, &statements, name) {
            if let PythonBinding::Import { key } = b {
                keys.insert(key);
            }
        }
    }
    keys
}

/// The distinct module-qualified keys `name` is imported under in the file.
pub fn python_import_keys(name: &str, file_path: &str, ctx: &Ctx) -> Rc<HashSet<String>> {
    let memo = ctx.memo::<ImportKeysMemo>();
    let key = format!("{file_path}\0{name}");
    if let Some(k) = memo.0.borrow().get(&key) {
        return k.clone();
    }
    let keys = Rc::new(scan_python_import_keys(name, file_path, ctx));
    memo.0.borrow_mut().insert(key, keys.clone());
    keys
}

fn scan_python_global_bindings(name: &str, file_path: &str, ctx: &Ctx) -> Vec<PythonBinding> {
    let lines = python_member_lines(file_path, ctx);
    let statements = python_statement_starts(file_path, ctx);
    let scopes: Vec<NodeRef> = ctx
        .get_nodes_in_file(file_path)
        .iter()
        .filter(|n| matches!(n.kind, NodeKind::Class | NodeKind::Function | NodeKind::Method))
        .cloned()
        .collect();
    let mut regions: Vec<Vec<usize>> = vec![python_own_lines(None, file_path, ctx).to_vec()];
    for i in 0..lines.len() {
        if !re!(r"^\s*global\b").is_match(&lines[i]) || python_line_bindings(&lines, i, &statements, name).is_empty() {
            continue;
        }
        let mut here: Vec<&NodeRef> = scopes.iter().filter(|n| n.start_line as usize <= i + 1 && n.end_line as usize >= i + 1).collect();
        here.sort_by(|a, b| b.start_line.cmp(&a.start_line));
        if let Some(scope) = here.first() {
            if scope.kind != NodeKind::Class {
                regions.push(python_own_lines(Some(scope), file_path, ctx).to_vec());
            }
        }
    }
    let script = python_main_block_lines(file_path, ctx);
    regions
        .iter()
        .flat_map(|region| region.iter().filter(|i| !script.contains(i)).flat_map(|&i| python_line_bindings(&lines, i, &statements, name)).collect::<Vec<_>>())
        .filter(|b| !matches!(b, PythonBinding::Global))
        .collect()
}

pub fn python_global_bindings(name: &str, file_path: &str, ctx: &Ctx) -> Rc<Vec<PythonBinding>> {
    let memo = ctx.memo::<GlobalBindingsMemo>();
    let key = format!("{file_path}\0{name}");
    if let Some(b) = memo.0.borrow().get(&key) {
        return b.clone();
    }
    let bindings = Rc::new(scan_python_global_bindings(name, file_path, ctx));
    memo.0.borrow_mut().insert(key, bindings.clone());
    bindings
}

fn python_main_block_lines(file_path: &str, ctx: &Ctx) -> Rc<HashSet<usize>> {
    let memo = ctx.memo::<MainBlockMemo>();
    if let Some(m) = memo.0.borrow().get(file_path) {
        return m.clone();
    }
    let lines = python_member_lines(file_path, ctx);
    let mut inside: HashSet<usize> = HashSet::new();
    let guard_re = re!(r#"^if\s+(?:__name__\s*==\s*(['"])__main__\1|(['"])__main__\2\s*==\s*__name__)\s*:"#);
    for i in 0..lines.len() {
        let Some(guard) = guard_re.find(&lines[i]) else { continue };
        if !js_trim(&lines[i][guard.end()..]).is_empty() {
            inside.insert(i);
        }
        let mut j = i + 1;
        while j < lines.len() && !re!(r"^\S").is_match(&lines[j]) {
            inside.insert(j);
            j += 1;
        }
    }
    let inside = Rc::new(inside);
    memo.0.borrow_mut().insert(file_path.to_string(), inside.clone());
    inside
}

/// Replace the contents of string literals with spaces (keeping the quotes).
pub fn blank_python_strings(text: &str) -> String {
    re!(r#"(['"])(?:\\.|(?!\1)[^\\\n])*\1"#, "g").replace_all(text, |caps| {
        let whole = caps.text(0)?;
        let n = whole.chars().count();
        let q = whole.chars().next()?;
        Some(format!("{q}{}{q}", " ".repeat(n.saturating_sub(2))))
    })
}

fn is_python_test_file(file_path: &str) -> bool {
    is_test_path(file_path) || re!(r"(?:^|/)conftest\.py$").is_match(&file_path.replace('\\', "/"))
}

/// `Foo(...)` / `pkg.Foo(...)` — the class a constructor call names — when `text` is exactly that call.
pub fn python_constructor_call(text: &str) -> Option<String> {
    let mut text = text.to_string();
    // Peel redundant outer parentheses.
    loop {
        let wrapped = js_trim(&text).to_string();
        if !wrapped.starts_with('(') {
            break;
        }
        let chars: Vec<char> = wrapped.chars().collect();
        let mut depth = 0i64;
        let mut close: Option<usize> = None;
        let mut i = 0;
        while i < chars.len() && close.is_none() {
            if chars[i] == '(' {
                depth += 1;
            } else if chars[i] == ')' {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                }
            }
            i += 1;
        }
        if close != Some(chars.len() - 1) {
            break;
        }
        text = js_trim(&char_slice(&chars, 1, chars.len() - 1)).to_string();
    }
    let callee = re!(r"^((?:[A-Za-z_]\w*\.)*[A-Z]\w*)\s*\(").captures(&text)?;
    let callee_len = callee.text(0)?.chars().count();
    let callee_name = callee.text(1)?.to_string();
    let chars: Vec<char> = text.chars().collect();
    let mut depth = 0i64;
    let mut quote: Option<char> = None;
    let mut i = callee_len - 1;
    while i < chars.len() {
        let c = chars[i];
        if let Some(q) = quote {
            if c == '\\' {
                i += 1;
            } else if c == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
        } else if matches!(c, '(' | '[' | '{') {
            depth += 1;
        } else if matches!(c, ')' | ']' | '}') {
            depth -= 1;
            if depth == 0 {
                return if re!(r"^[\s\\]*$").is_match(&char_slice(&chars, i + 1, chars.len())) { Some(callee_name) } else { None };
            }
        }
        i += 1;
    }
    None
}

// -- Module-global writes ----------------------------------------------------------------

fn python_dynamic_global_write(name: &str, file_path: &str, ctx: &Ctx) -> bool {
    let lines = python_member_lines(file_path, ctx);
    let statements = python_statement_starts(file_path, ctx);
    let script = python_main_block_lines(file_path, ctx);
    let module_lines: HashSet<usize> = python_own_lines(None, file_path, ctx).iter().copied().collect();
    for i in 0..lines.len() {
        if !statements[i] || script.contains(&i) {
            continue;
        }
        let mut statement = lines[i].clone();
        let mut j = i + 1;
        while j < lines.len() && !statements[j] {
            statement.push('\n');
            statement.push_str(&lines[j]);
            j += 1;
        }
        let code = blank_python_strings(&statement);
        let namespace = if module_lines.contains(&i) {
            re!(r"\bglobals\(\s*\)|\bvars\(\s*\)|\bsys\.modules\s*\[\s*__name__\s*\]", "g")
        } else {
            re!(r"\bglobals\(\s*\)|\bsys\.modules\s*\[\s*__name__\s*\]", "g")
        };
        let uses = namespace.captures_iter(&code).count();
        if uses == 0 {
            continue;
        }
        let targets = python_assignment(&statement).map(|a| a.targets).unwrap_or_default();
        let mut safe = 0;
        for m in re!(r#"\bglobals\(\s*\)\s*(?:\[\s*(['"])(\w+)\1\s*\]|\.\s*get\s*\()"#, "g").captures_iter(&statement) {
            let key = m.text(2);
            let whole = m.text(0).unwrap_or("");
            let written = key.is_some() && targets.iter().any(|t| t.contains(whole));
            if written && key == Some(name) {
                return true;
            }
            safe += 1;
        }
        if uses > safe {
            return true;
        }
    }
    false
}

fn python_own_global_writes(global: &Node, ctx: &Ctx) -> Option<Rc<Vec<PythonWrite>>> {
    let memo = ctx.memo::<OwnWritesMemo>();
    if let Some(w) = memo.0.borrow().get(&global.id) {
        return w.clone();
    }
    let computed = (|| {
        let file = &global.file_path;
        if python_dynamic_global_write(&global.name, file, ctx) {
            return None;
        }
        let mut writes: Vec<PythonWrite> = Vec::new();
        for b in python_global_bindings(&global.name, file, ctx).iter() {
            let PythonBinding::Assign { ty, value, .. } = b else { return None };
            let constructor = if !value.is_empty() && value != "None" { python_constructor_call(value) } else { None };
            if let Some(ty) = ty {
                if let Some(c) = &constructor {
                    if c.rsplit('.').next() != ty.rsplit('.').next() {
                        return None;
                    }
                }
                writes.push(PythonWrite { ty: ty.clone(), file: file.clone() });
                continue;
            }
            if value == "None" {
                continue;
            }
            let c = constructor?;
            writes.push(PythonWrite { ty: c, file: file.clone() });
        }
        Some(Rc::new(writes))
    })();
    memo.0.borrow_mut().insert(global.id.clone(), computed.clone());
    computed
}

fn python_module_files(dotted: &str, from_file: &str, ctx: &Ctx) -> Vec<String> {
    let dots = dotted.chars().take_while(|&c| c == '.').count();
    let parts: Vec<&str> = dotted[dots..].split('.').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return Vec::new();
    }
    let mut dir = String::new();
    if dots > 0 {
        dir = codegraph_types::nodepath::posix::dirname(&from_file.replace('\\', "/"));
        for _ in 1..dots {
            dir = codegraph_types::nodepath::posix::dirname(&dir);
        }
        if dir == "." {
            dir.clear();
        }
    }
    let rel: String = std::iter::once(dir.as_str()).chain(parts.iter().copied()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("/");
    let matches = |file: &str, want: &str| if dots > 0 { file == want } else { file == want || file.ends_with(&format!("/{want}")) };
    let last = parts[parts.len() - 1];
    let mut out = Vec::new();
    for name in [format!("{last}.py"), format!("{last}.pyi"), "__init__.py".to_string()] {
        for n in ctx.get_nodes_by_name(&name).iter() {
            if n.kind == NodeKind::File
                && (matches(&n.file_path, &format!("{rel}.py")) || matches(&n.file_path, &format!("{rel}.pyi")) || matches(&n.file_path, &format!("{rel}/__init__.py")))
            {
                out.push(n.file_path.clone());
            }
        }
    }
    out
}

fn python_imported_files(m: &ImportMapping, file_path: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let memo = ctx.memo::<ImportedFilesMemo>();
    let key = format!("{file_path}\0{}\0{}\0{}\0{}", m.local_name, m.source, m.exported_name, m.is_namespace);
    if let Some(f) = memo.0.borrow().get(&key) {
        return f.clone();
    }
    let dotted = if m.is_namespace {
        m.source.clone()
    } else if re!(r"^\.+$").is_match(&m.source) {
        format!("{}{}", m.source, m.exported_name)
    } else {
        format!("{}.{}", m.source, m.exported_name)
    };
    let files = Rc::new(python_module_files(&dotted, file_path, ctx));
    memo.0.borrow_mut().insert(key, files.clone());
    files
}

/// How `file_path` spells the module `module_file`: aliases that name it uniquely, and ones that are ambiguous.
fn python_module_aliases(file_path: &str, module_file: &str, ctx: &Ctx) -> (Vec<String>, Vec<String>) {
    let mut aliases: IndexSet<String> = IndexSet::new();
    let mut ambiguous: IndexSet<String> = IndexSet::new();
    for m in ctx.get_import_mappings(file_path, Language::Python).iter() {
        let files = python_imported_files(m, file_path, ctx);
        if !files.iter().any(|f| f == module_file) {
            continue;
        }
        let explicit = Re::cached(
            &format!(r"\bimport\s[^\n]*(?<![\w.]){}\s+as\s+{}\b", escape_regex(&m.source), escape_regex(&m.local_name)),
            "",
        );
        let plain_dotted = m.is_namespace
            && m.source.contains('.')
            && Some(m.local_name.as_str()) == m.source.split('.').next_back()
            && !python_member_lines(file_path, ctx).iter().any(|line| explicit.is_match(&blank_python_strings(line)));
        let name = if plain_dotted { m.source.clone() } else { m.local_name.clone() };
        if files.len() == 1 {
            aliases.insert(name);
        } else {
            ambiguous.insert(name);
        }
    }
    (aliases.into_iter().collect(), ambiguous.into_iter().collect())
}

fn python_write_candidates(name: &str, ctx: &Ctx) -> Vec<String> {
    let memo = ctx.memo::<WriteCandidatesMemo>();
    let index = {
        let existing = memo.0.borrow().clone();
        match existing {
            Some(i) => i,
            None => {
                let files: Vec<String> = ctx.get_all_files().into_iter().filter(|f| re!(r"\.pyi?$").is_match(f)).collect();
                let mut spelled: HashMap<String, Vec<usize>> = HashMap::new();
                let mut dict: Vec<(usize, String)> = Vec::new();
                for (at, file) in files.iter().enumerate() {
                    let source = ctx.read_file(file).map(|s| s.to_string()).unwrap_or_default();
                    let mut names: IndexSet<String> = IndexSet::new();
                    for m in re!(r#"[.'"](\w+)"#, "g").captures_iter(&source) {
                        if let Some(n) = m.text(1) {
                            names.insert(n.to_string());
                        }
                    }
                    for n in &names {
                        spelled.entry(n.clone()).or_default().push(at);
                    }
                    if names.contains("__dict__") {
                        let words: IndexSet<&str> = re!(r"\w+", "g").captures_iter(&source).filter_map(|c| c.text(0)).collect();
                        dict.push((at, words.into_iter().collect::<Vec<_>>().join("\n")));
                    }
                }
                let built = Rc::new(WriteIndex { files, spelled, dict });
                *memo.0.borrow_mut() = Some(built.clone());
                built
            }
        }
    };
    if !re!(r"^\w+$").is_match(name) {
        return index.files.iter().filter(|f| ctx.read_file(f).is_some_and(|c| c.contains(name))).cloned().collect();
    }
    let mut hits: HashSet<usize> = index.spelled.get(name).map(|v| v.iter().copied().collect()).unwrap_or_default();
    for (at, words) in &index.dict {
        if words.contains(name) {
            hits.insert(*at);
        }
    }
    let mut sorted: Vec<usize> = hits.into_iter().collect();
    sorted.sort_unstable();
    sorted.into_iter().map(|at| index.files[at].clone()).collect()
}

fn python_external_writes(global: &Node, ctx: &Ctx) -> Rc<ExternalWrites> {
    let memo = ctx.memo::<ExternalWritesMemo>();
    if let Some(w) = memo.0.borrow().get(&global.id) {
        return w.clone();
    }
    let mut out = ExternalWrites::default();
    let name = global.name.as_str();
    'files: for file in python_write_candidates(name, ctx) {
        if file == global.file_path {
            continue;
        }
        let test = is_python_test_file(&file);
        let (aliases, ambiguous) = python_module_aliases(&file, &global.file_path, ctx);
        if !test && aliases.is_empty() && ambiguous.is_empty() {
            continue;
        }
        let spell = |names: &[String]| format!("(?:{})", names.iter().map(|n| escape_regex(n)).collect::<Vec<_>>().join("|"));
        let all: Vec<String> = aliases.iter().chain(ambiguous.iter()).cloned().collect();
        let receiver = if test { r"[\w.]+".to_string() } else { spell(&all) };
        let esc_name = escape_regex(name);
        let target = Re::cached(&format!(r"(?<![\w.]){receiver}\.{esc_name}\b(?!\s*[.\[(])"), "");
        let exact_receiver = if test {
            receiver.clone()
        } else {
            spell(&if aliases.is_empty() { vec!["\\0".to_string()] } else { aliases.clone() })
        };
        let exact = Re::cached(&format!(r"^{exact_receiver}\.{esc_name}(?:\s*:[^=]*)?$"), "");
        let dynamic = Re::cached(
            &format!(
                r#"\b(?:setattr|patch\.object)\s*\(\s*{receiver}\s*,\s*['"]{esc_name}['"]|(?<![\w.]){receiver}\.__dict__\s*(?:\[|\.\s*update\s*\()"#
            ),
            "",
        );
        let lines = python_member_lines(&file, ctx);
        let statements = python_statement_starts(&file, ctx);
        let script = python_main_block_lines(&file, ctx);
        for i in 0..lines.len() {
            if !statements[i] || script.contains(&i) {
                continue;
            }
            let mut statement = lines[i].clone();
            let mut j = i + 1;
            while j < lines.len() && !statements[j] {
                statement.push('\n');
                statement.push_str(&lines[j]);
                j += 1;
            }
            if !statement.contains(name) {
                continue;
            }
            let assignment = python_assignment(&statement);
            let assigned = assignment.as_ref().is_some_and(|a| a.targets.iter().any(|t| target.is_match(js_trim(t))));
            if !assigned && !dynamic.is_match(&statement) {
                continue;
            }
            if test {
                out.writers.insert(file.clone());
                continue;
            }
            let single = assignment
                .as_ref()
                .is_some_and(|a| a.targets.len() == 1 && !a.augmented && exact.is_match(js_trim(&a.targets[0])));
            let value: String = if single { js_trim(&assignment.as_ref().unwrap().value).to_string() } else { String::new() };
            if value == "None" {
                continue;
            }
            let constructor = if value.is_empty() { None } else { python_constructor_call(&value) };
            match constructor {
                None => {
                    out.unknown = true;
                    break 'files;
                }
                Some(c) => out.writes.push(PythonWrite { ty: c, file: file.clone() }),
            }
        }
    }
    let out = Rc::new(out);
    memo.0.borrow_mut().insert(global.id.clone(), out.clone());
    out
}

fn python_global_classes(global: &Node, r: &UnresolvedRef, ctx: &Ctx) -> Option<Rc<Vec<NodeRef>>> {
    let memo = ctx.memo::<GlobalClassesMemo>();
    if let Some(c) = memo.0.borrow().get(&global.id) {
        return c.clone();
    }
    let own = python_own_global_writes(global, ctx);
    let external = own.as_ref().map(|_| python_external_writes(global, ctx));
    let writes: Option<Vec<PythonWrite>> = match (&external, &own) {
        (Some(ext), Some(own)) if !ext.unknown => Some(ext.writes.iter().chain(own.iter()).cloned().collect()),
        _ => None,
    };
    let mut classes: Option<Vec<NodeRef>> = writes.as_ref().map(|_| Vec::new());
    let mut seen: HashSet<String> = HashSet::new();
    for write in writes.unwrap_or_default() {
        match python_ref_class(&write.ty, &with_file(r, &write.file), ctx) {
            None => {
                classes = None;
                break;
            }
            Some(cls) => {
                if seen.insert(cls.id.clone()) {
                    classes.as_mut().unwrap().push(cls);
                }
            }
        }
    }
    let result = classes.map(Rc::new);
    memo.0.borrow_mut().insert(global.id.clone(), result.clone());
    result
}

/// The declaration of `member` that every class written to the module global provides.
pub fn python_global_members(global: &Node, member: &str, r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    if python_own_global_writes(global, ctx).is_none() {
        return Vec::new();
    }
    if python_external_writes(global, ctx).writers.contains(&r.file_path) {
        return Vec::new();
    }
    let Some(classes) = python_global_classes(global, r, ctx) else { return Vec::new() };
    let mut by_id: IndexMap<String, NodeRef> = IndexMap::new();
    for cls in classes.iter() {
        for n in python_members(cls, member, r, ctx, &mut HashSet::new()) {
            by_id.insert(n.id.clone(), n);
        }
    }
    let targets: Vec<NodeRef> = by_id.into_values().collect();
    if targets.len() <= 1 {
        return targets;
    }
    let owner = |n: &Node| -> Option<NodeRef> {
        ctx.get_nodes_in_file(&n.file_path)
            .iter()
            .find(|c| c.kind == NodeKind::Class && n.qualified_name == format!("{}::{member}", c.qualified_name))
            .cloned()
    };
    let mut declarations: IndexMap<String, (NodeRef, NodeRef)> = IndexMap::new();
    let mut queue: std::collections::VecDeque<NodeRef> = targets.iter().cloned().collect();
    while !queue.is_empty() && declarations.len() < 32 {
        let decl = queue.pop_front().unwrap();
        let Some(cls) = owner(&decl) else { continue };
        if declarations.contains_key(&decl.id) {
            continue;
        }
        declarations.insert(decl.id.clone(), (decl.clone(), cls.clone()));
        for base in python_bases(&cls, r, ctx) {
            queue.extend(python_members(&base, member, r, ctx, &mut HashSet::new()));
        }
    }
    let inherits = |cls: &Node, base: &Node| cls.id == base.id || python_derives_from(cls, base, r, ctx, &mut HashSet::new());
    let shared: Vec<&(NodeRef, NodeRef)> = declarations.values().filter(|d| classes.iter().all(|c| inherits(c, &d.1))).collect();
    let nearest: Vec<&&(NodeRef, NodeRef)> = shared.iter().filter(|d| shared.iter().all(|o| inherits(&d.1, &o.1))).collect();
    if nearest.len() == 1 {
        vec![nearest[0].0.clone()]
    } else {
        targets
    }
}

/// A method called through a module-level global (`logger.info()`): the member every class
/// the global can hold provides, when that is exactly one function or method.
pub fn python_global_receiver_target(receiver: &str, member: &str, r: &UnresolvedRef, ctx: &Ctx, call: bool) -> Tri<NodeRef> {
    let memo = ctx.memo::<GlobalNodeMemo>();
    let key = format!("{}\0{receiver}", r.file_path);
    let cached = memo.0.borrow().get(&key).cloned();
    let global = match cached {
        Some(g) => g,
        None => {
            let g = ctx.get_nodes_in_file(&r.file_path).iter().find(|n| n.name == receiver && is_python_module_global(n, ctx)).cloned();
            memo.0.borrow_mut().insert(key, g.clone());
            g
        }
    };
    let Some(global) = global else { return Tri::Undefined };
    if python_binds_locally(receiver, r, ctx, true) {
        return Tri::Undefined;
    }
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let scopes: Vec<&NodeRef> =
        nodes.iter().filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method) && n.start_line <= r.line && n.end_line >= r.line).collect();
    let innermost = |n: &Node| -> Option<&NodeRef> {
        nodes
            .iter()
            .filter(|c| c.id != n.id && matches!(c.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class) && c.start_line < n.start_line && c.end_line >= n.start_line)
            .max_by(|a, b| a.start_line.cmp(&b.start_line).then(std::cmp::Ordering::Greater))
    };
    if nodes.iter().any(|n| {
        n.name == receiver
            && matches!(n.kind, NodeKind::Class | NodeKind::Function)
            && scopes.iter().any(|f| Some(&f.id) == innermost(n).map(|i| &i.id))
    }) {
        return Tri::Undefined;
    }
    if python_own_global_writes(&global, ctx).is_none() || python_external_writes(&global, ctx).writers.contains(&r.file_path) {
        return Tri::Null;
    }
    let Some(classes) = python_global_classes(&global, r, ctx) else { return Tri::Null };
    if classes.iter().any(|cls| python_members(cls, member, r, ctx, &mut HashSet::new()).is_empty()) {
        return Tri::Null;
    }
    let pool: Vec<NodeRef> = python_global_members(&global, member, r, ctx)
        .into_iter()
        .filter(|n| same_language_family(n.language, r.language))
        .collect();
    let target = if pool.len() == 1 { Some(pool[0].clone()) } else { None };
    match target {
        Some(t) if matches!(t.kind, NodeKind::Function | NodeKind::Method) && (call || t.id != r.from_node_id) && !is_python_property(&t, ctx) => Tri::Value(t),
        _ => Tri::Null,
    }
}

/// The annotated or constructed type of `self.field` within the owning class.
pub fn python_field_type(receiver: &str, owner: &Node, r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    let lines = python_member_lines(&r.file_path, ctx);
    let field = receiver.split('.').nth(1).unwrap_or("");
    let esc = escape_regex(field);
    let assignment = Re::cached(&format!(r#"^\s*(?:self|cls)\.{esc}\s*(?::\s*["']?([\w.]+)["']?)?\s*=\s*(.*)$"#), "");
    let annotation = Re::cached(&format!(r#"^\s*(?:(?:self|cls)\.)?{esc}\s*:\s*["']?([\w.]+)"#), "");
    let prefix = format!("{}::", owner.qualified_name);
    let methods: Vec<NodeRef> =
        ctx.get_nodes_in_file(&r.file_path).iter().filter(|n| n.kind == NodeKind::Method && n.qualified_name.starts_with(&prefix)).cloned().collect();
    let mut types: IndexSet<String> = IndexSet::new();
    let mut i = owner.start_line as usize;
    while i < owner.end_line as usize {
        let method = methods.iter().find(|n| n.start_line as usize <= i + 1 && n.end_line as usize >= i + 1);
        let skip = match method {
            Some(m) if m.name != "__init__" && m.id != r.from_node_id => true,
            Some(m) if m.id == r.from_node_id && i + 1 > r.line as usize => true,
            _ => false,
        };
        if skip {
            i += 1;
            continue;
        }
        let line = lines.get(i).map(|s| s.as_str()).unwrap_or("");
        let declared = if method.is_none() || re!(r"^\s*(?:self|cls)\.").is_match(line) {
            annotation.captures(line).and_then(|c| c.text(1).map(|s| s.to_string()))
        } else {
            None
        };
        if let Some(d) = declared {
            types.insert(d);
        }
        let Some(assigned) = assignment.captures(line) else {
            i += 1;
            continue;
        };
        if let Some(t) = assigned.text(1) {
            types.insert(t.to_string());
            i += 1;
            continue;
        }
        let rhs = assigned.text(2).unwrap_or("");
        if let Some(c) = re!(r"^([A-Z][\w.]*)\s*\(").captures(rhs).and_then(|c| c.text(1).map(|s| s.to_string())) {
            types.insert(c);
            i += 1;
            continue;
        }
        let param = js_trim(rhs);
        match method {
            Some(m) if re!(r"^\w+$").is_match(param) => {
                let signature = m.signature.clone().unwrap_or_default();
                if let Some(t) = Re::cached(&format!(r#"\b{param}\s*:\s*["']?([\w.]+)"#), "").captures(&signature).and_then(|c| c.text(1).map(|s| s.to_string())) {
                    types.insert(t);
                }
            }
            _ => {
                types.insert("<unknown>".to_string());
            }
        }
        i += 1;
    }
    match types.len() {
        0 => None,
        1 => types.into_iter().next(),
        _ => Some("<ambiguous>".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assignment_splits_chained_and_augmented_targets() {
        let a = python_assignment("x = y = Foo()").unwrap();
        assert_eq!(a.targets, vec!["x ", " y "]);
        assert_eq!(a.value, " Foo()");
        assert!(!a.augmented);
        let b = python_assignment("total += 1").unwrap();
        assert!(b.augmented);
        assert_eq!(b.targets, vec!["total "]);
        assert!(python_assignment("if a == b:").is_none());
        assert!(python_assignment("f(a=1)").is_none());
    }

    #[test]
    fn constructor_call_requires_the_whole_expression() {
        assert_eq!(python_constructor_call("Foo()"), Some("Foo".into()));
        assert_eq!(python_constructor_call("pkg.mod.Foo(1, bar=[2])"), Some("pkg.mod.Foo".into()));
        assert_eq!(python_constructor_call("(Foo())"), Some("Foo".into()));
        assert_eq!(python_constructor_call("Foo().bar"), None);
        assert_eq!(python_constructor_call("foo()"), None);
    }

    #[test]
    fn strings_are_blanked_keeping_quotes() {
        assert_eq!(blank_python_strings("a = 'xy' + \"z\""), "a = '  ' + \" \"");
    }

    #[test]
    fn line_bindings_classify_imports_and_assignments() {
        let lines: Vec<String> = ["import os.path as p", "x: int = 3", "for x in y: pass"].iter().map(|s| s.to_string()).collect();
        let statements = vec![true; 3];
        assert_eq!(python_line_bindings(&lines, 0, &statements, "p"), vec![PythonBinding::Import { key: "os.path:*".into() }]);
        assert!(matches!(python_line_bindings(&lines, 1, &statements, "x")[0], PythonBinding::Assign { .. }));
        assert_eq!(python_line_bindings(&lines, 2, &statements, "x"), vec![PythonBinding::OTHER]);
    }
}
