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
    /// Names introduced by declaration or parameter binding patterns.
    /// Non-binding rename sources, defaults, computed keys and types are excluded.
    pattern_names: HashSet<String>,
    pattern_unknown: bool,
}

// -- Binding patterns -------------------------------------------------------------------------

const PARAM_PAREN: &str = r"\((?:[^()]|\([^()]*\))*\)";
const PARAM_BRACE: &str = r"\{(?:[^{}]|\{[^{}]*\})*\}";
const PARAM_BRACKET: &str = r"\[(?:[^\[\]]|\[[^\[\]]*\])*\]";
const PARAM_ANGLE: &str = r"<(?!\s)(?:=>|=(?!>)|[^<>=]|<(?:=>|=(?!>)|[^<>=])*>)*>";
const PARAM_MODIFIERS: &str = r"(?:(?:public|private|protected|readonly|override)\s+)*";
const JS_SCOPE_SCAN_LIMIT: usize = 262_144;

fn param_part() -> String {
    format!(r"(?:=>|=(?!>)|[^,(){{}}\[\]<>=]|<(?=\s)|>(?=[\s=])|{PARAM_PAREN}|{PARAM_BRACE}|{PARAM_BRACKET}|{PARAM_ANGLE})")
}

pub struct LocalBindingPatterns {
    pub decl: Arc<Re>,
    pub fn_: Arc<Re>,
    pub param: Arc<Re>,
}

/// @param n: name.
fn param_source(n: &str) -> String {
    let part = param_part();
    let destructured = format!(
        r"(?:\{{\s*(?:[^{{}}]*?,\s*)?(?:[\w$]+\s*:\s*(?:\{{\s*(?:[^{{}}]*?,\s*)?(?:[\w$]+\s*:\s*|\.\.\.\s*)?)?|\.\.\.\s*)?{n}(?![\w$])\s*(?=[,}}=])[^{{}}]*\}}+|\[\s*(?:[^\]]*?,\s*)?(?:\{{\s*(?:[^{{}}]*?,\s*)?(?:[\w$]+\s*:\s*|\.\.\.\s*)?|\.\.\.\s*)?{n}(?![\w$])\s*(?=[,\]}}])[^\]]*\])"
    );
    format!(
        r"\(\s*(?:(?:{PARAM_MODIFIERS}(?:\.\.\.)?[\w$]+|{PARAM_BRACE}|{PARAM_BRACKET})(?:\s*(?:\?\s*)?:{part}+|\s*={part}+|\s*),\s*)*(?:{PARAM_MODIFIERS}{n}(?![\w$])|{destructured})(?:\s*\??\s*:{part}*)?(?:\s*={part}*)?(?:\s*,(?:[^()]|{PARAM_PAREN})*)?\)\s*(?::[^=;{{]*)?(?:=>|\{{)"
    )
}

/// @param name: local name; @param flags: regex flags.
pub fn local_binding_patterns(name: &str, flags: &str) -> LocalBindingPatterns {
    // A sticky pattern is only tried at the sites the scan picks, a few per name: compiling it to
    // machine code costs more than those matches gain (BUG-307).
    let cached = |source: &str| if flags.contains('y') { Re::cached_interpreted(source, flags) } else { Re::cached(source, flags) };
    let n = escape_regex(name);
    LocalBindingPatterns {
        decl: cached(&format!(r"\b(?:const|let|var)\s+(?:{n}(?![\w$])|[{{\[][^;]*?\b{n}(?![\w$])[^;]*?[}}\]])\s*(?:=\s*([^;\n]*))?")),
        fn_: cached(&format!(r"\b(?:function\s*\*\s*|function\s+|class\s+){n}(?![\w$])")),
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

#[cfg(test)]
/// @param name: local name; @param text: source text.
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
    unknown: bool,
    names: Vec<String>,
    namespace_names: Vec<(String, String)>,
}

/// @param code: source text; @param pos: source offset.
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

/// @param code: source text; @param pos: source offset.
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

/// @param code: source text; @param pos: source offset.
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

/// @param code: source text; @param pos: source offset; @param stops: stop characters.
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

/// @param code: source text; @param pos: source offset.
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

/// @param code: blanked source; @param pos: pattern start.
fn skip_js_balanced_pattern(code: &str, pos: usize) -> usize {
    let bytes = code.as_bytes();
    let mut depth = 0i32;
    let mut at = pos;
    while at < bytes.len() {
        match bytes[at] {
            b'{' | b'[' | b'(' => depth += 1,
            b'}' | b']' | b')' => {
                depth -= 1;
                at += 1;
                if depth <= 0 {
                    break;
                }
                continue;
            }
            b',' | b';' if depth == 0 => break,
            _ => {}
        }
        at += 1;
    }
    at
}

/// @param code: source text; @param pos: source offset; @param depth: pattern nesting depth.
fn parse_js_binding_pattern(
    code: &str,
    pos: usize,
    depth: usize,
) -> Option<(usize, Vec<String>, bool, Vec<(String, String)>)> {
    let pos = skip_js_ws(code, pos);
    let bytes = code.as_bytes();
    if depth > 64 {
        return Some((skip_js_balanced_pattern(code, pos), Vec::new(), true, Vec::new()));
    }
    match bytes.get(pos).copied()? {
        b'{' => {
            let mut pos = pos + 1;
            let mut names = Vec::new();
            let mut unknown = false;
            let mut namespace_names = Vec::new();
            loop {
                pos = skip_js_ws(code, pos);
                match bytes.get(pos).copied()? {
                    b'}' => return Some((pos + 1, names, unknown, namespace_names)),
                    b',' => {
                        pos += 1;
                        continue;
                    }
                    _ => {}
                }
                let namespace_before = namespace_names.len();
                if code[pos..].starts_with("...") {
                    let (end, mut bound, nested_unknown, _) =
                        parse_js_binding_pattern(code, pos + 3, depth + 1)?;
                    names.append(&mut bound);
                    unknown |= nested_unknown;
                    pos = end;
                } else if bytes[pos] == b'[' {
                    pos = skip_js_expression(code, pos + 1, &[b']']);
                    if bytes.get(pos) != Some(&b']') {
                        return None;
                    }
                    pos = skip_js_ws(code, pos + 1);
                    if bytes.get(pos) != Some(&b':') {
                        return None;
                    }
                    let (end, mut bound, nested_unknown, _) =
                        parse_js_binding_pattern(code, pos + 1, depth + 1)?;
                    names.append(&mut bound);
                    unknown |= nested_unknown;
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
                    let (end, mut bound, nested_unknown, _) =
                        parse_js_binding_pattern(code, pos + 1, depth + 1)?;
                    names.append(&mut bound);
                    unknown |= nested_unknown;
                    pos = end;
                } else if bytes[pos].is_ascii_digit() {
                    while pos < bytes.len()
                        && (bytes[pos].is_ascii_alphanumeric() || matches!(bytes[pos], b'.' | b'_'))
                    {
                        pos += 1;
                    }
                    pos = skip_js_ws(code, pos);
                    if bytes.get(pos) != Some(&b':') {
                        return None;
                    }
                    let (end, mut bound, nested_unknown, _) =
                        parse_js_binding_pattern(code, pos + 1, depth + 1)?;
                    names.append(&mut bound);
                    unknown |= nested_unknown;
                    pos = end;
                } else {
                    let (key, after_key) = js_ident_at(code, pos)?;
                    let after = skip_js_ws(code, after_key);
                    if bytes.get(after) == Some(&b':') {
                        let target_start = skip_js_ws(code, after + 1);
                        let (end, mut bound, nested_unknown, _) =
                            parse_js_binding_pattern(code, after + 1, depth + 1)?;
                        if depth == 0 && bound.len() == 1 {
                            if let Some((target, target_end)) = js_ident_at(code, target_start) {
                                if target_end == end && target == bound[0] {
                                    namespace_names.push((key.to_string(), target.to_string()));
                                }
                            }
                        }
                        names.append(&mut bound);
                        unknown |= nested_unknown;
                        pos = end;
                    } else {
                        names.push(key.to_string());
                        if depth == 0 {
                            namespace_names.push((key.to_string(), key.to_string()));
                        }
                        pos = after_key;
                    }
                }
                pos = skip_js_ws(code, pos);
                if bytes.get(pos) == Some(&b'=') && bytes.get(pos + 1) != Some(&b'>') {
                    namespace_names.truncate(namespace_before);
                    pos = skip_js_expression(code, pos + 1, &[b',', b'}']);
                }
            }
        }
        b'[' => {
            let mut pos = pos + 1;
            let mut names = Vec::new();
            let mut unknown = false;
            loop {
                pos = skip_js_ws(code, pos);
                match bytes.get(pos).copied()? {
                    b']' => return Some((pos + 1, names, unknown, Vec::new())),
                    b',' => {
                        pos += 1;
                        continue;
                    }
                    _ => {}
                }
                if code[pos..].starts_with("...") {
                    let (end, mut bound, nested_unknown, _) =
                        parse_js_binding_pattern(code, pos + 3, depth + 1)?;
                    names.append(&mut bound);
                    unknown |= nested_unknown;
                    pos = end;
                } else {
                    let (end, mut bound, nested_unknown, _) =
                        parse_js_binding_pattern(code, pos, depth + 1)?;
                    names.append(&mut bound);
                    unknown |= nested_unknown;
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
            Some((end, vec![name.to_string()], false, Vec::new()))
        }
    }
}

/// @param code: blanked source.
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
            let parsed = parse_js_binding_pattern(code, pattern_start, 0);
            let (pattern_end, names, unknown, mut namespace_names) = match parsed {
                Some(parsed) => parsed,
                None => {
                    let end = skip_js_expression(code, pattern_start, &[b',', b';', b')']);
                    out.push(JsPatternBinding {
                        start: keyword_start,
                        pattern_start,
                        pattern_end: end,
                        end,
                        var: word == "var",
                        initializer: false,
                        import_initializer: false,
                        arrow: false,
                        unknown: true,
                        names: Vec::new(),
                        namespace_names: Vec::new(),
                    });
                    let end = skip_js_ws(code, end);
                    if code.as_bytes().get(end) == Some(&b',') {
                        declarator = end + 1;
                        continue;
                    }
                    break;
                }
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
                let mut value = skip_js_ws(code, end + 1);
                if let Some((await_word, after_await)) = js_ident_at(code, value) {
                    if await_word == "await" {
                        value = skip_js_ws(code, after_await);
                    }
                }
                import_initializer = ["require", "import"].iter().any(|keyword| {
                    js_ident_at(code, value).is_some_and(|(ident, _)| ident == *keyword)
                        && code.as_bytes().get(skip_js_ws(code, value + keyword.len()))
                            == Some(&b'(')
                });
                if import_initializer
                    && namespace_names.is_empty()
                    && names.len() == 1
                    && !matches!(code.as_bytes().get(pattern_start), Some(b'{') | Some(b'['))
                {
                    namespace_names.push((String::new(), names[0].clone()));
                }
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
                unknown,
                names,
                namespace_names,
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

/// @param code: blanked source.
fn js_matching_closes(code: &str) -> Vec<Option<usize>> {
    let bytes = code.as_bytes();
    let mut closes = vec![None; bytes.len()];
    let mut stack: Vec<(u8, usize)> = Vec::new();
    for (at, &byte) in bytes.iter().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => stack.push((byte, at)),
            b')' | b']' | b'}' => {
                let opener = match byte {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                while let Some((kind, open)) = stack.pop() {
                    if kind == opener {
                        closes[open] = Some(at);
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    closes
}

/// @param code: blanked source; @param pos: decorator start; @param closes: matching closes.
fn skip_js_decorator(code: &str, pos: usize, closes: &[Option<usize>]) -> usize {
    let bytes = code.as_bytes();
    let mut at = skip_js_ws(code, pos + 1);
    loop {
        let Some((_, after)) = js_ident_at(code, at) else {
            return at;
        };
        at = skip_js_ws(code, after);
        if bytes.get(at) == Some(&b'.') {
            at = skip_js_ws(code, at + 1);
            continue;
        }
        break;
    }
    if bytes.get(at) == Some(&b'(') {
        if let Some(close) = closes.get(at).copied().flatten() {
            return skip_js_ws(code, close + 1);
        }
        return code.len();
    }
    at
}

/// @param code: blanked source; @param pos: return-type start.
fn skip_js_return_type(code: &str, pos: usize) -> usize {
    let bytes = code.as_bytes();
    let mut at = pos;
    let mut paren = 0i32;
    let mut bracket = 0i32;
    let mut angle = 0i32;
    let mut brace = 0i32;
    while at < bytes.len() {
        let byte = bytes[at];
        if paren == 0 && bracket == 0 && angle == 0 && brace == 0 {
            if byte == b';' {
                return at;
            }
            if byte == b'=' && bytes.get(at + 1) == Some(&b'>') {
                let before = prev_js_token(code, at).map(|(s, e)| &code[s..e]);
                if !matches!(before, Some(")" | "]" | "}" | ">")) {
                    return at;
                }
                let after = skip_js_ws(code, at + 2);
                if matches!(bytes.get(after), Some(b'{')) {
                    let close = skip_js_balanced_pattern(code, after);
                    let next = skip_js_ws(code, close);
                    if bytes.get(next) == Some(&b'{') || code[next..].starts_with("=>") {
                        at = after;
                        continue;
                    }
                    return at;
                }
                let mut lookahead = after;
                let mut lookahead_depth = 0i32;
                while lookahead < bytes.len() && lookahead < at + 512 {
                    match bytes[lookahead] {
                        b'(' | b'[' | b'<' => lookahead_depth += 1,
                        b')' | b']' | b'>' => lookahead_depth -= 1,
                        b'{' if lookahead_depth == 0 => {
                            at = after;
                            break;
                        }
                        b';' | b',' if lookahead_depth == 0 => break,
                        _ => {}
                    }
                    lookahead += 1;
                }
                if at != after {
                    return at;
                }
                continue;
            }
            if byte == b'{' {
                let before = prev_js_token(code, at).map(|(s, e)| &code[s..e]);
                if matches!(
                    before,
                    Some(
                        ":" | "|" | "&" | "<" | "(" | "[" | "," | "?" | "extends" | "readonly"
                            | "keyof" | "typeof" | "infer" | "is" | "asserts"
                    )
                ) || code[..at].trim_end().ends_with("=>") {
                    brace += 1;
                    at += 1;
                    continue;
                }
                return at;
            }
        }
        match byte {
            b'(' => paren += 1,
            b')' => paren -= 1,
            b'[' => bracket += 1,
            b']' => bracket -= 1,
            b'<' if paren == 0 && bracket == 0 && brace == 0 => angle += 1,
            b'>' if paren == 0 && bracket == 0 && brace == 0 && angle > 0 => {
                if at == 0 || bytes[at - 1] != b'=' {
                    angle -= 1;
                }
            }
            b'{' => brace += 1,
            b'}' => brace -= 1,
            _ => {}
        }
        at += 1;
    }
    at
}

/// @param code: blanked source.
fn js_parameter_pattern_bindings(code: &str) -> Vec<JsPatternBinding> {
    let bytes = code.as_bytes();
    let closes = js_matching_closes(code);
    let mut out = Vec::new();
    for (open, _) in code.match_indices('(') {
        let Some(close) = closes.get(open).copied().flatten() else {
            continue;
        };
        let mut end = skip_js_ws(code, close + 1);
        if bytes.get(end) == Some(&b':') {
            end = skip_js_ws(code, skip_js_return_type(code, end + 1));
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
                    && !matches!(
                        token,
                        "async" | "return" | "typeof" | "await" | "yield" | "case" | "default"
                    )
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
        let mut namespace_names = Vec::new();
        let mut unknown = false;
        let mut parameter_index = 0usize;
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
                    unknown = true;
                    break;
                }
                _ => {}
            }
            while bytes.get(pos) == Some(&b'@') {
                pos = skip_js_ws(code, skip_js_decorator(code, pos, &closes));
            }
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
            let mut parameter_namespace = Vec::new();
            if code[pos..].starts_with("...") {
                match parse_js_binding_pattern(code, pos + 3, 0) {
                    Some((pattern_end, mut bound, nested_unknown, _)) => {
                        names.append(&mut bound);
                        unknown |= nested_unknown;
                        pos = pattern_end;
                    }
                    None => {
                        unknown = true;
                        pos = skip_js_expression(code, pos, &[b',', b')']);
                    }
                }
            } else if matches!(bytes.get(pos), Some(b'{') | Some(b'[')) {
                match parse_js_binding_pattern(code, pos, 0) {
                    Some((pattern_end, mut bound, nested_unknown, namespace)) => {
                        names.append(&mut bound);
                        unknown |= nested_unknown;
                        parameter_namespace = namespace;
                        pos = pattern_end;
                    }
                    None => {
                        unknown = true;
                        pos = skip_js_expression(code, pos, &[b',', b')']);
                    }
                }
            } else if let Some((name, name_end)) = js_ident_at(code, pos) {
                if name != "this" {
                    names.push(name.to_string());
                }
                pos = name_end;
            } else {
                unknown = true;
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
                parameter_namespace.clear();
                pos = skip_js_expression(code, pos + 1, &[b',', b')']);
            }
            if parameter_index == 0 {
                namespace_names = parameter_namespace;
            }
            parameter_index += 1;
            if pos <= iteration_start {
                unknown = true;
                break;
            }
        }
        if names.is_empty() && !unknown {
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
            unknown,
            names,
            namespace_names,
        });
    }
    out
}

/// @param code: source text.
fn js_pattern_bindings(code: &str) -> Vec<JsPatternBinding> {
    let mut out = js_declaration_pattern_bindings(code);
    out.extend(js_parameter_pattern_bindings(code));
    out
}

/// @param ctx: resolution context; @param key: memo key; @param make_code: code producer.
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

/// @param func: function node; @param file_path: source file; @param ctx: resolution context.
fn js_function_code(func: &Node, file_path: &str, ctx: &Ctx) -> Rc<FnCode> {
    let key = format!("{file_path}\0{}\0{}", func.start_line, func.end_line);
    memoized::<FnCodeMemo>(ctx, key, || {
        let lines = lines_of(ctx, file_path);
        let slice: Vec<&str> = lines.iter().skip(func.start_line as usize - 1).take((func.end_line - func.start_line + 1) as usize).map(|s| s.as_str()).collect();
        let code = strip_comments_for_regex(&slice.join("\n"), "javascript");
        let mut line_ends: Vec<usize> = code.match_indices('\n').map(|(i, _)| i).collect();
        line_ends.truncate(slice.len().saturating_sub(1));
        line_ends.push(code.len());
        Rc::new(FnCode { code, line_ends })
    })
}

/// @param func: function node; @param file_path: source file; @param line: last line; @param ctx: resolution context.
pub fn js_function_code_through(func: &Node, file_path: &str, line: u32, ctx: &Ctx) -> String {
    let own = js_function_code(func, file_path, ctx);
    let last = (line as i64).min(func.start_line as i64 - 1 + own.line_ends.len() as i64) - func.start_line as i64;
    if last < 0 {
        return String::new();
    }
    own.code[..own.line_ends[last as usize]].to_string()
}

/// @param func: function node; @param file_path: source file; @param ctx: resolution context.
fn js_function_code_len(func: &Node, file_path: &str, ctx: &Ctx) -> usize {
    js_function_code(func, file_path, ctx).code.len()
}

/// @param name: local name; @param func: enclosing function; @param file_path: source file path; @param line: source line.
/// @param ctx: resolution context.
pub fn js_code_binds_name(name: &str, func: &Node, file_path: &str, line: u32, ctx: &Ctx) -> bool {
    let key = format!("{file_path}\0{}\0{line}\0{name}", func.start_line);
    memoized::<CodeBindsMemo>(ctx, key, || {
        if js_function_code_len(func, file_path, ctx) > JS_SCOPE_SCAN_LIMIT {
            return false;
        }
        let text = js_function_code_through(func, file_path, line, ctx);
        let n = escape_regex(name);
        let declared = Re::cached(
            &format!(r"\b(?:const|let|var)\s+{n}(?![\w$])(?!\s*[,\]}}])"),
            "",
        )
        .is_match(&text);
        let blanked = String::from_utf16_lossy(&blanked_code_units(&text, None));
        declared
            || js_pattern_bindings(&blanked)
                .iter()
                .any(|binding| binding_shadows_name(binding, name, &blanked, false))
            || Re::cached(
                &format!(r"(?:^|[(,=\[{{?:]|=>|\b(?:return|async|default|yield|await))\s*{n}\s*=>"),
                "",
            )
            .is_match(&blanked)
    })
}

/// @param name: local name; @param r: reference; @param ctx: resolution context.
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

/// @param binding: pattern binding; @param name: local name; @param code: blanked source; @param include_import_derived: shadow dynamic-import bindings.
fn binding_shadows_name(binding: &JsPatternBinding, name: &str, code: &str, include_import_derived: bool) -> bool {
    if binding.unknown && include_import_derived {
        let pattern = code.get(binding.pattern_start..binding.pattern_end).unwrap_or_default();
        return Re::cached(&format!(r"(?<![\w$]){}(?![\w$])", escape_regex(name)), "").is_match(pattern);
    }
    for bound in &binding.names {
        if bound == name
            && (include_import_derived || !binding_is_import_derived(binding, name, code))
        {
            return true;
        }
    }
    false
}

/// @param code: source text; @param func_start_line: func start line; @param byte: byte offset.
fn js_code_position(code: &str, func_start_line: u32, byte: usize) -> (u32, u32) {
    let before = &code[..byte.min(code.len())];
    let line = func_start_line + before.matches('\n').count() as u32;
    let line_start = before.rfind('\n').map_or(0, |p| p + 1);
    (line, utf16_len(&before[line_start..]) as u32)
}

/// @param code: source text; @param func: enclosing function; @param start: start offset; @param target: candidate declaration.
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

/// @param name: local name; @param func: enclosing function; @param r: reference; @param ctx: resolution context.
fn js_binding_encloses_reference(name: &str, func: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    js_binding_encloses_reference_excluding(name, func, r, ctx, None, false)
}

/// @param name: local name; @param func: enclosing function; @param r: reference; @param ctx: resolution context; @param exclude_target: declaration to exclude; @param include_import_derived: shadow dynamic-import bindings.
fn js_binding_encloses_reference_excluding(
    name: &str,
    func: &Node,
    r: &UnresolvedRef,
    ctx: &Ctx,
    exclude_target: Option<&Node>,
    include_import_derived: bool,
) -> bool {
    if js_function_code_len(func, &r.file_path, ctx) > JS_SCOPE_SCAN_LIMIT {
        return include_import_derived;
    }
    let through = js_function_code_through(func, &r.file_path, r.line, ctx);
    let line_start = through.rfind('\n').map_or(0, |p| p + 1);
    let tail = utf16_prefix(&through[line_start..], r.column as usize);
    let cut = format!("{}{}", &through[..line_start], tail);
    let units = blanked_code_units(&cut, None);
    let code = String::from_utf16_lossy(&units);
    let mut byte_to_unit = vec![0usize; code.len() + 1];
    let mut unit = 0usize;
    for (byte, ch) in code.char_indices() {
        byte_to_unit[byte] = unit;
        unit += ch.len_utf16();
        for slot in byte_to_unit.iter_mut().take(byte + ch.len_utf8()).skip(byte + 1) {
            *slot = unit;
        }
    }
    byte_to_unit[code.len()] = unit;
    /// @param byte: byte offset.
    let unit_at = |byte: usize| byte_to_unit[byte.min(code.len())];
    let mut prefix_depth = vec![0i64; units.len() + 1];
    for (index, &unit) in units.iter().enumerate() {
        prefix_depth[index + 1] = prefix_depth[index]
            + match unit {
                x if x == u('{') => 1,
                x if x == u('}') => -1,
                _ => 0,
            };
    }
    let mut suffix_min_depth = vec![i64::MAX; units.len() + 2];
    for index in (0..=units.len()).rev() {
        suffix_min_depth[index] = suffix_min_depth[index + 1].min(prefix_depth[index]);
    }
    /// @param at: source offset.
    let block_open = |at: usize| suffix_min_depth[at.min(units.len())] >= prefix_depth[at.min(units.len())];
    let n = escape_regex(name);
    let declaration = Re::cached(&format!(r"\b(?:function\s*\*\s*|function\s+|class\s+){n}(?![\w$])"), "g");
    let full_key = format!("{}\0{}\0{}", r.file_path, func.start_line, func.end_line);
    let cached = js_pattern_bindings_memo(ctx, full_key, || {
        let full = js_function_code_through(func, &r.file_path, func.end_line, ctx);
        String::from_utf16_lossy(&blanked_code_units(&full, None))
    });
    let full_code = &cached.0;
    let pattern_bindings = &cached.1;
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    /// @param at: declaration offset in the enclosing function text.
    let in_sibling_function = |at: usize| {
        let (line, column) = js_code_position(full_code, func.start_line, at);
        nodes.iter().any(|node| {
            node.id != func.id
                && matches!(node.kind, NodeKind::Function | NodeKind::Method)
                && (node.start_line, node.start_column) <= (line, column)
                && (line, column) <= (node.end_line, node.end_column)
                && (node.start_line, node.start_column) != (line, column)
                && !((node.start_line, node.start_column) <= (r.line, r.column)
                    && (r.line, r.column) <= (node.end_line, node.end_column))
        })
    };
    /// @param text: blanked source; @param at: declaration offset.
    let declaration_binds_outside = |text: &str, at: usize| {
        let Some((start, end)) = prev_js_token(text, at) else {
            return true;
        };
        let prev = &text[start..end];
        if matches!(prev, ";" | "{" | "}" | ")" | "export" | "default" | "else" | "do") {
            return true;
        }
        if prev != "async" {
            return prev.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                && !matches!(prev, "return" | "typeof" | "await" | "yield" | "case" | "delete" | "void" | "in" | "of" | "instanceof");
        }
        match prev_js_token(text, start) {
            None => true,
            Some((before_start, before_end)) => {
                matches!(&text[before_start..before_end], ";" | "{" | "}" | "export" | "default" | "else" | "do")
            }
        }
    };
    /// @param binding: pattern binding.
    let is_declaration = |binding: &JsPatternBinding| binding.pattern_start != binding.start;
    /// @param binding: pattern binding.
    let binding_is_target = |binding: &JsPatternBinding| {
        exclude_target.is_some_and(|target| {
            let (line, column) = js_code_position(full_code, func.start_line, binding.pattern_start);
            let (end_line, end_column) =
                js_code_position(full_code, func.start_line, binding.pattern_end);
            target.file_path == r.file_path
                && (line, column) <= (target.start_line, target.start_column)
                && (target.start_line, target.start_column) <= (end_line, end_column)
        })
    };
    let mut declaration_starts: Vec<(usize, bool)> = pattern_bindings
        .iter()
        .filter(|binding| {
            is_declaration(binding)
                && binding.start < cut.len()
                && binding_shadows_name(binding, name, full_code, include_import_derived)
                && !binding_is_target(binding)
                && !(binding.var && in_sibling_function(binding.start))
        })
        .map(|binding| (binding.start, binding.var))
        .collect();
    declaration_starts.extend(
        declaration
            .captures_iter(&code)
            .filter_map(|m| m.get(0).map(|g| g.start()))
            .filter(|&at| {
                declaration_binds_outside(&code, at)
                    && !js_declaration_is_target(&code, func, at, exclude_target)
            })
            .map(|at| (at, false)),
    );
    for (at, is_var) in declaration_starts {
        if is_var {
            return true;
        }
        let in_for_head = re!(r"\bfor\s*(?:await\s*)?\(\s*$").is_match(safe_slice(
            &code,
            at.saturating_sub(16),
            at,
        ));
        let open = if in_for_head {
            js_for_statement_open_at_end(&units, unit_at(at))
        } else {
            block_open(unit_at(at))
        };
        if open {
            return true;
        }
    }
    let full_units = blanked_code_units(full_code, None);
    let ref_unit = units.len();
    let mut late_declarations: Vec<(usize, bool)> = pattern_bindings
        .iter()
        .filter(|binding| {
            is_declaration(binding)
                && binding_shadows_name(binding, name, full_code, include_import_derived)
                && !binding_is_target(binding)
        })
        .map(|binding| (binding.start, binding.var))
        .collect();
    late_declarations.extend(
        declaration
            .captures_iter(full_code)
            .filter_map(|m| m.get(0).map(|g| g.start()))
            .filter(|&at| {
                declaration_binds_outside(full_code, at)
                    && !js_declaration_is_target(full_code, func, at, exclude_target)
            })
            .map(|at| (at, false)),
    );
    late_declarations.sort_unstable();
    let mut brace_stack: Vec<usize> = Vec::new();
    let mut scanned = 0usize;
    for (decl_start, is_var) in late_declarations {
        if decl_start < cut.len() {
            continue;
        }
        if re!(r"\bfor\s*(?:await\s*)?\(\s*$").is_match(safe_slice(
            full_code,
            decl_start.saturating_sub(16),
            decl_start,
        )) {
            continue;
        }
        let decl_unit = utf16_len(&full_code[..decl_start.min(full_code.len())]);
        let (decl_line, decl_column) = js_code_position(full_code, func.start_line, decl_start);
        let in_other_function = nodes.iter().any(|node| {
            node.id != func.id
                && matches!(node.kind, NodeKind::Function | NodeKind::Method)
                && (node.start_line, node.start_column) <= (decl_line, decl_column)
                && (decl_line, decl_column) <= (node.end_line, node.end_column)
                && (node.start_line, node.start_column) != (decl_line, decl_column)
                && !((node.start_line, node.start_column) <= (r.line, r.column)
                    && (r.line, r.column) <= (node.end_line, node.end_column))
        });
        if in_other_function {
            continue;
        }
        if is_var {
            return true;
        }
        while scanned < decl_unit.min(full_units.len()) {
            match full_units[scanned] {
                x if x == u('{') => brace_stack.push(scanned),
                x if x == u('}') => {
                    brace_stack.pop();
                }
                _ => {}
            }
            scanned += 1;
        }
        if let Some(&block_start) = brace_stack.last() {
            let block_end = js_block_end(&full_units, block_start + 1);
            if block_start < ref_unit && ref_unit < block_end {
                return true;
            }
        }
    }
    let parameter_bindings: Vec<&JsPatternBinding> = pattern_bindings
        .iter()
        .filter(|binding| !is_declaration(binding) && binding.end <= cut.len())
        .collect();
    let own_parameter_start = parameter_bindings.iter().map(|binding| binding.start).min();
    /// @param start: start offset.
    let is_own_parameter = |start: usize| {
        exclude_target.is_some()
            && Some(start) == own_parameter_start
            && js_code_position(&code, func.start_line, start).0 == func.start_line
    };
    for binding in parameter_bindings {
        if !binding_shadows_name(binding, name, full_code, include_import_derived)
            || is_own_parameter(binding.start)
        {
            continue;
        }
        let end_unit = unit_at(binding.end);
        let open = if binding.arrow {
            js_body_open_at_end(&units, end_unit)
        } else {
            block_open(end_unit)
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

/// @param name: local name; @param func: declaring function; @param r: reference; @param ctx: resolution context; @param target: nested declaration.
fn js_target_replaced_by_binding(
    name: &str,
    func: &Node,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: &Node,
) -> bool {
    if js_function_code_len(func, &r.file_path, ctx) > JS_SCOPE_SCAN_LIMIT {
        return true;
    }
    let full_key = format!("{}\0{}\0{}", r.file_path, func.start_line, func.end_line);
    let cached = js_pattern_bindings_memo(ctx, full_key, || {
        let full = js_function_code_through(func, &r.file_path, func.end_line, ctx);
        String::from_utf16_lossy(&blanked_code_units(&full, None))
    });
    let code = &cached.0;
    let pattern_bindings = &cached.1;
    let units = blanked_code_units(code, None);
    let mut line_starts = vec![0usize];
    line_starts.extend(code.match_indices('\n').map(|(at, _)| at + 1));
    /// @param byte: byte offset.
    let position = |byte: usize| {
        let byte = byte.min(code.len());
        let line_index = line_starts.partition_point(|&start| start <= byte) - 1;
        (
            func.start_line + line_index as u32,
            utf16_len(&code[line_starts[line_index]..byte]) as u32,
        )
    };
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let nested_functions: Vec<&NodeRef> = nodes
        .iter()
        .filter(|node| {
            node.id != func.id
                && matches!(node.kind, NodeKind::Function | NodeKind::Method)
                && (node.start_line, node.start_column) >= (func.start_line, func.start_column)
                && (node.end_line, node.end_column) <= (func.end_line, func.end_column)
        })
        .collect();
    /// @param byte: byte offset.
    let innermost_nested = |byte: usize| {
        let at = position(byte);
        nested_functions
            .iter()
            .copied()
            .filter(|node| {
                (node.start_line, node.start_column) <= at
                    && at <= (node.end_line, node.end_column)
            })
            .min_by_key(|node| {
                (
                    node.end_line.saturating_sub(node.start_line),
                    std::cmp::Reverse(node.start_line),
                )
            })
    };
    /// @param byte: byte offset.
    let effective = |byte: usize| {
        r.from_node_id != func.id || position(byte) < (r.line, r.column)
    };
    let declaration_bindings: Vec<&JsPatternBinding> = pattern_bindings
        .iter()
        .filter(|binding| binding.pattern_start != binding.start)
        .collect();
    let parameter_bindings: Vec<&JsPatternBinding> = pattern_bindings
        .iter()
        .filter(|binding| binding.pattern_start == binding.start)
        .collect();
    /// @param binding: pattern binding.
    let binding_is_target = |binding: &JsPatternBinding| {
        let start = position(binding.pattern_start);
        let end = position(binding.pattern_end);
        start <= (target.start_line, target.start_column)
            && (target.start_line, target.start_column) <= end
    };
    for binding in &declaration_bindings {
        if binding.var
            && binding.initializer
            && binding_shadows_name(binding, name, code, true)
            && !binding_is_target(binding)
            && effective(binding.pattern_start)
            && innermost_nested(binding.pattern_start).is_none()
        {
            return true;
        }
    }
    let mut prefix_depth = vec![0i64; units.len() + 1];
    for (index, &unit) in units.iter().enumerate() {
        prefix_depth[index + 1] = prefix_depth[index]
            + match unit {
                x if x == u('{') => 1,
                x if x == u('}') => -1,
                _ => 0,
            };
    }
    let n = escape_regex(name);
    let function_declaration = Re::cached(&format!(r"\bfunction(?:\s*\*\s*|\s+){n}(?![\w$])"), "g");
    for m in function_declaration.captures_iter(code) {
        let at = m.get(0).unwrap().start();
        if js_declaration_is_target(code, func, at, Some(target))
            || innermost_nested(at).is_some()
        {
            continue;
        }
        let unit = utf16_len(&code[..at.min(code.len())]);
        if prefix_depth[unit.min(units.len())] <= 1 {
            return true;
        }
    }
    let mut pattern_intervals: Vec<(usize, usize)> = declaration_bindings
        .iter()
        .map(|binding| (binding.pattern_start, binding.pattern_end))
        .chain(
            parameter_bindings
                .iter()
                .map(|binding| (binding.start, binding.end)),
        )
        .collect();
    pattern_intervals.sort_unstable();
    let mut pattern_max_end = Vec::with_capacity(pattern_intervals.len());
    let mut max_end = 0usize;
    for &(_, end) in &pattern_intervals {
        max_end = max_end.max(end);
        pattern_max_end.push(max_end);
    }
    /// @param byte: byte offset.
    let in_pattern = |byte: usize| {
        let index = pattern_intervals.partition_point(|&(start, _)| start <= byte);
        index > 0 && pattern_max_end[index - 1] > byte
    };
    /// @param at: source offset.
    let assignment_replaces = |at: usize| {
        if !effective(at) {
            return false;
        }
        let Some(nested) = innermost_nested(at) else {
            return true;
        };
        let nested_start = (nested.start_line, nested.start_column);
        let nested_end = (nested.end_line, nested.end_column);
        let parameter_binds = parameter_bindings.iter().any(|binding| {
            let start = position(binding.start);
            nested_start <= start
                && start <= nested_end
                && binding.end <= at
                && binding_shadows_name(binding, name, code, true)
        });
        if parameter_binds {
            return false;
        }
        let declaration_binds = declaration_bindings.iter().any(|binding| {
            let start = position(binding.start);
            if !(nested_start <= start
                && start <= nested_end
                && binding.start < at
                && binding_shadows_name(binding, name, code, true)
                && !binding_is_target(binding))
            {
                return false;
            }
            if binding.var {
                return true;
            }
            let from = utf16_len(&code[..binding.start.min(code.len())]).min(units.len());
            let to = utf16_len(&code[..at.min(code.len())]).min(units.len());
            prefix_depth[from..=to]
                .iter()
                .all(|&depth| depth >= prefix_depth[from])
        });
        !declaration_binds
    };
    let mut pos = 0usize;
    while pos < code.len() {
        let Some((word, after)) = js_ident_at(code, pos) else {
            pos += code[pos..].chars().next().map_or(1, |c| c.len_utf8());
            continue;
        };
        pos = after;
        if word != name {
            continue;
        }
        let at = pos - word.len();
        if in_pattern(at) {
            continue;
        }
        let prev = prev_js_token(code, at).map(|(s, e)| &code[s..e]);
        if matches!(
            prev,
            Some("." | "const" | "let" | "var" | "function" | "class" | "*")
        ) {
            continue;
        }
        let next = skip_js_ws(code, after);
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
                && js_ident_at(code, next)
                    .is_some_and(|(keyword, _)| matches!(keyword, "of" | "in")));
        if assignment && assignment_replaces(at) {
            return true;
        }
    }
    let mut parse_work = 0usize;
    for (at, _) in code.match_indices(['{', '[']) {
        if in_pattern(at) {
            continue;
        }
        let prev = prev_js_token(code, at).map(|(s, e)| &code[s..e]);
        if prev.is_some_and(|token| {
            token.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                && !matches!(token, "return" | "case" | "typeof" | "await" | "yield" | "else" | "do")
        }) {
            continue;
        }
        let Some((pattern_end, names, unknown, _)) = parse_js_binding_pattern(code, at, 0)
        else {
            continue;
        };
        parse_work += pattern_end.saturating_sub(at);
        if parse_work > code.len().saturating_mul(8).saturating_add(8192) {
            return true;
        }
        if !unknown && !names.iter().any(|bound| bound == name) {
            continue;
        }
        let next = skip_js_ws(code, pattern_end);
        let assigned = code.as_bytes().get(next) == Some(&b'=')
            && code.as_bytes().get(next + 1) != Some(&b'>');
        let for_target = js_ident_at(code, next)
            .is_some_and(|(keyword, _)| matches!(keyword, "of" | "in"))
            && re!(r"\bfor\s*(?:await\s*)?\(\s*$")
                .is_match(safe_slice(code, at.saturating_sub(16), at));
        if (assigned || for_target) && assignment_replaces(at) {
            return true;
        }
    }
    false
}

/// @param result: resolution result; @param r: reference; @param ctx: resolution context.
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
    if member && !is_calls(r) && r.reference_kind != ReferenceKind::FunctionRef {
        return false;
    }
    let Some(target) = ctx.node_by_id(&result.target_node_id) else {
        return false;
    };
    // (A parameter or local is a value: it hides no interface or type alias, `let coords: Bounds`.)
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
    if r.reference_kind != ReferenceKind::FunctionRef
        && !is_locally_bound_js_name(name, &r.file_path, ctx)
    {
        return false;
    }
    if !member && is_calls(r) && bare_call_receiver(r, ctx).is_some() {
        return false;
    }
    if r.reference_kind == ReferenceKind::FunctionRef {
        js_binding_around_reference_fnref(name, r, ctx, Some(&*target))
    } else {
        js_binding_around_reference(name, r, ctx, Some(&*target))
    }
}

/// @param name: local name; @param r: reference; @param ctx: resolution context; @param target: candidate declaration.
pub(crate) fn js_candidate_binding_encloses_reference(
    name: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: &Node,
) -> bool {
    if target.file_path != r.file_path {
        return true;
    }
    if crate::js_class_expressions::is_js_class_expression(target) {
        return crate::js_class_expressions::written_in(target, r);
    }
    let nodes = ctx.get_nodes_in_file(&r.file_path);
    let target_at = (target.start_line, target.start_column);
    let reference_at = (r.line, r.column);
    let mut declaring: Vec<&NodeRef> = nodes
        .iter()
        .filter(|node| {
            node.id != target.id
                && matches!(node.kind, NodeKind::Function | NodeKind::Method)
                && (node.start_line, node.start_column) <= target_at
                && target_at <= (node.end_line, node.end_column)
        })
        .collect();
    if declaring.is_empty() {
        return true;
    }
    declaring.sort_by_key(|node| {
        (
            node.end_line.saturating_sub(node.start_line),
            std::cmp::Reverse(node.start_line),
        )
    });
    let func = declaring[0];
    if !((func.start_line, func.start_column) <= reference_at
        && reference_at <= (func.end_line, func.end_column))
    {
        return false;
    }
    if js_function_code_len(func, &r.file_path, ctx) > JS_SCOPE_SCAN_LIMIT {
        return false;
    }
    let full_key = format!("{}\0{}\0{}", r.file_path, func.start_line, func.end_line);
    let cached = js_pattern_bindings_memo(ctx, full_key, || {
        let full = js_function_code_through(func, &r.file_path, func.end_line, ctx);
        String::from_utf16_lossy(&blanked_code_units(&full, None))
    });
    let code = &cached.0;
    let mut line_starts = vec![0usize];
    line_starts.extend(code.match_indices('\n').map(|(at, _)| at + 1));
    /// @param line: source line; @param column: source column.
    let offset = |line: u32, column: u32| {
        let index = line.saturating_sub(func.start_line) as usize;
        let Some(&start) = line_starts.get(index) else {
            return code.len();
        };
        let end = line_starts.get(index + 1).copied().unwrap_or(code.len());
        start + utf16_prefix(&code[start..end], column as usize).len()
    };
    let target_offset = offset(target.start_line, target.start_column);
    let reference_offset = offset(r.line, r.column);
    let declaration = cached.1.iter().find(|binding| {
        binding.pattern_start != binding.start
            && binding.pattern_start <= target_offset
            && target_offset <= binding.pattern_end
            && (binding.unknown || binding.names.iter().any(|bound| bound == name))
    });
    if let Some(binding) = declaration {
        if binding.var {
            return true;
        }
        if reference_offset < binding.pattern_end {
            return false;
        }
        if re!(r"\bfor\s*(?:await\s*)?\(\s*$").is_match(safe_slice(
            code,
            binding.start.saturating_sub(16),
            binding.start,
        )) {
            let units = blanked_code_units(code, None);
            let decl_unit = utf16_len(&code[..binding.start.min(code.len())]);
            let ref_unit = utf16_len(&code[..reference_offset.min(code.len())]);
            return decl_unit <= ref_unit
                && js_for_statement_open_at_end(&units[..ref_unit.min(units.len())], decl_unit);
        }
    }
    if declaration.is_none()
        && target.kind == NodeKind::Class
        && reference_offset < target_offset
    {
        return false;
    }
    let declaration_offset = declaration.map_or(target_offset, |binding| binding.start);
    let units = blanked_code_units(code, None);
    let decl_unit = utf16_len(&code[..declaration_offset.min(code.len())]).min(units.len());
    let ref_unit = utf16_len(&code[..reference_offset.min(code.len())]).min(units.len());
    let mut stack: Vec<usize> = Vec::new();
    for (index, &unit) in units.iter().enumerate().take(decl_unit) {
        match unit {
            x if x == u('{') => stack.push(index),
            x if x == u('}') => {
                stack.pop();
            }
            _ => {}
        }
    }
    match stack.last() {
        Some(&block_start) => {
            block_start < ref_unit && ref_unit < js_block_end(&units, block_start + 1)
        }
        None => true,
    }
}

/// @param candidate: candidate declaration; @param r: reference; @param ctx: resolution context.
pub(crate) fn js_declaration_visible_at(candidate: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    js_candidate_binding_encloses_reference(&candidate.name, r, ctx, candidate)
}

/// @param name: local name; @param r: reference; @param ctx: resolution context; @param target: candidate declaration.
pub(crate) fn js_binding_around_reference(
    name: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: Option<&Node>,
) -> bool {
    js_binding_around_reference_inner(name, r, ctx, target, false)
}

/// @param name: local name; @param r: reference; @param ctx: resolution context; @param target: candidate declaration.
pub(crate) fn js_binding_around_reference_fnref(
    name: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: Option<&Node>,
) -> bool {
    js_binding_around_reference_inner(name, r, ctx, target, true)
}

/// @param name: local name; @param r: reference; @param ctx: resolution context; @param target: candidate declaration.
fn js_file_binding_shadows_reference(
    name: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: Option<&Node>,
) -> bool {
    let Some(source) = ctx.read_file(&r.file_path) else {
        return true;
    };
    if source.len() > JS_SCOPE_SCAN_LIMIT {
        return true;
    }
    let cached = js_pattern_bindings_memo(ctx, format!("{}\0file", r.file_path), || {
        String::from_utf16_lossy(&blanked_code_units(&source, None))
    });
    let code = &cached.0;
    let mut line_starts = vec![0usize];
    line_starts.extend(code.match_indices('\n').map(|(at, _)| at + 1));
    /// @param line: one-based source line; @param column: UTF-16 column.
    let offset = |line: u32, column: u32| {
        let Some(&start) = line_starts.get(line.saturating_sub(1) as usize) else {
            return code.len();
        };
        let end = line_starts
            .get(line as usize)
            .copied()
            .unwrap_or(code.len());
        start + utf16_prefix(&code[start..end], column as usize).len()
    };
    let reference = offset(r.line, r.column);
    let target_offset = target
        .filter(|target| target.file_path == r.file_path)
        .map(|target| offset(target.start_line, target.start_column));
    let target_end = target
        .filter(|target| target.file_path == r.file_path)
        .map(|target| offset(target.end_line, target.end_column));
    let closes = js_matching_closes(code);
    /// @param at: byte offset inside the scope.
    let enclosing_brace = |at: usize| {
        code.match_indices('{')
            .filter_map(|(open, _)| closes.get(open).copied().flatten().map(|close| (open, close)))
            .filter(|&(open, close)| open < at && at < close)
            .max_by_key(|&(open, _)| open)
    };
    for binding in &cached.1 {
        let pattern = safe_slice(code, binding.pattern_start, binding.pattern_end);
        let unknown_named = binding.unknown
            && Re::cached(&format!(r"(?<![\w$]){}(?![\w$])", escape_regex(name)), "").is_match(pattern);
        if !(unknown_named || binding_shadows_name(binding, name, code, true)) {
            continue;
        }
        if target_offset.is_some_and(|at| binding.start <= at && at <= binding.end) {
            continue;
        }
        let declaration = binding.pattern_start != binding.start;
        if declaration && binding.var {
            match enclosing_brace(binding.start) {
                None => {
                    if target_offset.is_none() {
                        return true;
                    }
                }
                Some((open, close)) => {
                    if open < reference && reference < close {
                        return true;
                    }
                    let prev = prev_js_token(code, open).map(|(start, end)| &code[start..end]);
                    if !matches!(prev, Some(")" | "=>")) {
                        match enclosing_brace(open) {
                            None => return true,
                            Some((outer_open, outer_close)) => {
                                if outer_open < reference && reference < outer_close {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }
        if declaration {
            let for_head = prev_js_token(code, binding.start).is_some_and(|(open, close)| {
                &code[open..close] == "("
                    && prev_js_token(code, open).is_some_and(|(start, end)| {
                        matches!(&code[start..end], "for" | "await")
                    })
            });
            if for_head {
                if let Some((open, _)) = prev_js_token(code, binding.start) {
                    if let Some(close) = closes.get(open).copied().flatten() {
                        let body = skip_js_ws(code, close + 1);
                        if code.as_bytes().get(body) == Some(&b'{') {
                            if let Some(end) = closes.get(body).copied().flatten() {
                                if body < reference && reference < end {
                                    return true;
                                }
                            }
                        } else if body <= reference
                            && reference < skip_js_expression(code, body, &[b';'])
                        {
                            return true;
                        }
                    }
                }
                continue;
            }
            match enclosing_brace(binding.start) {
                None => {
                    if target_offset.is_none() {
                        return true;
                    }
                }
                Some((open, close)) => {
                    let contains_target = target_offset.is_some_and(|at| open < at && at < close);
                    if !contains_target && open < reference && reference < close {
                        return true;
                    }
                }
            }
            continue;
        }
        let body = skip_js_ws(code, binding.end);
        let brace = if binding.end > 0 && code.as_bytes().get(binding.end - 1) == Some(&b'{') {
            Some(binding.end - 1)
        } else if code.as_bytes().get(body) == Some(&b'{') {
            Some(body)
        } else {
            None
        };
        if let Some(brace) = brace {
            if let Some(close) = closes.get(brace).copied().flatten() {
                if brace < reference && reference < close {
                    return true;
                }
            }
        } else if binding.arrow && binding.end <= reference {
            let end = skip_js_expression(code, body, &[b',', b';', b')', b']', b'}']);
            if reference < end {
                return true;
            }
        }
    }
    let declaration = Re::cached(
        &format!(r"\b(?:function\s*\*\s*|function\s+|class\s+){}(?![\w$])", escape_regex(name)),
        "g",
    );
    for found in declaration.captures_iter(code) {
        let at = found.get(0).unwrap().start();
        if target_offset.is_some_and(|target| {
            (at <= target && target <= at + 32)
                || target_end.is_some_and(|end| target <= at && at <= end)
        }) {
            continue;
        }
        let prev = prev_js_token(code, at).map(|(start, end)| &code[start..end]);
        let binds = match prev {
            None => true,
            Some(";" | "{" | "}" | ")" | "export" | "default" | "else" | "do") => true,
            Some("async") => match prev_js_token(code, prev_js_token(code, at).unwrap().0) {
                None => true,
                Some((start, end)) => matches!(&code[start..end], ";" | "{" | "}" | ")" | "export" | "default" | "else" | "do"),
            },
            Some(token) => {
                token.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$')
                    && !matches!(token, "return" | "typeof" | "await" | "yield" | "case" | "delete" | "void" | "in" | "of" | "instanceof")
            }
        };
        if !binds {
            continue;
        }
        match enclosing_brace(at) {
            None => {
                if target_offset.is_none() {
                    return true;
                }
            }
            Some((open, close)) => {
                let contains_target = target_offset.is_some_and(|target| open < target && target < close);
                if !contains_target && open < reference && reference < close {
                    return true;
                }
            }
        }
    }
    false
}

/// @param name: local name; @param r: reference; @param ctx: resolution context; @param target: candidate declaration; @param include_import_derived: shadow dynamic-import bindings.
fn js_binding_around_reference_inner(
    name: &str,
    r: &UnresolvedRef,
    ctx: &Ctx,
    target: Option<&Node>,
    include_import_derived: bool,
) -> bool {
    if ctx.class_expressions().is_some_and(|index| {
        index.by_name.get(name).is_some_and(|classes| {
            classes.iter().any(|class| {
                crate::js_class_expressions::written_in(class, r)
                    && target.is_none_or(|target| target.id != class.id)
            })
        })
    }) {
        return true;
    }
    if include_import_derived && js_file_binding_shadows_reference(name, r, ctx, target) {
        return true;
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
                return js_binding_encloses_reference_excluding(name, func, r, ctx, Some(target), include_import_derived)
                    || js_target_replaced_by_binding(name, func, r, ctx, target);
            }
        }
        if js_binding_encloses_reference_excluding(name, func, r, ctx, None, include_import_derived) {
            return true;
        }
    }
    false
}

// -- File-wide binding scan -------------------------------------------------------------------

/// @param code: blanked source; @param at: parameter-list start.
fn is_dynamic_import_callback(code: &str, at: usize) -> bool {
    let prefix = safe_slice(code, at.saturating_sub(300), at);
    re!(r"\bimport\s*\([\s\S]*\)\s*\.\s*then\s*\(\s*(?:async\s*)?$").is_match(prefix)
}

/// @param binding: pattern binding; @param name: local name; @param code: blanked source.
fn binding_is_import_derived(binding: &JsPatternBinding, name: &str, code: &str) -> bool {
    let namespace = binding
        .namespace_names
        .iter()
        .any(|(source, target)| target == name && (source.is_empty() || source == name));
    (binding.import_initializer && namespace)
        || (is_dynamic_import_callback(code, binding.start) && namespace)
}

/// @param file_path: source file path; @param source: source text; @param ctx: resolution context.
fn local_binding_sites(file_path: &str, source: &str, ctx: &Ctx) -> Rc<LocalBindingSites> {
    memoized::<SitesMemo>(ctx, file_path.to_string(), || {
        let var_decls = re!(r"\b(?:const|let|var)\s", "g")
            .captures_iter(source)
            .filter_map(|c| c.get(0).map(|m| m.start()))
            .collect();
        let fn_decls = re!(r"\b(?:function(?:\s*\*\s*|\s+)|class\s+)", "g")
            .captures_iter(source)
            .filter_map(|c| c.get(0).map(|m| m.start()))
            .collect();
        let arrows = source.match_indices("=>").map(|(i, _)| i).collect();
        let blanked =
            String::from_utf16_lossy(&blanked_code_units(source, Some("javascript")));
        let mut pattern_names = HashSet::new();
        let mut pattern_unknown = false;
        for binding in js_pattern_bindings(&blanked) {
            pattern_unknown |= binding.unknown;
            for name in &binding.names {
                if !binding_is_import_derived(&binding, name, &blanked) {
                    pattern_names.insert(name.clone());
                }
            }
        }
        Rc::new(LocalBindingSites {
            var_decls,
            fn_decls,
            arrows,
            pattern_names,
            pattern_unknown,
        })
    })
}

/// @param text: source text.
fn import_binding_value(text: &str) -> bool {
    re!(r"^\s*(?:await\s+)?(?:require|import)\s*\(").is_match(text)
}

/// @param source: source text; @param at: source offset.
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

/// @param source: source text; @param name: local name; @param sites: local binding sites.
fn binds_at_sites(source: &str, name: &str, sites: &LocalBindingSites) -> bool {
    let patterns = local_binding_patterns(name, "y");
    if sites.pattern_names.contains(name) {
        return true;
    }
    let mut from = 0usize;
    for &at in &sites.var_decls {
        if at < from {
            continue;
        }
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

/// @param source: source text; @param name: local name.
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

/// @param name: local name; @param file_path: source file path; @param ctx: resolution context.
pub fn is_locally_bound_js_name(name: &str, file_path: &str, ctx: &Ctx) -> bool {
    memoized::<LocalBindingMemo>(ctx, format!("{file_path}\0{name}"), || {
        let source = ctx.read_file(file_path).map(|s| s.to_string()).unwrap_or_default();
        if source.len() > JS_SCOPE_SCAN_LIMIT {
            return false;
        }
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
                .filter(|binding| !binding.import_initializer || binding.namespace_names.is_empty())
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
            pattern_unknown: false,
        };
        assert!(binds_at_sites(src, "x", &sites));
        assert!(binds_at_sites(src, "g", &sites));
        assert!(!binds_at_sites(src, "y", &sites));
    }
}
