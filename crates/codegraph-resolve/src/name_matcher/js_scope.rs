//! Does a JavaScript/TypeScript name resolve to something declared inside the function that uses
//! it (a `const`, a parameter, an inner `function`) rather than to the project symbol of the same
//! name? — the local-binding scans of `src/resolution/name-matcher.ts`.

use super::calls::bare_call_receiver;
use super::util::*;
use crate::ctx::Ctx;
use crate::types::{NodeRef, ResolvedRef, UnresolvedRef};
use codegraph_extract::strip_comments::{blank_string_contents, strip_comments_for_regex};
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::jscompat::{is_js_space, utf16_len, utf16_prefix};
use codegraph_types::{EdgeKind, Node, NodeKind, ReferenceKind};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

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
memo_map!(PatternBindingsMemo, String, Rc<(String, Vec<JsPatternBinding>)>);

pub struct FnCode {
    code: String,
    /// Byte index of the end of each source line within `code`.
    line_ends: Vec<usize>,
}

pub struct LocalBindingSites {
    var_decls: Vec<usize>,
    fn_decls: Vec<usize>,
    arrows: Vec<usize>,
    /// Names introduced by a declaration or parameter binding pattern anywhere
    /// in the file. Rename sources, default references, computed keys and
    /// type-only names are not introduced names.
    pattern_names: HashSet<String>,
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

fn param_source(n: &str) -> String {
    let part = param_part();
    // A destructured parameter binds the name it introduces: shorthand
    // (`{ helper }`), a rename target (`{ other: helper }`), a rest
    // (`...helper`) or an array element (`[helper]`). A rename source
    // (`{ helper: other }`) binds the other name, not this one.
    let destructured = format!(
        r"(?:\{{\s*(?:[^{{}}]*?,\s*)?(?:[\w$]+\s*:\s*(?:\{{\s*(?:[^{{}}]*?,\s*)?(?:[\w$]+\s*:\s*|\.\.\.\s*)?)?|\.\.\.\s*)?{n}(?![\w$])\s*(?=[,}}=])[^{{}}]*\}}+|\[\s*(?:[^\]]*?,\s*)?(?:\{{\s*(?:[^{{}}]*?,\s*)?(?:[\w$]+\s*:\s*|\.\.\.\s*)?|\.\.\.\s*)?{n}(?![\w$])\s*(?=[,\]}}])[^\]]*\])"
    );
    format!(
        r"\(\s*(?:(?:{PARAM_MODIFIERS}(?:\.\.\.)?[\w$]+|{PARAM_BRACE}|{PARAM_BRACKET})(?:\s*(?:\?\s*)?:{part}+|\s*={part}+|\s*),\s*)*(?:{PARAM_MODIFIERS}{n}(?![\w$])|{destructured})(?:\s*\??\s*:{part}*)?(?:\s*={part}*)?(?:\s*,(?:[^()]|{PARAM_PAREN})*)?\)\s*(?::[^=;{{]*)?(?:=>|\{{)"
    )
}

pub fn local_binding_patterns(name: &str, flags: &str) -> LocalBindingPatterns {
    // A sticky pattern is only tried at the sites the scan picks, a few per name: compiling it to
    // machine code costs more than those matches gain (BUG-307).
    let cached = |source: &str| if flags.contains('y') { Re::cached_interpreted(source, flags) } else { Re::cached(source, flags) };
    let n = escape_regex(name);
    LocalBindingPatterns {
        decl: cached(&format!(r"\b(?:const|let|var)\s+(?:{n}(?![\w$])|[{{\[][^;]*?\b{n}(?![\w$])[^;]*?[}}\]])\s*(?:=\s*([^;\n]*))?")),
        fn_: cached(&format!(r"\b(?:function|class)\s+{n}(?![\w$])")),
        param: cached(&param_source(&n)),
    }
}

/// The parameter-list pattern with a return-type annotation that may hold braces, minus the
/// `if (…) {` / `while (…) {` heads the TypeScript source excludes with a variable-length
/// lookbehind (which PCRE2 cannot compile; `param_list_at` applies it as a filter).
fn param_list_regex(name: &str) -> Arc<Re> {
    let n = escape_regex(name);
    let source = param_source(&n);
    let return_type = format!(r"(?::(?:[^=;{{}}()\n]|{PARAM_BRACE})*)?");
    let replaced = source.replacen(r"(?::[^=;{]*)?", &return_type, 1);
    Re::cached(&format!(r"(?=\()(?:{replaced})"), "")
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

#[cfg(test)]
fn has_param_list(name: &str, text: &str) -> bool {
    param_list_at(&param_list_regex(name), text, 0).is_some()
}

// -- Binding-pattern parser -------------------------------------------------------------------
//
// The regular expressions above are deliberately shallow. They cannot tell a
// name a destructuring pattern introduces from a rename source, a default
// reference, a computed key or a type-only name once patterns nest, so the
// shadow checks use this small balanced parser for declaration and parameter
// patterns. Callers pass code with comments and string contents blanked.

#[derive(Debug, Clone)]
pub struct JsPatternBinding {
    /// Declaration keyword, or the opening parenthesis of a parameter list.
    start: usize,
    pattern_start: usize,
    pattern_end: usize,
    /// End of the declarator, or just after the parameter list's `=>` / `{`.
    end: usize,
    var: bool,
    initializer: bool,
    import_initializer: bool,
    arrow: bool,
    names: Vec<String>,
}

fn skip_js_ws(code: &str, mut pos: usize) -> usize {
    while pos < code.len() {
        let c = code[pos..].chars().next().unwrap();
        if !c.is_whitespace() {
            break;
        }
        pos += c.len_utf8();
    }
    pos
}

fn js_ident_at(code: &str, pos: usize) -> Option<(&str, usize)> {
    let mut chars = code[pos..].char_indices();
    let (_, first) = chars.next()?;
    if !(first.is_alphabetic() || first == '_' || first == '$') {
        return None;
    }
    let mut end = pos + first.len_utf8();
    for (offset, c) in chars {
        if !(c.is_alphanumeric() || c == '_' || c == '$') {
            break;
        }
        end = pos + offset + c.len_utf8();
    }
    Some((&code[pos..end], end))
}

fn prev_js_token(code: &str, pos: usize) -> Option<(usize, usize)> {
    let mut end = pos.min(code.len());
    while end > 0 {
        let c = code[..end].chars().next_back().unwrap();
        if !c.is_whitespace() {
            break;
        }
        end -= c.len_utf8();
    }
    if end == 0 {
        return None;
    }
    let mut start = end;
    while start > 0 {
        let c = code[..start].chars().next_back().unwrap();
        if !(c.is_alphanumeric() || c == '_' || c == '$') {
            break;
        }
        start -= c.len_utf8();
    }
    if start == end {
        let c = code[..end].chars().next_back().unwrap();
        start = end - c.len_utf8();
    }
    Some((start, end))
}

/// Skip an expression until a stop byte at delimiter depth zero. The stop
/// byte itself is not consumed.
fn skip_js_expression(code: &str, mut pos: usize, stops: &[u8]) -> usize {
    let bytes = code.as_bytes();
    let mut depth = 0i32;
    while pos < bytes.len() {
        let b = bytes[pos];
        if depth == 0 && stops.contains(&b) {
            break;
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
        pos += 1;
    }
    pos
}

/// Skip a TypeScript type annotation, stopping at the default, separator or
/// closing parenthesis that follows it at depth zero.
fn skip_js_type(code: &str, mut pos: usize) -> usize {
    let bytes = code.as_bytes();
    let mut depth = 0i32;
    let mut angle = 0i32;
    while pos < bytes.len() {
        let b = bytes[pos];
        if depth == 0 && angle == 0 {
            if matches!(b, b',' | b')' | b';') {
                break;
            }
            if b == b'=' && bytes.get(pos + 1) != Some(&b'>') && bytes.get(pos + 1) != Some(&b'=') {
                break;
            }
        }
        match b {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            b'<' if depth == 0 => angle += 1,
            b'>' if depth == 0 && angle > 0 && (pos == 0 || bytes[pos - 1] != b'=') => angle -= 1,
            _ => {}
        }
        pos += 1;
    }
    pos
}

fn parse_js_binding_pattern(code: &str, pos: usize, depth: usize) -> Option<(usize, Vec<String>)> {
    if depth > 64 {
        return None;
    }
    let pos = skip_js_ws(code, pos);
    let bytes = code.as_bytes();
    match bytes.get(pos).copied()? {
        b'{' => {
            let mut pos = pos + 1;
            let mut names = Vec::new();
            loop {
                pos = skip_js_ws(code, pos);
                match bytes.get(pos).copied()? {
                    b'}' => return Some((pos + 1, names)),
                    b',' => {
                        pos += 1;
                        continue;
                    }
                    _ => {}
                }
                if code[pos..].starts_with("...") {
                    let (end, mut bound) = parse_js_binding_pattern(code, pos + 3, depth + 1)?;
                    names.append(&mut bound);
                    pos = end;
                } else if bytes[pos] == b'[' {
                    // A computed key is a reference, never a binding.
                    pos = skip_js_expression(code, pos + 1, &[b']']);
                    if bytes.get(pos) != Some(&b']') {
                        return None;
                    }
                    pos = skip_js_ws(code, pos + 1);
                    if bytes.get(pos) != Some(&b':') {
                        return None;
                    }
                    let (end, mut bound) = parse_js_binding_pattern(code, pos + 1, depth + 1)?;
                    names.append(&mut bound);
                    pos = end;
                } else if matches!(bytes[pos], b'\'' | b'"') {
                    let quote = bytes[pos];
                    pos += 1;
                    while pos < bytes.len() && bytes[pos] != quote {
                        pos += 1;
                    }
                    pos = skip_js_ws(code, pos.saturating_add(1));
                    if bytes.get(pos) != Some(&b':') {
                        return None;
                    }
                    let (end, mut bound) = parse_js_binding_pattern(code, pos + 1, depth + 1)?;
                    names.append(&mut bound);
                    pos = end;
                } else {
                    let (key, after_key) = js_ident_at(code, pos)?;
                    let after = skip_js_ws(code, after_key);
                    if bytes.get(after) == Some(&b':') {
                        // Rename source: only the target pattern binds.
                        let (end, mut bound) =
                            parse_js_binding_pattern(code, after + 1, depth + 1)?;
                        names.append(&mut bound);
                        pos = end;
                    } else {
                        names.push(key.to_string());
                        pos = after_key;
                    }
                }
                pos = skip_js_ws(code, pos);
                if bytes.get(pos) == Some(&b'=') && bytes.get(pos + 1) != Some(&b'>') {
                    // A default is a reference expression, not a binding.
                    pos = skip_js_expression(code, pos + 1, &[b',', b'}']);
                }
            }
        }
        b'[' => {
            let mut pos = pos + 1;
            let mut names = Vec::new();
            loop {
                pos = skip_js_ws(code, pos);
                match bytes.get(pos).copied()? {
                    b']' => return Some((pos + 1, names)),
                    b',' => {
                        pos += 1;
                        continue;
                    }
                    _ => {}
                }
                if code[pos..].starts_with("...") {
                    let (end, mut bound) = parse_js_binding_pattern(code, pos + 3, depth + 1)?;
                    names.append(&mut bound);
                    pos = end;
                } else {
                    let (end, mut bound) = parse_js_binding_pattern(code, pos, depth + 1)?;
                    names.append(&mut bound);
                    pos = end;
                }
                pos = skip_js_ws(code, pos);
                if bytes.get(pos) == Some(&b'=') && bytes.get(pos + 1) != Some(&b'>') {
                    pos = skip_js_expression(code, pos + 1, &[b',', b']']);
                }
            }
        }
        _ => {
            let (name, end) = js_ident_at(code, pos)?;
            Some((end, vec![name.to_string()]))
        }
    }
}

fn js_declaration_pattern_bindings(code: &str) -> Vec<JsPatternBinding> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < code.len() {
        let Some((word, after_word)) = js_ident_at(code, pos) else {
            pos += code[pos..].chars().next().map_or(1, |c| c.len_utf8());
            continue;
        };
        pos = after_word;
        if !matches!(word, "const" | "let" | "var") {
            continue;
        }
        if prev_js_token(code, pos - word.len()).is_some_and(|(s, e)| &code[s..e] == ".") {
            continue;
        }
        let keyword_start = pos - word.len();
        let mut declarator = after_word;
        loop {
            let pattern_start = skip_js_ws(code, declarator);
            let Some((pattern_end, names)) = parse_js_binding_pattern(code, pattern_start, 0)
            else {
                break;
            };
            let mut end = skip_js_ws(code, pattern_end);
            if code.as_bytes().get(end) == Some(&b'?') {
                end = skip_js_ws(code, end + 1);
            }
            if code.as_bytes().get(end) == Some(&b':') {
                end = skip_js_type(code, end + 1);
            }
            end = skip_js_ws(code, end);
            let mut initializer = false;
            let mut import_initializer = false;
            if code.as_bytes().get(end) == Some(&b'=')
                && code.as_bytes().get(end + 1) != Some(&b'>')
            {
                initializer = true;
                let value = skip_js_ws(code, end + 1);
                import_initializer = ["require", "import"].iter().any(|keyword| {
                    code[value..].starts_with(keyword)
                        && js_ident_at(code, value).is_some_and(|(ident, _)| ident == *keyword)
                        && code.as_bytes().get(skip_js_ws(code, value + keyword.len()))
                            == Some(&b'(')
                });
                end = skip_js_expression(code, value, &[b',', b';', b')']);
            }
            out.push(JsPatternBinding {
                start: keyword_start,
                pattern_start,
                pattern_end,
                end,
                var: word == "var",
                initializer,
                import_initializer,
                arrow: false,
                names,
            });
            end = skip_js_ws(code, end);
            if code.as_bytes().get(end) == Some(&b',') {
                declarator = end + 1;
                continue;
            }
            break;
        }
    }
    out
}

fn js_parameter_pattern_bindings(code: &str) -> Vec<JsPatternBinding> {
    let bytes = code.as_bytes();
    let mut out = Vec::new();
    for (open, _) in code.match_indices('(') {
        // Most parentheses are calls. Find the matching close and require a
        // function body after it before parsing or allocating any names.
        let mut depth = 0i32;
        let mut close = None;
        for (offset, &b) in bytes[open..].iter().enumerate() {
            match b {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        if b == b')' {
                            close = Some(open + offset);
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else { continue };
        let mut end = skip_js_ws(code, close + 1);
        if bytes.get(end) == Some(&b':') {
            let mut type_depth = 0i32;
            end += 1;
            while end < bytes.len() {
                match bytes[end] {
                    b'(' | b'[' => type_depth += 1,
                    b')' | b']' => type_depth -= 1,
                    b'{' if type_depth == 0 => break,
                    b'=' if type_depth == 0 && bytes.get(end + 1) == Some(&b'>') => break,
                    b';' if type_depth == 0 => break,
                    _ => {}
                }
                end += 1;
            }
            end = skip_js_ws(code, end);
        }
        let arrow = code[end..].starts_with("=>");
        if !arrow && bytes.get(end) != Some(&b'{') {
            continue;
        }
        let prev_range = prev_js_token(code, open);
        let prev = prev_range.map(|(start, finish)| &code[start..finish]);
        if matches!(prev, Some("if" | "while" | "for" | "switch" | "with")) {
            continue;
        }
        if arrow {
            if prev.is_some_and(|token| {
                token.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                    && !matches!(token, "async" | "return" | "typeof" | "await" | "yield" | "case" | "default")
            }) {
                continue;
            }
        } else if prev.is_some() {
            let before = prev_range
                .and_then(|(start, _)| prev_js_token(code, start))
                .map(|(start, finish)| &code[start..finish]);
            if before == Some(".") || before == Some("new") {
                continue;
            }
        }
        let mut pos = open + 1;
        let mut names = Vec::new();
        let mut parsed = true;
        loop {
            let iteration_start = pos;
            pos = skip_js_ws(code, pos);
            match bytes.get(pos).copied() {
                Some(b')') => {
                    pos += 1;
                    break;
                }
                Some(b',') => {
                    pos += 1;
                    continue;
                }
                None => {
                    parsed = false;
                    break;
                }
                _ => {}
            }
            // Parameter decorators are expressions before the binding.
            while bytes.get(pos) == Some(&b'@') {
                pos = skip_js_expression(code, pos + 1, &[b',', b')']);
                // A decorator call's closing parenthesis is part of the
                // decorator; skip_js_expression stops at the list's own
                // separators only at depth zero, so a following pattern is
                // still read below when one is present.
                pos = skip_js_ws(code, pos);
                if bytes.get(pos) == Some(&b',') || bytes.get(pos) == Some(&b')') {
                    break;
                }
            }
            // TypeScript parameter-property modifiers precede the binding.
            loop {
                let Some((word, after)) = js_ident_at(code, pos) else {
                    break;
                };
                if !matches!(
                    word,
                    "public" | "private" | "protected" | "readonly" | "override"
                ) {
                    break;
                }
                let next = skip_js_ws(code, after);
                if matches!(bytes.get(next), Some(b'{') | Some(b'['))
                    || js_ident_at(code, next).is_some()
                {
                    pos = next;
                } else {
                    break;
                }
            }
            if code[pos..].starts_with("...") {
                let Some((end, mut bound)) = parse_js_binding_pattern(code, pos + 3, 0) else {
                    parsed = false;
                    break;
                };
                names.append(&mut bound);
                pos = end;
            } else if matches!(bytes.get(pos), Some(b'{') | Some(b'[')) {
                let Some((end, mut bound)) = parse_js_binding_pattern(code, pos, 0) else {
                    parsed = false;
                    break;
                };
                names.append(&mut bound);
                pos = end;
            } else if let Some((name, end)) = js_ident_at(code, pos) {
                if name != "this" {
                    names.push(name.to_string());
                }
                pos = end;
            } else {
                pos = skip_js_expression(code, pos, &[b',', b')']);
            }
            pos = skip_js_ws(code, pos);
            if bytes.get(pos) == Some(&b'?') {
                pos = skip_js_ws(code, pos + 1);
            }
            if bytes.get(pos) == Some(&b':') {
                pos = skip_js_type(code, pos + 1);
            }
            pos = skip_js_ws(code, pos);
            if bytes.get(pos) == Some(&b'=') && bytes.get(pos + 1) != Some(&b'>') {
                pos = skip_js_expression(code, pos + 1, &[b',', b')']);
            }
            if pos <= iteration_start {
                parsed = false;
                break;
            }
        }
        if !parsed || names.is_empty() {
            continue;
        }
        out.push(JsPatternBinding {
            start: open,
            pattern_start: open,
            pattern_end: pos,
            end: if arrow { end + 2 } else { end + 1 },
            var: false,
            initializer: false,
            import_initializer: false,
            arrow,
            names,
        });
    }
    out
}

fn js_pattern_bindings(code: &str) -> Vec<JsPatternBinding> {
    let mut out = js_declaration_pattern_bindings(code);
    out.extend(js_parameter_pattern_bindings(code));
    out
}

fn js_pattern_bindings_memo(
    ctx: &Ctx,
    key: String,
    make_code: impl FnOnce() -> String,
) -> Rc<(String, Vec<JsPatternBinding>)> {
    memoized::<PatternBindingsMemo>(ctx, key, || {
        let code = make_code();
        let bindings = js_pattern_bindings(&code);
        Rc::new((code, bindings))
    })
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
pub fn js_code_binds_name(name: &str, func: &Node, file_path: &str, line: u32, ctx: &Ctx) -> bool {
    let key = format!("{file_path}\0{}\0{line}\0{name}", func.start_line);
    memoized::<CodeBindsMemo>(ctx, key, || {
        let text = js_function_code_through(func, file_path, line, ctx);
        let n = escape_regex(name);
        let declared = Re::cached(
            &format!(r"\b(?:const|let|var)\s+{n}(?![\w$])(?!\s*[,\]}}])"),
            "",
        )
        .is_match(&text);
        declared
            || js_pattern_bindings(&String::from_utf16_lossy(&blanked_code_units(&text, None)))
                .iter()
                .any(|binding| {
                    binding.names.iter().any(|bound| bound == name)
                        && !binding.import_initializer
                        && !is_dynamic_import_callback(&text, binding.start)
                })
            || param_list_matches(name, &text)
                .iter()
                .any(|(start, _)| !is_dynamic_import_callback(&text, *start))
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

/// A destructured parameter of a dynamic-import callback binds the imported
/// names themselves (`import('./m').then(({ URL }) => new URL())`), so it
/// does not shadow the import identity.
fn is_dynamic_import_callback(code: &str, at: usize) -> bool {
    let prefix = safe_slice(code, at.saturating_sub(300), at);
    re!(r"\bimport\s*\([\s\S]*\)\s*\.\s*then\s*\(\s*(?:async\s*)?$").is_match(prefix)
}

fn js_code_position(code: &str, func_start_line: u32, byte: usize) -> (u32, u32) {
    let before = &code[..byte.min(code.len())];
    let line = func_start_line + before.matches('\n').count() as u32;
    let line_start = before.rfind('\n').map_or(0, |p| p + 1);
    (line, utf16_len(&before[line_start..]) as u32)
}

fn js_declaration_is_target(code: &str, func: &Node, start: usize, target: Option<&Node>) -> bool {
    let Some(target) = target else { return false };
    if target.file_path.is_empty() {
        return false;
    }
    let (line, column) = js_code_position(code, func.start_line, start);
    line == target.start_line
        && column >= target.start_column
        && column <= target.start_column.saturating_add(32)
}

/// Does a declaration of `name` that is still open at the reference enclose it? (An inner block
/// scope, a parameter list whose body is still open, or a lone arrow parameter.)
fn js_binding_encloses_reference(name: &str, func: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    js_binding_encloses_reference_excluding(name, func, r, ctx, None)
}

fn js_binding_encloses_reference_excluding(
    name: &str,
    func: &Node,
    r: &UnresolvedRef,
    ctx: &Ctx,
    exclude_target: Option<&Node>,
) -> bool {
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
    let n = escape_regex(name);
    let declaration = Re::cached(&format!(r"\b(?:function|class)\s+{n}(?![\w$])"), "g");
    let full_key = format!("{}\0{}\0{}", r.file_path, func.start_line, func.end_line);
    let cached = js_pattern_bindings_memo(ctx, full_key, || {
        let full = js_function_code_through(func, &r.file_path, func.end_line, ctx);
        String::from_utf16_lossy(&blanked_code_units(&full, None)).to_string()
    });
    let full_code = &cached.0;
    let pattern_bindings = &cached.1;
    let is_declaration = |binding: &JsPatternBinding| binding.pattern_start != binding.start;
    let mut declaration_starts: Vec<usize> = pattern_bindings
        .iter()
        .filter(|binding| {
            is_declaration(binding)
                && binding.start < cut.len()
                && binding.names.iter().any(|bound| bound == name)
                && !binding.import_initializer
                && !js_declaration_is_target(&code, func, binding.start, exclude_target)
        })
        .map(|binding| binding.start)
        .collect();
    declaration_starts.extend(
        declaration
            .captures_iter(&code)
            .filter_map(|m| m.get(0).map(|g| g.start()))
            .filter(|&at| !js_declaration_is_target(&code, func, at, exclude_target)),
    );
    for at in declaration_starts {
        let in_for_head = re!(r"\bfor\s*(?:await\s*)?\(\s*$").is_match(safe_slice(
            &code,
            at.saturating_sub(16),
            at,
        ));
        let open = if in_for_head {
            js_for_statement_open_at_end(&units, unit_at(at))
        } else {
            js_block_open_at_end(&units, unit_at(at))
        };
        if open {
            return true;
        }
    }
    // A lexical declaration binds its whole block, including a nested function
    // written before the declaration. Scan the rest of this function for a
    // declaration whose enclosing block also contains the reference; a `var`
    // hoists to the function unless it sits in another nested function.
    if utf16_len(full_code) <= 100_000 {
        let full_units = blanked_code_units(full_code, None);
        let ref_unit = units.len();
        let mut late_declarations: Vec<(usize, bool)> = pattern_bindings
            .iter()
            .filter(|binding| {
                is_declaration(binding)
                    && binding.names.iter().any(|bound| bound == name)
                    && !binding.import_initializer
                    && !js_declaration_is_target(full_code, func, binding.start, exclude_target)
            })
            .map(|binding| (binding.start, binding.var))
            .collect();
        late_declarations.extend(
            declaration
                .captures_iter(full_code)
                .filter_map(|m| m.get(0).map(|g| g.start()))
                .filter(|&at| !js_declaration_is_target(full_code, func, at, exclude_target))
                .map(|at| (at, false)),
        );
        for (decl_start, is_var) in late_declarations {
            if decl_start < cut.len() {
                continue;
            }
            let decl_unit = utf16_len(&full_code[..decl_start]);
            let (decl_line, decl_column) =
                js_code_position(full_code, func.start_line, decl_start);
            let in_other_function = ctx.get_nodes_in_file(&r.file_path).iter().any(|node| {
                node.id != func.id
                    && matches!(node.kind, NodeKind::Function | NodeKind::Method)
                    && node.start_line <= decl_line
                    && node.end_line >= decl_line
                    // The declaration's own arrow/function node starts at or
                    // after the declaration; it is not another function
                    // containing the declaration.
                    && !(node.start_line == decl_line && node.start_column >= decl_column)
                    && !(node.start_line <= r.line && node.end_line >= r.line)
            });
            if in_other_function {
                continue;
            }
            if is_var {
                return true;
            }
            let mut stack: Vec<usize> = Vec::new();
            for (i, &c) in full_units.iter().enumerate().take(decl_unit) {
                if c == u('{') {
                    stack.push(i);
                } else if c == u('}') {
                    stack.pop();
                }
            }
            if let Some(&block_start) = stack.last() {
                let block_end = js_block_end(&full_units, block_start + 1);
                if block_start < ref_unit && ref_unit < block_end {
                    return true;
                }
            }
        }
    }
    // When the target declaration itself sits in this function, the
    // function's own parameter list does not shadow that declaration: a
    // nested function declaration is instantiated over a same-named
    // parameter. Parameter lists of functions inside it still shadow.
    let parameter_bindings: Vec<&JsPatternBinding> = pattern_bindings
        .iter()
        .filter(|binding| !is_declaration(binding) && binding.end <= cut.len())
        .collect();
    let own_parameter_start = parameter_bindings.iter().map(|binding| binding.start).min();
    let is_own_parameter = |start: usize| {
        exclude_target.is_some()
            && Some(start) == own_parameter_start
            && js_code_position(&code, func.start_line, start).0 == func.start_line
    };
    for (start, end) in param_list_matches(name, &code) {
        if is_dynamic_import_callback(&code, start) || is_own_parameter(start) {
            continue;
        }
        let end_unit = unit_at(end);
        let opens_block = end_unit > 0 && units.get(end_unit - 1) == Some(&u('{'));
        let open = if opens_block {
            js_block_open_at_end(&units, end_unit)
        } else {
            js_body_open_at_end(&units, end_unit)
        };
        if open {
            return true;
        }
    }
    // A destructured parameter binds only the names its pattern introduces,
    // at any nesting depth; rename sources, defaults and type-only names do
    // not bind.
    for binding in parameter_bindings {
        if !binding.names.iter().any(|bound| bound == name)
            || is_dynamic_import_callback(&code, binding.start)
            || is_own_parameter(binding.start)
        {
            continue;
        }
        let end_unit = unit_at(binding.end);
        let open = if binding.arrow {
            js_body_open_at_end(&units, end_unit)
        } else {
            js_block_open_at_end(&units, end_unit)
        };
        if open {
            return true;
        }
    }
    let lone = Re::cached(
        &format!(r"(^|[(,=\[{{?:]|=>|\b(?:return|async|default|yield|await))\s*{n}\s*=>"),
        "g",
    );
    let lone_matches: Vec<_> = lone.captures_iter(&code).collect();
    let own_lone_start = lone_matches
        .iter()
        .filter_map(|m| m.get(0).map(|g| g.start()))
        .min();
    for m in lone_matches {
        let whole = m.get(0).unwrap();
        if exclude_target.is_some()
            && Some(whole.start()) == own_lone_start
            && js_code_position(&code, func.start_line, whole.start()).0 == func.start_line
        {
            continue;
        }
        if m.text(1) == Some(":")
            && re!(r"\)\s*$").is_match(safe_slice(
                &code,
                whole.start().saturating_sub(200),
                whole.start(),
            ))
        {
            continue;
        }
        if js_body_open_at_end(&units, unit_at(whole.end())) {
            return true;
        }
    }
    false
}

/// Whether an assignment in `func` replaces the nested declaration `target`
/// before the reference can be proven to read it. A direct reference reads
/// the value at its own position; a reference in a nested function reads the
/// cell when that function is called, so an assignment anywhere in the
/// enclosing function outside another nested function defeats proof.
fn js_target_replaced_by_binding(
    name: &str,
    func: &Node,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: &Node,
) -> bool {
    let full_through = js_function_code_through(func, &r.file_path, func.end_line, ctx);
    if utf16_len(&full_through) > 100_000 {
        return false;
    }
    let units = blanked_code_units(&full_through, None);
    let code = String::from_utf16_lossy(&units);
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let in_nested_function = |byte: usize| {
        let (line, column) = js_code_position(&code, func.start_line, byte);
        nodes.iter().any(|node| {
            node.id != func.id
                && matches!(node.kind, NodeKind::Function | NodeKind::Method)
                && (node.start_line > func.start_line
                    || (node.start_line == func.start_line
                        && node.start_column > func.start_column))
                && node.end_line <= func.end_line
                && (node.start_line < line
                    || (node.start_line == line && node.start_column <= column))
                && (node.end_line > line || (node.end_line == line && node.end_column >= column))
        })
    };
    let effective = |byte: usize| {
        if r.from_node_id != func.id {
            return true;
        }
        js_code_position(&code, func.start_line, byte) < (r.line, r.column)
    };
    let declaration_bindings = js_declaration_pattern_bindings(&code);
    let parameter_bindings = js_parameter_pattern_bindings(&code);
    for binding in &declaration_bindings {
        if binding.var
            && binding.initializer
            && !binding.import_initializer
            && binding.names.iter().any(|bound| bound == name)
            && !js_declaration_is_target(&code, func, binding.start, Some(target))
            && effective(binding.pattern_start)
            && !in_nested_function(binding.pattern_start)
        {
            return true;
        }
    }
    // A second top-level function declaration of the name is the one
    // instantiated for the whole function.
    let n = escape_regex(name);
    let function_declaration = Re::cached(&format!(r"\bfunction\s+{n}(?![\w$])"), "g");
    for m in function_declaration.captures_iter(&code) {
        let at = m.get(0).unwrap().start();
        if js_declaration_is_target(&code, func, at, Some(target)) || in_nested_function(at) {
            continue;
        }
        let mut depth = 0i32;
        for &unit in units.iter().take(utf16_len(&code[..at])) {
            if unit == u('{') {
                depth += 1;
            } else if unit == u('}') {
                depth -= 1;
            }
        }
        if depth <= 1 {
            return true;
        }
    }
    let in_pattern = |byte: usize| {
        declaration_bindings
            .iter()
            .any(|binding| byte >= binding.pattern_start && byte < binding.pattern_end)
            || parameter_bindings
                .iter()
                .any(|binding| byte >= binding.start && byte < binding.end)
    };
    // Plain, augmented, increment and for-of/in assignment to the name.
    let mut pos = 0usize;
    while pos < code.len() {
        let Some((word, after)) = js_ident_at(&code, pos) else {
            pos += code[pos..].chars().next().map_or(1, |c| c.len_utf8());
            continue;
        };
        pos = after;
        if word != name || in_pattern(pos - word.len()) {
            continue;
        }
        let at = pos - word.len();
        let prev = prev_js_token(&code, at).map(|(s, e)| &code[s..e]);
        if matches!(
            prev,
            Some("." | "const" | "let" | "var" | "function" | "class")
        ) {
            continue;
        }
        let next = skip_js_ws(&code, after);
        let rest = &code[next..];
        let assignment = [
            "**=", ">>>=", ">>=", "<<=", "&&=", "||=", "??=", "+=", "-=", "*=", "/=", "%=", "&=",
            "|=", "^=",
        ]
        .iter()
        .any(|op| rest.starts_with(op))
            || (rest.starts_with('=') && !rest.starts_with("=>") && !rest.starts_with("=="))
            || rest.starts_with("++")
            || rest.starts_with("--")
            || code[..at].trim_end().ends_with("++")
            || code[..at].trim_end().ends_with("--")
            || (prev == Some("(")
                && js_ident_at(&code, next)
                    .is_some_and(|(keyword, _)| matches!(keyword, "of" | "in")));
        if assignment && effective(at) && !in_nested_function(at) {
            return true;
        }
    }
    // Destructuring assignment replaces the existing binding.
    for (at, _) in code.match_indices(['{', '[']) {
        if in_pattern(at) {
            continue;
        }
        let Some((pattern_end, names)) = parse_js_binding_pattern(&code, at, 0) else {
            continue;
        };
        if !names.iter().any(|bound| bound == name) {
            continue;
        }
        let next = skip_js_ws(&code, pattern_end);
        if code.as_bytes().get(next) == Some(&b'=')
            && code.as_bytes().get(next + 1) != Some(&b'>')
            && effective(at)
            && !in_nested_function(at)
        {
            return true;
        }
    }
    false
}

/// A resolved reference whose target a local binding of the same name in an enclosing scope shadows.
pub fn is_import_shadowed_by_js_binding(
    result: &ResolvedRef,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> bool {
    let kind_ok = matches!(
        r.reference_kind,
        ReferenceKind::Edge(EdgeKind::Calls | EdgeKind::References | EdgeKind::Instantiates)
            | ReferenceKind::FunctionRef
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
    let Some(target) = ctx.node_by_id(&result.target_node_id) else {
        return false;
    };
    // (A parameter or local is a value: it hides no interface or type alias, `let coords: Bounds`.)
    // An import alias (`helper as util`, including one forwarded through a
    // re-export) is shadowed by a binding of the local name even though the
    // target keeps its original declaration name. This check is only called
    // for an import-resolved result, so a mapping for the local name is the
    // binding that result came through.
    let alias_of_target = ctx
        .get_import_mappings(&r.file_path, r.language)
        .iter()
        .any(|m| m.local_name == name);
    if (!member && target.name != name && !alias_of_target)
        || matches!(target.kind, NodeKind::Interface | NodeKind::TypeAlias)
    {
        return false;
    }
    if member
        && !ctx
            .get_import_mappings(&r.file_path, r.language)
            .iter()
            .any(|m| m.local_name == name)
    {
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

/// Whether a binding of `name` holds at a JS/TS reference in the function it is made in or in
/// any function around that one (#2949: `skipValue`'s call of the `skipString` its enclosing
/// function declares), read innermost first, each through `js_binding_encloses_reference`. A
/// function holding `target`, the declaration the import resolved to, ends the walk: what it
/// binds is that.
pub(crate) fn js_binding_around_reference(
    name: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: Option<&Node>,
) -> bool {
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
        (a.end_line.saturating_sub(a.start_line))
            .cmp(&b.end_line.saturating_sub(b.start_line))
            .then(b.start_line.cmp(&a.start_line))
    });
    for func in scopes {
        if let Some(target) = target {
            if target.file_path == r.file_path
                && target.start_line >= func.start_line
                && target.start_line <= func.end_line
            {
                // The target declaration itself and this function's own
                // parameter list do not shadow it, but a nearer lexical
                // binding or a replacing assignment in this function does.
                return js_binding_encloses_reference_excluding(name, func, r, ctx, Some(target))
                    || js_target_replaced_by_binding(name, func, r, ctx, target);
            }
        }
        if js_binding_encloses_reference(name, func, r, ctx) {
            return true;
        }
    }
    false
}

/// Whether a same-file JS/TS candidate declaration is in a scope that also
/// contains the reference. A declaration in a sibling block or sibling
/// function is not a competing candidate for a reference outside it.
pub(crate) fn js_declaration_visible_at(candidate: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if candidate.file_path != r.file_path {
        return true;
    }
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let mut enclosing: Vec<&NodeRef> = nodes
        .iter()
        .filter(|n| {
            n.id != candidate.id
                && matches!(n.kind, NodeKind::Function | NodeKind::Method)
                && n.start_line <= candidate.start_line
                && n.end_line >= candidate.end_line
                && !(n.start_line == candidate.start_line && n.start_column >= candidate.start_column)
        })
        .collect();
    enclosing.sort_by_key(|n| n.end_line.saturating_sub(n.start_line));
    let Some(func) = enclosing.first().copied() else {
        return true;
    };
    if r.line < func.start_line || r.line > func.end_line {
        return false;
    }
    let key = format!("{}\0{}\0{}", r.file_path, func.start_line, func.end_line);
    let cached = js_pattern_bindings_memo(ctx, key, || {
        let full = js_function_code_through(func, &r.file_path, func.end_line, ctx);
        String::from_utf16_lossy(&blanked_code_units(&full, None)).to_string()
    });
    let code = &cached.0;
    let offset_at = |line: u32, column: u32| -> usize {
        let mut offset = 0usize;
        for (index, text) in code.split('\n').enumerate() {
            if func.start_line + index as u32 == line {
                return offset + utf16_prefix(text, column as usize).len();
            }
            offset += text.len() + 1;
        }
        code.len()
    };
    let candidate_offset = offset_at(candidate.start_line, candidate.start_column);
    let declaration_offset = cached
        .1
        .iter()
        .filter(|binding| {
            binding.pattern_start != binding.start
                && binding.names.iter().any(|name| name == &candidate.name)
                && binding.start <= candidate_offset
                && binding.end >= candidate_offset
        })
        .map(|binding| binding.start)
        .min()
        .unwrap_or(candidate_offset);
    let reference_offset = offset_at(r.line, r.column);
    let units = blanked_code_units(code, None);
    let declaration_unit = utf16_len(&code[..declaration_offset.min(code.len())]);
    let reference_unit = utf16_len(&code[..reference_offset.min(code.len())]);
    let mut stack: Vec<usize> = Vec::new();
    for (index, &unit) in units.iter().enumerate().take(declaration_unit) {
        if unit == u('{') {
            stack.push(index);
        } else if unit == u('}') {
            stack.pop();
        }
    }
    stack.iter().all(|&block_start| {
        block_start < reference_unit && reference_unit < js_block_end(&units, block_start + 1)
    })
}

// -- File-wide binding scan -------------------------------------------------------------------

fn local_binding_sites(file_path: &str, source: &str, ctx: &Ctx) -> Rc<LocalBindingSites> {
    memoized::<SitesMemo>(ctx, file_path.to_string(), || {
        let var_decls = re!(r"\b(?:const|let|var)\s", "g")
            .captures_iter(source)
            .filter_map(|c| c.get(0).map(|m| m.start()))
            .collect();
        let fn_decls = re!(r"\b(?:function|class)\s", "g")
            .captures_iter(source)
            .filter_map(|c| c.get(0).map(|m| m.start()))
            .collect();
        let arrows = source.match_indices("=>").map(|(i, _)| i).collect();
        let blanked = String::from_utf16_lossy(&blanked_code_units(source, Some("javascript")));
        let mut pattern_names = HashSet::new();
        for binding in js_pattern_bindings(&blanked) {
            if binding.import_initializer || is_dynamic_import_callback(&blanked, binding.start) {
                continue;
            }
            pattern_names.extend(binding.names);
        }
        Rc::new(LocalBindingSites {
            var_decls,
            fn_decls,
            arrows,
            pattern_names,
        })
    })
}

fn import_binding_value(text: &str) -> bool {
    re!(r"^\s*(?:await\s+)?(?:require|import)\s*\(").is_match(text)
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

fn binds_at_sites(source: &str, name: &str, sites: &LocalBindingSites) -> bool {
    let patterns = local_binding_patterns(name, "y");
    // Declaration and parameter patterns bind only the names they introduce.
    if sites.pattern_names.contains(name) {
        return true;
    }
    let mut from = 0usize;
    for &at in &sites.var_decls {
        if at < from {
            continue;
        }
        // The declaration regex cannot distinguish a destructured binding
        // from a rename source or default reference; the pattern parser
        // above has already answered for destructured declarations.
        let after_keyword = source[at..]
            .find(|c: char| c.is_whitespace())
            .map_or(source.len(), |offset| at + offset);
        let pattern_start = skip_js_ws(source, after_keyword);
        if matches!(
            source.as_bytes().get(pattern_start),
            Some(b'{') | Some(b'[')
        ) {
            continue;
        }
        let Some(m) = patterns.decl.captures_at(source, at) else {
            continue;
        };
        let whole = m.get(0).unwrap();
        from = at + (whole.end() - whole.start());
        if !import_binding_value(m.text(1).unwrap_or("")) {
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
        let Some(open) = enclosing_open_paren(source, at) else {
            continue;
        };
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
        let Some(start) = end.checked_sub(name.len()) else {
            continue;
        };
        if source.get(start..).is_some_and(|s| s.starts_with(name)) {
            let prev = if start == 0 {
                None
            } else {
                Some(bytes[start - 1])
            };
            if prev.map_or(true, |b| {
                !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.'))
            }) {
                return true;
            }
        }
    }
    false
}

fn binds_anywhere(source: &str, name: &str) -> bool {
    let patterns = local_binding_patterns(name, "");
    for m in patterns.decl.captures_iter(source) {
        if !import_binding_value(m.text(1).unwrap_or("")) {
            return true;
        }
    }
    let n = escape_regex(name);
    patterns.fn_.is_match(source) || patterns.param.is_match(source) || Re::cached(&format!(r"(?:^|[^\w$.]){n}\s*=>"), "").is_match(source)
}

/// Does the file declare `name` locally anywhere (a `const`, a function, a parameter)?
pub fn is_locally_bound_js_name(name: &str, file_path: &str, ctx: &Ctx) -> bool {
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
    fn a_destructured_parameter_binds_the_name_it_introduces() {
        assert!(has_param_list("helper", "function f({ helper }: { helper: () => number }) {"));
        assert!(has_param_list("helper", "function f(a, { helper }: T) {"));
        assert!(has_param_list("helper", "function f({ helper }, x) {"));
        assert!(has_param_list("helper", "function f({ other: helper }: T) {"));
        assert!(has_param_list("helper", "function f([helper, x]: T) {"));
        assert!(has_param_list("helper", "const g = ({ helper }: T) => helper;"));
        // A rename source binds the other name; a call argument binds nothing.
        assert!(!has_param_list("helper", "function f({ helper: other }: T) {"));
        assert!(!has_param_list("helper", "call({ helper })"));
        assert!(!has_param_list("helper", "function f(x: { helper: () => number }) {"));
    }

    #[test]
    fn a_keyword_head_is_not_a_parameter_list() {
        assert!(!has_param_list("x", "if (x) {"));
        assert!(!has_param_list("x", "while  (x) {"));
        assert!(has_param_list("x", "function f(x) {"));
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

    /// BUG-307: a sticky binding pattern is matched only at given positions, so it is not worth
    /// compiling to machine code; one that searches stays JIT-compiled.
    #[test]
    fn sticky_binding_patterns_are_interpreted() {
        if !Re::new("a", "").is_jit() {
            return; // No PCRE2 JIT on this platform: nothing to choose.
        }
        let sticky = local_binding_patterns("bug307Sticky", "y");
        assert!(!sticky.decl.is_jit() && !sticky.fn_.is_jit() && !sticky.param.is_jit());
        let searching = local_binding_patterns("bug307Searching", "");
        assert!(searching.decl.is_jit() && searching.fn_.is_jit() && searching.param.is_jit());
        let src = "const x = 1;\nfunction f(a, bug307Sticky) {}\n";
        assert!(sticky.param.captures_at(src, src.find("(a").unwrap()).is_some());
        assert!(sticky.param.captures_at(src, 0).is_none());
    }

    #[test]
    fn binding_pattern_parser_introduces_only_bound_names() {
        let cases: &[(&str, &[&str], &[&str])] = &[
            ("function f({ document }: Props) {}", &["document"], &["Props", "f"]),
            ("const g = ({ a, b }) => a;", &["g", "a", "b"], &["ab"]),
            ("const h = ([first, second]) => first;", &["h", "first", "second"], &["irst"]),
            ("call({ helper })", &[], &["helper", "call"]),
            ("function f({ a: { b: { helper } } }: T) {}", &["helper"], &["a", "b", "T"]),
            ("function f([[helper]]) {}", &["helper"], &[]),
            ("function f({ a: [helper] }) {}", &["helper"], &["a"]),
            ("function f([{ a: { helper } }]) {}", &["helper"], &["a"]),
            ("const { a: { b: { helper } } } = source;", &["helper"], &["a", "b", "source"]),
            ("const [[helper]] = source;", &["helper"], &["source"]),
            ("const { helper: other } = source;", &["other"], &["helper"]),
            ("function f({ helper: other }: T) {}", &["other"], &["helper", "T"]),
            ("const { other = helper } = source;", &["other"], &["helper"]),
            ("function f({ other = helper }: T) {}", &["other"], &["helper", "T"]),
            ("const { [helper]: renamed, ...rest } = source;", &["renamed", "rest"], &["helper"]),
            ("function f({ other }: { helper: () => number; other: () => number }) {}", &["other"], &["helper"]),
            (
                "function f({ a: { other } }: { a: { helper: () => number; other: () => number } }) {}",
                &["other"],
                &["a", "helper"],
            ),
            ("function f(x: { helper: () => number }) {}", &["x"], &["helper"]),
            ("const { helper = () => 3 } = source;", &["helper"], &["source"]),
        ];
        for (source, bound, unbound) in cases {
            let names: HashSet<String> = js_pattern_bindings(source)
                .into_iter()
                .filter(|binding| !binding.import_initializer)
                .flat_map(|binding| binding.names)
                .collect();
            for name in *bound {
                assert!(
                    names.contains(*name),
                    "{name:?} should bind in {source:?}: {names:?}"
                );
            }
            for name in *unbound {
                assert!(
                    !names.contains(*name),
                    "{name:?} should not bind in {source:?}: {names:?}"
                );
            }
        }
    }

    #[test]
    fn local_declarations_are_found_by_the_site_scan() {
        let src = "const x = 1;\nfunction g() { const y = require('y'); }";
        let sites = LocalBindingSites {
            var_decls: re!(r"\b(?:const|let|var)\s", "g")
                .captures_iter(src)
                .filter_map(|c| c.get(0).map(|m| m.start()))
                .collect(),
            fn_decls: re!(r"\b(?:function|class)\s", "g")
                .captures_iter(src)
                .filter_map(|c| c.get(0).map(|m| m.start()))
                .collect(),
            arrows: Vec::new(),
            pattern_names: HashSet::new(),
        };
        assert!(binds_at_sites(src, "x", &sites));
        assert!(binds_at_sites(src, "g", &sites));
        assert!(!binds_at_sites(src, "y", &sites));
    }
}
