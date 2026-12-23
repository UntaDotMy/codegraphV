//! Does a JavaScript/TypeScript name resolve to something declared inside the function that uses
//! it (a `const`, a parameter, an inner `function`) rather than to the project symbol of the same
//! name? — the local-binding scans of `src/resolution/name-matcher.ts`.

use super::calls::bare_call_receiver;
use super::util::*;
use crate::ctx::Ctx;
use crate::ts_types::check::Checker;
use crate::ts_types::names::SourceFile;
use crate::types::{NodeRef, ResolvedRef, UnresolvedRef};
use codegraph_extract::strip_comments::{blank_string_contents, strip_comments_for_regex};
use codegraph_jsre::{named_re, re, NamedRe, Re, NAME};
use codegraph_types::jscompat::{is_js_space, utf16_len, utf16_prefix};
use codegraph_types::{EdgeKind, Node, NodeKind, ReferenceKind};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

memo_map!(FnLocalMemo, String, Option<Span>);
memo_map!(CodeBindsMemo, String, bool);
memo_map!(FnCodeMemo, String, Rc<FnCode>);
memo_map!(LocalBindingMemo, String, bool);
memo_map!(SitesMemo, String, Rc<LocalBindingSites>);

pub struct FnCode {
    code: String,
    /// Byte index of the end of each source line within `code`.
    line_ends: Vec<usize>,
}

pub struct LocalBindingSites {
    var_decls: Vec<usize>,
    fn_decls: Vec<usize>,
    arrows: Vec<usize>,
    /// The inside of each destructured parameter list (`({ document }: Props)`, `([a, b])`).
    destructured: Vec<(usize, usize)>,
}

// -- Binding patterns -------------------------------------------------------------------------

const PARAM_PAREN: &str = r"\((?:[^()]|\([^()]*\))*\)";
const PARAM_BRACE: &str = r"\{(?:[^{}]|\{[^{}]*\})*\}";
const PARAM_BRACKET: &str = r"\[(?:[^\[\]]|\[[^\[\]]*\])*\]";
const PARAM_ANGLE: &str = r"<(?!\s)(?:=>|=(?!>)|[^<>=]|<(?:=>|=(?!>)|[^<>=])*>)*>";
const PARAM_MODIFIERS: &str = r"(?:(?:public|private|protected|readonly|override)\s+)*";

fn param_part() -> String {
    format!(r"(?:=>|=(?!>)|[^,(){{}}\[\]<>=]|<(?=\s)|>(?=[\s=])|{PARAM_PAREN}|{PARAM_BRACE}|{PARAM_BRACKET}|{PARAM_ANGLE})")
}

pub struct LocalBindingPatterns {
    pub decl: Arc<Re>,
    pub fn_: Arc<Re>,
    pub param: Arc<Re>,
}

/// Parameter-list pattern binding `n`, rest parameters included. @param n: binding name pattern.
fn param_source(n: &str) -> String {
    let part = param_part();
    format!(
        r"\({JS_GAP}(?:(?:{PARAM_MODIFIERS}(?:\.\.\.{JS_GAP})?[\w$]+|{PARAM_BRACE}|{PARAM_BRACKET})(?:\s*(?:\?\s*)?:{part}+|\s*={part}+|\s*),{JS_GAP})*{PARAM_MODIFIERS}(?:\.\.\.{JS_GAP})?{n}(?![\w$])(?:\s*\??\s*:{part}*)?(?:\s*={part}*)?(?:\s*,(?:[^()]|{PARAM_PAREN})*)?\)\s*(?::[^=;{{]*)?(?:=>|\{{)"
    )
}

/// The declaration, function and parameter patterns, compiled once for every name.
struct NamedBindings {
    decl: NamedRe,
    fn_: NamedRe,
    param: NamedRe,
}

impl NamedBindings {
    /// @param flags: regex flags.
    fn new(flags: &str) -> NamedBindings {
        NamedBindings {
            decl: NamedRe::new(&format!(r"\b(?:const|let|var){JS_SEP}{JS_GAP}(?:{NAME}(?![\w$])|[{{\[][^;=]*?\b{NAME}(?![\w$])[^;=]*?[}}\]]){JS_GAP}(?:={JS_GAP}([^;\n]*))?"), flags),
            fn_: NamedRe::new(&format!(r"\b(?:function|class){JS_SEP}{JS_GAP}{NAME}(?![\w$])"), flags),
            param: NamedRe::new(&param_source(NAME), flags),
        }
    }
}

/// Declaration, function and parameter patterns binding a name. @param name: binding name; @param sticky: match only at the start position, as a scan that picks the places does.
pub fn local_binding_patterns(name: &str, sticky: bool) -> LocalBindingPatterns {
    static AT_SITES: LazyLock<NamedBindings> = LazyLock::new(|| NamedBindings::new("y"));
    static ANYWHERE: LazyLock<NamedBindings> = LazyLock::new(|| NamedBindings::new(""));
    let bindings = if sticky { &*AT_SITES } else { &*ANYWHERE };
    LocalBindingPatterns { decl: bindings.decl.with(name), fn_: bindings.fn_.with(name), param: bindings.param.with(name) }
}

/// The parameter-list pattern with a return-type annotation that may hold braces. @param name: the parameter.
/// It also takes `if (…) {` and `while (…) {` heads: PCRE2 cannot compile the lookbehind that excludes them, so `param_list_at` does.
fn param_list_regex(name: &str) -> Arc<Re> {
    static PARAM_LIST: LazyLock<NamedRe> = LazyLock::new(|| {
        let return_type = format!(r"(?::(?:[^=;{{}}()\n]|{PARAM_BRACE})*)?");
        let replaced = param_source(NAME).replacen(r"(?::[^=;{]*)?", &return_type, 1);
        NamedRe::new(&format!(r"(?=\()(?:{replaced})"), "")
    });
    PARAM_LIST.with(name)
}

/// The first parameter-list match at or after `from`, honouring the keyword-head exclusion.
fn param_list_at(re: &Re, text: &str, from: usize) -> Option<(usize, usize)> {
    let mut pos = from;
    while pos <= text.len() {
        let caps = re.captures_at(text, pos)?;
        let m = caps.get(0)?;
        let head = &text[..m.start()];
        let window_start = {
            let mut s = head.len().saturating_sub(160);
            while !head.is_char_boundary(s) {
                s += 1;
            }
            s
        };
        if !re!(r"\b(?:if|while|for|switch|with)\s*$").is_match(&head[window_start..]) {
            return Some((m.start(), m.end()));
        }
        let mut next = m.start() + 1;
        while next < text.len() && !text.is_char_boundary(next) {
            next += 1;
        }
        pos = next;
    }
    None
}

fn param_list_matches(name: &str, text: &str) -> Vec<(usize, usize)> {
    let re = param_list_regex(name);
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some((s, e)) = param_list_at(&re, text, pos) {
        out.push((s, e));
        pos = if e > s { e } else { s + 1 };
        if pos > text.len() {
            break;
        }
    }
    out
}

fn has_param_list(name: &str, text: &str) -> bool {
    param_list_at(&param_list_regex(name), text, 0).is_some()
}

// -- Function-local scope ---------------------------------------------------------------------

/// A function's source up to the end of line `line`, comments blanked.
pub fn js_function_code_through(func: &Node, file_path: &str, line: u32, ctx: &Ctx) -> String {
    let key = format!("{file_path}\0{}\0{}", func.start_line, func.end_line);
    let own = memoized::<FnCodeMemo>(ctx, key, || {
        let lines = lines_of(ctx, file_path);
        let slice: Vec<&str> = lines.iter().skip(func.start_line as usize - 1).take((func.end_line - func.start_line + 1) as usize).map(|s| s.as_str()).collect();
        let code = strip_comments_for_regex(&slice.join("\n"), "javascript");
        let mut line_ends: Vec<usize> = code.match_indices('\n').map(|(i, _)| i).collect();
        line_ends.truncate(slice.len().saturating_sub(1));
        line_ends.push(code.len());
        Rc::new(FnCode { code, line_ends })
    });
    let last = (line as i64).min(func.start_line as i64 - 1 + own.line_ends.len() as i64) - func.start_line as i64;
    if last < 0 {
        return String::new();
    }
    own.code[..own.line_ends[last as usize]].to_string()
}

/// Is `name` declared by `func` (before `line`) as a local `const`/`let`/`var` or a parameter?
/// @param name: binding name; @param func: enclosing function; @param file_path: file; @param line: line; @param ctx: context.
pub fn js_code_binds_name(name: &str, func: &Node, file_path: &str, line: u32, ctx: &Ctx) -> bool {
    let key = format!("{file_path}\0{}\0{line}\0{name}", func.start_line);
    memoized::<CodeBindsMemo>(ctx, key, || {
        let text = js_function_code_through(func, file_path, line, ctx);
        let declared = named_re!(name, format!(r"\b(?:const|let|var){JS_SEP}{JS_GAP}{NAME}(?![\w$])(?!{JS_GAP}[,\]}}])")).is_match(&text);
        declared || has_param_list(name, &text)
    })
}

/// The function that declares `name` locally, when the reference sits inside it.
pub fn js_function_local_scope(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Span> {
    if !is_js_family(r.language) || !is_js_ident(name) {
        return None;
    }
    let key = format!("{}\0{name}\0{}", r.from_node_id, r.line);
    memoized::<FnLocalMemo>(ctx, key, || {
        let func = ctx.node_by_id(&r.from_node_id)?;
        if is_callable_kind(func.kind) && func.start_line <= r.line && func.end_line >= r.line && js_code_binds_name(name, &func, &r.file_path, r.line, ctx) {
            Some(Span { start: func.start_line, end: func.end_line })
        } else {
            None
        }
    })
}

/// A declaration of `n` outside the function-local scope of the name the reference spells.
pub fn is_outside_js_local(n: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if is_calls(r) && bare_call_receiver(r, ctx).is_some() {
        return false;
    }
    match js_function_local_scope(&r.reference_name, r, ctx) {
        Some(scope) => !(n.file_path == r.file_path && n.start_line >= scope.start && n.start_line <= scope.end),
        None => false,
    }
}

// -- Block and body scanners (UTF-16 unit slices, as the offsets they work with are) ------------

fn u(c: char) -> u16 {
    c as u16
}

fn unit_is_space(c: u16) -> bool {
    char::from_u32(c as u32).is_some_and(is_js_space)
}

fn unit_is_word(c: u16) -> bool {
    c < 128 && ((c as u8).is_ascii_alphanumeric() || c == u('_'))
}

pub fn js_block_end(code: &[u16], at: usize) -> usize {
    let mut depth: i64 = 0;
    for (i, &c) in code.iter().enumerate().skip(at) {
        if c == u('{') {
            depth += 1;
        } else if c == u('}') {
            depth -= 1;
            if depth < 0 {
                return i;
            }
        }
    }
    code.len()
}

pub fn js_block_open_at_end(code: &[u16], at: usize) -> bool {
    js_block_end(code, at) == code.len()
}

pub(super) fn operand_end(c: u16) -> bool {
    unit_is_word(c) || [u('$'), u(')'), u(']'), u('}'), u('\''), u('"'), u('`')].contains(&c)
}

pub(super) fn operand_start(c: u16) -> bool {
    unit_is_word(c) || [u('$'), u('\''), u('"'), u('`')].contains(&c)
}

pub fn js_body_end(code: &[u16], at: usize) -> usize {
    let mut i = at;
    while i < code.len() && unit_is_space(code[i]) {
        i += 1;
    }
    if code.get(i) == Some(&u('{')) {
        return js_block_end(code, i + 1);
    }
    let mut depth: i64 = 0;
    while i < code.len() {
        let c = code[i];
        if c == u('(') || c == u('[') || c == u('{') {
            depth += 1;
        } else if c == u(')') || c == u(']') || c == u('}') {
            depth -= 1;
            if depth < 0 {
                return i;
            }
        } else if depth == 0 && (c == u(',') || c == u(';')) {
            return i;
        } else if depth == 0 && c == u('\n') {
            let mut before = i as i64 - 1;
            while before >= 0 && unit_is_space(code[before as usize]) {
                before -= 1;
            }
            let mut after = i + 1;
            while after < code.len() && unit_is_space(code[after]) {
                after += 1;
            }
            if before >= 0 && operand_end(code[before as usize]) && (after == code.len() || operand_start(code[after])) {
                return i;
            }
            i = after - 1;
        }
        i += 1;
    }
    code.len()
}

pub fn js_body_open_at_end(code: &[u16], at: usize) -> bool {
    js_body_end(code, at) == code.len()
}

fn js_for_statement_open_at_end(code: &[u16], at: usize) -> bool {
    let mut depth: i64 = 0;
    for (i, &c) in code.iter().enumerate().skip(at) {
        if c == u('(') || c == u('[') || c == u('{') {
            depth += 1;
        } else if c == u(')') || c == u(']') || c == u('}') {
            depth -= 1;
            if depth < 0 {
                return c == u(')') && js_body_open_at_end(code, i + 1);
            }
        }
    }
    true
}

/// `blankStringContents(text)` with regex-literal bodies blanked too, as UTF-16 units.
pub fn blanked_code_units(text: &str, strip_language: Option<&str>) -> Vec<u16> {
    let source = match strip_language {
        Some(lang) => strip_comments_for_regex(text, lang),
        None => text.to_string(),
    };
    let mut regexes: Vec<usize> = Vec::new();
    let blanked = blank_string_contents(&source, Some(&mut regexes));
    let mut units: Vec<u16> = blanked.encode_utf16().collect();
    let mut k = 0;
    while k + 1 < regexes.len() {
        let (from, to) = (regexes[k] + 1, regexes[k + 1].min(units.len()));
        for slot in units.iter_mut().take(to).skip(from) {
            *slot = u(' ');
        }
        k += 2;
    }
    units
}

/// `text.slice(from, to)` where the bounds are byte positions that may fall inside a character.
pub fn safe_slice(text: &str, from: usize, to: usize) -> &str {
    let mut a = from.min(text.len());
    while a < text.len() && !text.is_char_boundary(a) {
        a += 1;
    }
    let mut b = to.min(text.len());
    while b > 0 && !text.is_char_boundary(b) {
        b -= 1;
    }
    if a >= b {
        ""
    } else {
        &text[a..b]
    }
}

/// Does an open declaration of `name` enclose the reference (inner block, parameter list, arrow)?
/// @param name: binding name; @param func: enclosing function; @param r: reference; @param ctx: context.
fn js_binding_encloses_reference(name: &str, func: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let through = js_function_code_through(func, &r.file_path, r.line, ctx);
    let line_start = through.rfind('\n').map_or(0, |p| p + 1);
    let tail = utf16_prefix(&through[line_start..], r.column as usize);
    let cut = format!("{}{}", &through[..line_start], tail);
    if utf16_len(&cut) > 100_000 {
        return false;
    }
    let units = blanked_code_units(&cut, None);
    let code = String::from_utf16_lossy(&units);
    let unit_at = |byte: usize| utf16_len(&code[..byte]);
    let declaration = named_re!(
        name,
        format!(
            r#"\b(?:(?:const|let|var){JS_SEP}{JS_GAP}{NAME}(?![\w$])(?!{JS_GAP}[,\]}}])({JS_GAP}={JS_GAP}(?:await(?![\w$]){JS_GAP})?(?:import{JS_GAP}\(|require{JS_GAP}\((?!(?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)(?:{}|(?:{JS_GAP}(?:(?:\?\.)|\.){JS_GAP}[A-Za-z_$][\w$]*|{JS_GAP}(?:\?\.)?{JS_GAP}\[[^\]\n]*\]){{2}}))))?|(?:function|class){JS_SEP}{JS_GAP}{NAME}(?![\w$]))"#,
            js_called_require_tail()
        )
    );
    for m in declaration.captures_iter(&code) {
        if m.text(1).is_some() {
            continue;
        }
        let at = m.get(0).map_or(0, |g| g.start());
        let in_for_head = re!(r"\bfor\s*(?:await\s*)?\(\s*$").is_match(safe_slice(&code, at.saturating_sub(16), at));
        let open = if in_for_head { js_for_statement_open_at_end(&units, unit_at(at)) } else { js_block_open_at_end(&units, unit_at(at)) };
        if open {
            return true;
        }
    }
    for (_, end) in param_list_matches(name, &code) {
        let end_unit = unit_at(end);
        let opens_block = end_unit > 0 && units.get(end_unit - 1) == Some(&u('{'));
        let open = if opens_block { js_block_open_at_end(&units, end_unit) } else { js_body_open_at_end(&units, end_unit) };
        if open {
            return true;
        }
    }
    let lone = named_re!(name, format!(r"(^|[(,=\[{{?:]|=>|\b(?:return|async|default|yield|await))\s*{NAME}\s*=>"));
    for m in lone.captures_iter(&code) {
        let whole = m.get(0).unwrap();
        if m.text(1) == Some(":") && re!(r"\)\s*$").is_match(safe_slice(&code, whole.start().saturating_sub(200), whole.start())) {
            continue;
        }
        if js_body_open_at_end(&units, unit_at(whole.end())) {
            return true;
        }
    }
    false
}

/// A resolved reference whose target a local binding of the same name in an enclosing scope shadows.
pub fn is_import_shadowed_by_js_binding(result: &ResolvedRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let kind_ok = matches!(
        r.reference_kind,
        ReferenceKind::Edge(EdgeKind::Calls | EdgeKind::References | EdgeKind::Instantiates) | ReferenceKind::FunctionRef
    );
    if !is_js_family(r.language) || !kind_ok {
        return false;
    }
    // A member call, `stream.onAbort()`, is answered through the import of its receiver, which is
    // read where the call is written as a bare name is (upstream 34ce0f49, their #2953).
    if !re!(r"^[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)*$").is_match(&r.reference_name) {
        return false;
    }
    let name = r.reference_name.split('.').next().unwrap_or("");
    let member = name.len() < r.reference_name.len();
    if member && !is_calls(r) {
        return false;
    }
    let Some(target) = ctx.node_by_id(&result.target_node_id) else { return false };
    // (A parameter or local is a value: it hides no interface or type alias, `let coords: Bounds`.)
    if (!member && target.name != name) || matches!(target.kind, NodeKind::Interface | NodeKind::TypeAlias) {
        return false;
    }
    if member && !ctx.get_import_mappings(&r.file_path, r.language).iter().any(|m| m.local_name == name) {
        return false;
    }
    // No function binds a name its file never does (read once per file and name).
    if !is_locally_bound_js_name(name, &r.file_path, ctx) {
        return false;
    }
    if !member && is_calls(r) && bare_call_receiver(r, ctx).is_some() {
        return false;
    }
    js_binding_around_reference(name, r, ctx, Some(&*target))
}

/// Whether a binding of `name` holds at a JS/TS reference in the function it is made in or in any function around that one, read innermost first, each through `js_binding_encloses_reference`. A function holding `target`, the declaration the import resolved to, ends the walk: what it binds is that.
/// @param name: the name; @param r: the reference; @param ctx: resolution context; @param target: the declaration.
pub(crate) fn js_binding_around_reference(name: &str, r: &UnresolvedRef, ctx: &Ctx, target: Option<&Node>) -> bool {
    if let Some(file) = names_of(&r.file_path, ctx) {
        return file.hides(name, (r.line, r.column), target.filter(|t| t.file_path == r.file_path).map(|t| t.start_line), is_module_value);
    }
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let mut scopes: Vec<&NodeRef> = nodes
        .iter()
        .filter(|n| {
            matches!(n.kind, NodeKind::Function | NodeKind::Method)
                && (n.start_line < r.line || (n.start_line == r.line && n.start_column <= r.column))
                && (n.end_line > r.line || (n.end_line == r.line && n.end_column >= r.column))
        })
        .collect();
    scopes.sort_by(|a, b| {
        (a.end_line.saturating_sub(a.start_line)).cmp(&b.end_line.saturating_sub(b.start_line)).then(b.start_line.cmp(&a.start_line))
    });
    for func in scopes {
        if let Some(target) = target {
            if target.file_path == r.file_path && target.start_line >= func.start_line && target.start_line <= func.end_line {
                return false;
            }
        }
        if js_binding_encloses_reference(name, func, r, ctx) {
            return true;
        }
    }
    false
}

// -- File-wide binding scan -------------------------------------------------------------------

fn local_binding_sites(file_path: &str, source: &str, ctx: &Ctx) -> Rc<LocalBindingSites> {
    memoized::<SitesMemo>(ctx, file_path.to_string(), || {
        let var_decls = re!(r"\b(?:const|let|var)\s", "g").captures_iter(source).filter_map(|c| c.get(0).map(|m| m.start())).collect();
        let fn_decls = re!(r"\b(?:function|class)\s", "g").captures_iter(source).filter_map(|c| c.get(0).map(|m| m.start())).collect();
        let arrows = source.match_indices("=>").map(|(i, _)| i).collect();
        Rc::new(LocalBindingSites { var_decls, fn_decls, arrows, destructured: destructured_param_spans(source) })
    })
}

/// The inside of every `(` + `{…}` or `[…]` + optional `: Type` + `)` in `source`, tried at each
/// `(` so that overlapping candidates are all found. A name between those brackets is what the
/// per-name pattern `\(\s*(?:\{[^{}]*\bNAME\b[^{}]*\}|\[[^\[\]]*\bNAME\b[^\[\]]*\])\s*(?::[^)=]*)?\)`
/// matched; collecting the spans once per file spares compiling that pattern for every name
/// (BUG-303).
fn destructured_param_spans(source: &str) -> Vec<(usize, usize)> {
    let at = re!(r"\(\s*(?:\{([^{}]*)\}|\[([^\[\]]*)\])\s*(?::[^)=]*)?\)", "y");
    source
        .match_indices('(')
        .filter_map(|(i, _)| {
            let caps = at.captures_at(source, i)?;
            caps.get(1).or_else(|| caps.get(2)).map(|m| (m.start(), m.end()))
        })
        .collect()
}

/// Does `name` occur in `source[start..end]` where `\bname\b` would find it (JavaScript's ASCII
/// word characters)? A span is bounded by brackets, so its edges read as non-word on both sides.
fn has_word_in(source: &str, (start, end): (usize, usize), name: &str) -> bool {
    let is_word = |b: Option<u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    let bytes = source.as_bytes();
    let (first, last) = (name.as_bytes().first().copied(), name.as_bytes().last().copied());
    source[start..end].match_indices(name).any(|(i, _)| {
        let at = start + i;
        let before = at.checked_sub(1).map(|j| bytes[j]);
        let after = bytes.get(at + name.len()).copied();
        is_word(before) != is_word(first) && is_word(last) != is_word(after)
    })
}

/// Whitespace and comments between JS tokens, for the called-require patterns below.
pub(crate) const JS_GAP: &str = r"\s*(?:(?:/\*[\s\S]*?\*/|//[^\n\r\u2028\u2029]*(?:\n|\r\n?|\u2028|\u2029|$))\s*)*";

/// One required separator after a JS keyword: whitespace or a comment, never nothing.
pub(crate) const JS_SEP: &str = r"(?:\s|/\*[\s\S]*?\*/|//[^\n\r\u2028\u2029]*(?:\n|\r\n?|\u2028|\u2029|$))";

/// A plain, compound (including `**=`, `>>>=`, `&&=`) or update assignment operator, never `==` or `=>`.
pub(crate) const JS_ASSIGN_OP: &str = r"(?:(?:\*\*|<<|>>>?|&&|\|\||\?\?|[+\-*/%&|^])?=(?![=>])|\+\+|--)";

/// A template-literal require specifier, capturing its text; a `${…}` part stays in the capture, so it resolves to no module and the result abstains.
pub(crate) const JS_TEMPLATE_SPECIFIER: &str = r"`((?:[^`\\$]|\$(?!\{)|\\.|\$\{[^{}]*\})*)`";

/// The tail that calls a required module on the spot: member chain, optional or commented call, or tagged template.
pub(crate) fn js_called_require_tail() -> String {
    format!(
        r"{JS_GAP}(?:(?:\?\.|\.){JS_GAP}[A-Za-z_$][\w$]*{JS_GAP}|(?:\?\.)?{JS_GAP}\[[^\]\n]*\]{JS_GAP})*(?:\?\.)?{JS_GAP}(?:\(|`)"
    )
}

/// A value that binds an import: a relative require called on the spot, or read past a member, is a plain local; a package require stays bound to the package; a static concatenation of string or template parts (an empty first part included) binds as its joined specifier, and any other computed specifier is a plain local of unknown module. On blanked code every called require is plain, which can only lose a package edge.
/// @param text: declaration value text; @param blanked_specifier: specifier contents are blanked.
pub(crate) fn js_import_binding_value(text: &str, blanked_specifier: bool) -> bool {
    static WRITTEN: LazyLock<ImportValue> = LazyLock::new(|| ImportValue::new(r#"(?:'\.[^'\n]*'|"\.[^"\n]*"|`\.(?:[^`\\$]|\\.|\$(?!\{))*`)"#));
    static BLANKED: LazyLock<ImportValue> = LazyLock::new(|| ImportValue::new(SPECIFIER_PART));
    let value = if blanked_specifier { &*BLANKED } else { &*WRITTEN };
    !value.called.is_match(text) && !value.chained.is_match(text) && value.bound.is_match(text)
}

/// A string or a template without a substitution, as a specifier is written.
const SPECIFIER_PART: &str = r#"(?:'[^'\n]*'|"[^"\n]*"|`(?:[^`\\$]|\\.|\$(?!\{))*`)"#;

/// The patterns `js_import_binding_value` reads a value with.
struct ImportValue {
    /// A relative require called on the spot.
    called: Re,
    /// A relative require read past a member.
    chained: Re,
    /// An import or a require.
    bound: Re,
}

impl ImportValue {
    /// @param relative: the first part of a relative specifier.
    fn new(relative: &str) -> ImportValue {
        let concat = format!(r"(?:{JS_GAP}\+{JS_GAP}{SPECIFIER_PART})*");
        let empty = r#"(?:''|""|``)"#;
        let require = format!(r"^{JS_GAP}(?:await(?![\w$]){JS_GAP})?require{JS_GAP}\({JS_GAP}(?:{relative}{concat}|{empty}(?:{JS_GAP}\+{JS_GAP}{empty})*{JS_GAP}\+{JS_GAP}{relative}{concat}){JS_GAP}\)");
        ImportValue {
            called: Re::new(&format!("{require}{}", js_called_require_tail()), ""),
            chained: Re::new(&format!(r"{require}(?:{JS_GAP}(?:(?:\?\.)|\.){JS_GAP}[A-Za-z_$][\w$]*|{JS_GAP}(?:\?\.)?{JS_GAP}\[[^\]\n]*\]){{2}}"), ""),
            bound: Re::new(&format!(r"^{JS_GAP}(?:await(?![\w$]){JS_GAP})?(?:import{JS_GAP}\(|require{JS_GAP}\({JS_GAP}{SPECIFIER_PART}{concat}{JS_GAP}\))"), ""),
        }
    }
}

/// A bracket still open while code is read forward.
struct OpenBracket {
    paren: bool,
    /// The `{` or `[` of the outermost pattern this one can be part of.
    outermost: usize,
    /// A `;` followed at this level, so it is a block and no pattern.
    block: bool,
}

/// The brackets still open while code is read forward, to name the outermost pattern around an offset.
#[derive(Default)]
struct PatternNesting {
    read: usize,
    /// The last byte read that is not white space.
    last: u8,
    open: Vec<OpenBracket>,
}

impl PatternNesting {
    /// The `{` or `[` that opens the outermost pattern `at` can be a target of. Offsets must be asked in rising order.
    /// @param code: blanked code; @param at: byte offset of a name.
    fn outermost_open(&mut self, code: &[u8], at: usize) -> Option<usize> {
        for (i, &c) in code.iter().enumerate().take(at).skip(self.read) {
            match c {
                b'{' | b'[' => {
                    let outermost = self.enclosing_pattern().unwrap_or(i);
                    self.open.push(OpenBracket { paren: false, outermost, block: false });
                }
                b'(' => self.open.push(OpenBracket { paren: true, outermost: i, block: false }),
                b'}' | b']' | b')' => {
                    self.open.pop();
                }
                b';' => {
                    if let Some(inner) = self.open.last_mut() {
                        inner.block = true;
                    }
                }
                _ => {}
            }
            if !c.is_ascii_whitespace() {
                self.last = c;
            }
        }
        self.read = at;
        self.enclosing_pattern()
    }

    /// The outermost pattern the next thing read is a target of: one follows `{`, `[`, `,`, `:` or `...`, never a default's `=`, a call or a function head.
    fn enclosing_pattern(&self) -> Option<usize> {
        let inner = self.open.last().filter(|b| !b.paren && !b.block)?;
        matches!(self.last, b'{' | b'[' | b',' | b':' | b'.').then_some(inner.outermost)
    }
}

/// Whether the pattern opening at `open` is assigned as a whole: `{ a } = value`, `for ([a] of list)`, and no declaration's.
/// @param code: blanked code; @param open: byte offset of its `{` or `[`.
fn js_pattern_assigned(code: &str, open: usize) -> bool {
    let head = code[..open].trim_end();
    let declared = ["const", "let", "var"].iter().any(|kw| {
        head.ends_with(kw)
            && head[..head.len() - kw.len()].chars().last().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
    });
    if declared {
        return false;
    }
    let (open_c, close_c) = if code.as_bytes()[open] == b'{' { ('{', '}') } else { ('[', ']') };
    let mut depth = 0i32;
    let mut close = None;
    for (i, c) in code[open..].char_indices() {
        match c {
            x if x == open_c => depth += 1,
            x if x == close_c => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else { return false };
    let tail = code[close + 1..].trim_start();
    (tail.starts_with('=') && !tail.starts_with("==") && !tail.starts_with("=>"))
        || (re!(r"^(?:of|in)(?![\w$])").is_match(tail) && re!(r"\bfor\s*(?:await\s*)?\($").is_match(head))
}

/// Byte offsets where `name` is assigned in blanked code: plain, compound, update, `for`-of/`in`, or in a destructuring pattern assigned as a whole; declaration initializers included, callers filter their own.
/// @param code: blanked code; @param name: binding name.
pub(crate) fn js_name_reassigned_at(code: &str, name: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for pattern in [
        named_re!(name, format!(r"(?<![\w$.]){NAME}(?![\w$]){JS_GAP}{JS_ASSIGN_OP}")),
        named_re!(name, format!(r"(?:\+\+|--){JS_GAP}{NAME}(?![\w$])")),
        named_re!(name, format!(r"\bfor\s*(?:await\s*)?\({JS_GAP}{NAME}(?![\w$]){JS_SEP}{JS_GAP}(?:of|in)\b")),
    ] {
        for m in pattern.captures_iter(code) {
            let whole = m.get(0).unwrap();
            out.push(whole.start() + whole.as_str().find(name).unwrap_or(0));
        }
    }
    let bytes = code.as_bytes();
    let mut nesting = PatternNesting::default();
    let mut last: Option<(usize, bool)> = None;
    let mut search = 0usize;
    while let Some(rel) = code[search..].find(name) {
        let at = search + rel;
        search = at + name.chars().next().map_or(1, char::len_utf8);
        let before = code[..at].chars().last();
        let after = code[at + name.len()..].chars().next();
        let rest = code[..at].trim_end().ends_with("...");
        if matches!(before, Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '$' || (c == '.' && !rest))
            || after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        {
            continue;
        }
        let prev = code[..at].trim_end();
        if code[at + name.len()..].trim_start().starts_with(':') && (prev.ends_with('{') || prev.ends_with(',')) {
            continue;
        }
        let Some(open) = nesting.outermost_open(bytes, at) else { continue };
        let assigned = match last {
            Some((seen, assigned)) if seen == open => assigned,
            _ => js_pattern_assigned(code, open),
        };
        last = Some((open, assigned));
        if assigned {
            out.push(at);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// The `(` that opens the innermost unclosed parenthesis before `at`, within 2000 units.
fn enclosing_open_paren(source: &str, at: usize) -> Option<usize> {
    let mut depth: i64 = 0;
    let mut back = 0usize;
    for (i, c) in source[..at].char_indices().rev() {
        back += c.len_utf16();
        if back > 2000 {
            break;
        }
        match c {
            ')' | ']' | '}' => depth += 1,
            '(' | '[' | '{' => {
                if depth == 0 {
                    return if c == '(' { Some(i) } else { None };
                }
                depth -= 1;
            }
            ';' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Whether a local binding of `name` exists at the collected sites.
/// @param source: file source; @param name: binding name; @param sites: collected sites.
fn binds_at_sites(source: &str, name: &str, sites: &LocalBindingSites) -> bool {
    let patterns = local_binding_patterns(name, true);
    // A destructured parameter (`({ document }: Props)`) binds its members too.
    if sites.destructured.iter().any(|&span| has_word_in(source, span, name)) {
        return true;
    }
    let mut from = 0usize;
    for &at in &sites.var_decls {
        if at < from {
            continue;
        }
        let Some(m) = patterns.decl.captures_at(source, at) else { continue };
        let whole = m.get(0).unwrap();
        from = at + (whole.end() - whole.start());
        if !js_import_binding_value(m.text(1).unwrap_or(""), false) {
            return true;
        }
    }
    for &at in &sites.fn_decls {
        if patterns.fn_.captures_at(source, at).is_some() {
            return true;
        }
    }
    let mut tried: Option<usize> = None;
    let mut search = 0usize;
    while let Some(rel) = source[search..].find(name) {
        let at = search + rel;
        search = at + 1;
        while search < source.len() && !source.is_char_boundary(search) {
            search += 1;
        }
        let Some(open) = enclosing_open_paren(source, at) else { continue };
        if tried == Some(open) {
            continue;
        }
        tried = Some(open);
        if patterns.param.captures_at(source, open).is_some() {
            return true;
        }
    }
    let bytes = source.as_bytes();
    for &arrow in &sites.arrows {
        let mut end = arrow;
        while end > 0 && matches!(bytes[end - 1], b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r') {
            end -= 1;
        }
        let Some(start) = end.checked_sub(name.len()) else { continue };
        if source.get(start..).is_some_and(|s| s.starts_with(name)) {
            let prev = if start == 0 { None } else { Some(bytes[start - 1]) };
            if prev.is_none_or(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.'))) {
                return true;
            }
        }
    }
    false
}

/// Whether a local binding of `name` exists anywhere in the source.
/// @param source: file source; @param name: binding name.
fn binds_anywhere(source: &str, name: &str) -> bool {
    let patterns = local_binding_patterns(name, false);
    for m in patterns.decl.captures_iter(source) {
        if !js_import_binding_value(m.text(1).unwrap_or(""), false) {
            return true;
        }
    }
    patterns.fn_.is_match(source) || patterns.param.is_match(source) || named_re!(name, format!(r"(?:^|[^\w$.]){NAME}\s*=>")).is_match(source)
}

/// The names of a script that is parsed without an error. @param file_path: the script; @param ctx: resolution context.
fn names_of(file_path: &str, ctx: &Ctx) -> Option<Arc<SourceFile>> {
    let checker = Checker::new(ctx);
    checker.file(checker.file_id(file_path)).filter(|file| file.ast.is_whole)
}

/// Whether a declared value, as written, is a module. @param value: the value.
fn is_module_value(value: &str) -> bool {
    js_import_binding_value(value, false)
}

/// Does the file declare `name` locally anywhere (a `const`, a function, a parameter)? @param name: the name; @param file_path: the file; @param ctx: resolution context.
pub fn is_locally_bound_js_name(name: &str, file_path: &str, ctx: &Ctx) -> bool {
    if let Some(file) = names_of(file_path, ctx) {
        return file.declares(name, is_module_value);
    }
    memoized::<LocalBindingMemo>(ctx, format!("{file_path}\0{name}"), || {
        let source = ctx.read_file(file_path).map(|s| s.to_string()).unwrap_or_default();
        let simple = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
        if simple {
            binds_at_sites(&source, name, &local_binding_sites(file_path, &source, ctx))
        } else {
            binds_anywhere(&source, name)
        }
    })
}

/// The enclosing function of `r`, as the node the matchers see.
pub fn enclosing_function(r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    ctx.node_by_id(&r.from_node_id).filter(|f| is_callable_kind(f.kind) && f.start_line <= r.line && f.end_line >= r.line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_jsre::escape_regex;

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn a_parameter_list_pattern_finds_an_arrow_function_head() {
        assert!(has_param_list("x", "const f = (x) => x + 1;"));
        assert!(has_param_list("x", "function f(a, x: number = 3): void {"));
        assert!(!has_param_list("x", "call(x)"));
    }

    #[test]
    fn a_keyword_head_is_not_a_parameter_list() {
        assert!(!has_param_list("x", "if (x) {"));
        assert!(!has_param_list("x", "while  (x) {"));
        assert!(has_param_list("x", "function f(x) {"));
    }

    #[test]
    fn a_name_is_reassigned_only_where_a_pattern_or_an_operator_writes_it() {
        let cases: &[(&str, &[usize])] = &[
            ("a = 1; b == a; a++; --a; a ||= 2; a => a", &[0, 15, 22, 25]),
            ("({ x: { a } } = v); f({ a }); [a] = w", &[8, 31]),
            ("for ([a] of l) {} for (a in o) {} const { a } = q", &[6, 23]),
            ("({ b = f(1), a } = v)", &[13]),
            ("[b = () => { g(a) }, ...a] = v", &[24]),
            ("({ b = a, c = { a }, d = [a] } = v)", &[]),
            ("{ let c; g(a); [a, c] = v }", &[16]),
            ("{ a } if (x) { a } x = { a }", &[]),
        ];
        for (code, want) in cases {
            assert_eq!(js_name_reassigned_at(code, "a"), *want, "{code}");
        }
    }

    #[test]
    fn block_ends_track_braces() {
        let open = units("{ a { b } c ");
        assert_eq!(js_block_end(&open, 1), open.len());
        let closed = units("a } rest");
        assert_eq!(js_block_end(&closed, 0), 2);
    }

    #[test]
    fn a_statement_body_ends_at_a_comma_or_semicolon() {
        let code = units("a + b; rest");
        assert_eq!(js_body_end(&code, 0), 5);
        let open = units("{ still open");
        assert!(js_body_open_at_end(&open, 0));
    }

    /// A sticky binding pattern matches only where it is asked to.
    #[test]
    fn a_sticky_binding_pattern_matches_only_at_its_start() {
        let sticky = local_binding_patterns("second", true);
        let src = "const x = 1;\nfunction f(a, second) {}\n";
        assert!(sticky.param.captures_at(src, src.find("(a").unwrap()).is_some());
        assert!(sticky.param.captures_at(src, 0).is_none());
    }

    /// BUG-303: the per-file spans answer exactly as v0.0.10's per-name pattern did.
    #[test]
    fn destructured_param_check_matches_the_per_name_pattern() {
        let cases: &[(&str, &[&str])] = &[
            ("function f({ document }: Props) {}", &["document", "Props", "f"]),
            ("const g = ({ a, b }) => a;", &["a", "b", "g", "ab"]),
            ("const h = ([first, second]) => first;", &["first", "second", "irst"]),
            ("call({ x: 1 })", &["x", "call"]),
            ("f({ a = 1 }: T = {})", &["a", "T"]),
            ("f({ ab, cd })", &["a", "ab", "b", "cd", "c"]),
            ("f({ $a, b$ })", &["$a", "a", "b$", "b"]),
            ("f({ x$a })", &["$a", "x$a", "x"]),
            ("f({ a } , b)", &["a", "b"]),
            ("f(\n  { a }\n)", &["a"]),
            ("f({ a: { b } })", &["a", "b"]),
            ("f({ a }: X ({ b })", &["a", "b", "X"]),
            ("f({ a = g([b]) })", &["a", "b", "g"]),
            ("f([ x }) more ] )", &["x", "more"]),
            ("f({ é, a })", &["a", "é"]),
            ("é({ ok })", &["ok"]),
            ("f({ a\n}: {\n b })", &["a", "b"]),
            ("(  [a, [b]] )", &["a", "b"]),
            ("no parens { a } [ b ]", &["a", "b"]),
            ("", &["a"]),
        ];
        for (source, names) in cases {
            let spans = destructured_param_spans(source);
            for name in *names {
                let n = escape_regex(name);
                let per_name =
                    Re::new(&format!(r"\(\s*(?:\{{[^{{}}]*\b{n}\b[^{{}}]*\}}|\[[^\[\]]*\b{n}\b[^\[\]]*\])\s*(?::[^)=]*)?\)"), "m");
                let spanned = spans.iter().any(|&span| has_word_in(source, span, name));
                assert_eq!(spanned, per_name.is_match(source), "{name:?} in {source:?}");
            }
        }
    }

    #[test]
    fn local_declarations_are_found_by_the_site_scan() {
        let src = "const x = 1;\nfunction g() { const y = require('y'); }";
        let sites = LocalBindingSites {
            var_decls: re!(r"\b(?:const|let|var)\s", "g").captures_iter(src).filter_map(|c| c.get(0).map(|m| m.start())).collect(),
            fn_decls: re!(r"\b(?:function|class)\s", "g").captures_iter(src).filter_map(|c| c.get(0).map(|m| m.start())).collect(),
            arrows: Vec::new(),
            destructured: destructured_param_spans(src),
        };
        assert!(binds_at_sites(src, "x", &sites));
        assert!(binds_at_sites(src, "g", &sites));
        assert!(!binds_at_sites(src, "y", &sites));
    }
}
