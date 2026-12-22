//! Python attribute and factory typing: the class `self.engine`, `Class.attr`, `local.attr` or
//! `make().x` is, read from the annotations and assignments that give the attribute its value —
//! the region of `name-matcher.ts` from `pythonAnnotationEvidence` to `matchPythonFactoryChain`.
//!
//! An answer is a class node, the runtime (a builtin / outside type — nothing in the project), or
//! nothing at all (the evidence disagrees or cannot be read). Every file whose text decided an
//! answer is recorded in `read`, so the edge can say where its type came from.

use super::infer::infer_local_receiver_type;
use super::python::python_derives_from;
use super::python_scope::{is_python_outside_module_name, is_python_outside_module_receiver};
use super::python::{
    python_binds_locally, python_closing_paren, python_constructor_call, python_global_bindings, python_line_bindings_with, python_member_lines, python_own_lines,
    python_statement_starts, PythonBinding, PythonTargetSource,
};
use super::util::*;
use crate::ctx::Ctx;
use crate::types::{NodeRef, ResolvedBy, ResolvedRef, Tri, UnresolvedRef};
use codegraph_extract::strip_comments::strip_comments_for_regex;
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::jscompat::{is_js_space, js_trim, utf16_from, utf16_len, utf16_prefix};
use codegraph_types::{Language, Node, NodeKind, ReferenceKind};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

static PYTHON_RUNTIME_TYPES: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "list", "dict", "set", "frozenset", "tuple", "str", "bytes", "bytearray", "int", "float", "complex", "bool", "object", "type", "range", "slice",
        "List", "Dict", "Set", "FrozenSet", "Tuple", "Sequence", "Mapping", "MutableMapping", "MutableSequence", "Iterable", "Iterator", "Callable",
        "deque", "defaultdict", "OrderedDict", "Counter", "collections.deque", "collections.defaultdict", "collections.OrderedDict",
        "collections.Counter",
    ]
    .into_iter()
    .collect()
});

// -- Evidence and answers -------------------------------------------------------------------------

/// What one annotation or assignment says an attribute's value is.
#[derive(Clone, Debug)]
pub enum PyEvidence {
    /// A builtin or outside type: nothing in the project.
    Runtime,
    /// A class written by name; `class_level` when a class body (not a method) assigns it.
    Type { ty: String, class_level: bool },
    /// The result of calling a function; `awaited` when written `await f()`.
    Factory { factory: String, awaited: bool },
    /// A conditional expression: both arms.
    Arms(Box<PyEvidence>, Box<PyEvidence>),
}

type PyAttrEvidence = Option<PyEvidence>;

#[derive(Clone, Debug)]
pub enum PyAnswer {
    Runtime,
    Class(NodeRef),
}

/// `Node | 'runtime' | null`.
pub type PyTypeAnswer = Option<PyAnswer>;

#[derive(Clone, Debug)]
pub enum AttrAnswer {
    Absent,
    Answer(PyTypeAnswer),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PyKind {
    Class,
    Function,
}

impl PyKind {
    fn node_kind(self) -> NodeKind {
        match self {
            PyKind::Class => NodeKind::Class,
            PyKind::Function => NodeKind::Function,
        }
    }
}

pub struct AttrStatements {
    mentioned: bool,
    evidence: Vec<PyEvidence>,
}

memo_map!(PyLinesMemo, String, Option<Rc<Vec<String>>>);
memo_map!(PyAttrMemo, String, Rc<(AttrAnswer, Vec<String>)>);
memo_map!(PyFactoryMemo, String, Rc<(PyTypeAnswer, Vec<String>)>);
memo_map!(PyStatementsMemo, String, Rc<AttrStatements>);
memo_map!(PyBasesMemo, String, Rc<Vec<Option<NodeRef>>>);
memo_map!(PyAttrCallMemo, String, Rc<(Tri<ResolvedRef>, Vec<String>)>);
memo_map!(PyFileClassesMemo, String, Rc<Vec<NodeRef>>);

fn python_lines(ctx: &Ctx, file_path: &str) -> Option<Rc<Vec<String>>> {
    memoized::<PyLinesMemo>(ctx, file_path.to_string(), || {
        ctx.read_file(file_path).map(|source| Rc::new(strip_comments_for_regex(&source, "python").split('\n').map(String::from).collect()))
    })
}

fn indent_of(l: &str) -> usize {
    utf16_len(l) - utf16_len(l.trim_start_matches(is_js_space))
}

fn line_text(lines: &[String], index: usize) -> &str {
    lines.get(index).map_or("", String::as_str)
}

fn is_upper_first(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

fn last_segment(s: &str) -> &str {
    s.rsplit('.').next().unwrap_or("")
}

// -- Annotations and values ------------------------------------------------------------------------

fn unquote(s: &str) -> String {
    js_trim(&re!(r#"^['"]|['"]$"#, "g").replace_all_str(js_trim(s), "")).to_string()
}

/// An annotation's evidence: `Optional[Engine]`, `Engine | None`, `"Engine"` → the class written.
fn python_annotation_evidence(raw: &str) -> PyAttrEvidence {
    let mut t = unquote(raw);
    for _ in 0..4 {
        if t.is_empty() {
            break;
        }
        let inner = re!(r"^(?:typing\.)?Optional\s*\[\s*(.+)\s*\]$")
            .captures(&t)
            .or_else(|| re!(r"^(?:typing\.)?Union\s*\[\s*([^,\]]+?)\s*,\s*None\s*\]$").captures(&t))
            .or_else(|| re!(r"^(.+?)\s*\|\s*None$").captures(&t))
            .or_else(|| re!(r"^None\s*\|\s*(.+)$").captures(&t))
            .and_then(|c| c.text(1).map(String::from));
        match inner {
            Some(inner) => t = unquote(&inner),
            None => break,
        }
    }
    let head = re!(r"^typing\.").replace_first(js_trim(t.split('[').next().unwrap_or("")), |_| String::new());
    if PYTHON_RUNTIME_TYPES.contains(head.as_str()) {
        return Some(PyEvidence::Runtime);
    }
    if t.contains('[') || !re!(r"^[A-Za-z_][\w.]*$").is_match(&t) || head == "Any" {
        return None;
    }
    Some(PyEvidence::Type { ty: t, class_level: false })
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Open {
    No,
    Continues,
    Broken,
}

fn run_at(chars: &[char], at: usize, c: char, n: usize) -> bool {
    at + n <= chars.len() && chars[at..at + n].iter().all(|x| *x == c)
}

/// The shape of an expression at bracket depth zero — strings collapse to `S`, bracketed groups
/// to their brackets — and whether it runs on to the next line.
fn python_expr_scan(raw: &str) -> (Option<String>, Open) {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let triple = run_at(&chars, i, c, 3);
            let close = if triple { 3 } else { 1 };
            let mut j = i + close;
            while j < chars.len() && !run_at(&chars, j, c, close) {
                j += if chars[j] == '\\' { 2 } else { 1 };
            }
            if j >= chars.len() {
                return (None, if triple { Open::Continues } else { Open::Broken });
            }
            if depth == 0 {
                out = re!(r"[rbfuRBFU]{1,2}$").replace_first(&out, |_| String::new());
                out.push('S');
            }
            i = j + close;
            continue;
        } else if matches!(c, '(' | '[' | '{') {
            if depth == 0 {
                out.push(c);
            }
            depth += 1;
        } else if matches!(c, ')' | ']' | '}') {
            depth -= 1;
            if depth < 0 {
                return (None, Open::Broken);
            }
            if depth == 0 {
                out.push(c);
            }
        } else if depth == 0 {
            out.push(c);
        }
        i += 1;
    }
    let shape = js_trim(&re!(r"\s+", "g").replace_all_str(&out, " ")).to_string();
    if depth > 0 || shape.ends_with('\\') {
        return (None, Open::Continues);
    }
    (Some(shape), Open::No)
}

fn python_expr_shape(raw: &str) -> Option<String> {
    python_expr_scan(raw).0
}

/// `a if cond else b` → `(a, b)`, read at bracket depth zero.
fn python_conditional_arms(raw: &str) -> Option<(String, String)> {
    let chars: Vec<char> = raw.chars().collect();
    let mut depth = 0i32;
    let mut if_at: Option<usize> = None;
    let word_then_space = |i: usize, word: &str| {
        let w: Vec<char> = word.chars().collect();
        chars.len() > i + w.len() && chars[i..i + w.len()] == w[..] && is_js_space(chars[i + w.len()])
    };
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            let close = if run_at(&chars, i, c, 3) { 3 } else { 1 };
            let mut j = i + close;
            while j < chars.len() && !run_at(&chars, j, c, close) {
                j += if chars[j] == '\\' { 2 } else { 1 };
            }
            i = j + close;
            continue;
        } else if matches!(c, '(' | '[' | '{') {
            depth += 1;
        } else if matches!(c, ')' | ']' | '}') {
            depth -= 1;
        } else if depth == 0 && i > 0 && is_js_space(chars[i - 1]) {
            if if_at.is_none() && word_then_space(i, "if") {
                if_at = Some(i);
            } else if let Some(at) = if_at {
                if word_then_space(i, "else") {
                    let head: String = chars[..at].iter().collect();
                    let tail: String = chars[(i + 4).min(chars.len())..].iter().collect();
                    return Some((js_trim(&head).to_string(), js_trim(&tail).to_string()));
                }
            }
        }
        i += 1;
    }
    None
}

/// An assigned value's evidence: a literal is the runtime, `Engine()` the class, `make()` a factory
/// call, a parameter name its annotation.
fn python_value_evidence(raw: &str, signature: Option<&str>) -> PyAttrEvidence {
    let mut v = js_trim(raw).to_string();
    // `(a if c else b)`, a value wrapped over lines: the shape reads it as a tuple.
    while let Some(inner) = python_parenthesized(&v) {
        v = inner;
    }
    if let Some((a, b)) = python_conditional_arms(&v) {
        let (a, b) = (python_value_evidence(&a, signature), python_value_evidence(&b, signature));
        return match (a, b) {
            (Some(a), Some(b)) => Some(PyEvidence::Arms(Box::new(a), Box::new(b))),
            _ => None,
        };
    }
    let awaited = re!(r"^await\s").is_match(&v);
    if awaited {
        v = re!(r"^await\s+").replace_first(&v, |_| String::new());
    }
    let shape = python_expr_shape(&v)?;
    if re!(r"^(?:S(?: S)*|-?\d[\w.]*|True|False|\[\]|\{\}|\(\))$").is_match(&shape) {
        return if awaited { None } else { Some(PyEvidence::Runtime) };
    }
    if let Some(ctor) = re!(r"^([A-Za-z_][\w.]*) ?\(\)$").captures(&shape) {
        let callee = ctor.text(1).unwrap_or("");
        if PYTHON_RUNTIME_TYPES.contains(callee) {
            return if awaited { None } else { Some(PyEvidence::Runtime) };
        }
        if is_upper_first(last_segment(callee)) {
            return if awaited { None } else { Some(PyEvidence::Type { ty: callee.to_string(), class_level: false }) };
        }
        return Some(PyEvidence::Factory { factory: callee.to_string(), awaited });
    }
    if let Some(signature) = signature.filter(|_| !awaited && re!(r"^[A-Za-z_]\w*$").is_match(&v)) {
        let param = Re::cached(&format!(r"[(,]\s*\*{{0,2}}{v}\s*:\s*([^,)=]+)"), "").captures(signature);
        if let Some(param) = param {
            return python_annotation_evidence(param.text(1).unwrap_or(""));
        }
    }
    None
}

/// The expression a pair of parentheses wraps whole — `(a if c else b)`, or a value wrapped over
/// lines — or None for anything else: `()`, a tuple, a generator expression, a call on what the
/// parentheses hold.
fn python_parenthesized(v: &str) -> Option<String> {
    if !v.starts_with('(') || !v.ends_with(')') || python_expr_shape(v).as_deref() != Some("()") {
        return None;
    }
    let inner = js_trim(&v[1..v.len() - 1]);
    if inner.is_empty() || python_top_level_parts(inner).len() > 1 {
        return None;
    }
    let shape = python_expr_shape(inner)?;
    if re!(r"(?:^|\s)for\s").is_match(&shape) {
        return None;
    }
    Some(inner.to_string())
}

/// A value that runs over several lines (an open bracket, a trailing backslash), joined; the line
/// it ends on.
fn python_joined_value(lines: &[String], ln: usize, first: &str, last_line: usize) -> (String, usize) {
    if python_expr_scan(first).1 != Open::Continues {
        return (first.to_string(), ln);
    }
    let mut text = first.to_string();
    let mut end = ln;
    while end < last_line && end - ln < 30 {
        text = format!("{} {}", re!(r"\\\s*$").replace_first(&text, |_| String::new()), js_trim(line_text(lines, end)));
        end += 1;
        match python_expr_scan(&text).1 {
            Open::No => return (text, end),
            Open::Broken => break,
            Open::Continues => {}
        }
    }
    (first.to_string(), ln)
}

/// The callee of a value that is a call (or of each arm of a conditional).
fn python_value_callees(value: &str) -> Vec<String> {
    let mut v = js_trim(value).to_string();
    while let Some(inner) = python_parenthesized(&v) {
        v = inner;
    }
    if let Some((a, b)) = python_conditional_arms(&v) {
        let mut out = python_value_callees(&a);
        out.extend(python_value_callees(&b));
        return out;
    }
    let stripped = re!(r"^await\s+").replace_first(&v, |_| String::new());
    python_expr_shape(&stripped)
        .and_then(|shape| re!(r"^([A-Za-z_][\w.]*) ?\(\)$").captures(&shape).and_then(|c| c.text(1).map(String::from)))
        .into_iter()
        .collect()
}

/// Whether a Python `self.x()` or `cls.x()` call, recorded by its bare name, can mean `target`, the
/// answer a strategy gave by that name (upstream 905b1fd7, their #2958). The call names a member
/// of the instance or the class: a method the class has or inherits, or an attribute holding a
/// callable. So:
/// - a method of the class, of a project base or of a subclass is the call;
/// - when the class or a base binds `x` itself (`self.x = …`, `cls.x = …`, `x = …` in its body),
///   the call is that value, and `target` only when the value names it under its own name:
///   `self.x = x` with a module-level `x`, `x = staticmethod(x)`, `self.Graph = nx.Graph`.
///   flask's `self.create_app = create_app` takes the parameter, and `self.out = Layer()` an
///   instance: neither is a function named `create_app` or `out` elsewhere;
/// - otherwise a module-level function or variable is out of reach, but for a function of the
///   caller's own file, which the file can put on the class;
/// - a class stays (an attribute holds one under its own name), and so does another class's
///   method when nothing binds `x`: a mixin calls one of the class it is mixed into.
pub fn python_self_call_reaches(target: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Python || !r.is_kind(codegraph_types::EdgeKind::Calls) || target.kind == NodeKind::Class {
        return true;
    }
    if !re!(r"^[A-Za-z_]\w*$").is_match(&r.reference_name) {
        return true;
    }
    let receiver = super::calls::bare_call_receiver(r, ctx).map(|b| b.receiver);
    if !matches!(receiver.as_deref(), Some("self" | "cls")) {
        return true;
    }
    let owner = ctx
        .get_nodes_in_file(&r.file_path)
        .iter()
        .filter(|n| n.kind == NodeKind::Class && n.start_line <= r.line && n.end_line >= r.line)
        .max_by_key(|n| n.start_line)
        .cloned();
    let Some(owner) = owner else { return true };
    if target.kind == NodeKind::Method {
        let holder_name = target.qualified_name.rfind("::").filter(|&c| c > 0).map_or("", |c| &target.qualified_name[..c]);
        if !holder_name.is_empty() {
            let is_holder = |c: &Node| c.file_path == target.file_path && c.qualified_name == holder_name;
            if is_holder(&owner) || python_class_lineage_nodes(&owner, r, ctx).iter().any(|c| is_holder(c)) {
                return true;
            }
            // A subclass's override is what the call runs on its instances: django's ListMixin
            // calls `self._set_single()`, which LineString defines.
            let holder = ctx
                .get_nodes_by_qualified_name(holder_name)
                .iter()
                .find(|n| n.kind == NodeKind::Class && n.file_path == target.file_path)
                .cloned();
            if holder.is_some_and(|h| python_derives_from(&h, &owner, r, ctx, &mut HashSet::new())) {
                return true;
            }
        }
    }
    let values = python_attribute_values(&owner, &r.reference_name, r, ctx);
    if !values.is_empty() {
        return values.iter().any(|v| python_value_names(v, target, r, ctx));
    }
    if target.qualified_name.contains("::") {
        return true;
    }
    target.kind == NodeKind::Function && target.file_path == r.file_path
}

memo_map!(PythonLineageMemo, String, Rc<Vec<NodeRef>>);

/// The project classes a Python class derives from, nearest first, without the class itself.
fn python_class_lineage_nodes(cls: &Node, r: &UnresolvedRef, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    memoized::<PythonLineageMemo>(ctx, cls.id.clone(), || {
        let mut out: Vec<NodeRef> = Vec::new();
        let mut queue: std::collections::VecDeque<NodeRef> = super::python::python_bases(cls, r, ctx).into();
        let mut seen: HashSet<String> = HashSet::from([cls.id.clone()]);
        while seen.len() < 32 {
            let Some(c) = queue.pop_front() else { break };
            if !seen.insert(c.id.clone()) {
                continue;
            }
            queue.extend(super::python::python_bases(&c, r, ctx));
            out.push(c);
        }
        Rc::new(out)
    })
}

/// A value a Python class binds to an attribute: its text (`''` for a tuple's element, which
/// nothing can name) and where it is written.
/// Public only because its memo type (`memo_map!`) is; the fields stay private.
#[derive(Debug, Clone)]
pub struct PythonAttributeValue {
    value: String,
    file_path: String,
    line: u32,
}

memo_map!(PythonAttributeValuesMemo, (String, String), Rc<Vec<PythonAttributeValue>>);

/// The values a Python class, or a project base of it, binds to its attribute `member`:
/// `self.member = value` / `cls.member = value` in any method, or `member = value` in the class
/// body. A tuple target (`self.repo, self.run = f()`) gives each name a value nothing can name.
fn python_attribute_values(cls: &NodeRef, member: &str, r: &UnresolvedRef, ctx: &Ctx) -> Rc<Vec<PythonAttributeValue>> {
    memoized::<PythonAttributeValuesMemo>(ctx, (cls.id.clone(), member.to_string()), || {
        let mut out: Vec<PythonAttributeValue> = Vec::new();
        let attr = Re::cached(&format!(r"^\(?\s*(?:self|cls)\s*\.\s*{}\s*\)?$", escape_regex(member)), "");
        let lineage = python_class_lineage_nodes(cls, r, ctx);
        for c in std::iter::once(cls).chain(lineage.iter()) {
            let lines = python_member_lines(&c.file_path, ctx);
            let starts = python_statement_starts(&c.file_path, ctx);
            let own: HashSet<usize> = python_own_lines(Some(c.as_ref()), &c.file_path, ctx).iter().copied().collect();
            for i in (c.start_line as usize)..(c.end_line as usize).min(lines.len()) {
                if !starts.get(i).copied().unwrap_or(false) || !lines[i].contains(member) {
                    continue;
                }
                let Some(assignment) = super::python::python_assignment(&python_blank_strings(&lines[i])) else { continue };
                if assignment.augmented {
                    continue;
                }
                for target in &assignment.targets {
                    let t = js_trim(target.split(':').next().unwrap_or(""));
                    let inner = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')).unwrap_or(t);
                    let parts: Vec<String> = python_top_level_parts(inner).into_iter().map(|p| js_trim(p).to_string()).collect();
                    let binds = parts.iter().any(|p| attr.is_match(p)) || (own.contains(&i) && parts.iter().any(|p| p == member));
                    if binds {
                        out.push(PythonAttributeValue {
                            value: if parts.len() == 1 { js_trim(&assignment.value).to_string() } else { String::new() },
                            file_path: c.file_path.clone(),
                            line: i as u32 + 1,
                        });
                    }
                }
            }
        }
        Rc::new(out)
    })
}

/// `text` split at its top-level commas (none inside brackets).
pub(crate) fn python_top_level_parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut from = 0;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&text[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&text[from..]);
    parts
}

/// Whether an attribute's value names `target` under the target's own name: `create_app`,
/// `mod.create_app`, `staticmethod(create_app)`. A bare name the function around the binding binds
/// itself (a parameter, a local) is that value, not the module-level one.
fn python_value_names(bound: &PythonAttributeValue, target: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let value = re!(r"^(?:static|class)method\s*\(\s*([\s\S]*?)\s*\)$")
        .captures(&bound.value)
        .and_then(|c| c.text(1).map(str::to_string))
        .unwrap_or_else(|| bound.value.clone());
    let Some(m) = re!(r"^((?:[A-Za-z_]\w*\s*\.\s*)*)([A-Za-z_]\w*)$").captures(&value) else { return false };
    if m.text(2) != Some(target.name.as_str()) {
        return false;
    }
    if m.text(1).is_some_and(|q| !q.is_empty()) {
        return true;
    }
    let at = UnresolvedRef { file_path: bound.file_path.clone(), line: bound.line, column: 0, ..r.clone() };
    !python_binds_locally(&target.name, &at, ctx, false)
}

/// A line with its string contents blanked (one space per UTF-16 unit), quotes kept.
fn python_blank_strings(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = chars.clone();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '"' && c != '\'' {
            i += 1;
            continue;
        }
        let q = if run_at(&chars, i, c, 3) { 3 } else { 1 };
        let mut j = i + q;
        while j < chars.len() && !run_at(&chars, j, c, q) {
            j += if chars[j] == '\\' { 2 } else { 1 };
        }
        for slot in out.iter_mut().take(j.min(chars.len())).skip(i + q) {
            *slot = ' ';
        }
        i = (j + q).min(chars.len());
    }
    let mut blanked = String::with_capacity(line.len());
    for (k, c) in out.iter().enumerate() {
        if *c == ' ' && chars[k] != ' ' {
            for _ in 0..chars[k].len_utf16() {
                blanked.push(' ');
            }
        } else {
            blanked.push(*c);
        }
    }
    blanked
}

/// The assignment targets of a statement, `a = b = value` → `a`, `b`.
fn python_assign_targets(statement: &str) -> Vec<String> {
    let stmt = re!(r"^\s*(?:(?:el)?if|while|else|try|finally|except|with|for)\b[^:]*:(?!=)").replace_first(statement, |_| String::new());
    let chars: Vec<char> = stmt.chars().collect();
    let mut targets = Vec::new();
    let mut depth = 0i32;
    let mut from = 0usize;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '(' | '[' | '{') {
            depth += 1;
        } else if matches!(c, ')' | ']' | '}') {
            depth = (depth - 1).max(0);
        } else if c == '=' && depth == 0 {
            if chars.get(i + 1) == Some(&'=') {
                i += 2;
                continue;
            }
            let prev = if i > 0 { chars[i - 1] } else { '\0' };
            if prev == '!' || prev == ':' {
                i += 1;
                continue;
            }
            if (prev == '<' || prev == '>') && (i < 2 || chars[i - 2] != prev) {
                i += 1;
                continue;
            }
            let seg: String = chars[from..i].iter().collect();
            if re!(r"\blambda\b").is_match(&seg) {
                break;
            }
            let seg = re!(r"(?:\*\*|\/\/|>>|<<|[-+*/%&|^@])$").replace_first(&seg, |_| String::new());
            targets.push(js_trim(seg.split(':').next().unwrap_or("")).to_string());
            from = i + 1;
        }
        i += 1;
    }
    targets
}

struct DefStatement {
    statements: Vec<String>,
    nested: Option<String>,
}

/// A `def` header and the top-level statements of its body up to line `upto`.
/// @param lines: the file's lines; @param def_line: the `def`'s 1-based line; @param upto: the last line to read.
fn python_def_statements(lines: &[String], def_line: usize, upto: usize) -> (String, Vec<DefStatement>) {
    let mut header = String::new();
    let mut ln = def_line;
    while ln <= upto && ln <= lines.len() {
        header.push(' ');
        header.push_str(js_trim(line_text(lines, ln - 1)));
        if re!(r"\)\s*(?:->[^:]*)?:\s*$").is_match(&header) {
            break;
        }
        ln += 1;
    }
    let mut body = Vec::new();
    let mut depth = 0i32;
    let mut continued = false;
    let mut nested_indent: i64 = -1;
    let mut k = ln + 1;
    while k < upto {
        let raw = line_text(lines, k - 1);
        k += 1;
        if js_trim(raw).is_empty() {
            continue;
        }
        let blanked = python_blank_strings(raw);
        let inside = depth > 0 || continued;
        for c in blanked.chars() {
            if matches!(c, '(' | '[' | '{') {
                depth += 1;
            } else if matches!(c, ')' | ']' | '}') {
                depth = (depth - 1).max(0);
            }
        }
        continued = re!(r"\\\s*$").is_match(&blanked);
        if inside {
            continue;
        }
        if nested_indent >= 0 {
            if indent_of(raw) as i64 > nested_indent {
                continue;
            }
            nested_indent = -1;
        }
        let text = js_trim(&blanked);
        if let Some(nested) = re!(r"^(?:async\s+)?(?:def|class)\s+(\w+)").captures(text) {
            nested_indent = indent_of(raw) as i64;
            body.push(DefStatement { statements: Vec::new(), nested: nested.text(1).map(String::from) });
            continue;
        }
        body.push(DefStatement {
            statements: text.split(';').map(|t| js_trim(t).to_string()).filter(|t| !t.is_empty()).collect(),
            nested: None,
        });
    }
    (header, body)
}

/// Whether `target` (the left side of an assignment) binds `name` itself, not an attribute or
/// element of it.
pub(crate) fn python_target_binds(target: &str, name: &str) -> bool {
    let n = escape_regex(name);
    for m in Re::cached(&format!(r"(?<![.\w]){n}\b"), "g").captures_iter(target) {
        let Some(whole) = m.get(0) else { continue };
        let index = whole.start();
        let after = target[index + name.len()..].trim_start_matches(is_js_space);
        if after.starts_with('.') || after.starts_with('[') || after.starts_with('(') {
            continue;
        }
        let mut stack: Vec<bool> = Vec::new();
        for (i, c) in target.char_indices() {
            if i >= index {
                break;
            }
            match c {
                '[' => stack.push(re!(r"[\w)\]]\s*$").is_match(&target[..i])),
                ']' | ')' => {
                    stack.pop();
                }
                '(' => stack.push(false),
                _ => {}
            }
        }
        if !stack.iter().any(|b| *b) {
            return true;
        }
    }
    false
}

/// Whether `name` is bound inside the function starting at `def_line`, before line `upto`: a
/// parameter (when `params`), an assignment, loop target, `with … as`, walrus or nested definition.
fn python_bound_in_def(lines: &[String], def_line: usize, upto: usize, name: &str, params: bool) -> bool {
    let n = escape_regex(name);
    let (header, body) = python_def_statements(lines, def_line, upto);
    if params {
        let list = re!(r"\((.*)\)").captures(&header).and_then(|c| c.text(1).map(String::from)).unwrap_or_default();
        let bound = list.split(',').any(|p| {
            let p = re!(r"^\*{1,2}").replace_first(js_trim(p), |_| String::new());
            js_trim(re!(r"[:=]").split(&p).first().copied().unwrap_or("")) == name
        });
        if bound {
            return true;
        }
    }
    let loop_re = Re::cached(&format!(r"^(?:async\s+)?for\s+[\w\s,()\[\]]*(?<![.\w]){n}\b[\w\s,()\[\]]*\bin\b"), "");
    let as_re = Re::cached(&format!(r"\bas\s+\(?\s*{n}\b"), "");
    let walrus = Re::cached(&format!(r"(?<![.\w]){n}\s*:="), "");
    for item in &body {
        if item.nested.as_deref() == Some(name) {
            return true;
        }
        for st in &item.statements {
            if python_assign_targets(st).iter().any(|t| python_target_binds(t, name)) {
                return true;
            }
            if loop_re.is_match(st) || walrus.is_match(st) {
                return true;
            }
            if !re!(r"^(?:from|import)\b").is_match(st) && as_re.is_match(st) {
                return true;
            }
        }
    }
    false
}

// -- What a class says about an attribute ----------------------------------------------------------------

fn python_attr_statements(owner: &Node, attr: &str, ctx: &Ctx) -> Rc<AttrStatements> {
    memoized::<PyStatementsMemo>(ctx, format!("{}\0{attr}", owner.id), || Rc::new(python_attr_statements_uncached(owner, attr, ctx)))
}

fn python_attr_statements_uncached(owner: &Node, attr: &str, ctx: &Ctx) -> AttrStatements {
    let Some(lines) = python_lines(ctx, &owner.file_path) else { return AttrStatements { mentioned: false, evidence: Vec::new() } };
    let nested: Vec<NodeRef> = ctx
        .get_nodes_in_file(&owner.file_path)
        .iter()
        .filter(|n| n.kind == NodeKind::Class && n.id != owner.id && n.start_line > owner.start_line && n.end_line <= owner.end_line)
        .cloned()
        .collect();
    let a = escape_regex(attr);
    let class_level = Re::cached(&format!(r"^{a}\s*(?::\s*([^=]+?))?\s*(?:=\s*(.+?))?\s*$"), "");
    let via_self = Re::cached(&format!(r"\b(?:self|cls)\.{a}\s*(?::\s*([^=]+?))?\s*(?:=(?!=)\s*(.+?))?\s*$"), "");
    let mut body_indent: i64 = -1;
    let mut signature: Option<String> = None;
    let mut def_start: usize = 0;
    let mut nested_def_indent: i64 = -1;
    let mut mentioned = false;
    let mut evidence: Vec<PyEvidence> = Vec::new();
    let end_line = owner.end_line as usize;
    let mut next = owner.start_line as usize + 1;
    while next <= end_line {
        let ln = next;
        next += 1;
        let line = line_text(&lines, ln - 1);
        if js_trim(line).is_empty() {
            continue;
        }
        if nested.iter().any(|n| ln as u32 >= n.start_line && ln as u32 <= n.end_line) {
            continue;
        }
        if body_indent < 0 {
            body_indent = indent_of(line) as i64;
        }
        let text = js_trim(line);
        let line_indent = indent_of(line) as i64;
        if re!(r"^(?:async\s+)?def\s").is_match(text) && line_indent == body_indent {
            def_start = ln;
            nested_def_indent = -1;
            let mut sig = text.to_string();
            let mut k = ln;
            while k < end_line && !re!(r"\)\s*(?:->[^:]*)?:\s*$").is_match(&sig) {
                sig.push(' ');
                sig.push_str(js_trim(line_text(&lines, k)));
                k += 1;
            }
            signature = Some(sig);
            continue;
        }
        if nested_def_indent >= 0 && line_indent <= nested_def_indent {
            nested_def_indent = -1;
        }
        if nested_def_indent < 0 && re!(r"^(?:async\s+)?def\s").is_match(text) && line_indent > body_indent {
            nested_def_indent = line_indent;
            continue;
        }
        let m = if line_indent == body_indent { class_level.captures(text) } else { via_self.captures(text) };
        let Some(m) = m else { continue };
        let annotation = m.text(1).filter(|s| !s.is_empty());
        let assigned = m.text(2).filter(|s| !s.is_empty());
        if annotation.is_none() && assigned.is_none() {
            continue;
        }
        mentioned = true;
        if nested_def_indent >= 0 && line_indent > nested_def_indent {
            continue;
        }
        let in_def = line_indent != body_indent && def_start > 0;
        let at = ln;
        let mut value = assigned.map(String::from);
        if annotation.is_none() {
            if let Some(first) = value.clone() {
                let (joined, end) = python_joined_value(&lines, ln, &first, end_line);
                value = Some(joined);
                next = end + 1;
            }
        }
        if annotation.is_none() && in_def {
            let v = js_trim(value.as_deref().unwrap_or("")).to_string();
            let reads: Vec<String> = python_value_callees(&v).iter().map(|c| c.split('.').next().unwrap_or("").to_string()).collect();
            if reads.iter().any(|c| python_bound_in_def(&lines, def_start, at, c, true)) {
                continue;
            }
            if re!(r"^[A-Za-z_]\w*$").is_match(&v) && python_bound_in_def(&lines, def_start, at, &v, false) {
                continue;
            }
        }
        let ev = match annotation {
            Some(a) => python_annotation_evidence(a),
            None => python_value_evidence(value.as_deref().unwrap_or(""), if in_def { signature.as_deref() } else { None }),
        };
        if let Some(ev) = ev {
            evidence.push(match ev {
                PyEvidence::Type { ty, .. } if annotation.is_none() && !in_def => PyEvidence::Type { ty, class_level: true },
                other => other,
            });
        }
    }
    AttrStatements { mentioned, evidence }
}

// -- Classes by name ------------------------------------------------------------------------------------

fn python_module_class(module_path: &str, class_name: &str, from_file: &str, ctx: &Ctx, kind: PyKind) -> Option<NodeRef> {
    let dots = module_path.chars().take_while(|c| *c == '.').count();
    let mut rel = module_path[dots..].replace('.', "/");
    if dots > 0 {
        let normalized = from_file.replace('\\', "/");
        let mut dir: Vec<&str> = normalized.split('/').collect();
        dir.pop();
        for _ in 1..dots {
            if dir.is_empty() {
                return None;
            }
            dir.pop();
        }
        let mut parts: Vec<String> = dir.iter().map(|s| s.to_string()).collect();
        if !rel.is_empty() {
            parts.push(rel);
        }
        rel = parts.join("/");
    }
    if rel.is_empty() {
        return None;
    }
    let wanted = [format!("{rel}.py"), format!("{rel}/__init__.py"), format!("{rel}.pyi")];
    let hits: Vec<NodeRef> = ctx
        .get_nodes_by_name(class_name)
        .iter()
        .filter(|n| {
            if n.kind != kind.node_kind() || n.language != Language::Python {
                return false;
            }
            if kind == PyKind::Function && n.qualified_name != n.name {
                return false;
            }
            let fp = n.file_path.replace('\\', "/");
            wanted.iter().any(|w| fp == *w || (dots == 0 && fp.ends_with(&format!("/{w}"))))
        })
        .cloned()
        .collect();
    if hits.len() == 1 {
        Some(hits[0].clone())
    } else {
        None
    }
}

/// The class (or module-level function) a possibly dotted name denotes in `from_file`: through the
/// file's imports, or declared in the file itself.
fn python_class_named(type_name: &str, from_file: &str, ctx: &Ctx, kind: PyKind) -> Option<NodeRef> {
    let segs: Vec<&str> = type_name.split('.').collect();
    let class_name = segs[segs.len() - 1];
    let imports = ctx.get_import_mappings(from_file, Language::Python);
    let mut candidates: Vec<Option<NodeRef>> = Vec::new();
    for imp in imports.iter() {
        if imp.is_namespace && segs.len() > 1 && type_name.starts_with(&format!("{}.", imp.source)) {
            let tail = &type_name[imp.source.len() + 1..];
            let parts: Vec<&str> = tail.split('.').collect();
            let mut module = vec![imp.source.as_str()];
            module.extend(&parts[..parts.len() - 1]);
            candidates.push(python_module_class(&module.join("."), class_name, from_file, ctx, kind));
        } else if imp.local_name == segs[0] {
            if segs.len() == 1 {
                candidates.push(if imp.is_namespace { None } else { python_module_class(&imp.source, &imp.exported_name, from_file, ctx, kind) });
            } else {
                let base = if imp.is_namespace {
                    imp.source.clone()
                } else if imp.source.ends_with('.') {
                    format!("{}{}", imp.source, imp.exported_name)
                } else {
                    format!("{}.{}", imp.source, imp.exported_name)
                };
                let mut module = vec![base.as_str()];
                module.extend(&segs[1..segs.len() - 1]);
                candidates.push(python_module_class(&module.join("."), class_name, from_file, ctx, kind));
            }
        }
    }
    if !candidates.is_empty() {
        let ids: HashSet<&str> = candidates.iter().map(|c| c.as_ref().map_or("", |n| n.id.as_str())).collect();
        return if ids.len() == 1 { candidates[0].clone() } else { None };
    }
    if segs.len() > 1 {
        return None;
    }
    let local: Vec<NodeRef> = ctx
        .get_nodes_by_name(type_name)
        .iter()
        .filter(|n| n.kind == kind.node_kind() && n.language == Language::Python && n.file_path == from_file && (kind == PyKind::Class || n.qualified_name == n.name))
        .cloned()
        .collect();
    if local.len() == 1 {
        Some(local[0].clone())
    } else {
        None
    }
}

fn python_class_base_names(cls: &Node, ctx: &Ctx) -> Vec<String> {
    let Some(lines) = python_lines(ctx, &cls.file_path) else { return Vec::new() };
    let from = (cls.start_line as usize).saturating_sub(1).min(lines.len());
    let to = (cls.start_line as usize + 4).min(lines.len());
    let header = lines[from..to.max(from)].join(" ");
    let bases = Re::cached(&format!(r"\bclass\s+{}\s*\(([^)]*)\)", escape_regex(&cls.name)), "").captures(&header).and_then(|c| c.text(1).map(String::from));
    bases
        .unwrap_or_default()
        .split(',')
        .map(|b| js_trim(b).to_string())
        .filter(|b| re!(r"^[A-Za-z_][\w.]*$").is_match(b) && b != "object")
        .collect()
}

fn python_class_bases(cls: &Node, ctx: &Ctx) -> Rc<Vec<Option<NodeRef>>> {
    memoized::<PyBasesMemo>(ctx, cls.id.clone(), || {
        Rc::new(python_class_base_names(cls, ctx).iter().map(|b| python_class_named(b, &cls.file_path, ctx, PyKind::Class)).collect())
    })
}

/// Whether every base of `cls`, transitively, is a project class or a module from outside the
/// project — so a method it lacks is truly absent.
fn python_hierarchy_known(cls: &Node, ctx: &Ctx, seen: &mut HashSet<String>) -> bool {
    if seen.contains(&cls.id) || seen.len() >= 5 {
        return true;
    }
    seen.insert(cls.id.clone());
    let bases = python_class_bases(cls, ctx);
    for (i, name) in python_class_base_names(cls, ctx).iter().enumerate() {
        let known = match bases.get(i).and_then(|b| b.as_ref()) {
            Some(base) => python_hierarchy_known(base, ctx, seen),
            None => is_python_outside_module_name(name.split('.').next().unwrap_or(""), &cls.file_path, ctx),
        };
        if !known {
            return false;
        }
    }
    true
}

/// @param cls: the class; @param method_name: the method's name; @param ctx: the resolver's context; @param read: takes every file the answer was read from; @param seen: the classes already looked at.
fn python_find_method(cls: &Node, method_name: &str, ctx: &Ctx, read: &mut BTreeSet<String>, seen: &mut HashSet<String>) -> Option<(NodeRef, bool)> {
    if seen.contains(&cls.id) || seen.len() >= 5 {
        return None;
    }
    seen.insert(cls.id.clone());
    let own_qualified = format!("{}::{method_name}", cls.name);
    let nested_qualified = format!("::{own_qualified}");
    let own = ctx
        .get_nodes_by_name(method_name)
        .iter()
        .find(|m| {
            m.kind == NodeKind::Method
                && m.language == Language::Python
                && m.file_path == cls.file_path
                && (m.qualified_name == own_qualified || m.qualified_name.ends_with(&nested_qualified))
        })
        .cloned();
    if let Some(own) = own {
        return Some((own, false));
    }
    read.insert(cls.file_path.clone());
    for base in python_class_bases(cls, ctx).iter().flatten() {
        if let Some((method, _)) = python_find_method(base, method_name, ctx, read, seen) {
            return Some((method, true));
        }
    }
    None
}

fn python_method_on_class(cls: &Node, method_name: &str, r: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> Option<ResolvedRef> {
    let (method, inherited) = python_find_method(cls, method_name, ctx, read, &mut HashSet::new())?;
    Some(ResolvedRef::new(r, method.id.clone(), if inherited { 0.8 } else { 0.85 }, ResolvedBy::InstanceMethod))
}

/// The one subclass method of that name, when the receiver's class is a base the hierarchy narrows.
fn python_subclass_method(cls: &Node, method_name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let descendants: Vec<NodeRef> = ctx
        .get_nodes_by_name(method_name)
        .iter()
        .filter(|m| {
            if m.kind != NodeKind::Method || m.language != Language::Python {
                return false;
            }
            let parent = ctx
                .get_nodes_in_file(&m.file_path)
                .iter()
                .find(|c| c.kind == NodeKind::Class && m.qualified_name == format!("{}::{method_name}", c.qualified_name))
                .cloned();
            parent.is_some_and(|p| python_derives_from(&p, cls, r, ctx, &mut HashSet::new()))
        })
        .cloned()
        .collect();
    if descendants.len() == 1 {
        Some(ResolvedRef::new(r, descendants[0].id.clone(), 0.8, ResolvedBy::InstanceMethod))
    } else {
        None
    }
}

fn answer_key(a: &PyTypeAnswer) -> String {
    match a {
        None => "?".to_string(),
        Some(PyAnswer::Runtime) => String::new(),
        Some(PyAnswer::Class(n)) => n.id.clone(),
    }
}

/// All the answers agree on one class (or on the runtime).
fn python_agree(answers: &[PyTypeAnswer]) -> PyTypeAnswer {
    if answers.is_empty() || answers.iter().any(|a| a.is_none()) {
        return None;
    }
    let keys: HashSet<String> = answers.iter().map(answer_key).collect();
    if keys.len() == 1 {
        answers[0].clone()
    } else {
        None
    }
}

fn python_evidence_class(ev: &PyEvidence, from_file: &str, ctx: &Ctx, read: &mut BTreeSet<String>, depth: u32, cls_is: &Option<NodeRef>) -> PyTypeAnswer {
    match ev {
        PyEvidence::Runtime => Some(PyAnswer::Runtime),
        PyEvidence::Arms(a, b) => python_agree(&[
            python_evidence_class(a, from_file, ctx, read, depth, cls_is),
            python_evidence_class(b, from_file, ctx, read, depth, cls_is),
        ]),
        PyEvidence::Type { ty, class_level } => python_class_named(ty, from_file, ctx, PyKind::Class).map(PyAnswer::Class).or_else(|| {
            if !*class_level && is_python_outside_module_name(ty.split('.').next().unwrap_or(""), from_file, ctx) {
                Some(PyAnswer::Runtime)
            } else {
                None
            }
        }),
        PyEvidence::Factory { factory, awaited } => {
            if factory == "cls" {
                return if *awaited { None } else { cls_is.clone().map(PyAnswer::Class) };
            }
            python_factory_type(factory, *awaited, from_file, ctx, read, depth)
        }
    }
}

/// The class a call of `callee` returns, from its return annotation or its `return` statements.
fn python_factory_type(callee: &str, awaited: bool, from_file: &str, ctx: &Ctx, read: &mut BTreeSet<String>, depth: u32) -> PyTypeAnswer {
    if depth > 0 {
        return python_factory_type_uncached(callee, awaited, from_file, ctx, read, depth);
    }
    let hit = memoized::<PyFactoryMemo>(ctx, format!("{from_file}\0{callee}\0{}", awaited as u8), || {
        let mut own = BTreeSet::new();
        let answer = python_factory_type_uncached(callee, awaited, from_file, ctx, &mut own, 0);
        Rc::new((answer, own.into_iter().collect()))
    });
    read.extend(hit.1.iter().cloned());
    hit.0.clone()
}

/// @param callee: what is called, as written; @param awaited: whether the call is awaited; @param from_file: the file it is written in; @param ctx: the resolver's context; @param read: takes every file the answer was read from; @param depth: how many steps deep the reading is; it stops past a few.
fn python_factory_type_uncached(callee: &str, awaited: bool, from_file: &str, ctx: &Ctx, read: &mut BTreeSet<String>, depth: u32) -> PyTypeAnswer {
    if depth > 3 {
        return None;
    }
    let segs: Vec<&str> = callee.split('.').collect();
    let fname = segs[segs.len() - 1];
    let prefix = segs[..segs.len() - 1].join(".");
    let mut receiver: Option<NodeRef> = None;
    let func: Option<NodeRef>;
    if !prefix.is_empty() && segs.len() >= 2 && is_upper_first(segs[segs.len() - 2]) {
        receiver = python_class_named(&prefix, from_file, ctx, PyKind::Class);
        func = receiver.as_ref().and_then(|r| python_find_method(r, fname, ctx, read, &mut HashSet::new()).map(|(m, _)| m));
    } else {
        func = python_class_named(callee, from_file, ctx, PyKind::Function);
    }
    let func = func?;
    read.insert(func.file_path.clone());
    let lines = python_lines(ctx, &func.file_path)?;
    let def_line = js_trim(line_text(&lines, (func.start_line as usize).saturating_sub(1)));
    let is_async = re!(r"^async\s+def\b").is_match(def_line);
    if is_async != awaited {
        return None;
    }
    if let Some(returns) = re!(r"->\s*(.+)$").captures(func.signature.as_deref().unwrap_or("")) {
        return match python_annotation_evidence(returns.text(1).unwrap_or("")) {
            Some(PyEvidence::Runtime) => Some(PyAnswer::Runtime),
            Some(PyEvidence::Type { ty, .. }) => {
                if re!(r"^(?:typing(?:_extensions)?\.)?Self$").is_match(&ty) {
                    receiver.map(PyAnswer::Class)
                } else {
                    // `-> Path` after `from pathlib import Path`: a class from outside the project,
                    // which no project method belongs to (upstream #3038).
                    python_class_named(&ty, &func.file_path, ctx, PyKind::Class).map(PyAnswer::Class).or_else(|| {
                        is_python_outside_module_name(ty.split('.').next().unwrap_or(""), &func.file_path, ctx).then_some(PyAnswer::Runtime)
                    })
                }
            }
            _ => None,
        };
    }
    let nested: Vec<NodeRef> = ctx
        .get_nodes_in_file(&func.file_path)
        .iter()
        .filter(|n| {
            n.id != func.id
                && n.start_line > func.start_line
                && n.end_line <= func.end_line
                && matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class)
        })
        .cloned()
        .collect();
    let mut decorated = String::new();
    let mut dl = func.start_line as i64 - 2;
    while dl >= 0 && re!(r"^\s*@").is_match(line_text(&lines, dl as usize)) {
        decorated.push_str(line_text(&lines, dl as usize));
        dl -= 1;
    }
    let is_classmethod = re!(r"@classmethod\b").is_match(&decorated);
    let class_is = if is_classmethod { receiver.clone() } else { None };
    let end_line = func.end_line as usize;
    let mut answers: Vec<PyTypeAnswer> = Vec::new();
    let mut next = func.start_line as usize + 1;
    while next <= end_line {
        let ln = next;
        next += 1;
        if nested.iter().any(|n| ln as u32 >= n.start_line && ln as u32 <= n.end_line) {
            continue;
        }
        let text = js_trim(line_text(&lines, ln - 1));
        let code = python_blank_strings(text);
        if re!(r"^yield\b|[=(\s]yield\b").is_match(&code) {
            return None;
        }
        let Some(ret) = re!(r"(?:^|[:;]\s*)return\b\s*").find(&code) else { continue };
        let at = ln;
        let offset = utf16_len(&code[..ret.end()]);
        let (joined, end) = python_joined_value(&lines, ln, utf16_from(text, offset), end_line);
        next = end + 1;
        let expr = js_trim(&joined);
        if expr.is_empty() || expr == "None" {
            continue;
        }
        let ev = python_value_evidence(expr, None)?;
        if python_value_callees(expr).iter().any(|c| c != "cls" && python_bound_in_def(&lines, func.start_line as usize, at, c.split('.').next().unwrap_or(""), true)) {
            return None;
        }
        answers.push(python_evidence_class(&ev, &func.file_path, ctx, read, depth + 1, &class_is));
    }
    python_agree(&answers)
}

/// The class a `self.attr` / `Class.attr` holds, from every statement of the class (and its
/// bases) that annotates or assigns it.
fn python_attr_class(owner: &Node, attr: &str, ctx: &Ctx, read: &mut BTreeSet<String>) -> AttrAnswer {
    let hit = memoized::<PyAttrMemo>(ctx, format!("{}\0{attr}", owner.id), || {
        let mut own = BTreeSet::new();
        let answer = python_attr_class_walk(owner, attr, ctx, &mut own, &mut HashSet::new());
        Rc::new((answer, own.into_iter().collect()))
    });
    read.extend(hit.1.iter().cloned());
    hit.0.clone()
}

fn python_attr_class_walk(owner: &Node, attr: &str, ctx: &Ctx, read: &mut BTreeSet<String>, seen: &mut HashSet<String>) -> AttrAnswer {
    if seen.contains(&owner.id) || seen.len() >= 5 {
        return AttrAnswer::Absent;
    }
    seen.insert(owner.id.clone());
    read.insert(owner.file_path.clone());
    let statements = python_attr_statements(owner, attr, ctx);
    if statements.mentioned {
        let mut answers: Vec<PyTypeAnswer> = Vec::new();
        for ev in &statements.evidence {
            let made = python_evidence_class(ev, &owner.file_path, ctx, read, 0, &None);
            if made.is_some() || matches!(ev, PyEvidence::Runtime) || !matches!(ev, PyEvidence::Factory { .. }) {
                answers.push(made);
            }
        }
        let keys: HashSet<String> = answers.iter().map(answer_key).collect();
        if keys.len() != 1 {
            return AttrAnswer::Answer(None);
        }
        return AttrAnswer::Answer(answers[0].clone());
    }
    let mut from_bases: Vec<PyTypeAnswer> = Vec::new();
    for base in python_class_bases(owner, ctx).iter() {
        let Some(base) = base else { continue };
        if let AttrAnswer::Answer(got) = python_attr_class_walk(base, attr, ctx, read, seen) {
            from_bases.push(got);
        }
    }
    if !from_bases.is_empty() {
        return AttrAnswer::Answer(python_agree(&from_bases));
    }
    if python_has_outside_base(owner, ctx) {
        AttrAnswer::Answer(Some(PyAnswer::Runtime))
    } else {
        AttrAnswer::Absent
    }
}

/// A base from outside the project that may define attributes of its own (not an ABC, an enum or an
/// exception).
fn python_has_outside_base(cls: &Node, ctx: &Ctx) -> bool {
    python_class_base_names(cls, ctx)
        .iter()
        .filter(|b| !re!(r"^(?:ABC|Protocol|NamedTuple|TypedDict|Enum|IntEnum|StrEnum|Flag|IntFlag|\w*(?:Error|Exception|Warning))$").is_match(last_segment(b)))
        .any(|b| is_python_outside_module_name(b.split('.').next().unwrap_or(""), &cls.file_path, ctx))
}

fn python_file_classes(file_path: &str, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    memoized::<PyFileClassesMemo>(ctx, file_path.to_string(), || {
        Rc::new(ctx.get_nodes_in_file(file_path).iter().filter(|n| n.kind == NodeKind::Class).cloned().collect())
    })
}

fn python_attr_call_on(owner: &Node, attr: &str, method_name: &str, r: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> Tri<ResolvedRef> {
    let hit = memoized::<PyAttrCallMemo>(ctx, format!("{}\0{attr}\0{method_name}", owner.id), || {
        let mut own = BTreeSet::new();
        let cls = python_attr_class(owner, attr, ctx, &mut own);
        let answer = match cls {
            AttrAnswer::Answer(Some(PyAnswer::Runtime)) => Tri::Null,
            AttrAnswer::Absent | AttrAnswer::Answer(None) => Tri::Undefined,
            AttrAnswer::Answer(Some(PyAnswer::Class(cls))) => {
                match python_method_on_class(&cls, method_name, r, ctx, &mut own).or_else(|| python_subclass_method(&cls, method_name, r, ctx)) {
                    Some(m) => Tri::Value(m),
                    None => {
                        if python_hierarchy_known(&cls, ctx, &mut HashSet::new()) {
                            Tri::Null
                        } else {
                            Tri::Undefined
                        }
                    }
                }
            }
        };
        Rc::new((answer, own.into_iter().collect()))
    });
    read.extend(hit.1.iter().cloned());
    match &hit.0 {
        Tri::Value(m) => {
            let mut m = m.clone();
            m.original = r.clone();
            Tri::Value(m)
        }
        other => other.clone(),
    }
}

fn with_type_from(mut hit: ResolvedRef, read: &BTreeSet<String>) -> ResolvedRef {
    if !read.is_empty() {
        let mut metadata = codegraph_types::Metadata::new();
        metadata.insert("typeFrom".to_string(), serde_json::Value::Array(read.iter().map(|f| serde_json::Value::String(f.clone())).collect()));
        hit.metadata = Some(metadata);
    }
    hit
}

/// `self.engine.start()`, `Config.engine.start()`, `local.engine.start()`: the method on the class
/// the attribute holds.
pub fn match_python_attr_call(receiver: &str, method_name: &str, r: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> Tri<ResolvedRef> {
    let segs: Vec<&str> = receiver.split('.').collect();
    let root = segs[0];
    if is_python_outside_module_receiver(root, r, ctx)
        || (ctx.get_import_mappings(&r.file_path, Language::Python).iter().any(|m| m.is_namespace && m.local_name == root)
            && !python_binds_locally(root, r, ctx, false))
    {
        return Tri::Null;
    }
    if segs.len() != 2 {
        return Tri::Undefined;
    }
    let (head, attr) = (segs[0], segs[1]);
    let mut owner: Option<NodeRef> = None;
    if head == "self" || head == "cls" {
        for n in python_file_classes(&r.file_path, ctx).iter() {
            if n.start_line > r.line || n.end_line < r.line {
                continue;
            }
            if owner.as_ref().is_none_or(|o| n.start_line > o.start_line) {
                owner = Some(n.clone());
            }
        }
    } else if is_upper_first(head) {
        owner = python_class_named(head, &r.file_path, ctx, PyKind::Class);
    } else if let Some(head_type) = infer_local_receiver_type(head, r, ctx, None) {
        owner = python_class_named(&head_type, &r.file_path, ctx, PyKind::Class);
    }
    let Some(owner) = owner else { return Tri::Undefined };
    match python_attr_call_on(&owner, attr, method_name, r, ctx, read) {
        Tri::Value(hit) => {
            read.remove(&r.file_path);
            Tri::Value(with_type_from(hit, read))
        }
        other => other,
    }
}

/// `make().method()` / `Factory.create().method()`: the method on the class the factory returns.
pub fn match_python_factory_chain(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let m = re!(r"^([A-Za-z_][\w.]*)\(\)\.(\w+)$").captures(&r.reference_name)?;
    let (callee, method_name) = (m.text(1)?, m.text(2)?);
    let lines = python_lines(ctx, &r.file_path);
    let mut func: Option<NodeRef> = None;
    for n in ctx.get_nodes_in_file(&r.file_path).iter() {
        if !matches!(n.kind, NodeKind::Function | NodeKind::Method) || n.start_line > r.line || n.end_line < r.line {
            continue;
        }
        if func.as_ref().is_none_or(|f| n.start_line > f.start_line) {
            func = Some(n.clone());
        }
    }
    if let (Some(lines), Some(func)) = (&lines, &func) {
        if python_bound_in_def(lines, func.start_line as usize, r.line as usize, callee.split('.').next().unwrap_or(""), true) {
            return None;
        }
    }
    let mut read: BTreeSet<String> = BTreeSet::new();
    let made: PyTypeAnswer = if is_upper_first(last_segment(callee)) {
        python_class_named(callee, &r.file_path, ctx, PyKind::Class).map(PyAnswer::Class)
    } else {
        python_factory_type(callee, false, &r.file_path, ctx, &mut read, 0)
    };
    let Some(PyAnswer::Class(made)) = made else { return None };
    let hit = python_method_on_class(&made, method_name, r, ctx, &mut read)?;
    read.remove(&r.file_path);
    Some(with_type_from(hit, &read))
}

/// Whether a Python attribute reference (`self.engine.start`, `make().start`) resolves through
/// the attribute machinery.
pub fn python_attr_ref_resolves(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Python {
        return false;
    }
    if r.reference_name.contains("().") {
        return match_python_factory_chain(r, ctx).is_some();
    }
    let Some(dot) = r.reference_name.rfind('.').filter(|d| *d > 0) else { return false };
    let receiver = &r.reference_name[..dot];
    if !receiver.contains('.') {
        return false;
    }
    match_python_attr_call(receiver, &r.reference_name[dot + 1..], r, ctx, &mut BTreeSet::new()).value().is_some()
}

/// `from pkg import name` binds a module only: the import reference whose name is the `from`
/// module of its own statement.
pub fn is_python_from_import_module(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Python || r.reference_kind != ReferenceKind::Edge(codegraph_types::EdgeKind::Imports) {
        return false;
    }
    let lines = lines_of(ctx, &r.file_path);
    let Some(line) = (r.line as usize).checked_sub(1).and_then(|i| lines.get(i)) else { return false };
    if !starts_with_at(line, "from", r.column) {
        return false;
    }
    let mut text = after_col(line, r.column + 4).to_string();
    let mut next = r.line as usize;
    while re!(r"\\\s*$").is_match(&text) && next < r.line as usize + 3 {
        text = format!("{}{}", re!(r"\\\s*$").replace_first(&text, |_| " ".to_string()), lines.get(next).map_or("", String::as_str));
        next += 1;
    }
    let name = text.trim_start_matches(is_js_space);
    name.len() < text.len() && name.starts_with(r.reference_name.as_str()) && re!(r"^\s+import\b").is_match(&name[r.reference_name.len()..])
}

/// A module a Python `import …` statement names (`import time`, `import os.path as p`, either of
/// `import a, b`), which the extractor refs where the module's name starts. Like a from-import's
/// module, it names a module or package, never a function, class or variable: `import time` is
/// the standard library's module, not a project function that happens to be named `time`
/// (upstream ffaaf6f2, their #3239). The names a `from X import a` takes are not this: those may
/// be any symbol.
pub fn is_python_import_statement_module(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if r.language != Language::Python || r.reference_kind != ReferenceKind::Edge(codegraph_types::EdgeKind::Imports) {
        return false;
    }
    let lines = lines_of(ctx, &r.file_path);
    let Some(current) = (r.line as usize).checked_sub(1) else { return false };
    let Some(line) = lines.get(current) else { return false };
    let mut before = utf16_prefix(line, r.column as usize).to_string();
    // `import os, \` continues the statement on the next line.
    for above in (current.saturating_sub(3)..current).rev() {
        let text = &lines[above];
        if !re!(r"\\\s*$").is_match(text) {
            break;
        }
        before = format!("{}{before}", re!(r"\\\s*$").replace_first(text, |_| " ".to_string()));
    }
    // The statement starts the line, or follows `;` or a compound statement's `:`.
    re!(r"(?:^|[;:])\s*import\s+(?:[\w.]+(?:\s+as\s+\w+)?\s*,\s*)*$").is_match(&before)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_annotation_names_its_class_through_optional_and_union() {
        for written in ["Engine", "Optional[Engine]", "\"Engine\"", "Engine | None", "typing.Optional[Engine]", "Union[Engine, None]"] {
            match python_annotation_evidence(written) {
                Some(PyEvidence::Type { ty, .. }) => assert_eq!(ty, "Engine", "{written}"),
                other => panic!("{written}: {other:?}"),
            }
        }
        assert!(matches!(python_annotation_evidence("dict[str, int]"), Some(PyEvidence::Runtime)));
        assert!(python_annotation_evidence("Foo[int]").is_none());
        assert!(matches!(python_annotation_evidence("List[Engine]"), Some(PyEvidence::Runtime)));
    }

    #[test]
    fn a_value_is_a_literal_a_constructor_or_a_factory_call() {
        assert!(matches!(python_value_evidence("[]", None), Some(PyEvidence::Runtime)));
        assert!(matches!(python_value_evidence("'text'", None), Some(PyEvidence::Runtime)));
        assert!(matches!(python_value_evidence("Engine()", None), Some(PyEvidence::Type { .. })));
        assert!(matches!(python_value_evidence("make_engine()", None), Some(PyEvidence::Factory { awaited: false, .. })));
        assert!(matches!(python_value_evidence("await make_engine()", None), Some(PyEvidence::Factory { awaited: true, .. })));
        assert!(matches!(python_value_evidence("Engine(1, 2)", None), Some(PyEvidence::Type { .. })));
        assert!(python_value_evidence("engine", None).is_none());
    }

    #[test]
    fn a_conditional_value_has_two_arms() {
        assert_eq!(python_conditional_arms("Engine() if fast else Slow()"), Some(("Engine()".to_string(), "Slow()".to_string())));
        assert_eq!(python_conditional_arms("foo(a if b else c)"), None);
    }

    #[test]
    fn assignment_targets_skip_comparisons_and_compound_operators() {
        assert_eq!(python_assign_targets("a = b = c()"), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(python_assign_targets("a == b"), Vec::<String>::new());
        assert_eq!(python_assign_targets("a += 1"), vec!["a".to_string()]);
    }

    #[test]
    fn a_target_binds_the_name_not_its_attribute() {
        assert!(python_target_binds("engine", "engine"));
        assert!(python_target_binds("a, engine", "engine"));
        assert!(!python_target_binds("engine.x", "engine"));
        assert!(!python_target_binds("table[engine]", "engine"));
    }
}

// -- Typed locals: `reg = Registry(); reg.get(k)` (#2583) ------------------------------------------

memo_map!(PyFileDefsMemo, String, Rc<Vec<NodeRef>>);
memo_map!(PyScopeBindingsMemo, String, Rc<ScopeBindings>);
memo_map!(PyLocalClassMemo, String, Rc<(PyTypeAnswer, Vec<String>)>);
memo_map!(PyHasNonlocalMemo, String, bool);
memo_map!(PyTargetClassMemo, String, Rc<(PyTypeAnswer, Vec<String>)>);
memo_map!(PyYieldsMemo, String, Rc<(PyTypeAnswer, Vec<String>)>);
memo_map!(PyDecoratorsMemo, String, Rc<Vec<String>>);
memo_map!(PyContainerChangedMemo, String, bool);
memo_map!(PyStatementSpansMemo, String, Rc<(Vec<usize>, Vec<usize>)>);
memo_map!(PyStatementBindersMemo, (String, usize), Option<Rc<StatementBinders>>);

/// What a def's parameter of a name is annotated with — `None` when the def has no parameter of
/// that name, `Some(None)` for one without an annotation (or `*name` / `**name`) — and every
/// binding of the name in the def's own body.
pub struct ScopeBindings {
    param: Option<Option<String>>,
    bindings: Vec<PythonBinding>,
}

/// A call of a builtin-named method — `get`, `update`, `items`, `close` — through a local or a
/// parameter: `reg = SystemPackRegistry(); reg.get(k)`, a factory typed by its `-> T`, `def f(reg:
/// SystemPackRegistry)`. The builtin filter drops such a call by its method's name; this is its one
/// way back, by evidence only: the def that binds the name where the call reads it gives it one
/// project class everywhere it binds it, and the method is that class's own or a declared base's
/// (matchPythonTypedLocalCall).
pub fn match_python_typed_local_call(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    if r.language != Language::Python || !r.is_kind(codegraph_types::EdgeKind::Calls) {
        return None;
    }
    let m = re!(r"^([A-Za-z_]\w*)\.(\w+)$").captures(&r.reference_name)?;
    let (receiver, method) = (m.text(1)?, m.text(2)?);
    if receiver == "self" || receiver == "cls" {
        return None;
    }
    let scope = python_binding_scope(receiver, r, ctx)?;
    let mut read = BTreeSet::new();
    let Some(PyAnswer::Class(cls)) = python_local_class(&scope, receiver, r, ctx, &mut read) else { return None };
    let hit = python_method_on_class(&cls, method, r, ctx, &mut read)?;
    read.remove(&r.file_path);
    Some(with_type_from(hit, &read))
}

/// A method call on a Python local or parameter, typed by what the def that binds it gives it
/// everywhere (python_local_class): that class's method, its own or a base's, else the one
/// subclass that defines it. `Tri::Null` when the local holds a builtin or a class from outside the
/// project, or a project class with no such method; `Tri::Undefined` when its class is unknown or
/// contested, and the name strategies decide as before.
pub fn match_python_local_class_call(receiver: &str, method_name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Tri<ResolvedRef> {
    let Some(scope) = python_binding_scope(receiver, r, ctx) else { return Tri::Undefined };
    let mut read = BTreeSet::new();
    let cls = match python_local_class(&scope, receiver, r, ctx, &mut read) {
        None => return Tri::Undefined,
        Some(PyAnswer::Runtime) => return Tri::Null,
        Some(PyAnswer::Class(cls)) => cls,
    };
    let Some(hit) = python_method_on_class(&cls, method_name, r, ctx, &mut read).or_else(|| python_subclass_method(&cls, method_name, r, ctx)) else {
        return Tri::Null;
    };
    read.remove(&r.file_path);
    Tri::Value(with_type_from(hit, &read))
}

/// A python file's functions and methods, the latest-starting first.
/// @param file_path: the file's path; @param ctx: the resolver's context.
fn python_file_defs(file_path: &str, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    memoized::<PyFileDefsMemo>(ctx, file_path.to_string(), || {
        let mut defs: Vec<NodeRef> =
            ctx.get_nodes_in_file(file_path).iter().filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method)).cloned().collect();
        defs.sort_by_key(|n| std::cmp::Reverse(n.start_line));
        Rc::new(defs)
    })
}

fn python_scope_bindings(scope: &Node, name: &str, ctx: &Ctx) -> Rc<ScopeBindings> {
    memoized::<PyScopeBindingsMemo>(ctx, format!("{}\0{name}", scope.id), || {
        let lines = python_member_lines(&scope.file_path, ctx);
        let statements = python_statement_starts(&scope.file_path, ctx);
        // A statement that names the name only as a receiver or a container (`reg.get(…)`,
        // `reg[k]`), its continuation lines included, binds nothing: skip its per-line work.
        let n = escape_regex(name);
        let word = Re::cached(&format!(r"(?<![\w.]){n}\b(?!\s*[.\[])"), "");
        let mention = Re::cached(&format!(r"(?<![\w.]){n}\b"), "");
        let starts = |i: usize| statements.get(i).copied().unwrap_or(false);
        let names = |i: usize| -> bool {
            let test = if re!(r"^\s*(?:from|import)\b").is_match(&lines[i]) { &mention } else { &word };
            if test.is_match(&lines[i]) {
                return true;
            }
            if !starts(i) {
                return false;
            }
            let mut j = i + 1;
            while j < lines.len() && !starts(j) {
                if test.is_match(&lines[j]) {
                    return true;
                }
                j += 1;
            }
            false
        };
        let mut bindings = Vec::new();
        for i in python_own_lines(Some(scope), &scope.file_path, ctx).iter().copied() {
            if i < lines.len() && names(i) {
                bindings.extend(python_line_bindings_with(&lines, i, &statements, name, true));
            }
        }
        Rc::new(ScopeBindings { param: python_param_annotation(scope.signature.as_deref().unwrap_or(""), name), bindings })
    })
}

/// The def whose local `name` is the one `r` reads: the innermost def around the reference that
/// binds the name, by a parameter or in its own body. None for a module global, or when the def
/// declares it `global`.
fn python_binding_scope(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    for scope in python_file_defs(&r.file_path, ctx).iter() {
        if scope.start_line > r.line || scope.end_line < r.line {
            continue;
        }
        let b = python_scope_bindings(scope, name, ctx);
        if b.param.is_some() {
            return Some(Rc::clone(scope));
        }
        if b.bindings.iter().any(|b| matches!(b, PythonBinding::Global)) {
            return None;
        }
        if !b.bindings.is_empty() {
            return Some(Rc::clone(scope));
        }
    }
    None
}

/// What the parameter `name` of a def with this signature says of its type (see ScopeBindings).
fn python_param_annotation(signature: &str, name: &str) -> Option<Option<String>> {
    let sig: Vec<u16> = signature.encode_utf16().collect();
    let open = sig.iter().position(|&c| c == u16::from(b'('))?;
    if !signature.contains(name) {
        return None;
    }
    // Parameters split at the commas directly inside the parentheses; strings are blanked (same
    // length) so a quoted comma or bracket doesn't count.
    let blank: Vec<u16> = python_blank_strings(signature).encode_utf16().collect();
    let opens = |c: u16| c == u16::from(b'(') || c == u16::from(b'[') || c == u16::from(b'{');
    let closes = |c: u16| c == u16::from(b')') || c == u16::from(b']') || c == u16::from(b'}');
    let mut params: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0i64;
    let mut from = open + 1;
    for (i, &c) in blank.iter().enumerate().skip(open) {
        if opens(c) {
            depth += 1;
        } else if closes(c) {
            depth -= 1;
            if depth == 0 {
                params.push((from, i));
                break;
            }
        } else if c == u16::from(b',') && depth == 1 {
            params.push((from, i));
            from = i + 1;
        }
    }
    let text = |a: usize, b: usize| String::from_utf16_lossy(&sig[a.min(sig.len())..b.min(sig.len())]);
    for (start, end) in params {
        let part = text(start, end);
        let Some(head) = re!(r"^\s*(\*{0,2})([A-Za-z_]\w*)\s*(:?)").captures(&part) else { continue };
        if head.text(2) != Some(name) {
            continue;
        }
        if !head.text(1).unwrap_or("").is_empty() || head.text(3).unwrap_or("").is_empty() {
            return Some(None);
        }
        // The annotation runs up to the default's `=`, outside brackets.
        let at = start + utf16_len(head.text(0).unwrap_or(""));
        let mut d = 0i64;
        let mut to = end;
        for (i, &c) in blank.iter().enumerate().take(end).skip(at) {
            if opens(c) {
                d += 1;
            } else if closes(c) {
                d -= 1;
            } else if c == u16::from(b'=') && d == 0 {
                to = i;
                break;
            }
        }
        let ann = text(at, to);
        let ann = js_trim(&ann);
        return Some(if ann.is_empty() { None } else { Some(ann.to_string()) });
    }
    None
}

/// The project class the local or parameter `name` of `scope` holds, the same for every binding of
/// it there (pythonLocalClass).
fn python_local_class(scope: &Node, name: &str, r: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let hit = memoized::<PyLocalClassMemo>(ctx, format!("{}\0{name}", scope.id), || {
        let mut own = BTreeSet::new();
        let answer = python_local_class_uncached(scope, name, r, ctx, &mut own, true);
        Rc::new((answer, own.into_iter().collect()))
    });
    read.extend(hit.1.iter().cloned());
    hit.0.clone()
}

/// @param scope: the function around the reference; @param name: the local's name; @param r: the reference; @param ctx: the resolver's context; @param read: takes every file the answer was read from; @param via_local_calls: whether calls on other locals' methods may be read.
fn python_local_class_uncached(scope: &Node, name: &str, r: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>, via_local_calls: bool) -> PyTypeAnswer {
    let file_path = &scope.file_path;
    let sb = python_scope_bindings(scope, name, ctx);
    let mut evidence: Vec<PyEvidence> = Vec::new();
    // Answers read through another local's method (`s = store.stage()`), already classes.
    let mut made: Vec<PyTypeAnswer> = Vec::new();
    if let Some(param) = &sb.param {
        evidence.push(param.as_deref().and_then(python_annotation_evidence)?);
    }
    for b in &sb.bindings {
        if let PythonBinding::Other { from, line, repeated } = b {
            if *repeated {
                continue;
            }
            // A loop or `with` target holds one value of what it is bound from, where that says
            // what it makes (python_target_class, upstream #3446).
            let held = match from {
                Some(from) if via_local_calls => {
                    let mut at = r.clone();
                    at.line = (line.unwrap_or((scope.start_line as usize).saturating_sub(1)) + 1) as u32;
                    python_target_class(from, scope, &at, ctx, read)
                }
                _ => None,
            };
            held.as_ref()?;
            made.push(held);
            continue;
        }
        let PythonBinding::Assign { ty, value, line } = b else { return None };
        let ev: PyAttrEvidence = if let Some(ty) = ty {
            // `reg: Base = make()` trusts the annotation; `reg: A = B()` contradicts it.
            let constructor = if !value.is_empty() && value != "None" { python_constructor_call(value) } else { None };
            if constructor.is_some_and(|c| last_segment(&c) != last_segment(ty)) {
                return None;
            }
            python_annotation_evidence(ty)
        } else if value == "None" {
            continue;
        } else if re!(r"^[A-Za-z_]\w*$").is_match(value) {
            // `reg = registry`: what the parameter's annotation names, unless the def rebinds it.
            let copied = python_scope_bindings(scope, value, ctx);
            match &copied.param {
                Some(Some(p)) if copied.bindings.is_empty() => python_annotation_evidence(p),
                _ => return None,
            }
        } else {
            let mut at = r.clone();
            at.line = *line as u32 + 1;
            // `s = store.stage()` on a local `store`: what `stage` returns on the class the local
            // holds (upstream #3240).
            if let Some(call) = via_local_calls.then(|| python_local_method_call(value)).flatten() {
                if call.head != name && python_binds_locally(&call.head, &at, ctx, false) {
                    let result = python_local_method_result(&call, &at, ctx, read);
                    result.as_ref()?;
                    made.push(result);
                    continue;
                }
            }
            if python_value_callees(value).iter().any(|c| python_binds_locally(c.split('.').next().unwrap_or(""), &at, ctx, false)) {
                return None;
            }
            python_value_evidence(value, None)
        };
        evidence.push(ev?);
    }
    // Nothing here can be a project class: a builtin, or no evidence.
    let is_runtime = |m: &PyTypeAnswer| matches!(m, Some(PyAnswer::Runtime));
    if !evidence.iter().any(|ev| !matches!(ev, PyEvidence::Runtime)) && made.iter().all(is_runtime) {
        return if evidence.is_empty() && made.is_empty() { None } else { Some(PyAnswer::Runtime) };
    }
    // A def or class of the name nested in the scope binds it there, and a def nested in it can
    // rebind the scope's own through `nonlocal`. (`with … as (a, name)` is a binding the line reader
    // reads.)
    let nested = ctx.get_nodes_in_file(file_path).iter().any(|n| {
        n.name == name
            && n.id != scope.id
            && matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class)
            && n.start_line > scope.start_line
            && n.end_line <= scope.end_line
    });
    if nested {
        return None;
    }
    let lines = python_member_lines(file_path, ctx);
    if memoized::<PyHasNonlocalMemo>(ctx, file_path.to_string(), || lines.iter().any(|l| l.contains("nonlocal"))) {
        let n = escape_regex(name);
        let nonlocal = Re::cached(&format!(r"^\s*nonlocal\b.*(?<![\w.]){n}\b"), "");
        let from = (scope.start_line as usize).saturating_sub(1);
        for line in lines.iter().take((scope.end_line as usize).min(lines.len())).skip(from) {
            if line.contains(name) && nonlocal.is_match(line) {
                return None;
            }
        }
    }
    let mut answers: Vec<PyTypeAnswer> = evidence.iter().map(|ev| python_evidence_class(ev, file_path, ctx, read, 0, &None)).collect();
    answers.extend(made);
    python_agree(&answers)
}

/// A whole value `head.method(…)` (awaited or not) on a plain name other than `self` / `cls`.
struct PythonLocalMethodCall {
    head: String,
    method: String,
    awaited: bool,
}

fn python_local_method_call(value: &str) -> Option<PythonLocalMethodCall> {
    let mut v = js_trim(value).to_string();
    let awaited = re!(r"^await\s").is_match(&v);
    if awaited {
        v = re!(r"^await\s+").replace_first(&v, |_| String::new());
    }
    let shape = python_expr_shape(&v)?;
    let m = re!(r"^([A-Za-z_]\w*)\.([A-Za-z_]\w*) ?\(\)$").captures(&shape)?;
    let head = m.text(1)?;
    if head == "self" || head == "cls" {
        return None;
    }
    Some(PythonLocalMethodCall { head: head.to_string(), method: m.text(2)?.to_string(), awaited })
}

/// What `head.method(…)` returns, `head` a local of a project class: the method's (own or a
/// base's) `-> T`, or the class its returns agree on (python_factory_type). The local's own class is
/// read without going through another local's method, so a chain of them stops after one link.
fn python_local_method_result(call: &PythonLocalMethodCall, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let scope = python_binding_scope(&call.head, at, ctx)?;
    let Some(PyAnswer::Class(owner)) = python_local_class_uncached(&scope, &call.head, at, ctx, read, false) else { return None };
    python_factory_type(&format!("{}.{}", owner.name, call.method), call.awaited, &owner.file_path, ctx, read, 0)
}

// -- Loop and `with` targets, def receivers (upstream e645e429) -----------------------------------

/// The class a loop or `with` target of `scope` holds, read from what it is bound from (#3446):
/// one element of an iterable whose elements are written out, or what a context manager hands to
/// `as`. None when that cannot be read exactly, and the target stays as unknown as it was.
///
/// Kept per def and source: a long body that binds many targets from one iterable or manager reads
/// it once. Every binding line of the def reads the same scopes around it, so where it sits
/// changes nothing.
fn python_target_class(from: &PythonTargetSource, scope: &Node, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let source = match from {
        PythonTargetSource::Loop { iterable } => format!("loop\0{iterable}"),
        PythonTargetSource::With { manager, index } => format!("with\0{}\0{manager}", index.map_or(String::new(), |i| i.to_string())),
    };
    let hit = memoized::<PyTargetClassMemo>(ctx, format!("{}\0{source}", scope.id), || {
        let mut own = BTreeSet::new();
        let answer = match from {
            PythonTargetSource::Loop { iterable } => python_element_class(iterable, scope, at, ctx, &mut own),
            PythonTargetSource::With { manager, index } => python_managed_class(manager, *index, scope, at, ctx, &mut own),
        };
        Rc::new((answer, own.into_iter().collect()))
    });
    read.extend(hit.1.iter().cloned());
    hit.0.clone()
}

/// The class of each element of `iterable`, an expression of `scope` read at `at`: a list, tuple
/// or set written out or built by a comprehension, in place (`for t in [Thread(), Thread()]`) or as
/// the one value of a local the def never rebinds or adds to (`threads = [Thread(target=f) for f
/// in fs]`), whose element expressions all make one class; or what an annotation says iterating it
/// gives (#3445): a parameter's `items: list[T]`, or the `-> list[T]` of the def a call runs,
/// written in place or assigned once to a local.
fn python_element_class(iterable: &str, scope: &Node, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let mut v = js_trim(iterable).to_string();
    while let Some(inner) = python_parenthesized(&v) {
        v = inner;
    }
    if let Some(shown) = python_display_elements(&v) {
        return python_values_class(&shown, at, ctx, read);
    }
    if !re!(r"^[A-Za-z_]\w*$").is_match(&v) {
        return python_returned_element_class(&v, scope, at, ctx, read);
    }
    let sb = python_scope_bindings(scope, &v, ctx);
    if let Some(param) = &sb.param {
        // A parameter the def never rebinds: one element of what its annotation says it holds.
        let element = match param {
            Some(p) if sb.bindings.is_empty() => python_element_annotation(p, &scope.file_path, ctx),
            _ => None,
        };
        return element.and_then(|e| python_annotation_class(&e, &scope.file_path, ctx));
    }
    let [PythonBinding::Assign { ty: None, value, line }] = sb.bindings.as_slice() else { return None };
    let mut there = at.clone();
    there.line = (*line + 1) as u32;
    if let Some(elements) = python_display_elements(value) {
        return if python_container_changed(scope, &v, ctx) { None } else { python_values_class(&elements, &there, ctx, read) };
    }
    python_returned_element_class(value, scope, &there, ctx, read)
}

/// The class of each element of what a whole call returns (#3445): the `-> list[T]` of the def it
/// runs (python_called_def, python_element_annotation), read from that def's file. None for a
/// callee without such an annotation, an `async def` (it returns a coroutine), and one under a
/// decorator that may return something else.
fn python_returned_element_class(value: &str, scope: &Node, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let f = python_called_def(value, scope, at, ctx, read)?;
    let lines = python_lines(ctx, &f.file_path)?;
    if re!(r"^\s*async\s+def\b").is_match(line_text(&lines, (f.start_line as usize).saturating_sub(1))) {
        return None;
    }
    // Decorators under which a call still returns what the def's annotation says.
    let same_result = re!(r"^(?:staticmethod|classmethod|(?:abc\.)?abstractmethod|(?:typing\.|typing_extensions\.|t\.)?(?:override|final)|(?:functools\.)?(?:cache|lru_cache)(?:\(.*\))?)$");
    if !python_decorators_of(&f, ctx).iter().all(|d| same_result.is_match(d)) {
        return None;
    }
    let returns = re!(r"->\s*(.+)$").captures(f.signature.as_deref().unwrap_or(""))?;
    let element = python_element_annotation(returns.text(1).unwrap_or(""), &f.file_path, ctx)?;
    python_annotation_class(&element, &f.file_path, ctx)
}

/// The decorators written above a def, nearest first, each without its `@` and joined over the
/// lines it spans. A blank or comment line between them is skipped, as Python skips it.
fn python_decorators_of(f: &Node, ctx: &Ctx) -> Rc<Vec<String>> {
    memoized::<PyDecoratorsMemo>(ctx, f.id.clone(), || {
        let lines = python_member_lines(&f.file_path, ctx);
        let starts = python_statement_starts(&f.file_path, ctx);
        let mut out = Vec::new();
        let mut end = f.start_line as isize - 2;
        while end >= 0 && out.len() < 16 {
            let e = end as usize;
            if js_trim(line_text(&lines, e)).is_empty() {
                end -= 1;
                continue;
            }
            let mut first = e;
            while first > 0 && starts.get(first) == Some(&false) {
                first -= 1;
            }
            let text = (first..=e).map(|i| js_trim(line_text(&lines, i))).collect::<Vec<_>>().join(" ");
            let Some(decorator) = text.strip_prefix('@') else { break };
            out.push(js_trim(decorator).to_string());
            end = first as isize - 1;
        }
        Rc::new(out)
    })
}

/// The `def` a plain receiver names where a call reads it: the one function of that name written
/// directly in the innermost def around the call that binds the name, or else the module's own or
/// the one it imports from a project module. None when the name is bound any other way there: a
/// parameter, an assignment or another target, a class, two defs, a module-level rebinding.
fn python_def_named(receiver: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let named: Vec<&NodeRef> = nodes.iter().filter(|n| n.name == receiver && matches!(n.kind, NodeKind::Function | NodeKind::Class)).collect();
    // Most receivers name no def of the file and no import: nothing more is read for those.
    if named.is_empty() && !ctx.get_import_mappings(&r.file_path, Language::Python).iter().any(|i| i.local_name == receiver) {
        return None;
    }
    // A lambda parameter or comprehension variable of the call's own statement is the receiver instead.
    if python_statement_binds_at(receiver, r, ctx) {
        return None;
    }
    for scope in python_file_defs(&r.file_path, ctx).iter().filter(|s| s.start_line <= r.line && s.end_line >= r.line) {
        let sb = python_scope_bindings(scope, receiver, ctx);
        if sb.bindings.iter().any(|b| matches!(b, PythonBinding::Global)) {
            break;
        }
        if sb.param.is_some() || !sb.bindings.is_empty() {
            return None;
        }
        let qualified = format!("{}::{receiver}", scope.qualified_name);
        let nested: Vec<&NodeRef> = named.iter().copied().filter(|n| n.qualified_name == qualified).collect();
        if !nested.is_empty() {
            return (nested.len() == 1 && nested[0].kind == NodeKind::Function).then(|| Rc::clone(nested[0]));
        }
    }
    if python_global_bindings(receiver, &r.file_path, ctx).iter().any(|b| !matches!(b, PythonBinding::Import { .. })) {
        return None;
    }
    if named.iter().any(|n| n.kind == NodeKind::Class && n.qualified_name == receiver) {
        return None;
    }
    python_class_named(receiver, &r.file_path, ctx, PyKind::Function)
}

/// What a receiver that names a `def` holds (python_def_named): the class the `-> T` of its one
/// decorator names, when that decorator is written bare and is a project function (`@command` over
/// `def command(f) -> Command`), with the files read for it. `Some(None)` for any other def:
/// undecorated, under a decorator factory (`@click.command()` returns a callable), several
/// decorators, or one whose return says nothing usable. None when the receiver names no def.
fn python_def_receiver_class(receiver: &str, r: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> Option<PyTypeAnswer> {
    let f = python_def_named(receiver, r, ctx)?;
    let decorators = python_decorators_of(&f, ctx);
    if decorators.len() != 1 || !re!(r"^[A-Za-z_][\w.]*$").is_match(&decorators[0]) {
        return Some(None);
    }
    let Some(decorator) = python_class_named(&decorators[0], &f.file_path, ctx, PyKind::Function) else { return Some(None) };
    let signature = decorator.signature.clone().unwrap_or_default();
    let Some(returns) = re!(r"->\s*(.+)$").captures(&signature) else { return Some(None) };
    let is_async = python_lines(ctx, &decorator.file_path)
        .is_some_and(|lines| re!(r"^\s*async\s+def\b").is_match(line_text(&lines, (decorator.start_line as usize).saturating_sub(1))));
    if is_async {
        return Some(None);
    }
    read.insert(f.file_path.clone());
    read.insert(decorator.file_path.clone());
    Some(python_annotation_class(returns.text(1).unwrap_or(""), &decorator.file_path, ctx))
}

/// A call on a receiver that names a `def` (python_def_receiver_class, upstream #3445): None when
/// the receiver names no def; `Tri::Undefined` for a def whose decorators say nothing usable, whose
/// name then says nothing of a class either; else the method of the class its decorator makes, or
/// `Tri::Null` for a builtin or a class without that method.
pub fn match_python_def_receiver_call(receiver: &str, method_name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Tri<ResolvedRef>> {
    let mut read = BTreeSet::new();
    Some(match python_def_receiver_class(receiver, r, ctx, &mut read)? {
        None => Tri::Undefined,
        Some(PyAnswer::Runtime) => Tri::Null,
        Some(PyAnswer::Class(cls)) => {
            match python_method_on_class(&cls, method_name, r, ctx, &mut read).or_else(|| python_subclass_method(&cls, method_name, r, ctx)) {
                None => Tri::Null,
                Some(hit) => {
                    read.remove(&r.file_path);
                    Tri::Value(with_type_from(hit, &read))
                }
            }
        }
    })
}

/// `line` with its string contents blanked as python_blank_strings blanks them, one space per
/// byte, so an offset into the result is one into `line`.
fn python_blank_bytes(line: &str) -> String {
    let indexed: Vec<(usize, char)> = line.char_indices().collect();
    let chars: Vec<char> = indexed.iter().map(|&(_, c)| c).collect();
    let byte_at = |k: usize| indexed.get(k).map_or(line.len(), |&(b, _)| b);
    let mut out = line.as_bytes().to_vec();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '"' && c != '\'' {
            i += 1;
            continue;
        }
        let q = if run_at(&chars, i, c, 3) { 3 } else { 1 };
        let mut j = i + q;
        while j < chars.len() && !run_at(&chars, j, c, q) {
            j += if chars[j] == '\\' { 2 } else { 1 };
        }
        for byte in out.iter_mut().take(byte_at(j.min(chars.len()))).skip(byte_at(i + q)) {
            *byte = b' ';
        }
        i = (j + q).min(chars.len());
    }
    String::from_utf8(out).unwrap_or_else(|_| line.to_string())
}

/// The element expressions of a list, tuple or set that is the whole of `value`: each one written
/// out (`[A(), B()]`), or the one a comprehension builds (`[A(x) for x in xs]` → `A(x)`). None for
/// anything else: a dict, a starred element, a parenthesized expression, an empty display, a long
/// one.
fn python_display_elements(value: &str) -> Option<Vec<String>> {
    let v = js_trim(value);
    let code = python_blank_bytes(v);
    let b = code.as_bytes();
    let open = *b.first()?;
    if !matches!(open, b'[' | b'(' | b'{') || python_closing_paren(b, 0) + 1 != b.len() {
        return None;
    }
    let mut cuts = vec![0usize];
    let mut depth = 0i32;
    for i in 1..b.len() - 1 {
        let c = b[i];
        if matches!(c, b'(' | b'[' | b'{') {
            depth += 1;
        } else if matches!(c, b')' | b']' | b'}') {
            depth -= 1;
        } else if depth != 0 {
            continue;
        } else if c == b',' {
            cuts.push(i);
        } else if c == b':' {
            // A dict, a lambda, a walrus.
            return None;
        } else if (c == b'f' || c == b'a') && b[i - 1].is_ascii_whitespace() && re!(r"^(?:async\s+for|for)\s").is_match(&code[i..]) {
            let element = js_trim(&v[1..i]);
            return (cuts.len() == 1 && !element.is_empty()).then(|| vec![element.to_string()]);
        }
    }
    cuts.push(b.len() - 1);
    let mut parts: Vec<String> = cuts.windows(2).map(|w| js_trim(&v[w[0] + 1..w[1]]).to_string()).collect();
    if parts.len() > 1 && parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    } else if open == b'(' && parts.len() == 1 {
        // `(a)` is `a`.
        return None;
    }
    if parts.is_empty() || parts.len() > 32 || parts.iter().any(|p| p.is_empty() || p.starts_with('*')) {
        return None;
    }
    Some(parts)
}

/// The one class every one of these expressions makes, each read at `at`; None when any is
/// unknown or they differ.
fn python_values_class(values: &[String], at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let mut answers = Vec::new();
    for value in values {
        let ev = python_value_evidence(value, None)?;
        if python_value_callees(value).iter().any(|c| python_binds_locally(c.split('.').next().unwrap_or(""), at, ctx, false)) {
            return None;
        }
        answers.push(python_evidence_class(&ev, &at.file_path, ctx, read, 0, &None));
    }
    python_agree(&answers)
}

/// Whether `scope`'s own lines add to or store into the container `name` (`name.append(x)`,
/// `name[0] = x`): its elements are then not only the ones its one assignment wrote.
fn python_container_changed(scope: &Node, name: &str, ctx: &Ctx) -> bool {
    memoized::<PyContainerChangedMemo>(ctx, format!("{}\0{name}", scope.id), || {
        let lines = python_member_lines(&scope.file_path, ctx);
        let changed = Re::cached(
            &format!(r"(?<![\w.]){}\s*(?:\.\s*(?:append|extend|insert|add|update|appendleft|extendleft)\b|\[[^\]]*\]\s*=(?!=))", escape_regex(name)),
            "",
        );
        python_own_lines(Some(scope), &scope.file_path, ctx).iter().any(|&i| lines.get(i).is_some_and(|l| l.contains(name) && changed.is_match(l)))
    })
}

/// The def a whole call expression of `scope` runs, read at `at`: a module-level function or
/// `Class.method` as the file's imports name them (as python_factory_type reads a factory), a
/// method of the class around the calling method (`self.method(…)`), or a method of the class a
/// local of the def holds (`runner.isolation()`), each the class's own or a declared base's. None
/// for any other callee and for one the code around the call rebinds.
fn python_called_def(value: &str, scope: &Node, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> Option<NodeRef> {
    let shape = python_expr_shape(js_trim(value))?;
    let callee = re!(r"^([A-Za-z_][\w.]*) ?\(\)$").captures(&shape)?.text(1)?.to_string();
    let segs: Vec<&str> = callee.split('.').collect();
    let head = segs[0];
    let last = segs[segs.len() - 1];
    let on_class = |owner: Option<NodeRef>, read: &mut BTreeSet<String>| -> Option<NodeRef> {
        let owner = owner?;
        let (method, _) = python_find_method(&owner, last, ctx, read, &mut HashSet::new())?;
        read.insert(method.file_path.clone());
        Some(method)
    };
    if head == "self" || head == "cls" {
        // The first parameter of a method is the instance, or the class for a classmethod.
        if segs.len() != 2
            || scope.kind != NodeKind::Method
            || !Re::cached(&format!(r"^\(\s*{head}\s*[,):]"), "").is_match(scope.signature.as_deref().unwrap_or(""))
        {
            return None;
        }
        let owner = python_file_classes(&scope.file_path, ctx).iter().find(|c| scope.qualified_name == format!("{}::{}", c.qualified_name, scope.name)).cloned();
        return on_class(owner, read);
    }
    if python_binds_locally(head, at, ctx, false) {
        if segs.len() != 2 {
            return None;
        }
        let binder = python_binding_scope(head, at, ctx)?;
        return match python_local_class_uncached(&binder, head, at, ctx, read, false) {
            Some(PyAnswer::Class(owner)) => on_class(Some(owner), read),
            _ => None,
        };
    }
    if segs.len() > 1 && is_upper_first(segs[segs.len() - 2]) {
        return on_class(python_class_named(&segs[..segs.len() - 1].join("."), &scope.file_path, ctx, PyKind::Class), read);
    }
    let f = python_class_named(&callee, &scope.file_path, ctx, PyKind::Function)?;
    read.insert(f.file_path.clone());
    Some(f)
}

/// The typing names whose one type argument is what iterating them gives.
const PYTHON_ELEMENT_CONTAINERS: &[&str] = &[
    "list", "List", "set", "Set", "frozenset", "FrozenSet", "AbstractSet", "MutableSet", "Sequence", "MutableSequence", "Collection", "Iterable",
    "Iterator", "Reversible", "deque", "Deque", "AsyncIterable", "AsyncIterator",
];

/// What iterating a value of the annotation `raw` gives, as written: `list[T]`, `Sequence[T]`, `t.Iterator[T]`, `tuple[T, ...]`, a generator's `Generator[T, S, R]`. The container must be the typing or builtin one: a project class of that name read from `from_file` is its own business. None for anything else, a dict and a fixed-length tuple included.
/// @param raw: the annotation; @param from_file: the file it is written in; @param ctx: the resolver's context.
fn python_element_annotation(raw: &str, from_file: &str, ctx: &Ctx) -> Option<String> {
    let t = unquote(raw);
    let m = re!(r"^((?:[A-Za-z_]\w*\.)*[A-Za-z_]\w*)\s*\[([\s\S]*)\]$").captures(&t)?;
    let container = m.text(1)?;
    // (`list[A] | list[B]` ends in a bracket that is not the first one's.)
    let open = container.len() + t[container.len()..].find('[')?;
    if python_closing_paren(t.as_bytes(), open) + 1 != t.len() {
        return None;
    }
    let head = last_segment(container);
    let mut args: Vec<&str> = python_top_level_parts(m.text(2).unwrap_or("")).into_iter().map(js_trim).collect();
    if args.last() == Some(&"") {
        args.pop();
    }
    let element = match (head, args.as_slice()) {
        ("tuple" | "Tuple", &[element, "..."]) => element,
        ("Generator" | "AsyncGenerator", &[element] | &[element, _] | &[element, _, _]) => element,
        (_, &[element]) if PYTHON_ELEMENT_CONTAINERS.contains(&head) => element,
        _ => return None,
    };
    if element.is_empty() || python_class_named(container, from_file, ctx, PyKind::Class).is_some() {
        return None;
    }
    Some(element.to_string())
}

/// The class an annotation written in `from_file` names: a project class, the runtime for a
/// builtin or one from outside, else None.
fn python_annotation_class(raw: &str, from_file: &str, ctx: &Ctx) -> PyTypeAnswer {
    match python_annotation_evidence(raw)? {
        PyEvidence::Runtime => Some(PyAnswer::Runtime),
        PyEvidence::Type { ty, .. } => python_class_named(&ty, from_file, ctx, PyKind::Class)
            .map(PyAnswer::Class)
            .or_else(|| is_python_outside_module_name(ty.split('.').next().unwrap_or(""), from_file, ctx).then_some(PyAnswer::Runtime)),
        _ => None,
    }
}

/// The class `with <manager> as …` binds, the whole value (`index` None) or the element at `index`
/// of the tuple it is: what a generator the standard library's `contextmanager` wraps yields. Its
/// `-> Iterator[T]` annotation decides when it has one (`Iterator[tuple[A, B]]` for a tuple
/// target); else every `yield` of its body, which must agree, each a value that says what it makes
/// or a local of the generator that does. Any other manager is unknown: a class's `__enter__`
/// returns what it likes, and a function from outside the project may hand back a value of the
/// project's (`closing(thing)`).
fn python_managed_class(manager: &str, index: Option<usize>, scope: &Node, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    let f = python_called_def(manager, scope, at, ctx, read)?;
    let lines = python_lines(ctx, &f.file_path)?;
    // Its one decorator is `contextmanager`, the name its file imports from outside the project
    // (contextlib's), not a project function called that.
    let decorators = python_decorators_of(&f, ctx);
    if decorators.len() != 1 {
        return None;
    }
    let decorator = re!(r"^((?:[A-Za-z_]\w*\.)*)((?:async)?contextmanager)$").captures(&decorators[0])?;
    let qualifier = decorator.text(1).unwrap_or("");
    let named = if qualifier.is_empty() { decorator.text(2).unwrap_or("") } else { qualifier.split('.').next().unwrap_or("") };
    if !is_python_outside_module_name(named, &f.file_path, ctx) {
        return None;
    }
    // Kept per generator and place: every `with` over it, in every def of a file of thousands, asks
    // the same thing of the same body.
    let key = format!("{}\0{}", f.id, index.map_or(String::new(), |i| i.to_string()));
    let hit = memoized::<PyYieldsMemo>(ctx, key, || {
        let mut own = BTreeSet::new();
        let answer = python_yielded_class(&f, &lines, index, at, ctx, &mut own);
        Rc::new((answer, own.into_iter().collect()))
    });
    read.extend(hit.1.iter().cloned());
    hit.0.clone()
}

/// python_managed_class, once the generator `f` is known: what it yields, whole or at `index`.
fn python_yielded_class(f: &Node, lines: &[String], index: Option<usize>, at: &UnresolvedRef, ctx: &Ctx, read: &mut BTreeSet<String>) -> PyTypeAnswer {
    if let Some(returns) = re!(r"->\s*(.+)$").captures(f.signature.as_deref().unwrap_or("")) {
        let yielded = python_element_annotation(returns.text(1).unwrap_or(""), &f.file_path, ctx)?;
        let Some(index) = index else { return python_annotation_class(&yielded, &f.file_path, ctx) };
        let parts: Vec<String> = re!(r"^(?:[A-Za-z_]\w*\.)*[Tt]uple\s*\[([\s\S]*)\]$")
            .captures(&unquote(&yielded))
            .map(|c| python_top_level_parts(c.text(1).unwrap_or("")).into_iter().map(|p| js_trim(p).to_string()).collect())
            .unwrap_or_default();
        if index >= parts.len() || parts.iter().any(|p| p == "...") {
            return None;
        }
        return python_annotation_class(&parts[index], &f.file_path, ctx);
    }

    let nested: Vec<(u32, u32)> = ctx
        .get_nodes_in_file(&f.file_path)
        .iter()
        .filter(|n| {
            n.id != f.id
                && n.start_line > f.start_line
                && n.end_line <= f.end_line
                && matches!(n.kind, NodeKind::Function | NodeKind::Method | NodeKind::Class)
        })
        .map(|n| (n.start_line, n.end_line))
        .collect();
    let mut answers: Vec<PyTypeAnswer> = Vec::new();
    let end_line = f.end_line as usize;
    let mut ln = f.start_line as usize + 1;
    while ln <= end_line {
        let this = ln;
        ln += 1;
        if nested.iter().any(|&(s, e)| this >= s as usize && this <= e as usize) {
            continue;
        }
        let text = js_trim(line_text(lines, this - 1)).to_string();
        let code = python_blank_strings(&text);
        if !re!(r"\byield\b").is_match(&code) {
            continue;
        }
        // Only a `yield` statement hands a value to `as`; one used as an expression, and `yield
        // from`, are not read. (The match is `yield` and spaces, the same bytes in `text`.)
        let stmt = re!(r"^yield\b(?!\s+from\b)\s*").find(&code)?;
        let (joined, last) = python_joined_value(lines, this, &text[stmt.end()..], end_line);
        ln = last + 1;
        let mut expr = js_trim(&joined).to_string();
        if let Some(index) = index {
            // The tuple yielded, written with or without its parentheses.
            let wrapped = expr.starts_with('(') && python_closing_paren(python_blank_bytes(&expr).as_bytes(), 0) + 1 == expr.len();
            let elements = python_display_elements(&if wrapped { expr.clone() } else { format!("({expr})") })?;
            expr = elements.get(index)?.clone();
        }
        if expr.is_empty() || expr == "None" {
            answers.push(Some(PyAnswer::Runtime));
            continue;
        }
        let mut here = at.clone();
        here.file_path = f.file_path.clone();
        here.line = this as u32;
        if re!(r"^[A-Za-z_]\w*$").is_match(&expr) {
            // A local of the generator: what its own bindings there make.
            answers.push(python_local_class_uncached(f, &expr, &here, ctx, read, false));
            continue;
        }
        let ev = python_value_evidence(&expr, None)?;
        if python_value_callees(&expr).iter().any(|c| c != "cls" && python_bound_in_def(lines, f.start_line as usize, this, c.split('.').next().unwrap_or(""), true)) {
            return None;
        }
        answers.push(python_evidence_class(&ev, &f.file_path, ctx, read, 1, &None));
    }
    python_agree(&answers)
}

// -- What a statement's lambdas and comprehensions bind --------------------------------------------

/// Where a lambda's parameters or a comprehension's targets hold in a statement's text: `from`…`to`,
/// both ends out; `reach` is the furthest `to` of it and those before it.
#[derive(Clone, Copy)]
struct BinderSpan {
    from: usize,
    to: usize,
    reach: usize,
}

/// What one Python statement's lambdas and comprehensions bind, read once for the statement: a
/// lambda's parameters hold from its `:` to where its body ends, a comprehension's `for` targets
/// inside the brackets around it. Offsets are bytes of the statement's text (strings blanked).
pub struct StatementBinders {
    /// Where each of the statement's lines starts in its text.
    line_starts: Vec<usize>,
    lambdas: Vec<(BinderSpan, Vec<String>)>,
    loops: Vec<(BinderSpan, String)>,
}

/// For each line of a Python file, the first and the last line of the statement it belongs to.
/// Read once per file.
fn python_statement_spans(file_path: &str, ctx: &Ctx) -> Rc<(Vec<usize>, Vec<usize>)> {
    memoized::<PyStatementSpansMemo>(ctx, file_path.to_string(), || {
        let starts = python_statement_starts(file_path, ctx);
        let n = starts.len();
        let mut first = vec![0usize; n];
        let mut last = vec![0usize; n];
        for i in 1..n {
            first[i] = if starts[i] { i } else { first[i - 1] };
        }
        for i in (0..n).rev() {
            last[i] = if i + 1 >= n || starts[i + 1] { i } else { last[i + 1] };
        }
        Rc::new((first, last))
    })
}

/// Whether the reference sits inside a lambda whose parameters, or a comprehension whose `for`
/// targets, bind `name` on its own statement: `lambda other: other.update(1)`, `[other.get() for
/// other in items]`. Those bind only there, so the rest of the function still reads the module.
fn python_statement_binds_at(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(at) = (r.line as usize).checked_sub(1) else { return false };
    let spans = python_statement_spans(&r.file_path, ctx);
    let lines = python_member_lines(&r.file_path, ctx);
    if at >= spans.0.len() || at >= lines.len() {
        return false;
    }
    let first = spans.0[at];
    let last = spans.1[at].min(lines.len() - 1);
    let binders = memoized::<PyStatementBindersMemo>(ctx, (r.file_path.clone(), first), || python_statement_binders(&lines, first, last).map(Rc::new));
    let Some(binders) = binders else { return false };
    let offset = binders.line_starts[at - first] + col_byte(&lines[at], r.column);
    binder_holds(&binders.lambdas, offset, |params| params.iter().any(|p| p == name)) || binder_holds(&binders.loops, offset, |targets| python_target_binds(targets, name))
}

/// Of the binders opening before `offset`, nearest first, for as long as one of them or of those
/// before it still reaches past it: whether one holds at `offset` and `binds` the name.
fn binder_holds<T>(all: &[(BinderSpan, T)], offset: usize, binds: impl Fn(&T) -> bool) -> bool {
    let low = all.partition_point(|(s, _)| s.from < offset);
    for (span, what) in all[..low].iter().rev() {
        if span.reach <= offset {
            break;
        }
        if span.to > offset && binds(what) {
            return true;
        }
    }
    false
}

/// A statement's binders (StatementBinders), from its lines `first..=last`; None when it has
/// neither a lambda nor a `for`.
fn python_statement_binders(lines: &[String], first: usize, last: usize) -> Option<StatementBinders> {
    let mut line_starts = Vec::with_capacity(last + 1 - first);
    let mut text = String::new();
    for line in &lines[first..=last] {
        line_starts.push(text.len());
        text.push_str(&python_blank_bytes(line));
        text.push('\n');
    }
    if !re!(r"\b(?:lambda|for)\b").is_match(&text) {
        return None;
    }
    let b = text.as_bytes();
    // A lambda's body runs from its `:` to the first comma or closing bracket of its own level.
    let mut lambdas: Vec<(BinderSpan, Vec<String>)> = Vec::new();
    for m in re!(r"\blambda\b", "g").captures_iter(&text) {
        let Some(whole) = m.get(0) else { continue };
        let from = whole.start() + 6;
        let mut depth = 0i32;
        let mut colon = None;
        for (i, &c) in b.iter().enumerate().skip(from) {
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                b':' if depth == 0 => {
                    colon = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let Some(colon) = colon else { continue };
        let mut stop = b.len();
        depth = 0;
        for (i, &c) in b.iter().enumerate().skip(colon + 1) {
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    if depth == 0 {
                        stop = i;
                        break;
                    }
                    depth -= 1;
                }
                b',' if depth == 0 => {
                    stop = i;
                    break;
                }
                _ => {}
            }
        }
        lambdas.push((BinderSpan { from: colon, to: stop, reach: stop }, python_param_names(&text[from..colon])));
    }
    // A comprehension's `for` sits inside the brackets it binds in: the nearest still open where it
    // stands.
    let fors: Vec<usize> = re!(r"\bfor\b", "g").captures_iter(&text).filter_map(|m| m.get(0).map(|w| w.start())).collect();
    let mut around: Vec<Option<usize>> = Vec::with_capacity(fors.len());
    let mut closes: HashMap<usize, usize> = HashMap::new();
    let mut opens: Vec<usize> = Vec::new();
    let mut next = 0;
    let mut i = 0;
    while i < b.len() && (next < fors.len() || !opens.is_empty()) {
        if next < fors.len() && i == fors[next] {
            around.push(opens.last().copied());
            next += 1;
        } else {
            match b[i] {
                b'(' | b'[' | b'{' => opens.push(i),
                b')' | b']' | b'}' => {
                    if let Some(open) = opens.pop() {
                        closes.insert(open, i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    let mut loops: Vec<(BinderSpan, String)> = Vec::new();
    for (k, &at) in fors.iter().enumerate() {
        let Some(open) = around.get(k).copied().flatten() else { continue };
        let close = closes.get(&open).copied().unwrap_or(b.len());
        if at + 3 > close {
            continue;
        }
        if let Some(targets) = re!(r"^\s*([\s\S]+?)\s+in\b").captures(&text[at + 3..close]) {
            loops.push((BinderSpan { from: open, to: close, reach: close }, targets.text(1).unwrap_or("").to_string()));
        }
    }
    fn by_reach<T>(all: &mut [(BinderSpan, T)]) {
        all.sort_by_key(|(s, _)| s.from);
        for i in 1..all.len() {
            all[i].0.reach = all[i].0.reach.max(all[i - 1].0.reach);
        }
    }
    by_reach(&mut lambdas);
    by_reach(&mut loops);
    Some(StatementBinders { line_starts, lambdas, loops })
}

/// The names a parameter list binds: `a`, `*b`, `c: int = 1`, `**d`; never the bare `*` or `/`
/// markers.
fn python_param_names(list: &str) -> Vec<String> {
    python_top_level_parts(list)
        .into_iter()
        .filter_map(|p| re!(r"^\s*\*{0,2}\s*([A-Za-z_]\w*)").captures(p).and_then(|c| c.text(1).map(str::to_string)))
        .collect()
}
