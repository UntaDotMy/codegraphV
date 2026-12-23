//! The binding a JS/TS receiver has in scope at a call, read across the whole file (#2589) — the
//! `jsScopeFile` / `jsBindingAt` / `jsReceiverBindingReading` reader of
//! `src/resolution/name-matcher.ts`, and the React lifecycle filter that rides with it.
//!
//! Offsets are UTF-16 units, as the TypeScript string indices are; a regex runs on the blanked
//! code as a `String` at the byte offset a unit offset maps to.

use super::infer::normalize_inferred_type_name;
use super::js_scope::{
    blanked_code_units, js_block_end, js_body_end, js_import_binding_value, js_name_reassigned_at,
    local_binding_patterns, operand_end, operand_start, JS_ASSIGN_OP, JS_GAP, JS_SEP, JS_TEMPLATE_SPECIFIER,
};
use super::util::{lines_of, memo_map};
use crate::ctx::Ctx;
use crate::types::{NodeRef, UnresolvedRef};
use codegraph_jsre::{escape_regex, named_re, re, NamedRe, Re, NAME};
use codegraph_search::generated::is_minified_content;
use codegraph_types::jscompat::is_js_space;
use codegraph_types::{Node, NodeKind};
use indexmap::IndexMap;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::LazyLock;

/// The type a TS annotation writes, captured: `Logger`, `Repository<User>`, and with brackets
/// after it whole (`Item[]`, `Element["ids"]`) — TS_ANNOTATED_TYPE.
pub const TS_ANNOTATED_TYPE: &str = r"([A-Z][\w.$]*(?:(?:\s*<[^;=(){}<>]*(?:<[^;=(){}<>]*>[^;=(){}<>]*)*>)?\s*\[[^\]]*\])?)";

/// What a binding says its value is: an instance of the type it is written with, or of the class
/// its whole value makes with `new` (`raw` as written, on `line`).
#[derive(Debug, Clone, PartialEq)]
pub struct JsBindingReading {
    pub ty: String,
    pub raw: String,
    pub line: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SiteKind {
    Declaration,
    Parameter,
    Function,
    Other,
}

/// A binding of a name: where it holds (`from`, its block's `{` or its body's start, through
/// `to`) and where it is written (`at`).
struct Site {
    from: i64,
    to: usize,
    at: usize,
    kind: SiteKind,
    /// A later declarator's declaration keyword (js_declared_names), whose `at` is the
    /// declarator's own name.
    decl: Option<usize>,
    reading: RefCell<Option<Option<JsBindingReading>>>,
}

struct Scope {
    start: i64,
    end: usize,
    parent: usize,
}

/// A name at an offset.
type AtOffset = (usize, String);

/// What declares each name of a file.
type DeclaredNames = HashMap<String, Vec<JsDeclaredName>>;

/// A receiver, a member of it and where the receiver is bound.
type MemberOfBinding = (String, String, Option<usize>);

/// A JS/TS file's code read for the bindings its names have: comments, strings, templates and
/// regex literals blanked; line starts; braces as a tree of scopes, the first the file's own.
pub struct JsScopeFile {
    code: String,
    units: Vec<u16>,
    /// The source as written, in units; a computed require specifier is only visible here.
    original: Vec<u16>,
    /// Byte offset of each unit offset in `code` (`None` for ASCII code, where they agree).
    byte_of_unit: Option<Vec<u32>>,
    line_starts: Vec<usize>,
    scopes: Vec<Scope>,
    var_decls: Vec<usize>,
    fn_decls: Vec<usize>,
    arrows: Vec<usize>,
    bindings: RefCell<HashMap<String, Rc<Vec<Site>>>>,
    /// Possible writes to one destructured default, per binding location and member.
    default_writes: RefCell<HashMap<AtOffset, Rc<Vec<usize>>>>,
    /// Per name, what every `const`/`let`/`var` of the file declares (js_declared_names), read
    /// when first asked.
    declared: RefCell<Option<Rc<DeclaredNames>>>,
    /// Per name, the file's writes of it (js_name_writes) and the values it is given (js_assigned_values).
    writes: RefCell<HashMap<String, Rc<Vec<NameWrite>>>>,
    assigned: RefCell<HashMap<String, Rc<Vec<AssignedValue>>>>,
    /// Per receiver, member and binding, js_called_require_abstains's answer.
    abstains: RefCell<HashMap<MemberOfBinding, bool>>,
    /// Per receiver and binding, the called require its declaration writes (js_called_require_at).
    called: RefCell<HashMap<(String, usize), Option<CalledRequire>>>,
    /// Whether the source writes `require` anywhere.
    mentions_require: bool,
}

/// One write of a name besides its declaration: where, and the binding (`js_binding_sites` index) it reaches.
struct NameWrite {
    at: usize,
    site: Option<usize>,
}

/// One value a name is given, by the `ASSIGNED_*` form `kind` that matched `code[start..end]`.
struct AssignedValue {
    kind: usize,
    start: usize,
    end: usize,
    /// The name's byte offset; `name_at` and `value_at` are unit offsets.
    name: usize,
    name_at: usize,
    value_at: usize,
    segment: String,
    has_called: bool,
    site: Option<usize>,
}

/// A name a `const`/`let`/`var` declares: its own offset (`at`), the keyword's (`decl`), whether
/// the declarator is the name alone (`plain`, not a destructuring) and where its `=` value
/// starts, if it has one.
#[derive(Debug, Clone, Copy)]
struct JsDeclaredName {
    at: usize,
    decl: usize,
    plain: bool,
    /// Complete object or array binding pattern, not its nested default initializer.
    pattern: Option<(usize, usize)>,
    value: Option<usize>,
}

impl JsScopeFile {
    /// Read a file's bindings. @param source: file source text.
    fn new(source: &str) -> JsScopeFile {
        let units = blanked_code_units(source, Some("javascript"));
        let code = String::from_utf16_lossy(&units);
        let byte_of_unit = (!code.is_ascii()).then(|| {
            let mut map = Vec::with_capacity(units.len() + 1);
            for (b, c) in code.char_indices() {
                for _ in 0..c.len_utf16() {
                    map.push(b as u32);
                }
            }
            map.push(code.len() as u32);
            map
        });
        let mut line_starts = vec![0usize];
        let mut scopes = vec![Scope { start: -1, end: units.len(), parent: usize::MAX }];
        let mut open = vec![0usize];
        for (i, &c) in units.iter().enumerate() {
            if c == b'\n' as u16 {
                line_starts.push(i + 1);
            } else if c == b'{' as u16 {
                scopes.push(Scope { start: i as i64, end: units.len(), parent: *open.last().unwrap() });
                open.push(scopes.len() - 1);
            } else if c == b'}' as u16 && open.len() > 1 {
                let s = open.pop().unwrap();
                scopes[s].end = i;
            }
        }
        let mut file = JsScopeFile {
            code,
            units,
            original: source.encode_utf16().collect(),
            byte_of_unit,
            line_starts,
            scopes,
            var_decls: Vec::new(),
            fn_decls: Vec::new(),
            arrows: Vec::new(),
            bindings: RefCell::new(HashMap::new()),
            default_writes: RefCell::new(HashMap::new()),
            declared: RefCell::new(None),
            writes: RefCell::new(HashMap::new()),
            assigned: RefCell::new(HashMap::new()),
            abstains: RefCell::new(HashMap::new()),
            called: RefCell::new(HashMap::new()),
            mentions_require: source.contains("require"),
        };
        file.var_decls = re!(r"\b(?:const|let|var)\s", "g").captures_iter(&file.code).filter_map(|m| m.get(0)).map(|m| file.unit(m.start())).collect();
        file.fn_decls = re!(r"\b(?:function|class)\s", "g").captures_iter(&file.code).filter_map(|m| m.get(0)).map(|m| file.unit(m.start())).collect();
        file.arrows = file.code.match_indices("=>").map(|(b, _)| file.unit(b)).collect();
        file
    }

    /// The byte offset of unit offset `u` (clamped to the code's end).
    fn byte(&self, u: usize) -> usize {
        match &self.byte_of_unit {
            None => u.min(self.code.len()),
            Some(map) => map[u.min(map.len() - 1)] as usize,
        }
    }

    /// The unit offset of byte offset `b`.
    fn unit(&self, b: usize) -> usize {
        match &self.byte_of_unit {
            None => b,
            Some(map) => map.partition_point(|&x| (x as usize) < b),
        }
    }

    /// `code.slice(from, to)` in units.
    fn slice(&self, from: usize, to: usize) -> &str {
        let (a, b) = (self.byte(from), self.byte(to.max(from)));
        &self.code[a..b]
    }

    /// The source as written between unit offsets `from` and `to`.
    /// @param from: start unit offset; @param to: end unit offset.
    fn slice_original(&self, from: usize, to: usize) -> String {
        let end = to.min(self.original.len());
        String::from_utf16_lossy(&self.original[from.min(end)..end])
    }

    /// The UTF-16 length of `s`.
    fn len16(s: &str) -> usize {
        s.encode_utf16().count()
    }

    fn at(&self, i: usize) -> Option<u16> {
        self.units.get(i).copied()
    }

    /// The innermost scope that holds `offset`.
    fn scope_at(&self, offset: usize) -> usize {
        let (mut lo, mut hi) = (0usize, self.scopes.len());
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if self.scopes[mid].start < offset as i64 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        while lo > 0 && self.scopes[lo].end < offset {
            lo = self.scopes[lo].parent;
        }
        lo
    }

    /// The 1-based line of a unit offset.
    fn line_of(&self, offset: usize) -> u32 {
        (self.line_starts.partition_point(|&s| s <= offset).max(1)) as u32
    }
}

/// A bare JS/TS call's candidates without the calling file's declarations of the name that are
/// out of scope where the call is written, when the file declares the name more than once: two
/// `setup` helpers, each in its own `describe(…)` callback, which is no node, so neither has a
/// container that `is_lexically_reachable` could read, and the nearer one took both blocks' calls
/// (upstream a7fb6d89, their #2944). A declaration is the `function`, `class` or `const`/`let` of
/// the name alone written on the node's first line (`js_binding_sites`), in scope through the
/// block it is written in. A `var` (scoped to its function, not its block) or a declaration the
/// reader doesn't find stays a candidate.
pub(crate) fn js_declarations_in_scope(candidates: Vec<NodeRef>, r: &UnresolvedRef, ctx: &Ctx) -> Vec<NodeRef> {
    if candidates.iter().filter(|n| n.file_path == r.file_path).count() < 2 {
        return candidates;
    }
    let Some(file) = js_scope_file(&r.file_path, ctx) else { return candidates };
    let sites = js_binding_sites(&r.reference_name, &file);
    let line_start = (r.line as usize).checked_sub(1).and_then(|i| file.line_starts.get(i).copied()).unwrap_or(file.units.len());
    let at = line_start + r.column as usize;
    candidates
        .into_iter()
        .filter(|n| {
            if n.file_path != r.file_path {
                return true;
            }
            let site = sites.iter().find(|s| matches!(s.kind, SiteKind::Function | SiteKind::Declaration) && file.line_of(s.at) == n.start_line);
            let Some(site) = site else { return true };
            let keyword = site.decl.unwrap_or(site.at);
            if file.slice(keyword, keyword + 3) == "var" || (site.kind == SiteKind::Function && is_js_expression_at(&file, site.at)) {
                return true;
            }
            site.from <= at as i64 && site.to >= at
        })
        .collect()
}

/// Whether the `function` or `class` keyword at `at` starts an expression, whose name binds only
/// inside it: `readBinary = function readBinary(f) {…}`, `(function x() {…})`, `return class Y {…}`
/// — an operand's place, after an operator, an opening bracket, a comma, a colon or a keyword that
/// takes a value.
fn is_js_expression_at(file: &JsScopeFile, at: usize) -> bool {
    let mut before = file.slice(at.saturating_sub(64), at).trim_end_matches(is_js_space);
    if re!(r"(?:^|[^\w$])async$").is_match(before) {
        before = before[..before.len() - 5].trim_end_matches(is_js_space);
    }
    re!(r"(?:[=(,:?\[!&|+\-*/%<>~^]|=>|(?:^|[^\w$.])(?:return|yield|await|new|typeof|void|delete|in|of|case))$").is_match(before)
}

/// Per context, the files `js_scope_file` read last, most recent last.
#[derive(Default)]
struct JsScopeFiles(RefCell<IndexMap<String, Option<Rc<JsScopeFile>>>>);
const JS_SCOPE_FILES_KEEP: usize = 16;

fn js_scope_file(file_path: &str, ctx: &Ctx) -> Option<Rc<JsScopeFile>> {
    let memo = ctx.memo::<JsScopeFiles>();
    let cached = memo.0.borrow_mut().shift_remove(file_path);
    let file = match cached {
        Some(file) => file,
        None => {
            let source = ctx.read_file(file_path);
            // A bundle's names are nothing a person declares a receiver with.
            let file = source
                .filter(|s| s.encode_utf16().count() <= 1_000_000 && !is_minified_content(file_path, s))
                .map(|s| Rc::new(JsScopeFile::new(&s)));
            let mut files = memo.0.borrow_mut();
            if files.len() >= JS_SCOPE_FILES_KEEP {
                files.shift_remove_index(0);
            }
            file
        }
    };
    memo.0.borrow_mut().insert(file_path.to_string(), file.clone());
    file
}

fn is_word_unit(c: u16) -> bool {
    c < 128 && ((c as u8).is_ascii_alphanumeric() || c == b'_' as u16 || c == b'$' as u16)
}

fn is_space_unit(c: u16) -> bool {
    char::from_u32(c as u32).is_some_and(is_js_space)
}

/// The `(` that opens the innermost unclosed parenthesis before `at`, within 2000 units.
fn enclosing_open_paren(units: &[u16], at: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut i = at;
    while i > 0 && at - (i - 1) <= 2000 {
        i -= 1;
        match units[i] {
            c if c == b')' as u16 || c == b']' as u16 || c == b'}' as u16 => depth += 1,
            c if c == b'(' as u16 || c == b'[' as u16 || c == b'{' as u16 => {
                if depth == 0 {
                    return (c == b'(' as u16).then_some(i);
                }
                depth -= 1;
            }
            c if c == b';' as u16 && depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Where a `for` statement whose head holds `at` ends: past the statement after its head.
fn js_for_statement_end(units: &[u16], at: usize) -> usize {
    let mut depth = 0i64;
    for (i, &c) in units.iter().enumerate().skip(at) {
        if c == b'(' as u16 || c == b'[' as u16 || c == b'{' as u16 {
            depth += 1;
        } else if c == b')' as u16 || c == b']' as u16 || c == b'}' as u16 {
            depth -= 1;
            if depth < 0 {
                return if c == b')' as u16 { js_body_end(units, i + 1) } else { i };
            }
        }
    }
    units.len()
}

fn control_head_before(file: &JsScopeFile, open: usize) -> bool {
    re!(r"\b(?:if|while|for|switch|with)\s*$").is_match(file.slice(open.saturating_sub(12), open))
}

/// Determine the containing destructuring parameter body. @param file: scope file; @param at: bound identifier offset.
fn destructured_parameter_body(file: &JsScopeFile, at: usize) -> Option<(i64, usize)> {
    destructured_parameter_parts(file, at).map(|(_, from, to)| (from, to))
}

/// Opening parenthesis of a destructuring parameter list and the subsequent body scope.
/// @param file: scope file; @param at: candidate name offset.
fn destructured_parameter_parts(file: &JsScopeFile, at: usize) -> Option<(usize, i64, usize)> {
    let units = &file.units;
    let mut depth = 0i64;
    let mut nested = false;
    let mut open: Option<usize> = None;
    let mut i = at;
    while i > 0 && at - (i - 1) <= 2000 {
        i -= 1;
        let c = units[i];
        if c == b')' as u16 || c == b']' as u16 || c == b'}' as u16 {
            depth += 1;
        } else if c == b'(' as u16 || c == b'[' as u16 || c == b'{' as u16 {
            if depth > 0 {
                depth -= 1;
            } else if c == b'(' as u16 {
                open = Some(i);
                break;
            } else {
                nested = true;
            }
        } else if c == b';' as u16 && depth == 0 {
            return None;
        }
    }
    let open = open?;
    if !nested || control_head_before(file, open) {
        return None;
    }
    let mut close = open + 1;
    let mut d = 1;
    while close < units.len() && d > 0 {
        if units[close] == b'(' as u16 {
            d += 1;
        } else if units[close] == b')' as u16 {
            d -= 1;
        }
        close += 1;
    }
    let head = re!(r"^\s*(?::(?:[^=;{}()\n]|\{(?:[^{}]|\{[^{}]*\})*\})*)?(=>|\{)").captures(file.slice(close, close + 2000))?;
    let end = close + JsScopeFile::len16(head.text(0).unwrap_or(""));
    let (from, to) = if head.text(1) == Some("{") { (end as i64 - 1, js_block_end(units, end)) } else { (end as i64, js_body_end(units, end)) };
    Some((open, from, to))
}

/// Whether this exact binding is an object literal default inside a formal destructuring pattern.
/// @param file: masked scope file; @param site: binding; @param name: receiver identifier.
fn js_parameter_object_default(file: &JsScopeFile, site: &Site, name: &str) -> bool {
    if !matches!(site.kind, SiteKind::Other | SiteKind::Parameter) { return false }
    let eq = js_skip_space(&file.units, site.at + JsScopeFile::len16(name), true);
    if file.at(eq) != Some('=' as u16) || file.at(js_skip_space(&file.units, eq + 1, true)) != Some('{' as u16) {
        return false;
    }
    js_formal_pattern(file, site, name).is_some()
}

/// Find the complete formal binding pattern that actually binds this specific identifier.
/// @param file: scope file; @param site: binding; @param name: receiver identifier.
fn js_formal_pattern(file: &JsScopeFile, site: &Site, name: &str) -> Option<(usize, usize)> {
    let (open, from, to) = destructured_parameter_parts(file, site.at)?;
    if (from, to) != (site.from, site.to) { return None }
    let mut i = js_skip_space(&file.units, open + 1, true);
    while i < site.at {
        if matches!(file.at(i), Some(123 | 91)) {
            let end = js_matching_bracket(&file.units, i)?;
            if site.at < end {
                let mut names = Vec::new();
                return (js_pattern_names(&file.units, i, end, &mut names, 0)
                    && names.iter().any(|(bound, at)| *at == site.at && bound == name)).then_some((i, end));
            }
        }
        while i < site.at && file.at(i) != Some(',' as u16) {
            if matches!(file.at(i), Some(40 | 91 | 123)) {
                i = js_matching_bracket(&file.units, i)? + 1;
            } else { i += 1; }
        }
        i = js_skip_space(&file.units, i + 1, true);
    }
    None
}

/// Element type of the direct single-name form `[srv]: Server[]`; other pattern/type shapes are not inferred.
/// @param name: bound name; @param site: binding; @param file: scope file.
fn js_array_formal_reading(name: &str, site: &Site, file: &JsScopeFile) -> Option<JsBindingReading> {
    let right = js_skip_space(&file.units, site.at + JsScopeFile::len16(name), true);
    if file.at(right) != Some(']' as u16) { return None }
    let (start, end) = js_formal_pattern(file, site, name)?;
    if end != right || file.at(start) != Some('[' as u16)
        || js_skip_space(&file.units, start + 1, true) != site.at { return None }
    let ty = re!(r"^\s*:\s*(?:readonly\s+)?([A-Z][\w$]*)\s*\[\s*\]\s*(?=[,)=])")
        .captures(file.slice(end + 1, end + 250))?.text(1)?.to_string();
    Some(JsBindingReading { raw: ty.clone(), ty, line: file.line_of(site.at) })
}

/// Whether the call reads a distinct formal that hides a same-named outer class declaration.
/// @param name: receiver; @param r: call reference; @param ctx: resolution context.
pub(super) fn js_formal_shadows_class(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(file) = js_scope_file(&r.file_path, ctx) else { return false };
    let Some(&line) = file.line_starts.get((r.line as usize).saturating_sub(1)) else { return false };
    let Some((sites, i)) = js_binding_at(name, &file, line + r.column as usize) else { return false };
    let inner = &sites[i];
    matches!(inner.kind, SiteKind::Parameter | SiteKind::Other) && sites.iter().any(|s| s.kind == SiteKind::Function
        && s.from <= inner.at as i64 && s.to >= inner.at && file.slice(s.at, s.at + 5) == "class"
        && js_class_is_declaration(&file, s.at))
}

/// Writes that can replace this exact parameter or its named member, cached for the body.
/// @param file: scope file; @param name: receiver; @param method: requested member; @param site: declaration.
fn js_default_writes(file: &JsScopeFile, name: &str, method: &str, site: &Site) -> Rc<Vec<usize>> {
    let key = (site.at, method.to_string());
    if let Some(writes) = file.default_writes.borrow().get(&key) { return Rc::clone(writes) }
    let start = site.from.max(0) as usize;
    let body = file.slice(start, site.to);
    // @param b: byte offset relative to the body.
    let offset = |b| file.unit(file.byte(start) + b);
    let mut writes: Vec<_> = js_name_reassigned_at(body, name).into_iter().map(offset).collect();
    let ident = named_re!(name, format!(r"(?<![\w$.]){NAME}(?![\w$])"));
    static ASSIGN_OP: LazyLock<Re> = LazyLock::new(|| Re::new(&format!("^{JS_ASSIGN_OP}"), ""));
    for m in ident.captures_iter(body) {
        let Some(id) = m.get(0) else { continue };
        let id_at = offset(id.start());
        let sep = js_skip_space(&file.units, offset(id.end()), true);
        let end = match file.at(sep) {
            Some(46) => {
                let at = js_skip_space(&file.units, sep + 1, true);
                let Some(end) = js_name_end(&file.units, at) else { continue };
                if file.slice(at, end) != method { continue }
                end
            }
            Some(91) => {
                let Some(end) = js_matching_bracket(&file.units, sep) else { continue };
                let original = file.slice_original(sep + 1, end);
                if let Some(key) = re!(r#"^\s*(?:'([A-Za-z_$][\w$]*)'|"([A-Za-z_$][\w$]*)")\s*$"#).captures(&original) {
                    if key.text(1).or_else(|| key.text(2)) != Some(method) { continue }
                }
                end + 1
            }
            _ => continue,
        };
        let next = js_skip_space(&file.units, end, true);
        let prefix_write = re!(r"(?:\bdelete|\+\+|--)\s*$").is_match(&body[..id.start()]);
        if prefix_write || ASSIGN_OP.is_match(file.slice(next, next + 5)) {
            writes.push(id_at);
        }
    }
    writes.retain(|&at| js_binding_at(name, file, at)
        .is_some_and(|(sites, i)| sites[i].at == site.at && sites[i].decl == site.decl));
    let writes = Rc::new(writes);
    file.default_writes.borrow_mut().insert(key, Rc::clone(&writes));
    writes
}

/// A lexically later write can still precede a read if either executes in a nested scope or loop.
/// @param file: scope file; @param site: binding; @param name: receiver; @param method: member; @param call: read offset.
fn js_default_may_have_changed(file: &JsScopeFile, site: &Site, name: &str, method: &str, call: usize) -> bool {
    // @param at: UTF-16 offset inside the calling file.
    let direct = |at| file.scopes[file.scope_at(at)].start == site.from;
    let writes = js_default_writes(file, name, method, site);
    if writes.is_empty() { return false }
    let body = file.slice(site.from.max(0) as usize, site.to);
    let non_linear = re!(r"\b(?:for|while|do)\b|=>").is_match(body);
    writes.iter().any(|&at| at <= call || !direct(at) || !direct(call) || non_linear)
}

/// The enclosing lexical depth of the same unmodified default candidate. @param name: receiver; @param method: member.
/// @param path: calling file; @param holder: holder offset; @param call: reference offset in UTF-16; @param ctx: resolution context.
pub(super) fn js_destructured_holder_scope(name: &str, method: &str, path: &str, holder: usize, call: usize, ctx: &Ctx) -> Option<i64> {
    let file = js_scope_file(path, ctx)?;
    let (sites, idx) = js_binding_at(name, &file, call)?;
    let site = &sites[idx];
    (site.at == holder && js_parameter_object_default(&file, site, name)
        && !js_default_may_have_changed(&file, site, name, method, call)).then_some(site.from)
}

/// Every binding of `name` in the file, read once per file and name.
/// @param name: binding name; @param file: scope file.
fn js_binding_sites(name: &str, file: &JsScopeFile) -> Rc<Vec<Site>> {
    if let Some(known) = file.bindings.borrow().get(name) {
        return Rc::clone(known);
    }
    let mut sites: Vec<Site> = Vec::new();
    let push_decl = |sites: &mut Vec<Site>, from: i64, to: usize, at: usize, kind: SiteKind, decl: Option<usize>| {
        sites.push(Site { from, to, at, kind, decl, reading: RefCell::new(None) });
    };
    let push = |sites: &mut Vec<Site>, from: i64, to: usize, at: usize, kind: SiteKind| push_decl(sites, from, to, at, kind, None);
    let block_of = |at: usize| {
        let scope = &file.scopes[file.scope_at(at)];
        (scope.start, scope.end)
    };
    let patterns = local_binding_patterns(name, true);
    let in_for_head = |at: usize| re!(r"\bfor\s*(?:await\s*)?\(\s*$").is_match(file.slice(at.saturating_sub(16), at));
    let open_paren_before = |at: usize| file.units[..at].iter().rposition(|&c| c == b'(' as u16).map_or(-1, |p| p as i64);
    let mut resume = 0usize;
    let mut matched: HashSet<usize> = HashSet::new();
    for &at in &file.var_decls {
        if at < resume {
            continue;
        }
        let Some(m) = patterns.decl.captures_at(&file.code, file.byte(at)) else { continue };
        let whole = m.text(0).unwrap_or("");
        resume = at + JsScopeFile::len16(whole);
        matched.insert(at);
        if in_for_head(at) {
            // A `for` head's binding holds in the head and the statement after it.
            push(&mut sites, open_paren_before(at), js_for_statement_end(&file.units, at), at, SiteKind::Other);
            continue;
        }
        // `const x = require('./x')` binds an import, which the file's imports answer for.
        let whole_start = match m.get(0) {
            Some(w) => w.start(),
            None => 0,
        };
        let value_at = m.get(1).map(|g| at + JsScopeFile::len16(&whole[..g.start() - whole_start]));
        let bound = match value_at {
            Some(v) => js_import_binding_value(&file.slice_original(v, v + 240), false),
            None => false,
        };
        let plain = !re!(r"^(?:const|let|var)\s+[{\[]").is_match(whole) && !bound;
        let (from, to) = block_of(at);
        push(&mut sites, from, to, at, if plain { SiteKind::Declaration } else { SiteKind::Other });
    }
    // What the pattern reads only from the keyword, the name as the first declarator or in a
    // destructuring with no default, misses: a later declarator (`let n = 0, ob = make()`) and a
    // destructured name beside a default (`const { ob = make() } = o`). Each is written at its
    // own offset (upstream 46450bc3, their #3293).
    for d in js_declared_names(file).get(name).map(Vec::as_slice).unwrap_or_default() {
        if matched.contains(&d.decl) {
            continue;
        }
        if in_for_head(d.decl) {
            push_decl(&mut sites, open_paren_before(d.decl), js_for_statement_end(&file.units, d.decl), d.at, SiteKind::Other, Some(d.decl));
            continue;
        }
        let bound = match d.value {
            Some(v) => js_import_binding_value(&file.slice_original(v, v + 240), false),
            None => false,
        };
        let plain = d.plain && !bound;
        let (from, to) = block_of(d.decl);
        push_decl(&mut sites, from, to, d.at, if plain { SiteKind::Declaration } else { SiteKind::Other }, Some(d.decl));
    }
    for &at in &file.fn_decls {
        if patterns.fn_.captures_at(&file.code, file.byte(at)).is_some() {
            let (from, to) = block_of(at);
            push(&mut sites, from, to, at, SiteKind::Function);
        }
    }
    let param_name = named_re!(name, format!(r"(?:^\(|,){JS_GAP}(?:(?:public|private|protected|readonly|override){JS_SEP}{JS_GAP})*(?:\.\.\.{JS_GAP})?({NAME})(?![\w$])"));
    let name_len = JsScopeFile::len16(name);
    let mut tried: Option<usize> = None;
    let mut search = 0usize;
    while let Some(rel) = file.code.get(search..).and_then(|s| s.find(name)) {
        let byte_at = search + rel;
        search = byte_at + 1;
        while search < file.code.len() && !file.code.is_char_boundary(search) {
            search += 1;
        }
        let at = file.unit(byte_at);
        // A whole name, and no member's (`el.root`), though a rest parameter's (`...root`) is one.
        if (at > 0 && is_word_unit(file.units[at - 1]))
            || file.at(at + name_len).is_some_and(is_word_unit)
            || (at > 0 && file.units[at - 1] == b'.' as u16 && file.slice(at.saturating_sub(3), at) != "...")
        {
            continue;
        }
        let open = enclosing_open_paren(&file.units, at);
        // A control-flow head, `if (root) {`, binds nothing.
        if open.is_some_and(|o| control_head_before(file, o)) {
            continue;
        }
        let Some(open) = open else {
            // A destructured parameter: `({ root }) => …`, `function f([root]) {`.
            if let Some((from, to)) = destructured_parameter_body(file, at) {
                push(&mut sites, from, to, at, SiteKind::Other);
            }
            continue;
        };
        if tried == Some(open) {
            continue;
        }
        tried = Some(open);
        let Some(m) = patterns.param.captures_at(&file.code, file.byte(open)) else { continue };
        let whole = m.text(0).unwrap_or("");
        let end = open + JsScopeFile::len16(whole);
        let own_at = param_name.captures(whole).and_then(|own| {
            let g = own.get(0)?;
            Some(open + JsScopeFile::len16(&whole[..g.end()]) - name_len)
        });
        let (from, to) = if end > 0 && file.units[end - 1] == b'{' as u16 {
            (end as i64 - 1, js_block_end(&file.units, end))
        } else {
            (end as i64, js_body_end(&file.units, end))
        };
        push(&mut sites, from, to, own_at.unwrap_or(at), SiteKind::Parameter);
    }
    // `name =>`: the name ends where the whitespace before the arrow starts.
    let name_units: Vec<u16> = name.encode_utf16().collect();
    for &arrow in &file.arrows {
        let mut end = arrow;
        while end > 0 && is_space_unit(file.units[end - 1]) {
            end -= 1;
        }
        let Some(start) = end.checked_sub(name_len) else { continue };
        let head_char = |c: u16| is_word_unit(c) || c == b'.' as u16;
        if file.units[start..].starts_with(&name_units) && (start == 0 || !head_char(file.units[start - 1])) {
            push(&mut sites, arrow as i64 + 2, js_body_end(&file.units, arrow + 2), start, SiteKind::Other);
        }
    }
    let sites = Rc::new(sites);
    file.bindings.borrow_mut().insert(name.to_string(), Rc::clone(&sites));
    sites
}

/// Index every binding declared by a `const`, `let` or `var`, preserving complete destructuring and initializer spans.
/// @param file: scope file.
fn js_declared_names(file: &JsScopeFile) -> Rc<HashMap<String, Vec<JsDeclaredName>>> {
    if let Some(known) = file.declared.borrow().as_ref() {
        return Rc::clone(known);
    }
    let code = &file.units;
    let at = |i: usize| code.get(i).copied();
    let is = |i: usize, c: char| at(i) == Some(c as u16);
    // `=` that is neither `==` nor `=>`.
    let assigns = |i: usize| is(i, '=') && !(is(i + 1, '=') || is(i + 1, '>'));
    let mut declared: HashMap<String, Vec<JsDeclaredName>> = HashMap::new();
    for &decl in &file.var_decls {
        let mut i = decl;
        while at(i).is_some_and(|c| (b'a' as u16..=b'z' as u16).contains(&c)) {
            i += 1;
        }
        // Each declarator reads at least its name and the comma after it.
        loop {
            i = js_skip_space(code, i, true);
            let mut found: Vec<(String, usize)> = Vec::new();
            let mut plain = false;
            let mut pattern = None;
            if is(i, '{') || is(i, '[') {
                let Some(close) = js_matching_bracket(code, i) else { break };
                if !js_pattern_names(code, i, close, &mut found, 0) {
                    break;
                }
                pattern = Some((i, close + 1));
                i = close + 1;
            } else {
                let Some(end) = js_name_end(code, i) else { break };
                found.push((String::from_utf16_lossy(&code[i..end]), i));
                plain = true;
                i = end;
            }
            // What follows a declarator's name or pattern on its line: its type, its value, a comma
            // before the next one, or the end of the declaration.
            i = js_skip_space(code, i, false);
            if is(i, '!') && is(js_skip_space(code, i + 1, false), ':') {
                i = js_skip_space(code, i + 1, false);
            }
            if is(i, '\n') || is(i, '\r') {
                // The next line carries the declaration on only with a comma or a value.
                let next = js_skip_space(code, i, true);
                if is(next, ',') || assigns(next) {
                    i = next;
                }
            }
            if is(i, ':') {
                let Some(end) = js_type_end(code, i + 1) else { break };
                i = end;
            }
            let mut value = None;
            if assigns(i) {
                value = Some(i + 1);
                match js_declarator_value_end(file, i + 1) {
                    Some(end) => i = end,
                    None => {
                        for (name, name_at) in found {
                            declared.entry(name).or_default().push(JsDeclaredName { at: name_at, decl, plain, pattern, value });
                        }
                        break;
                    }
                }
            } else {
                let ends = i >= code.len() || [',', ';', ')', '\r', '\n', '}'].iter().any(|&c| is(i, c));
                let of_in = ((is(i, 'o') && is(i + 1, 'f')) || (is(i, 'i') && is(i + 1, 'n'))) && !at(i + 2).is_some_and(is_word_unit);
                if !ends && !of_in {
                    break;
                }
            }
            for (name, name_at) in found {
                declared.entry(name).or_default().push(JsDeclaredName { at: name_at, decl, plain, pattern, value });
            }
            if !is(i, ',') {
                break;
            }
            i += 1;
        }
    }
    let declared = Rc::new(declared);
    *file.declared.borrow_mut() = Some(Rc::clone(&declared));
    declared
}

/// Where the name (`[A-Za-z_$][\w$]*`) that starts at `i` ends, if one does.
fn js_name_end(code: &[u16], i: usize) -> Option<usize> {
    let first = *code.get(i)?;
    if !(first < 128 && ((first as u8).is_ascii_alphabetic() || first == b'_' as u16 || first == b'$' as u16)) {
        return None;
    }
    let mut end = i + 1;
    while code.get(end).is_some_and(|&c| is_word_unit(c)) {
        end += 1;
    }
    Some(end)
}

/// The first offset at or after `i` that holds no whitespace (no line break either, when `lines`
/// is false).
fn js_skip_space(code: &[u16], mut i: usize, lines: bool) -> usize {
    while let Some(&c) = code.get(i) {
        if c == b' ' as u16 || c == b'\t' as u16 || (lines && (c == b'\n' as u16 || c == b'\r' as u16)) {
            i += 1;
        } else {
            break;
        }
    }
    i
}

/// Where the `(`, `[` or `{` at `open` closes, counting all three kinds.
fn js_matching_bracket(code: &[u16], open: usize) -> Option<usize> {
    let mut depth = 0i64;
    for (i, &c) in code.iter().enumerate().skip(open) {
        if c == b'(' as u16 || c == b'[' as u16 || c == b'{' as u16 {
            depth += 1;
        } else if c == b')' as u16 || c == b']' as u16 || c == b'}' as u16 {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }
    None
}

/// The names a destructuring pattern `code[open..close]` binds, into `out`: shorthand and renamed
/// properties, elements, rest names and nested patterns, past each default
/// (`{ ob = make(), b: [c] }` binds `ob` and `c`). False when the pattern holds something it
/// doesn't read.
fn js_pattern_names(code: &[u16], open: usize, close: usize, out: &mut Vec<(String, usize)>, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    let is = |i: usize, c: char| code.get(i) == Some(&(c as u16));
    let object = is(open, '{');
    let mut i = open + 1;
    loop {
        i = js_skip_space(code, i, true);
        while is(i, ',') {
            i = js_skip_space(code, i + 1, true);
        }
        if i >= close {
            return true;
        }
        if is(i, '.') && is(i + 1, '.') && is(i + 2, '.') {
            i = js_skip_space(code, i + 3, true);
        }
        if object {
            // The property's key: a name, a quoted or computed key, or a number.
            let key_at = i;
            let mut key: Option<(usize, usize)> = None;
            if is(i, '[') {
                match js_matching_bracket(code, i) {
                    Some(end) if end <= close => i = end + 1,
                    _ => return false,
                }
            } else if is(i, '"') || is(i, '\'') {
                let quote = code[i];
                match code[i + 1..].iter().position(|&c| c == quote).map(|p| p + i + 1) {
                    Some(end) if end <= close => i = end + 1,
                    _ => return false,
                }
            } else {
                let mut end = i;
                while code.get(end).is_some_and(|&c| is_word_unit(c)) {
                    end += 1;
                }
                if end == i {
                    return false;
                }
                key = Some((i, end));
                i = end;
            }
            i = js_skip_space(code, i, true);
            if is(i, ':') {
                i = js_skip_space(code, i + 1, true);
            } else {
                // Shorthand: the key is the name it binds.
                let Some((from, to)) = key else { return false };
                if js_name_end(code, from).is_none() {
                    return false;
                }
                out.push((String::from_utf16_lossy(&code[from..to]), key_at));
                match js_pattern_default_end(code, i, close) {
                    Some(next) => i = next,
                    None => return false,
                }
                continue;
            }
        }
        // The binding target: a name or a nested pattern.
        if is(i, '{') || is(i, '[') {
            match js_matching_bracket(code, i) {
                Some(end) if end <= close && js_pattern_names(code, i, end, out, depth + 1) => i = end + 1,
                _ => return false,
            }
        } else {
            let Some(end) = js_name_end(code, i) else { return false };
            out.push((String::from_utf16_lossy(&code[i..end]), i));
            i = end;
        }
        match js_pattern_default_end(code, i, close) {
            Some(next) => i = next,
            None => return false,
        }
    }
}

/// Past an element's default (`= make()`) at `i` in a destructuring pattern that closes at
/// `close`: the offset of the comma or the close that follows the element, or None when something
/// else does.
fn js_pattern_default_end(code: &[u16], i: usize, close: usize) -> Option<usize> {
    let is = |i: usize, c: char| code.get(i) == Some(&(c as u16));
    let mut i = js_skip_space(code, i, true);
    if is(i, '=') && !(is(i + 1, '=') || is(i + 1, '>')) {
        let mut depth = 0i64;
        i += 1;
        while i < close {
            let c = code[i];
            if c == b'(' as u16 || c == b'[' as u16 || c == b'{' as u16 {
                depth += 1;
            } else if c == b')' as u16 || c == b']' as u16 || c == b'}' as u16 {
                depth -= 1;
            } else if c == b',' as u16 && depth == 0 {
                break;
            }
            i += 1;
        }
    }
    (i >= close || is(i, ',')).then_some(i)
}

/// Past a declarator's type annotation that starts at `i` (after its `:`): the `=` before its value, or the comma, semicolon or line break that ends it, with brackets, angle brackets and a function type's `=>` read as part of the type. A line starting with `|`, `&` or `=` carries it on. None when it doesn't end.
/// @param code: the file's text without comments and strings; @param i: where the annotation starts.
fn js_type_end(code: &[u16], mut i: usize) -> Option<usize> {
    let mut depth = 0i64;
    while i < code.len() {
        let c = code[i];
        if c == b'=' as u16 && code.get(i + 1) == Some(&(b'>' as u16)) {
            i += 1;
        } else if c == b'=' as u16 && depth == 0 {
            return Some(i);
        } else if b"([{<".iter().any(|&o| c == o as u16) {
            depth += 1;
        } else if b")]}>".iter().any(|&o| c == o as u16) {
            depth -= 1;
            if depth < 0 {
                return Some(i);
            }
        } else if depth == 0 && (c == b',' as u16 || c == b';' as u16) {
            return Some(i);
        } else if depth == 0 && c == b'\n' as u16 {
            let next = js_skip_space(code, i, true);
            if !code.get(next).is_some_and(|&n| n == b'|' as u16 || n == b'&' as u16 || n == b'=' as u16) {
                return Some(i);
            }
            i = next - 1;
        }
        i += 1;
    }
    None
}

/// Where the `=` value of a declarator that starts at `i` ends: at the comma before the next
/// declarator, the semicolon, the bracket closing around the declaration (a `for` head's `)`, a
/// block's `}`), or the line break that ends the statement where no semicolon does (as
/// js_body_end reads it). A `{` is skipped to its scope's end, type arguments before a call's `(`
/// are read past. None when the value can't be read: an element (`<p>Hi, ob</p>`) or an unclosed
/// brace.
fn js_declarator_value_end(file: &JsScopeFile, mut i: usize) -> Option<usize> {
    let code = &file.units;
    let mut depth = 0i64;
    while i < code.len() {
        let c = code[i];
        if c == b'{' as u16 {
            i = js_scope_end(file, i)?;
        } else if c == b'(' as u16 || c == b'[' as u16 {
            depth += 1;
        } else if c == b')' as u16 || c == b']' as u16 || c == b'}' as u16 {
            if depth == 0 {
                return Some(i);
            }
            depth -= 1;
        } else if depth == 0 && (c == b',' as u16 || c == b';' as u16) {
            return Some(i);
        } else if depth == 0 && c == b'<' as u16 {
            let before = js_prev_non_space(code, i)?;
            if !operand_end(code[before]) {
                return None;
            }
            // Type arguments on one line before a call's or `new`'s `(`: `<string, number>`, one
            // level of nesting.
            let typed = re!(r#"<(?:[\w$. \t,|&\[\]'"?]|<[\w$. \t,|&\[\]'"?]{0,200}>){0,200}>(?=[ \t]*\()"#, "y");
            if let Some(m) = typed.captures_at(&file.code, file.byte(i)) {
                i += JsScopeFile::len16(m.text(0).unwrap_or("")) - 1;
            }
        } else if depth == 0 && c == b'\n' as u16 {
            let before = js_prev_non_space(code, i);
            let after = js_skip_space(code, i, true);
            if before.is_some_and(|b| operand_end(code[b])) && (after == code.len() || operand_start(code[after])) {
                return Some(i);
            }
            i = after - 1;
        }
        i += 1;
    }
    Some(code.len())
}

/// The offset of the last unit before `at` that is no whitespace.
fn js_prev_non_space(code: &[u16], at: usize) -> Option<usize> {
    (0..at).rev().find(|&i| !is_space_unit(code[i]))
}

/// Where the scope the `{` at `open` starts ends, or None when it doesn't close.
fn js_scope_end(file: &JsScopeFile, open: usize) -> Option<usize> {
    let scopes = &file.scopes[1..];
    let k = scopes.partition_point(|s| s.start < open as i64);
    scopes.get(k).filter(|s| s.start == open as i64 && s.end < file.units.len()).map(|s| s.end)
}

/// The binding of `name` in scope at `offset`: the one whose scope holds it innermost, and of two
/// in one scope the declaration nearest before it.
fn js_binding_at(name: &str, file: &JsScopeFile, offset: usize) -> Option<(Rc<Vec<Site>>, usize)> {
    let sites = js_binding_sites(name, file);
    let mut best: Option<usize> = None;
    for (i, site) in sites.iter().enumerate() {
        if site.from > offset as i64 || site.to < offset {
            continue;
        }
        let better = match best {
            None => true,
            Some(b) => {
                let b = &sites[b];
                site.from > b.from
                    || (site.from == b.from
                        && if site.at <= offset { b.at > offset || site.at > b.at } else { b.at > offset && site.at < b.at })
            }
        };
        if better {
            best = Some(i);
        }
    }
    best.map(|i| (sites, i))
}

/// The type or whole value known for a binding in scope. @param name: binding name; @param site: chosen binding; @param file: scope file.
fn js_binding_reading(name: &str, site: &Site, file: &JsScopeFile) -> Option<JsBindingReading> {
    if let Some(known) = site.reading.borrow().as_ref() {
        return known.clone();
    }
    let reading = match site.kind {
        SiteKind::Parameter => js_parameter_reading(name, site, file).or_else(|| js_array_formal_reading(name, site, file)),
        SiteKind::Other => js_array_formal_reading(name, site, file),
        SiteKind::Declaration => js_declaration_reading(name, site, file),
        _ => None,
    };
    *site.reading.borrow_mut() = Some(reading.clone());
    reading
}

/// The type a parameter is written with (`root: Root`, `svc?: Store`).
/// @param name: the parameter. @param site: where it is bound. @param file: the scope file.
fn js_parameter_reading(name: &str, site: &Site, file: &JsScopeFile) -> Option<JsBindingReading> {
    let typed = named_re!(name, format!(r"{NAME}(?![\w$])\s*\??\s*:\s*{TS_ANNOTATED_TYPE}"), "y");
    let raw = typed.captures_at(&file.code, file.byte(site.at))?.text(1)?.to_string();
    let ty = normalize_inferred_type_name(&raw)?;
    Some(JsBindingReading { ty, raw, line: file.line_of(site.at) })
}

/// What a `const`/`let`/`var` says its value is: the type it is written with, or the class its whole value makes with `new`, unless a parameter or variable names it.
/// @param name: the variable. @param site: where it is bound. @param file: the scope file.
fn js_declaration_reading(name: &str, site: &Site, file: &JsScopeFile) -> Option<JsBindingReading> {
    // At the keyword, or at a later declarator's own name (js_declared_names).
    let head = named_re!(name, format!(r"(?:(?:const|let|var)\s+)?{NAME}(?![\w$])\s*(?:!?\s*:\s*{TS_ANNOTATED_TYPE})?"), "y");
    let m = head.captures_at(&file.code, file.byte(site.at))?;
    let value_at = site.at + JsScopeFile::len16(m.text(0).unwrap_or(""));
    let rest = file.slice(value_at, value_at + 400);
    // An object literal is its own members', whatever type it is written with.
    if re!(r"^[^=;]*=(?![=>])\s*\{").is_match(rest) {
        return None;
    }
    let line = file.line_of(site.at);
    if let Some(annotated) = m.text(1) {
        let ty = normalize_inferred_type_name(annotated)?;
        return Some(JsBindingReading { ty, raw: annotated.to_string(), line });
    }
    let made = re!(r"^\s*=\s*new\s+([A-Za-z_$][\w$]*(?:\s*\.\s*[A-Za-z_$][\w$]*)*)\s*(?:<[^;(){}]*>\s*)?\(").captures(rest)?;
    let class_name: String = made.text(1).unwrap_or("").chars().filter(|c| !c.is_whitespace()).collect();
    if let Some((sites, i)) = js_binding_at(class_name.split('.').next().unwrap_or(""), file, value_at) {
        if sites[i].kind != SiteKind::Function {
            return None;
        }
    }
    // The `new` is the whole value: no member, index, call or operator follows it.
    let mut close = value_at + JsScopeFile::len16(made.text(0).unwrap_or(""));
    let mut depth = 1;
    let limit = close + 5000;
    while close < file.units.len() && close < limit && depth > 0 {
        if file.units[close] == b'(' as u16 {
            depth += 1;
        } else if file.units[close] == b')' as u16 {
            depth -= 1;
        }
        close += 1;
    }
    if depth > 0 || !re!(r"^[ \t]*(?:[;,)}]|\r?\n(?![ \t]*(?:[.(\[?:]|\?\?|\|\||&&|as\b))|$)").is_match(file.slice(close, close + 200)) {
        return None;
    }
    let ty = normalize_inferred_type_name(&class_name)?;
    Some(JsBindingReading { ty, raw: class_name, line })
}

/// Per context and file: how many functions and methods hold each line, and the names the file's
/// module scope gives a variable or constant node.
#[derive(Default)]
struct JsModuleValues(RefCell<IndexMap<String, Rc<ModuleValues>>>);

/// How many functions and methods hold each line of a file, and its module scope's names.
type ModuleValues = (Vec<i32>, HashSet<String>);

/// Whether a receiver binding may lie outside the calling function.
/// @param name: receiver name. @param r: reference. @param ctx: context.
fn js_may_bind_outside(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let memo = ctx.memo::<JsModuleValues>();
    let cached = memo.0.borrow().get(&r.file_path).cloned();
    let scope = match cached {
        Some(s) => s,
        None => {
            let nodes = ctx.get_nodes_in_file(&r.file_path);
            let functions: Vec<&Node> = nodes.iter().map(|n| n.as_ref()).filter(|n| n.kind == NodeKind::Function || n.kind == NodeKind::Method).collect();
            let last = functions.iter().map(|n| n.end_line as usize).max().unwrap_or(0);
            let mut depth = vec![0i32; last + 2];
            for n in &functions {
                depth[n.start_line as usize] += 1;
                depth[n.end_line as usize + 1] -= 1;
            }
            for line in 1..depth.len() {
                depth[line] += depth[line - 1];
            }
            let names: HashSet<String> = nodes
                .iter()
                .filter(|n| {
                    matches!(n.kind, NodeKind::Variable | NodeKind::Constant | NodeKind::Class)
                        && (n.qualified_name == n.name || n.qualified_name.ends_with(&format!("::{}", n.name)))
                })
                .map(|n| n.name.clone())
                .collect();
            let scope = Rc::new((depth, names));
            let mut files = memo.0.borrow_mut();
            if files.len() >= 64 {
                files.shift_remove_index(0);
            }
            files.insert(r.file_path.clone(), Rc::clone(&scope));
            scope
        }
    };
    let around = scope.0.get(r.line as usize).copied().unwrap_or(0);
    around > 1 || (around == 1 && scope.1.contains(name))
}

/// A JS/TS receiver read by its binding in scope at the call (#2589).
/// @param receiver: receiver name. @param r: reference. @param ctx: context.
pub fn js_receiver_binding_reading(receiver: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<JsBindingReading> {
    if !js_may_bind_outside(receiver, r, ctx) {
        return None;
    }
    let file = js_scope_file(&r.file_path, ctx)?;
    let line_start = file.line_starts.get((r.line as usize).wrapping_sub(1)).copied().unwrap_or(file.units.len());
    let (sites, i) = js_binding_at(receiver, &file, line_start + r.column as usize)?;
    if let Some(reading) = js_binding_reading(receiver, &sites[i], &file) {
        return Some(reading);
    }
    js_class_binding_reading(receiver, &file, &sites, i)
}

/// What comes right before a declarator's name: the keyword, or the comma after the one before it.
static JS_DECLARATOR_HEAD: LazyLock<String> = LazyLock::new(|| format!(r"(?:\b(?:const|let|var){JS_SEP}{JS_GAP}|,{JS_GAP})"));

/// A type annotation between a binding and its `=`, if it has one.
static JS_ANNOTATION: LazyLock<String> = LazyLock::new(|| {
    format!(r"(?::(?:/\*[\s\S]*?\*/|//[^\n\r\u2028\u2029]*(?:\n|\r\n?|\u2028|\u2029|$)|[^=;{{}}]|\{{[^{{}}]*\}})*{JS_GAP})?")
});

/// A destructuring pattern that binds the name, up to its last closing bracket.
static JS_DESTRUCTURED: LazyLock<String> = LazyLock::new(|| {
    format!(r"(?:\{{(?![^{{}}]*\b(?:const|let|var|function|return)\b)[^}}]*?|\[[^\]]*?)\b({NAME})(?![\w$])(?:[^{{]*?\}}|[^\[]*?\]){{1,3}}")
});

/// `for (` up to what the loop binds.
static JS_FOR_HEAD: LazyLock<String> = LazyLock::new(|| format!(r"\bfor{JS_GAP}(?:await(?![\w$]){JS_GAP})?\({JS_GAP}"));

/// A destructuring pattern that binds the name and is given a value.
static JS_DESTRUCTURED_VALUE: LazyLock<NamedRe> =
    LazyLock::new(|| NamedRe::new(&format!(r"{}{JS_GAP}{}=(?![=>])", *JS_DESTRUCTURED, *JS_ANNOTATION), ""));

/// A parameter or later declarator that binds the name and is given a value.
static JS_PARAMETER_DEFAULT: LazyLock<NamedRe> =
    LazyLock::new(|| NamedRe::new(&format!(r"(?:\(|,)({NAME})(?![\w$]){JS_GAP}{}=(?![=>])", *JS_ANNOTATION), ""));

/// A static member of the name in a class body.
static JS_STATIC_MEMBER: LazyLock<NamedRe> = LazyLock::new(|| {
    let source = format!(r"(?<![\w$.])static(?![\w$]){JS_GAP}(?:async(?![\w$]){JS_GAP}|get(?![\w$]){JS_GAP}|set(?![\w$]){JS_GAP}|\*{JS_GAP})?{NAME}(?![\w$]){JS_GAP}(?:\(|=|;)");
    NamedRe::new(&source, "")
});

/// Reading for a receiver bound whole-value to a class expression: its own name is the type.
/// @param receiver: receiver name; @param file: scope file; @param sites: binding sites; @param current: site in scope.
fn js_class_binding_reading(receiver: &str, file: &JsScopeFile, sites: &[Site], current: usize) -> Option<JsBindingReading> {
    let patterns = [
        named_re!(receiver, format!(r"(?<![\w$.])({NAME})(?![\w$]){JS_GAP}=(?![=>])")),
        JS_PARAMETER_DEFAULT.with(receiver),
        JS_DESTRUCTURED_VALUE.with(receiver),
    ];
    for (kind, pattern) in patterns.iter().enumerate() {
        for m in pattern.captures_iter(&file.code) {
            let (Some(name), Some(whole)) = (m.get(1), m.get(0)) else { continue };
            let name_at = file.unit(name.start());
            let tied = name_at == sites[current].at
                || js_binding_at(receiver, file, name_at).is_some_and(|(_, j)| j == current);
            if !tied || (kind == 1 && sites[current].at != name_at) {
                continue;
            }
            let segment = js_value_segment(file, file.unit(whole.end()));
            let effective = if kind == 2 {
                match js_destructured_element(whole.as_str(), name.start() - whole.start(), receiver, &segment) {
                    Some(Some(element)) => element,
                    _ => continue,
                }
            } else {
                segment
            };
            if re!(r"^class\b").is_match(effective.trim_start()) {
                return Some(JsBindingReading {
                    ty: receiver.to_string(),
                    raw: receiver.to_string(),
                    line: file.line_of(name_at),
                });
            }
        }
    }
    None
}

/// A receiver bound to a required module called on the spot: specifier (empty for a concatenated or computed specifier, which abstains), member called (empty for tagged, bracketed, or `new`), and whole-value stability.
#[derive(Clone)]
pub struct CalledRequire {
    pub specifier: String,
    pub member: Option<String>,
    pub whole: bool,
}

/// Unit offset in the file of a byte offset in the declaration window starting at line `first`.
/// @param file: scope file; @param first: first window line; @param window: window text; @param byte: byte offset.
fn js_window_unit(file: &JsScopeFile, first: usize, window: &str, byte: usize) -> usize {
    let line = first + window[..byte].matches('\n').count();
    let col = window[..byte].rsplit('\n').next().map_or(0, |t| t.encode_utf16().count());
    file.line_starts.get(line).copied().unwrap_or(file.units.len()) + col
}

/// Every write of `name` in the file besides a declaration, with the binding it reaches, read once per file and name.
/// @param file: scope file; @param name: binding name.
fn js_name_writes(file: &JsScopeFile, name: &str) -> Rc<Vec<NameWrite>> {
    if let Some(known) = file.writes.borrow().get(name) {
        return Rc::clone(known);
    }
    let writes: Vec<NameWrite> = js_name_reassigned_at(&file.code, name)
        .into_iter()
        .map(|byte| file.unit(byte))
        .map(|at| NameWrite { at, site: js_binding_at(name, file, at).map(|(_, i)| i) })
        .collect();
    let writes = Rc::new(writes);
    file.writes.borrow_mut().insert(name.to_string(), Rc::clone(&writes));
    writes
}

/// Whether the binding at `site` is assigned besides its declaration initializer, making a called-require type stale.
/// @param file: scope file; @param receiver: receiver name; @param site: binding site; @param decl_name_at: declared name unit offset.
fn js_receiver_reassigned(file: &JsScopeFile, receiver: &str, site: &Site, decl_name_at: usize) -> bool {
    let sites = js_binding_sites(receiver, file);
    js_name_writes(file, receiver).iter().any(|write| {
        write.at != decl_name_at
            && write.site.is_some_and(|i| sites[i].at == site.at && sites[i].decl == site.decl)
    })
}

/// Whether a called require ending at `close` is the whole value: terminator, `satisfies`, or ASI before a non-continuing token (a template literal continues it; `as` retypes it, so not whole).
/// @param file: scope file; @param close: unit offset after the call; @param open_parens: parentheses before `require`.
fn js_called_require_whole(file: &JsScopeFile, close: usize, open_parens: usize) -> bool {
    let mut text = file.slice(close, close + 5000);
    let mut parens = open_parens;
    loop {
        let trimmed = text.trim_start_matches(is_js_space);
        let saw_newline = text[..text.len() - trimmed.len()].contains('\n');
        if parens > 0 && trimmed.starts_with(')') {
            parens -= 1;
            text = &trimmed[1..];
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with([';', ',', ')', ']', '}']) {
            return parens == 0;
        }
        let word: String = trimmed.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '$').collect();
        if trimmed.starts_with('!')
            && !trimmed.starts_with("!=")
            && !matches!(trimmed[1..].chars().next(), Some(c) if c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '('))
        {
            text = &trimmed[1..];
            continue;
        }
        if word == "as" {
            return false;
        }
        if word == "satisfies" {
            return parens == 0;
        }
        if word == "instanceof" || word == "in" || !saw_newline {
            return false;
        }
        return parens == 0
            && !trimmed.starts_with(['.', '(', '[', '?', ':', '+', '-', '*', '/', '%', '&', '|', '^', '<', '>', '=', '!', '`']);
    }
}

/// A value segment's units, copied from the source only as far as they are read.
struct SegmentUnits<'a> {
    source: &'a [u16],
    out: Vec<u16>,
}

impl SegmentUnits<'_> {
    /// The units before `to`, blanked where they were. @param to: end index.
    fn before(&mut self, to: usize) -> &mut Vec<u16> {
        if self.out.len() < to {
            self.out.extend_from_slice(&self.source[self.out.len()..to]);
        }
        &mut self.out
    }

    /// Blank one unit, keeping newlines. @param at: unit index.
    fn blank(&mut self, at: usize) {
        let out = self.before(at + 1);
        if out[at] != b'\n' as u16 {
            out[at] = b' ' as u16;
        }
    }
}

/// The value segment starting at `from`, read on the original source with string, comment, regex and template-literal text blanked but template interpolations kept as code, ending at its terminator, so a called require inside one reads and a backtick faked inside a string, comment or regex cannot end the template early.
/// @param file: scope file; @param from: start unit offset.
fn js_value_segment(file: &JsScopeFile, from: usize) -> String {
    let source = &file.original[from.min(file.original.len())..];
    let mut out = SegmentUnits { source, out: Vec::new() };
    let mut end = source.len();
    enum Frame {
        Template,
        Code { braces: i32, interp: bool },
    }
    let mut stack = vec![Frame::Code { braces: 0, interp: false }];
    let mut operand = false;
    let mut depth = 0i32;
    let mut seen = false;
    let mut i = 0usize;
    while i < source.len() {
        let c = source[i];
        let next = source.get(i + 1).copied().unwrap_or(0);
        let top = stack.len() == 1;
        match stack.last_mut() {
            Some(Frame::Template) => {
                if c == b'\\' as u16 {
                    out.blank(i);
                    if i + 1 < source.len() {
                        out.blank(i + 1);
                    }
                    i += 2;
                } else if c == b'`' as u16 {
                    stack.pop();
                    operand = true;
                    i += 1;
                } else if c == b'$' as u16 && next == b'{' as u16 {
                    stack.push(Frame::Code { braces: 0, interp: true });
                    operand = false;
                    i += 2;
                } else {
                    out.blank(i);
                    i += 1;
                }
            }
            Some(Frame::Code { braces, interp }) => {
                if top && depth == 0 && matches!(c, 59 | 44 | 41 | 93 | 125) {
                    end = i;
                    break;
                }
                if top && depth == 0 && matches!(c, 10 | 13 | 0x2028 | 0x2029) && seen {
                    let prev = out.before(i)[..i].iter().rev().find(|&&x| !matches!(x, 9 | 13 | 32 | 0x2028 | 0x2029)).copied();
                    let next_sig = source[i + 1..].iter().find(|&&x| !matches!(x, 9 | 10 | 13 | 32 | 0x2028 | 0x2029)).copied();
                    let operand_end = prev.is_some_and(|x| x < 128 && ((x as u8).is_ascii_alphanumeric() || matches!(x, 36 | 41 | 93 | 125 | 39 | 34 | 96)));
                    let operand_start = next_sig.is_none_or(|x| x < 128 && ((x as u8).is_ascii_alphanumeric() || matches!(x, 36 | 39 | 34 | 96)));
                    if operand_end && operand_start {
                        end = i;
                        break;
                    }
                }
                if top && !seen && !matches!(c, 9 | 10 | 13 | 32 | 0x2028 | 0x2029) {
                    seen = true;
                }
                if c == b'/' as u16 && next == b'/' as u16 {
                    while i < source.len() && !matches!(source[i], 10 | 13 | 0x2028 | 0x2029) {
                        out.blank(i);
                        i += 1;
                    }
                } else if c == b'/' as u16 && next == b'*' as u16 {
                    out.blank(i);
                    if i + 1 < source.len() {
                        out.blank(i + 1);
                    }
                    i += 2;
                    while i < source.len() {
                        let (a, b) = (source[i], source.get(i + 1).copied().unwrap_or(0));
                        out.blank(i);
                        i += 1;
                        if a == b'*' as u16 && b == b'/' as u16 {
                            if i < source.len() {
                                out.blank(i);
                                i += 1;
                            }
                            break;
                        }
                    }
                } else if c == b'\'' as u16 || c == b'"' as u16 {
                    i += 1;
                    while i < source.len() {
                        let a = source[i];
                        if a == b'\\' as u16 {
                            out.blank(i);
                            if i + 1 < source.len() {
                                out.blank(i + 1);
                            }
                            i += 2;
                            continue;
                        }
                        if a == c {
                            i += 1;
                            break;
                        }
                        if matches!(a, 10 | 13 | 0x2028 | 0x2029) {
                            break;
                        }
                        out.blank(i);
                        i += 1;
                    }
                    operand = true;
                } else if c == b'`' as u16 {
                    stack.push(Frame::Template);
                    i += 1;
                } else if c == b'/' as u16 && !operand {
                    i += 1;
                    let mut in_class = false;
                    while i < source.len() {
                        let a = source[i];
                        if a == b'\\' as u16 {
                            out.blank(i);
                            if i + 1 < source.len() {
                                out.blank(i + 1);
                            }
                            i += 2;
                            continue;
                        }
                        if matches!(a, 10 | 13 | 0x2028 | 0x2029) {
                            break;
                        }
                        if a == b'[' as u16 {
                            in_class = true;
                        }
                        if a == b']' as u16 {
                            in_class = false;
                        }
                        if a == b'/' as u16 && !in_class {
                            i += 1;
                            break;
                        }
                        out.blank(i);
                        i += 1;
                    }
                    operand = true;
                } else if c == b'{' as u16 {
                    *braces += 1;
                    if top {
                        depth += 1;
                    }
                    operand = false;
                    i += 1;
                } else if c == b'}' as u16 {
                    if *interp && *braces == 0 {
                        stack.pop();
                    } else {
                        *braces -= 1;
                        if top {
                            depth -= 1;
                        }
                    }
                    operand = true;
                    i += 1;
                } else if c == b'(' as u16 || c == b'[' as u16 {
                    if top {
                        depth += 1;
                    }
                    operand = false;
                    i += 1;
                } else if c == b')' as u16 || c == b']' as u16 {
                    if top {
                        depth -= 1;
                    }
                    operand = true;
                    i += 1;
                } else {
                    if c < 128 && ((c as u8).is_ascii_alphanumeric() || matches!(c as u8, b')' | b']' | b'_' | b'$')) {
                        operand = true;
                    } else if !matches!(c, 9 | 10 | 13 | 32 | 0x2028 | 0x2029) {
                        operand = false;
                    }
                    i += 1;
                }
            }
            None => break,
        }
    }
    String::from_utf16_lossy(&out.before(end)[..end])
}

/// Whether the class written at `class_at` has a static member `method`: `None` when it extends another class or its body cannot be read, so an inherited static is never ruled out.
/// @param file: scope file; @param class_at: unit offset of `class`; @param method: member name.
fn js_class_static_member(file: &JsScopeFile, class_at: usize, method: &str) -> Option<bool> {
    let open = (class_at..file.units.len()).find(|&i| file.units[i] == b'{' as u16)?;
    if re!(r"\bextends\b").is_match(file.slice(class_at, open)) {
        return None;
    }
    let body = file.slice(open, js_block_end(&file.units, open + 1));
    Some(JS_STATIC_MEMBER.with(method).is_match(body))
}

/// Whether a class receiver abstains for `method`: no static member and no static assignment of it, so an instance or prototype method never links from the class itself.
/// @param file: scope file; @param receiver: local name; @param method: called member; @param class_at: unit offset of `class`.
fn js_class_receiver_abstains(file: &JsScopeFile, receiver: &str, method: &str, class_at: usize) -> bool {
    let assigned = Re::cached(&format!(r"(?<![\w$.]){}(?![\w$]){JS_GAP}\.{JS_GAP}{}(?![\w$]){JS_GAP}=(?![=>])", escape_regex(receiver), escape_regex(method)), "");
    js_class_static_member(file, class_at, method) == Some(false) && !assigned.is_match(&file.code)
}

/// Inner text of the bracket pair opening `text`, if it starts with one.
/// @param text: segment text; @param open: opening bracket; @param close: closing bracket.
fn js_bracket_inner(text: &str, open: char, close: char) -> Option<&str> {
    let text = text.trim_start();
    if !text.starts_with(open) {
        return None;
    }
    let mut depth = 0i32;
    for (at, ch) in text.char_indices() {
        match ch {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => {
                depth -= 1;
                if depth == 0 {
                    return (ch == close).then(|| &text[open.len_utf8()..at]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether `text` is exactly one bracket pair with nothing after it.
/// @param text: segment text; @param open: opening bracket; @param close: closing bracket.
fn js_bracket_whole(text: &str, open: char, close: char) -> bool {
    let text = text.trim();
    if !text.starts_with(open) {
        return false;
    }
    let mut depth = 0i32;
    for (at, ch) in text.char_indices() {
        match ch {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => {
                depth -= 1;
                if depth == 0 {
                    return ch == close && text[at + ch.len_utf8()..].trim().is_empty();
                }
            }
            _ => {}
        }
    }
    false
}

/// Text inside balanced outer parentheses, repeatedly unwrapped.
/// @param text: value segment.
fn js_unwrap_parens(text: &str) -> &str {
    let mut text = text.trim();
    while js_bracket_whole(text, '(', ')') {
        text = text[1..text.len() - 1].trim();
    }
    text
}

/// Split `inner` on top-level commas, keeping empty hole chunks.
/// @param inner: bracket inner text.
fn js_split_top_level(inner: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (at, ch) in inner.char_indices() {
        match ch {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&inner[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(&inner[start..]);
    out
}

/// Whether an object literal segment proves a static `method` key at its top level.
/// @param object: object literal segment; @param method: called member.
fn js_object_has_method(object: &str, method: &str) -> bool {
    let Some(inner) = js_bracket_inner(object, '{', '}') else { return false };
    let pattern = named_re!(method, format!(r"^\s*(?:(?:async|get|set)\s+|\*\s*|async\s*\*\s*)?{NAME}(?![\w$])\s*(?:\(|:)"));
    js_split_top_level(inner).iter().any(|chunk| pattern.is_match(chunk))
}

/// Element `index` of an array literal segment; None for a hole, spread, or non-array.
/// @param segment: value segment; @param index: element index.
fn js_array_element(segment: &str, index: usize) -> Option<String> {
    if !js_bracket_whole(segment, '[', ']') {
        return None;
    }
    let inner = js_bracket_inner(segment, '[', ']')?;
    let elements = js_split_top_level(inner);
    if elements.iter().take(index + 1).any(|e| e.trim().is_empty() || e.trim_start().starts_with("...")) {
        return None;
    }
    elements.get(index).map(|e| e.trim().to_string())
}

/// Element bound by an array-destructured receiver: outer None for an object pattern, inner None to abstain.
/// @param whole: destructured pattern match; @param name_rel: receiver offset in match; @param receiver: receiver name; @param segment: value segment.
fn js_destructured_element(whole: &str, name_rel: usize, receiver: &str, segment: &str) -> Option<Option<String>> {
    let prefix = &whole[..name_rel];
    let compact: String = whole.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(",,") || compact.contains("[,") {
        return Some(None);
    }
    let mut stack: Vec<char> = Vec::new();
    let mut counts: Vec<usize> = vec![0; 32];
    for ch in prefix.chars() {
        match ch {
            '[' | '{' => stack.push(ch),
            ']' | '}' => {
                stack.pop();
                for count in counts.iter_mut().skip(stack.len() + 1) {
                    *count = 0;
                }
            }
            ',' if !stack.is_empty() && stack.len() < counts.len() => counts[stack.len()] += 1,
            _ => {}
        }
    }
    if stack.last() != Some(&'[') {
        return None;
    }
    if stack.len() >= counts.len() {
        return Some(None);
    }
    let indices: Vec<usize> = (1..=stack.len()).map(|depth| counts[depth]).collect();
    let rest = whole[name_rel + receiver.len()..].trim_start();
    let default = rest.strip_prefix('=').filter(|d| !d.starts_with('>')).map(|d| {
        let mut depth = 0i32;
        let mut end = d.len();
        for (at, ch) in d.char_indices() {
            match ch {
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' if depth == 0 => {
                    end = at;
                    break;
                }
                '}' | ']' | ')' => depth -= 1,
                ',' if depth == 0 => {
                    end = at;
                    break;
                }
                _ => {}
            }
        }
        d[..end].trim().to_string()
    });
    let mut current = segment.to_string();
    for (level, index) in indices.iter().enumerate() {
        let last = level + 1 == indices.len();
        if last {
            if !js_bracket_whole(&current, '[', ']') { return Some(None) };
            let Some(inner) = js_bracket_inner(&current, '[', ']') else { return Some(None) };
            let elements = js_split_top_level(inner);
            let element = elements.get(*index).map(|e| e.trim());
            if elements.iter().take(*index).any(|e| e.trim().is_empty() || e.trim_start().starts_with("...")) {
                return Some(None);
            }
            match element {
                Some(e) if !e.is_empty() && !e.starts_with("...") && e != "undefined" => {
                    current = e.to_string();
                }
                Some(e) if !e.is_empty() && e != "undefined" => return Some(None),
                _ => match &default {
                    Some(d) => current = d.clone(),
                    None => return Some(None),
                },
            }
        } else {
            match js_array_element(&current, *index) {
                Some(element) if !element.is_empty() => current = element,
                _ => return Some(None),
            }
        }
    }
    Some(Some(current))
}

/// Whether a class segment has no static `method`, so a receiver holding it abstains.
/// @param segment: class segment; @param method: called member.
fn js_class_segment_abstains(segment: &str, method: &str) -> bool {
    let Some(open) = segment.find('{') else { return true };
    if re!(r"\bextends\b").is_match(&segment[..open]) {
        return false;
    }
    !JS_STATIC_MEMBER.with(method).is_match(segment)
}

/// Name offset of a binding site whose `at` is its declaration keyword.
/// @param file: scope file; @param receiver: receiver name; @param site: binding site.
fn js_site_name_at(file: &JsScopeFile, receiver: &str, site: &Site) -> usize {
    let head = file.slice(site.at, site.at + 200);
    head.find(receiver).map_or(site.at, |at| site.at + at)
}

/// Whether a value segment is a whole object literal or class expression, with nothing after it.
/// @param text: value segment.
fn js_whole_known_value(text: &str) -> bool {
    let trimmed = js_unwrap_parens(text);
    if trimmed.starts_with('{') {
        return js_bracket_whole(trimmed, '{', '}');
    }
    if !re!(r"^class\b").is_match(trimmed) {
        return false;
    }
    let (mut paren, mut bracket) = (0i32, 0i32);
    for (at, ch) in trimmed.char_indices() {
        match ch {
            '(' => paren += 1,
            ')' => paren -= 1,
            '[' => bracket += 1,
            ']' => bracket -= 1,
            '{' if paren == 0 && bracket == 0 => {
                return js_bracket_whole(&trimmed[at..], '{', '}');
            }
            _ => {}
        }
    }
    false
}

/// Top-level split on the first `sep` outside any bracket pair.
/// @param text: entry text; @param sep: separator character.
fn js_split_once_top(text: &str, sep: char) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    for (at, ch) in text.char_indices() {
        match ch {
            '{' | '[' | '(' => depth += 1,
            '}' | ']' | ')' => depth -= 1,
            _ if ch == sep && depth == 0 => return Some((&text[..at], &text[at + sep.len_utf8()..])),
            _ => {}
        }
    }
    None
}

/// Whether an object-destructured binding holds a whole object/class value, by property or default.
/// @param whole: pattern match text; @param receiver: receiver name; @param segment: right-hand segment.
fn js_object_pattern_known(whole: &str, receiver: &str, segment: &str) -> bool {
    let Some(open) = whole.find('{') else { return false };
    let Some(inner) = js_bracket_inner(&whole[open..], '{', '}') else { return false };
    let mut found: Option<(String, Option<String>)> = None;
    for entry in js_split_top_level(inner) {
        let entry = entry.trim();
        if let Some(rest) = entry.strip_prefix("...") {
            if rest.trim() == receiver {
                found = None;
            }
            continue;
        }
        let (key, target) = match js_split_once_top(entry, ':') {
            Some((key, target)) => (Some(key.trim()), target.trim()),
            None => (None, entry),
        };
        let (name, default) = match js_split_once_top(target, '=') {
            Some((name, default)) => (name.trim(), Some(default.trim().to_string())),
            None => (target, None),
        };
        if name == receiver {
            found = Some((key.unwrap_or(name).to_string(), default));
        }
    }
    let Some((key, default)) = found else { return false };
    if key.starts_with(['\'', '"', '[']) {
        return false;
    }
    let rhs = js_unwrap_parens(segment);
    if !js_bracket_whole(rhs, '{', '}') {
        return false;
    }
    let Some(rhs_inner) = js_bracket_inner(rhs, '{', '}') else { return false };
    let mut value: Option<Option<String>> = None;
    let mut uncertain = false;
    for prop in js_split_top_level(rhs_inner) {
        let prop = prop.trim();
        if prop.starts_with("...") {
            uncertain = true;
            continue;
        }
        if let Some((prop_key, prop_value)) = js_split_once_top(prop, ':') {
            let prop_key = prop_key.trim();
            if prop_key == key {
                value = Some(Some(prop_value.trim().to_string()));
                uncertain = false;
            } else if prop_key.starts_with('[') {
                uncertain = true;
            }
            continue;
        }
        let shorthand = prop.split('(').next().unwrap_or(prop).trim();
        let shorthand = shorthand.strip_prefix("get ").or_else(|| shorthand.strip_prefix("set ")).map_or(shorthand, str::trim);
        let shorthand = shorthand.strip_prefix("async ").map_or(shorthand, str::trim).trim_start_matches('*').trim();
        if shorthand == key {
            value = Some(None);
            uncertain = false;
        }
    }
    if uncertain {
        return false;
    }
    match value {
        Some(Some(value)) => {
            js_whole_known_value(&value)
                || (value == "undefined" && default.as_deref().is_some_and(js_whole_known_value))
        }
        Some(None) => false,
        None => default.as_deref().is_some_and(js_whole_known_value),
    }
}

/// Whether the `class` at `at` starts a declaration, by the token and line terminator before it.
/// @param file: scope file; @param at: unit offset of `class`.
fn js_class_is_declaration(file: &JsScopeFile, at: usize) -> bool {
    let units = &file.units;
    let mut end = at;
    loop {
        let mut i = end;
        while i > 0 && matches!(units[i - 1], 9 | 32) {
            i -= 1;
        }
        let mut j = i;
        while j > 0 && (units[j - 1] < 128 && ((units[j - 1] as u8).is_ascii_alphanumeric() || matches!(units[j - 1], 36 | 95))) {
            j -= 1;
        }
        let word: String = units[j..i].iter().map(|&u| u as u8 as char).collect();
        if matches!(word.as_str(), "export" | "default" | "abstract" | "declare") {
            end = j;
            continue;
        }
        if j > 0 && units[j - 1] == b'@' as u16 {
            end = j - 1;
            continue;
        }
        if i > 0 && units[i - 1] == b')' as u16 {
            let mut depth = 0i32;
            let mut k = i;
            while k > 0 {
                k -= 1;
                match units[k] {
                    41 => depth += 1,
                    40 => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let mut m = k;
            while m > 0 && matches!(units[m - 1], 9 | 32 | 46) {
                m -= 1;
            }
            let mut n = m;
            while n > 0 && (units[n - 1] < 128 && ((units[n - 1] as u8).is_ascii_alphanumeric() || matches!(units[n - 1], 36 | 95))) {
                n -= 1;
            }
            if n > 0 && units[n - 1] == b'@' as u16 {
                end = n - 1;
                continue;
            }
        }
        break;
    }
    let mut i = end;
    let mut terminator = false;
    while i > 0 && matches!(units[i - 1], 9 | 10 | 13 | 32 | 0x2028 | 0x2029) {
        terminator |= matches!(units[i - 1], 10 | 13 | 0x2028 | 0x2029);
        i -= 1;
    }
    if i == 0 {
        return true;
    }
    let prev = units[i - 1];
    if matches!(prev, 59 | 123 | 125) {
        return true;
    }
    if prev < 128 && ((prev as u8).is_ascii_alphanumeric() || matches!(prev, 36 | 95)) {
        let mut j = i;
        while j > 0 && (units[j - 1] < 128 && ((units[j - 1] as u8).is_ascii_alphanumeric() || matches!(units[j - 1], 36 | 95))) {
            j -= 1;
        }
        let word: String = units[j..i].iter().map(|&u| u as u8 as char).collect();
        if matches!(word.as_str(), "return" | "yield") {
            return terminator;
        }
        if matches!(
            word.as_str(),
            "await" | "new" | "typeof" | "void" | "delete" | "in" | "of" | "case" | "throw" | "instanceof" | "extends" | "do" | "else"
        ) {
            return false;
        }
        return terminator;
    }
    terminator
}

/// Whether a destructured parameter binding carries a type annotation after its pattern.
/// @param file: scope file; @param at: unit offset of the bound name; @param receiver: receiver name.
fn js_typed_destructured_param(file: &JsScopeFile, at: usize, receiver: &str) -> bool {
    let units = &file.units;
    let before = (0..at).rev().find(|&i| !matches!(units[i], 9 | 10 | 13 | 32));
    if !before.is_some_and(|i| matches!(units[i], 123 | 91 | 44)) {
        return false;
    }
    let mut depth = 0i32;
    let mut i = at + receiver.len();
    while i < units.len() {
        match units[i] {
            123 | 91 | 40 => depth += 1,
            125 | 93 => {
                if depth == 0 {
                    let mut j = i + 1;
                    while j < units.len() && matches!(units[j], 9 | 10 | 13 | 32 | 0x2028 | 0x2029) {
                        j += 1;
                    }
                    if j < units.len() && units[j] == b':' as u16 {
                        return true;
                    }
                } else {
                    depth -= 1;
                }
            }
            41 => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            59 if depth == 0 => return false,
            _ => {}
        }
        i += 1;
    }
    false
}

/// One piece of a call's arguments: a string, a comment, a parenthesised group or plain text.
const JS_CALL_ARGUMENT: &str = r#"(?:'[^'\n]*'|"[^"\n]*"|`(?:[^`\\]|\\.|\$\{[^{}]*\})*`|/\*[\s\S]*?\*/|//[^\n\r\u2028\u2029]*(?:\n|\r\n?|\u2028|\u2029|$)|\((?:'[^'\n]*'|"[^"\n]*"|`(?:[^`\\]|\\.|\$\{[^{}]*\})*`|/\*[\s\S]*?\*/|//[^\n\r\u2028\u2029]*(?:\n|\r\n?|\u2028|\u2029|$)|[^()'"`/]|/(?![*/])|\([^()]*\))*\)|[^()'"`/]+|/(?![*/]))"#;

/// Every value the file gives `receiver`, in the order of the eight assignment forms, read once per file and name: declarator, plain or compound assignment, destructuring, `for` heads and parameter default.
/// @param file: scope file; @param receiver: local name.
fn js_assigned_values(file: &JsScopeFile, receiver: &str) -> Rc<Vec<AssignedValue>> {
    if let Some(known) = file.assigned.borrow().get(receiver) {
        return Rc::clone(known);
    }
    static CALLED: LazyLock<Re> = LazyLock::new(|| {
        let source = format!(
            r"(?<![\w$.])require(?![\w$]){JS_GAP}\((?:{JS_CALL_ARGUMENT})*\)(?:{JS_GAP}\))*(?:{JS_GAP}(?:(?:\?\.|\.){JS_GAP}[A-Za-z_$][\w$]*|(?:\?\.)?{JS_GAP}\[[^\]\n]*\]))*(?:{JS_GAP}\))*{JS_GAP}(?:\?\.)?{JS_GAP}(?:\(|`)"
        );
        Re::new(&source, "")
    });
    let patterns = [
        named_re!(receiver, format!(r"{}({NAME})(?![\w$]){JS_GAP}{}=(?![=>])", *JS_DECLARATOR_HEAD, *JS_ANNOTATION)),
        named_re!(receiver, format!(r"(?<![\w$.])({NAME})(?![\w$]){JS_GAP}(?:\*\*|<<|>>>?|&&|\|\||\?\?|[+\-*/%&|^])?=(?![=>])")),
        JS_DESTRUCTURED_VALUE.with(receiver),
        named_re!(receiver, format!(r"{}({NAME})(?![\w$]){JS_SEP}{JS_GAP}(?:of|in)(?![\w$])", *JS_FOR_HEAD)),
        named_re!(receiver, format!(r"{}{}{JS_GAP}(?:of|in)(?![\w$])", *JS_FOR_HEAD, *JS_DESTRUCTURED)),
        named_re!(receiver, format!(r"{}(?:const|let|var){JS_SEP}{JS_GAP}({NAME})(?![\w$]){JS_SEP}{JS_GAP}(?:of|in)(?![\w$])", *JS_FOR_HEAD)),
        named_re!(receiver, format!(r"{}(?:const|let|var){JS_SEP}{JS_GAP}{}{JS_GAP}(?:of|in)(?![\w$])", *JS_FOR_HEAD, *JS_DESTRUCTURED)),
        JS_PARAMETER_DEFAULT.with(receiver),
    ];
    let mut values = Vec::new();
    for (kind, pattern) in patterns.iter().enumerate() {
        for m in pattern.captures_iter(&file.code) {
            let (Some(name), Some(whole)) = (m.get(1), m.get(0)) else { continue };
            let (name_at, value_at) = (file.unit(name.start()), file.unit(whole.end()));
            let segment = js_value_segment(file, value_at);
            values.push(AssignedValue {
                kind,
                start: whole.start(),
                end: whole.end(),
                name: name.start(),
                name_at,
                value_at,
                has_called: CALLED.is_match(&segment),
                segment,
                site: js_binding_at(receiver, file, name_at).map(|(_, i)| i),
            });
        }
    }
    let values = Rc::new(values);
    file.assigned.borrow_mut().insert(receiver.to_string(), Rc::clone(&values));
    values
}

/// Whether a receiver with no whole called-require declaration still holds or is shadowed by a called-require value: a non-whole declaration, an assignment (a declaration-less global or `for`-of/`in` one included), or another binding of the name, so it abstains rather than name-guessing; a typed, object-literal, class, or plain-import value of its own is left to its own reader, and an untyped parameter, arrow, destructured, or catch binding shadowing a known whole-value outer object-literal or class abstains while a lone parameter keeps the general unknown-receiver reading.
/// @param receiver: local name; @param method: called member; @param file: scope file; @param sites: binding sites; @param current: site in scope at the call, if any.
fn js_called_require_abstains(receiver: &str, method: &str, file: &JsScopeFile, sites: &[Site], current: Option<usize>) -> bool {
    let key = (receiver.to_string(), method.to_string(), current);
    if let Some(&known) = file.abstains.borrow().get(&key) {
        return known;
    }
    let abstains = js_read_called_require_abstains(receiver, method, file, sites, current);
    file.abstains.borrow_mut().insert(key, abstains);
    abstains
}

/// The rule behind js_called_require_abstains, which asks it once per receiver, member and binding.
/// @param receiver: local name; @param method: called member; @param file: scope file; @param sites: binding sites; @param current: site in scope at the call, if any.
fn js_read_called_require_abstains(receiver: &str, method: &str, file: &JsScopeFile, sites: &[Site], current: Option<usize>) -> bool {
    if let Some(i) = current {
        if sites[i].kind == SiteKind::Function && file.slice(sites[i].at, sites[i].at + 5) == "class" {
            return js_class_receiver_abstains(file, receiver, method, sites[i].at)
                || js_receiver_reassigned(file, receiver, &sites[i], js_site_name_at(file, receiver, &sites[i]));
        }
        if matches!(sites[i].kind, SiteKind::Declaration | SiteKind::Other) {
            let declared = js_declared_names(file);
            if let Some(value) = declared.get(receiver).and_then(|names| names.iter().find(|d| d.at == sites[i].at || d.decl == sites[i].at || sites[i].decl == Some(d.decl))).and_then(|d| d.value) {
                let head = file.slice(value, value + 200);
                if let Some(class_at) = head.find("class").filter(|at| head[..*at].trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '(')).is_empty()) {
                    return js_class_receiver_abstains(file, receiver, method, value + class_at)
                        || js_receiver_reassigned(file, receiver, &sites[i], js_site_name_at(file, receiver, &sites[i]));
                }
            }
        }
    }
    if let Some(i) = current {
        if sites[i].kind == SiteKind::Parameter {
            let head = file.slice(sites[i].at, sites[i].at + 400);
            if let Some(class_at) = head.find("class").filter(|at| {
                let before = &head[..*at];
                before.starts_with(receiver) && before.contains('=') && !before.contains([';', '{', '}'])
            }) {
                return js_class_receiver_abstains(file, receiver, method, sites[i].at + class_at)
                    || js_receiver_reassigned(file, receiver, &sites[i], sites[i].at);
            }
        }
    }
    let shadow_form = current.is_some_and(|i| {
        !js_typed_destructured_param(file, sites[i].at, receiver)
            && (sites[i].kind == SiteKind::Parameter
            || (sites[i].kind == SiteKind::Other
                && !js_declared_names(file).get(receiver).is_some_and(|names| {
                    names.iter().any(|d| d.at == sites[i].at || d.decl == sites[i].at || sites[i].decl == Some(d.decl))
                })))
    });
    let param_shadow = sites.len() > 1 && shadow_form;
    if (!param_shadow && !file.mentions_require)
        || current.is_some_and(|i| js_binding_reading(receiver, &sites[i], file).is_some())
    {
        return false;
    }
    let assigned = js_assigned_values(file, receiver);
    let declared: Vec<usize> = if current.is_none() {
        js_declared_names(file).get(receiver).map(|v| v.iter().map(|d| d.at).collect()).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut shadowed = shadow_form
        && current.is_some_and(|i| {
            sites.iter().enumerate().any(|(j, site)| {
                j != i
                    && site.kind == SiteKind::Function
                    && site.from <= sites[i].at as i64
                    && site.to >= sites[i].at
                    && file.slice(site.at, site.at + 5) == "class"
                    && js_class_is_declaration(file, site.at)
                    && !js_receiver_reassigned(file, receiver, site, js_site_name_at(file, receiver, site))
            })
        });
    let mut own_value = false;
    if shadow_form {
        if let Some(i) = current {
            for value in assigned.iter().filter(|value| value.kind == 1) {
                let (name_at, segment) = (value.name_at, value.segment.as_str());
                if name_at + receiver.len() + 2 < sites[i].at || name_at > sites[i].at + receiver.len() + 2 {
                    continue;
                }
                let trimmed = js_unwrap_parens(segment);
                if (trimmed.starts_with('{') && js_whole_known_value(segment) && js_object_has_method(trimmed, method))
                    || (re!(r"^class\b").is_match(trimmed) && js_whole_known_value(segment) && !js_class_segment_abstains(trimmed, method))
                {
                    own_value = true;
                }
            }
        }
    }
    for value in assigned.iter() {
        let AssignedValue { kind, name_at, value_at, ref segment, has_called, site, .. } = *value;
        let whole = &file.code[value.start..value.end];
        let name_rel = value.name - value.start;
        let tied = current.is_some_and(|i| name_at == sites[i].at || site == Some(i));
        if tied && matches!(kind, 0 | 1 | 2 | 3 | 5 | 7) {
            let mut effective = segment.clone();
            let mut skip_own = kind == 7 && current.is_some_and(|i| sites[i].at != name_at);
            if kind == 2 {
                match js_destructured_element(whole, name_rel, receiver, segment) {
                    None => skip_own = true,
                    Some(None) => return true,
                    Some(Some(element)) => effective = element,
                }
            }
            if !skip_own {
                let trimmed = js_unwrap_parens(&effective);
                let reassigned = current.is_some_and(|i| js_receiver_reassigned(file, receiver, &sites[i], name_at));
                if re!(r"^class\b").is_match(trimmed) && js_whole_known_value(&effective) {
                    let abstains = if kind == 2 {
                        js_class_segment_abstains(trimmed, method)
                    } else {
                        let class_at = value_at + effective.find("class").unwrap_or(0);
                        js_class_receiver_abstains(file, receiver, method, class_at)
                    };
                    if abstains || reassigned {
                        return true;
                    }
                    own_value = true;
                    continue;
                }
                let objects: Vec<&str> = if matches!(kind, 3 | 5) {
                    match js_bracket_inner(trimmed, '[', ']') {
                        Some(inner) => js_split_top_level(inner).iter().map(|e| e.trim()).collect(),
                        None => Vec::new(),
                    }
                } else if trimmed.starts_with('{') {
                    vec![trimmed]
                } else {
                    Vec::new()
                };
                if !objects.is_empty() && objects.iter().all(|o| js_whole_known_value(o)) {
                    if !objects.iter().all(|o| js_object_has_method(o, method)) || reassigned {
                        return true;
                    }
                    own_value = true;
                    continue;
                }
                if kind <= 1 && !has_called && js_import_binding_value(segment, true) {
                    if reassigned {
                        return true;
                    }
                    own_value = true;
                    continue;
                }
                if kind <= 1 {
                    let mut depth = 0i32;
                    let bytes = effective.as_bytes();
                    for (at, ch) in effective.char_indices() {
                        match ch {
                            '{' | '[' | '(' => depth += 1,
                            '}' | ']' | ')' => depth -= 1,
                            '?' | '|' | '&' if depth == 0 && bytes.get(at + 1).is_some_and(|b| *b == ch as u8 || (ch == '?' && *b != b'.')) => return true,
                            _ => {}
                        }
                    }
                }
                if matches!(kind, 2 | 7) {
                    return true;
                }
            }
        }
        if !tied && shadow_form {
            let i = current.unwrap();
            let outer = match site {
                Some(j) => {
                    j != i && sites[j].from <= sites[i].at as i64 && sites[j].to >= sites[i].at
                }
                None => {
                    kind == 1
                        && file.scope_at(name_at) == 0
                        && (name_at < sites[i].from.max(0) as usize || name_at > sites[i].to)
                }
            };
            let plain = kind != 1 || whole.trim_end().strip_suffix('=')
                .is_some_and(|head| head.trim_end().ends_with(receiver));
            if outer && plain {
                let reassigned_after = js_name_writes(file, receiver).iter().any(|write| {
                    write.at > name_at
                        && match site {
                            Some(_) => write.site == site,
                            None => file.scope_at(write.at) == 0,
                        }
                });
                if !reassigned_after {
                let declared = js_declared_names(file);
                let nested = (kind == 1).then(|| declared.get(receiver)
                    .and_then(|v| v.iter().find(|d| d.at == name_at && d.pattern.is_some()))).flatten();
                let known = match (kind, nested) {
                    (_, Some(d)) => match (d.pattern, d.value) {
                        (Some((open, end)), Some(value)) => {
                            let pat = file.slice(open, end);
                            let rhs = js_value_segment(file, value);
                            if pat.starts_with('{') {
                                js_object_pattern_known(pat, receiver, &rhs)
                            } else {
                                js_destructured_element(pat, file.byte(name_at) - file.byte(open), receiver, &rhs)
                                    .flatten().is_some_and(|v| js_whole_known_value(&v))
                            }
                        }
                        _ => false,
                    },
                    (3 | 5, _) => {
                        let elements = if js_bracket_whole(segment, '[', ']') {
                            js_bracket_inner(segment.trim_start(), '[', ']')
                        } else {
                            None
                        }
                            .map(js_split_top_level)
                            .unwrap_or_default();
                        !elements.is_empty()
                            && elements.iter().all(|e| js_whole_known_value(e))
                    }
                    (4 | 6, _) => false,
                    (2, _) => match js_destructured_element(
                        whole,
                        name_rel,
                        receiver,
                        segment,
                    ) {
                        Some(Some(element)) => js_whole_known_value(&element),
                        Some(None) => false,
                        None => js_object_pattern_known(whole, receiver, segment),
                    },
                    _ => js_whole_known_value(segment),
                };
                let hidden_optional_default = nested.is_some() && js_whole_known_value(segment);
                if known || hidden_optional_default {
                    shadowed = true;
                }
                }
            }
        }
        if !has_called {
            continue;
        }
        if tied {
            return true;
        }
        if current.is_some() || (matches!(kind, 1..=4) && !declared.contains(&name_at)) {
            shadowed = true;
        }
    }
    shadowed && !own_value
}

/// The called-require declaration binding `receiver` where `r` is written (upstream 19f906a7): head read across blank/comment lines to 512 lines, then abstained; a concatenated or computed specifier, a non-whole, template-wrapped, parenthesised, assigned (global and `for`-of included), or shadowed called-require value abstains without name guessing; arguments and tail on blanked code uncapped.
/// @param receiver: receiver name; @param method: called member; @param r: call reference; @param ctx: context.
pub fn js_receiver_called_require(receiver: &str, method: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<CalledRequire> {
    let file = js_scope_file(&r.file_path, ctx)?;
    let line_start = file.line_starts.get((r.line as usize).wrapping_sub(1)).copied().unwrap_or(file.units.len());
    let offset = line_start + r.column as usize;
    let Some((sites, i)) = js_binding_at(receiver, &file, offset) else {
        return js_called_require_abstains(receiver, method, &file, &[], None)
            .then(|| CalledRequire { specifier: String::new(), member: Some(String::new()), whole: false });
    };
    let site = &sites[i];
    if js_parameter_object_default(&file, site, receiver)
        && js_default_may_have_changed(&file, site, receiver, method, offset) {
        return Some(CalledRequire { specifier: String::new(), member: Some(String::new()), whole: false });
    }

    if !matches!(site.kind, SiteKind::Declaration | SiteKind::Other) || site.at > offset {
        return js_called_require_abstains(receiver, method, &file, &sites, Some(i))
            .then(|| CalledRequire { specifier: String::new(), member: Some(String::new()), whole: false });
    }
    let key = (receiver.to_string(), i);
    let known = file.called.borrow().get(&key).cloned();
    let called = match known {
        Some(called) => called,
        None => {
            let called = js_called_require_at(receiver, &file, site, &ctx.read_file(&r.file_path)?);
            file.called.borrow_mut().insert(key, called.clone());
            called
        }
    };
    called.or_else(|| {
        js_called_require_abstains(receiver, method, &file, &sites, Some(i))
            .then(|| CalledRequire { specifier: String::new(), member: Some(String::new()), whole: false })
    })
}

/// The first token of the value declared at `site`, past whitespace, comments, `await`, `new` and opening parentheses; None when the declaration has no value.
/// @param file: scope file; @param receiver: declared name; @param site: its declaration.
fn js_declared_value_token(file: &JsScopeFile, receiver: &str, site: &Site) -> Option<usize> {
    let declared = js_declared_names(file);
    let names = declared.get(receiver)?;
    let own = names.iter().find(|d| d.at == site.at).or_else(|| names.iter().find(|d| d.decl == site.at))?;
    let mut at = own.value?;
    loop {
        let word_end = js_name_end(&file.units, at).unwrap_or(at);
        if matches!(file.slice(at, word_end), "await" | "new") {
            at = word_end;
        } else if file.units.get(at).is_some_and(|&c| c == b'(' as u16 || is_space_unit(c)) {
            at += 1;
        } else {
            return Some(at);
        }
    }
}

/// The called require the declaration of `receiver` at `site` writes, or None when it writes none.
/// @param receiver: receiver name; @param file: scope file; @param site: its declaration; @param source: source text.
fn js_called_require_at(receiver: &str, file: &JsScopeFile, site: &Site, source: &str) -> Option<CalledRequire> {
    let value = js_declared_value_token(file, receiver, site);
    let first = file.line_of(site.decl.unwrap_or(site.at)).min(file.line_of(site.at)).saturating_sub(1) as usize;
    let [near, far] = [32, 512].map(|lines| file.line_starts.get(first + lines).copied().unwrap_or(file.units.len()));
    if value.is_some_and(|at| at >= far) {
        return Some(CalledRequire { specifier: String::new(), member: Some(String::new()), whole: false });
    }
    let requires = match value {
        Some(at) => js_name_end(&file.units, at).is_some_and(|end| file.slice(at, end) == "require"),
        None => file.mentions_require,
    };
    if !requires {
        return None;
    }
    let site_line = file.line_of(site.at);
    let site_col = site.at - file.line_starts.get(site_line as usize - 1).copied().unwrap_or(0);
    let pattern = named_re!(
        receiver,
        format!(
            r#"{}{NAME}(?![\w$]){JS_GAP}{}={JS_GAP}(?:await(?![\w$]){JS_GAP})?(new(?![\w$]){JS_GAP})?((?:\({JS_GAP})+)?require{JS_GAP}\({JS_GAP}(?:(['"])([^'"\n]*)\3|{JS_TEMPLATE_SPECIFIER}){JS_GAP}\)((?:\s*\))*)((?:{JS_GAP}(?:(?:\?\.|\.){JS_GAP}([A-Za-z_$][\w$]*)|(?:\?\.)?{JS_GAP}\[[^\]\n]*\]))*){JS_GAP}(?:\?\.)?{JS_GAP}(\(|`)"#,
            *JS_DECLARATOR_HEAD, *JS_ANNOTATION
        )
    );
    static DECLARATOR_START: LazyLock<Re> = LazyLock::new(|| Re::new(&format!("^{}", *JS_DECLARATOR_HEAD), ""));
    let decl_line = file.line_of(site.decl.unwrap_or(site.at));
    let computed_pattern = named_re!(
        receiver,
        format!(
            r#"{}{NAME}(?![\w$]){JS_GAP}{}={JS_GAP}(?:await(?![\w$]){JS_GAP})?(?:new(?![\w$]){JS_GAP})?(?:\({JS_GAP})*require{JS_GAP}\((?:{JS_CALL_ARGUMENT})*\)((?:\s*\))*)((?:{JS_GAP}(?:(?:\?\.|\.){JS_GAP}[A-Za-z_$][\w$]*|(?:\?\.)?{JS_GAP}\[[^\]\n]*\]))*){JS_GAP}(?:\?\.)?{JS_GAP}(\(|`)"#,
            *JS_DECLARATOR_HEAD, *JS_ANNOTATION
        )
    );
    let mut candidates: Vec<(usize, CalledRequire, usize)> = Vec::new();
    let window: String = source.lines().skip(first).take(if value.is_some_and(|at| at >= near) { 512 } else { 32 }).collect::<Vec<_>>().join("\n");
    if window.contains("require") {
        for m in pattern.captures_iter(&window) {
            let Some(whole) = m.get(0) else { continue };
            let line = first as u32 + window[..whole.start()].matches('\n').count() as u32 + 1;
            if line != site_line && line != decl_line {
                continue;
            }
            let col = window[..whole.start()].rsplit('\n').next().map_or(0, |t| t.encode_utf16().count());
            let dist = col.abs_diff(site_col);
            let head_len = match DECLARATOR_START.captures(m.text(0).unwrap_or("")) {
                Some(h) => h.text(0).unwrap_or("").len(),
                None => 0,
            };
            let decl_name_at = js_window_unit(file, first, &window, whole.start() + head_len);
            let chain = m.text(7).unwrap_or("");
            let member = if m.text(1).is_some() || m.text(9) == Some("`") || !chain.trim().is_empty() {
                Some(m.text(8).unwrap_or("").to_string())
            } else {
                None
            };
            let open_parens = m.text(2).unwrap_or("").matches('(').count();
            let pre_closed = m.text(6).unwrap_or("").matches(')').count();
            let whole_value = if m.text(9) == Some("(") && pre_closed <= open_parens {
                let call_open = js_window_unit(file, first, &window, whole.end() - 1);
                let mut depth = 0i32;
                let mut close = None;
                for (at, unit) in file.units.iter().enumerate().skip(call_open) {
                    match *unit {
                        c if c == b'(' as u16 => depth += 1,
                        c if c == b')' as u16 => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(at + 1);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                close.is_some_and(|end| js_called_require_whole(file, end, open_parens - pre_closed))
            } else {
                false
            };
            candidates.push((
                dist,
                CalledRequire { specifier: m.text(4).or_else(|| m.text(5)).unwrap_or("").to_string(), member, whole: whole_value },
                decl_name_at,
            ));
        }
    }
    if candidates.is_empty() && window.contains("require") {
        for m in computed_pattern.captures_iter(&window) {
            let Some(whole) = m.get(0) else { continue };
            let line = first as u32 + window[..whole.start()].matches('\n').count() as u32 + 1;
            if line != site_line && line != decl_line {
                continue;
            }
            let col = window[..whole.start()].rsplit('\n').next().map_or(0, |t| t.encode_utf16().count());
            let dist = col.abs_diff(site_col);
            let head_len = match DECLARATOR_START.captures(m.text(0).unwrap_or("")) {
                Some(h) => h.text(0).unwrap_or("").len(),
                None => 0,
            };
            let decl_name_at = js_window_unit(file, first, &window, whole.start() + head_len);
            candidates.push((
                dist,
                CalledRequire { specifier: String::new(), member: Some(String::new()), whole: false },
                decl_name_at,
            ));
        }
    }
    let ambiguous = candidates.windows(2).any(|pair| {
        pair[0].1.specifier != pair[1].1.specifier || pair[0].1.member != pair[1].1.member
    });
    candidates.sort_by_key(|(dist, _, _)| *dist);
    let (_, mut found, decl_name_at) = candidates.into_iter().next()?;
    if ambiguous {
        found.whole = false;
    }
    if js_receiver_reassigned(file, receiver, site, decl_name_at) {
        found.whole = false;
    }
    Some(found)
}

/// Whether a binding of `r`'s name holds where `r` is written: a declaration, a parameter, a
/// destructured one (`.then(({ encode }) => encode(x))` after a dynamic import). Such a name is
/// no global. Upstream 6e03cda6 `isJsBoundAtRef`.
pub fn is_js_bound_at_ref(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let Some(file) = js_scope_file(&r.file_path, ctx) else {
        return super::js_scope::is_locally_bound_js_name(&r.reference_name, &r.file_path, ctx);
    };
    let line_start = file.line_starts.get((r.line as usize).wrapping_sub(1)).copied().unwrap_or(file.units.len());
    js_binding_at(&r.reference_name, &file, line_start + r.column as usize).is_some()
}

/// @param r: the call reference; @param ctx: resolution context; @param namespaces: namespace import names.
/// @returns the namespace and member of an exact `const { member: name } = namespace;` binding in scope, else None.
pub fn js_namespace_destructured_member(r: &UnresolvedRef, ctx: &Ctx, namespaces: &[String]) -> Option<(String, String)> {
    let file = js_scope_file(&r.file_path, ctx)?;
    let line_start = file.line_starts.get((r.line as usize).wrapping_sub(1)).copied().unwrap_or(file.units.len());
    let offset = line_start + r.column as usize;
    let (sites, i) = js_binding_at(&r.reference_name, &file, offset)?;
    let site = &sites[i];
    if site.kind != SiteKind::Other || site.at > offset {
        return None;
    }
    let decl = site.decl.unwrap_or(site.at);
    let text = file.slice(decl, decl + 4000);
    let m = re!(r"^const\s*\{([^{}]*)\}\s*=\s*([A-Za-z_$][\w$]*)\s*(?:;|\r?\n|$)").captures(text)?;
    let namespace = m.text(2)?.to_string();
    if !namespaces.iter().any(|n| n == &namespace) || js_binding_at(&namespace, &file, decl).is_some() {
        return None;
    }
    let mut member: Option<String> = None;
    for raw in m.text(1).unwrap_or("").split(',') {
        let entry = raw.trim();
        let (key, local) = match entry.split_once(':') {
            Some((k, l)) => (k.trim(), l.trim()),
            None => (entry, entry),
        };
        if local != r.reference_name {
            continue;
        }
        if member.is_some() || !re!(r"^[A-Za-z_$][\w$]*$").is_match(key) {
            return None;
        }
        member = Some(key.to_string());
    }
    member.map(|member| (namespace, member))
}

/// The methods React calls on a class component itself.
const REACT_LIFECYCLE_METHODS: [&str; 13] = [
    "render",
    "componentDidMount",
    "componentDidUpdate",
    "componentWillUnmount",
    "shouldComponentUpdate",
    "getSnapshotBeforeUpdate",
    "componentDidCatch",
    "componentWillMount",
    "componentWillReceiveProps",
    "componentWillUpdate",
    "UNSAFE_componentWillMount",
    "UNSAFE_componentWillReceiveProps",
    "UNSAFE_componentWillUpdate",
];

memo_map!(ReactLifecycleMemo, String, bool);

/// A lifecycle method (`render`, `componentDidMount`, …) of a class that extends React's
/// `Component` or `PureComponent` (or Preact's), read from the class's head.
pub fn is_react_lifecycle_method(n: &Node, ctx: &Ctx) -> bool {
    if n.kind != NodeKind::Method || !REACT_LIFECYCLE_METHODS.contains(&n.name.as_str()) {
        return false;
    }
    super::util::memoized::<ReactLifecycleMemo>(ctx, n.id.clone(), || {
        let owner_name = n.qualified_name.rfind("::").map(|i| &n.qualified_name[..i]).and_then(|q| q.rsplit("::").next()).unwrap_or("");
        if owner_name.is_empty() {
            return false;
        }
        let nodes = ctx.get_nodes_in_file(&n.file_path);
        let Some(owner) = nodes.iter().find(|c| c.kind == NodeKind::Class && c.name == owner_name && c.start_line <= n.start_line && c.end_line >= n.end_line) else {
            return false;
        };
        let lines = lines_of(ctx, &n.file_path);
        let from = (owner.start_line as usize).saturating_sub(1);
        let to = ((owner.start_line + 3).min(n.start_line) as usize).min(lines.len());
        let joined = if from < to { lines[from..to].join(" ") } else { String::new() };
        let head = joined.split('{').next().unwrap_or("");
        re!(r"\bextends\s+(?:React\s*\.\s*)?(?:Pure)?Component\b").is_match(head)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(src: &str, name: &str, at_text: &str) -> Option<JsBindingReading> {
        let file = JsScopeFile::new(src);
        let offset = JsScopeFile::len16(&src[..src.find(at_text).unwrap()]);
        let (sites, i) = js_binding_at(name, &file, offset)?;
        js_binding_reading(name, &sites[i], &file)
    }

    #[test]
    fn a_module_binding_types_a_call_in_a_nested_function() {
        let src = "let root: Root | null = null;\nfunction mount() {\n  function go() { root.render(x); }\n}\n";
        let r = reading(src, "root", "root.render").unwrap();
        assert_eq!((r.ty.as_str(), r.raw.as_str(), r.line), ("Root", "Root", 1));
    }

    #[test]
    fn an_inner_binding_shadows_the_module_one() {
        let src = "let root: Root;\nfunction f(root: Other) {\n  root.render();\n}\n";
        assert_eq!(reading(src, "root", "root.render").unwrap().ty, "Other");
    }

    #[test]
    fn a_new_of_a_parameter_names_no_class() {
        let src = "function f(Backend) {\n  const svc = new Backend(1);\n  return () => svc.go();\n}\n";
        assert!(reading(src, "svc", "svc.go").is_none());
        let made = "const svc = new Store(1);\nfunction g() { svc.go(); }\n";
        assert_eq!(reading(made, "svc", "svc.go").unwrap().ty, "Store");
    }

    #[test]
    fn an_object_literal_keeps_its_own_members() {
        let src = "const server: ViteDevServer = { close() {} };\nfunction g() { server.close(); }\n";
        assert!(reading(src, "server", "server.close").is_none());
    }

    #[test]
    fn non_ascii_code_keeps_unit_offsets() {
        let src = "const é = 'ü';\nlet root: Root;\nfunction g() { root.render(); }\n";
        assert_eq!(reading(src, "root", "root.render").unwrap().line, 2);
    }
}
