//! JSX names the JavaScript grammar refuses, given a name it reads (upstream 3974d58a, #3498).
//!
//! JSX takes any word as an attribute's name or as a link of an element's name:
//! `<div class="title">`, `<label for="name">`, `<NotFound default />`, `<this.props.component />`,
//! `<Icons.default />`. tree-sitter-javascript 0.25 reserves the language's keywords everywhere
//! but in a property's position, and a JSX name is not one to it, so each of those is an error:
//! the statement around the element is lost with what it declares and calls. The TSX grammar is
//! an older one and reads them all.
//!
//! [`rename_reserved_jsx_names`] is JavaScript's preParse: it returns the source with each such
//! word replaced by a stand-in of the same length, so every offset, line and column survives and
//! the grammar parses an ordinary name. The walker reads everything it stores from the file as
//! written (`tsjs::extract_with_text`), so no stand-in reaches the graph.
//!
//! The scan reads UTF-8 bytes where upstream reads UTF-16 units. Every delimiter and every renamed
//! word is ASCII, and a byte of a non-ASCII character counts as a name character, as a unit above
//! 127 does upstream, so the same words are renamed at the same places.

/// The words tree-sitter-javascript 0.25.0 refuses as a JSX name: the ones its grammar reserves.
/// `tests/jsx_reserved_names.rs` tries every word of the language against the bundled grammar, so
/// a grammar bump that changes the list fails there.
pub const JSX_RESERVED_WORDS: [&str; 35] = [
    "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do", "else", "export",
    "extends", "false", "finally", "for", "function", "if", "import", "in", "instanceof", "new", "null", "return",
    "super", "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with",
];

/// The longest and the shortest of [`JSX_RESERVED_WORDS`].
const LONGEST_RESERVED: usize = 10;
const SHORTEST_RESERVED: usize = 2;

/// The stand-in for a reserved word of `length` letters: `_$`, `$_$`, `$__$`, … A name that ends
/// this way is not one a JSX file is likely to write.
fn stand_in(length: usize) -> String {
    if length == 2 {
        "_$".to_string()
    } else {
        format!("${}_$", "_".repeat(length - 3))
    }
}

// The scanner's frames. Code is JavaScript; the other three are the places JavaScript's own
// tokens do not apply.
const CODE: u8 = 0;
/// The text of a template literal.
const TEMPLATE: u8 = 1;
/// An opening element, after its name: its attributes.
const TAG: u8 = 2;
/// Between an element's opening and closing tags.
const CHILDREN: u8 = 3;

/// More nesting than any file written by hand or by a bundler; past it the scan gives up.
const MAX_FRAMES: usize = 4000;

/// `source` with each reserved word that stands as a JSX attribute's name, or as a link of an
/// element's name, replaced by a stand-in of the same length; `source` itself when there is none,
/// which is nearly every file.
///
/// The positions are found by reading the file as JavaScript with JSX: strings, comments,
/// template text, regular expressions and JSX text are passed over, so a word is renamed only where
/// a JSX name stands. `class Foo {}`, `{ class: 1 }`, `` html`<div class="x">` `` and a
/// `class="x"` in a string or a comment keep their text. The reading is a tokenizer's, not a
/// parser's, and it stops and renames nothing at the first thing it cannot place (an unclosed
/// string, template or element, something that is not an attribute inside a tag): such a file is
/// left to the grammar as it is. One pass over the file.
pub fn rename_reserved_jsx_names(source: &str) -> String {
    // A JSX file closes an element somewhere; a file with neither has no JSX to read.
    if !source.contains("</") && !source.contains("/>") {
        return source.to_string();
    }
    let spans = match reserved_jsx_name_spans(source.as_bytes()) {
        Some(spans) if !spans.is_empty() => spans,
        _ => return source.to_string(),
    };
    let mut out = String::with_capacity(source.len());
    let mut at = 0;
    for (start, end) in spans {
        out.push_str(&source[at..start]);
        out.push_str(&stand_in(end - start));
        at = end;
    }
    out.push_str(&source[at..]);
    out
}

/// The byte at `i`, `None` past the end (where upstream's `charCodeAt` gives NaN, which no test
/// below accepts).
fn byte(b: &[u8], i: usize) -> Option<u8> {
    b.get(i).copied()
}

/// A byte a JavaScript name starts with (a letter, `_`, `$`, or any byte of a non-ASCII character).
fn is_name_start(c: Option<u8>) -> bool {
    matches!(c, Some(c) if c.is_ascii_alphabetic() || c == b'_' || c == b'$' || c > 127)
}

/// A byte a JavaScript name goes on with.
fn is_name_part(c: Option<u8>) -> bool {
    matches!(c, Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c > 127)
}

/// A space or a control character.
fn is_blank(c: Option<u8>) -> bool {
    matches!(c, Some(c) if c <= 32)
}

fn find(b: &[u8], needle: u8, from: usize) -> Option<usize> {
    b.get(from..)?.iter().position(|&c| c == needle).map(|p| p + from)
}

fn find_close_comment(b: &[u8], from: usize) -> Option<usize> {
    b.get(from..)?.windows(2).position(|w| w == b"*/").map(|p| p + from)
}

/// Whether the word at `[start, end)` is a keyword an expression follows, so that a `<` after it
/// opens an element and a `/` after it a regular expression: `return <div />`, `case /x/.test(s):`.
fn expression_follows(word: &[u8]) -> bool {
    matches!(
        word,
        b"do" | b"in" | b"of" | b"new" | b"case" | b"else" | b"void" | b"throw" | b"yield" | b"await" | b"return" | b"typeof" | b"delete"
            | b"default" | b"instanceof"
    )
}

/// Reads a JSX name at `at`: links joined by `.` or `:`, each a word that may hold dashes. Adds
/// the reserved links to `spans` and returns the name's end, or `None` when no name starts there.
fn read_jsx_name(b: &[u8], at: usize, spans: &mut Vec<(usize, usize)>) -> Option<usize> {
    let mut j = at;
    loop {
        let start = j;
        if !is_name_start(byte(b, j)) {
            return None;
        }
        j += 1;
        let mut dashed = false;
        loop {
            let c = byte(b, j);
            if c == Some(b'-') {
                dashed = true;
            } else if !is_name_part(c) {
                break;
            }
            j += 1;
        }
        let length = j - start;
        if !dashed && (SHORTEST_RESERVED..=LONGEST_RESERVED).contains(&length) && JSX_RESERVED_WORDS.iter().any(|w| w.as_bytes() == &b[start..j]) {
            spans.push((start, j));
        }
        let joint = byte(b, j);
        if !matches!(joint, Some(b'.' | b':')) || !is_name_start(byte(b, j + 1)) {
            return Some(j);
        }
        j += 1;
    }
}

/// Where the stretch from `at` with none of `stops` in it ends: `at` itself when none starts there.
fn run_end(b: &[u8], at: usize, stops: &[u8]) -> usize {
    let mut i = at;
    while i < b.len() && !stops.contains(&b[i]) {
        i += 1;
    }
    i
}

/// Whether the code in `[from, to)`, a stretch with no string, comment or brace in it, ends on a
/// value (a name, a number, `)`, `]`, a postfix `++`), so that a `<` after it is less-than and a
/// `/` after it division. `carried` answers for a stretch that is empty or blank: what stood
/// before it.
fn ends_on_value(b: &[u8], from: usize, to: usize, carried: bool) -> bool {
    let mut k = to;
    while k > from && b[k - 1] <= 32 {
        k -= 1;
    }
    if k == from {
        return carried;
    }
    let k = k - 1;
    let c = b[k];
    if c == b')' || c == b']' {
        return true;
    }
    if is_name_part(Some(c)) {
        let mut start = k;
        while start > from && is_name_part(Some(b[start - 1])) {
            start -= 1;
        }
        // A member's name is never a keyword (`mod.default < 3`); a spread's is (`...yield`).
        if start > from && b[start - 1] == b'.' && !(start >= from + 2 && b[start - 2] == b'.') {
            return true;
        }
        return !expression_follows(&b[start..=k]);
    }
    // `a++ < b`: a postfix operator leaves what was read a value.
    (c == b'+' || c == b'-') && k > from && b[k - 1] == c
}

/// The reserved words in JSX name positions of `b`, as `(start, end)` byte offsets in order, or `None` when the reading had to stop. The loop keeps its place in plain locals and changes frame in one spot at its top (`entering`, `opening`, `leaving`).
/// @param b: the file's bytes.
fn reserved_jsx_name_spans(b: &[u8]) -> Option<Vec<(usize, usize)>> {
    let n = b.len();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut frames: Vec<u8> = vec![CODE];
    // The brace depth of each code frame, kept while a frame inside it is read.
    let mut depths: Vec<usize> = vec![0];
    let mut frame = CODE;
    let mut depth: usize = 0;
    // In code: whether what was last read, before the stretch being read now, ends an expression
    // (a string, a template, an element, a regular expression), so that `<` is less-than and `/`
    // is division.
    let mut value = false;
    // The first line break at or after the last string that looked for one (`None`: not looked).
    let mut line_break: Option<usize> = None;
    // What the step just read asks for: a frame to enter, an element to open at `i` (its `<`), or
    // the frame to leave.
    let mut entering: Option<u8> = None;
    let mut opening = false;
    let mut leaving = false;
    let mut i = 0usize;

    loop {
        if opening {
            opening = false;
            if byte(b, i + 1) == Some(b'>') {
                i += 2;
                entering = Some(CHILDREN);
            } else {
                i = read_jsx_name(b, i + 1, &mut spans)?;
                entering = Some(TAG);
            }
        }
        if let Some(next) = entering.take() {
            if frames.len() >= MAX_FRAMES {
                return None;
            }
            *depths.last_mut()? = depth;
            frames.push(next);
            depths.push(0);
            frame = next;
            depth = 0;
            value = false;
        } else if leaving {
            // Code it returns to has just read a value: a template or an element.
            leaving = false;
            frames.pop();
            depths.pop();
            frame = *frames.last()?;
            depth = *depths.last()?;
            value = true;
        }
        if i >= n {
            break;
        }

        if frame == CODE {
            let from = i;
            i = run_end(b, from, b"\"'`/<{}");
            if i >= n {
                break;
            }
            let c = b[i];
            if c == b'{' {
                depth += 1;
                value = false;
                i += 1;
                continue;
            }
            if c == b'}' {
                i += 1;
                if depth > 0 {
                    depth -= 1;
                    value = false;
                    continue;
                }
                // The `}` that ends `${…}` or a JSX `{…}`; at the file's own level, a stray one.
                if frames.len() == 1 {
                    return None;
                }
                leaving = true;
                continue;
            }
            if c == b'"' || c == b'\'' {
                // To the closing quote: the next one an even number of backslashes stands before.
                let mut close = i;
                loop {
                    close = find(b, c, close + 1)?;
                    let mut slashes = close - 1;
                    while slashes > i && b[slashes] == b'\\' {
                        slashes -= 1;
                    }
                    if (close - 1 - slashes).is_multiple_of(2) {
                        break;
                    }
                }
                // A string ends on its line, unless the line break is escaped: one that runs on is
                // a quote this reading took for a string's.
                if line_break.is_none_or(|at| at < i) {
                    line_break = Some(find(b, b'\n', i).unwrap_or(n));
                }
                let mut at = line_break.unwrap_or(n);
                while at < close {
                    let mut before = at - 1;
                    if b[before] == b'\r' {
                        before -= 1;
                    }
                    if b[before] != b'\\' {
                        return None;
                    }
                    match find(b, b'\n', at + 1) {
                        Some(next) => at = next,
                        None => break,
                    }
                }
                value = true;
                i = close + 1;
                continue;
            }
            if c == b'`' {
                i += 1;
                entering = Some(TEMPLATE);
                continue;
            }
            // A `/` or a `<`: what it is depends on what stands before it.
            let after_value = ends_on_value(b, from, i, value);
            if c == b'/' {
                let d = byte(b, i + 1);
                if d == Some(b'/') {
                    // A comment says nothing of what stands before the code after it.
                    value = after_value;
                    i = find(b, b'\n', i + 2).map_or(n, |eol| eol + 1);
                    continue;
                }
                if d == Some(b'*') {
                    value = after_value;
                    i = find_close_comment(b, i + 2)? + 2;
                    continue;
                }
                if !after_value {
                    // A regular expression: to its closing `/`, a class's `/` aside.
                    let mut j = i + 1;
                    let mut in_class = false;
                    let mut closed = false;
                    while j < n {
                        let k = b[j];
                        if k == b'\n' || k == b'\r' {
                            break;
                        }
                        if k == b'\\' {
                            j += 1;
                        } else if k == b'[' {
                            in_class = true;
                        } else if k == b']' {
                            in_class = false;
                        } else if k == b'/' && !in_class {
                            closed = true;
                            break;
                        }
                        j += 1;
                    }
                    if closed {
                        j += 1;
                        while is_name_part(byte(b, j)) {
                            j += 1;
                        }
                        value = true;
                        i = j;
                        continue;
                    }
                }
                value = false;
                i += 1;
                continue;
            }
            // <
            if !after_value {
                let d = byte(b, i + 1);
                if d == Some(b'>') || is_name_start(d) {
                    opening = true;
                    continue;
                }
            }
            value = false;
            i += 1;
            // `1 << n` is one operator: its second `<` opens nothing.
            if byte(b, i) == Some(b'<') {
                i += 1;
            }
            continue;
        }

        if frame == TEMPLATE {
            // Text up to the closing backtick, an escape or a `${`.
            i = run_end(b, i, b"`\\$");
            if i >= n {
                return None;
            }
            let c = b[i];
            if c == b'`' {
                i += 1;
                leaving = true;
            } else if c == b'\\' {
                i += 2;
            } else if byte(b, i + 1) == Some(b'{') {
                i += 2;
                entering = Some(CODE);
            } else {
                i += 1;
            }
            continue;
        }

        if frame == TAG {
            let c = b[i];
            if c <= 32 {
                i += 1;
                continue;
            }
            if c == b'>' {
                i += 1;
                *frames.last_mut()? = CHILDREN;
                frame = CHILDREN;
                continue;
            }
            if c == b'/' {
                let d = byte(b, i + 1);
                if d == Some(b'>') {
                    i += 2;
                    leaving = true;
                    continue;
                }
                if d == Some(b'/') {
                    i = find(b, b'\n', i + 2).map_or(n, |eol| eol + 1);
                    continue;
                }
                if d == Some(b'*') {
                    i = find_close_comment(b, i + 2)? + 2;
                    continue;
                }
                return None;
            }
            if c == b'{' {
                // The `{` of a spread.
                i += 1;
                entering = Some(CODE);
                continue;
            }
            // An attribute: its name, then `=` and a string, a `{…}` or an element.
            i = read_jsx_name(b, i, &mut spans)?;
            while is_blank(byte(b, i)) {
                i += 1;
            }
            if byte(b, i) != Some(b'=') {
                continue;
            }
            i += 1;
            while is_blank(byte(b, i)) {
                i += 1;
            }
            match byte(b, i) {
                Some(quote @ (b'"' | b'\'')) => i = find(b, quote, i + 1)? + 1,
                Some(b'{') => {
                    i += 1;
                    entering = Some(CODE);
                }
                Some(b'<') => opening = true,
                _ => return None,
            }
            continue;
        }

        // CHILDREN: text up to an expression, an element or the closing tag.
        i = run_end(b, i, b"<{");
        if i >= n {
            return None;
        }
        if b[i] == b'{' {
            i += 1;
            entering = Some(CODE);
            continue;
        }
        let d = byte(b, i + 1);
        if d == Some(b'/') {
            // The closing tag, whose name is read like the opening one's.
            let mut k = i + 2;
            while is_blank(byte(b, k)) {
                k += 1;
            }
            if byte(b, k) != Some(b'>') {
                k = read_jsx_name(b, k, &mut spans)?;
                while is_blank(byte(b, k)) {
                    k += 1;
                }
                if byte(b, k) != Some(b'>') {
                    return None;
                }
            }
            i = k + 1;
            leaving = true;
        } else if d == Some(b'>') || is_name_start(d) {
            opening = true;
        } else {
            return None;
        }
    }

    // Everything opened was closed: the file was read to its end as what it is.
    (frames.len() == 1 && depth == 0).then_some(spans)
}
