//! The tokens of Rust code, each with its place in the text it was written in, so that what a macro makes of them can still be found.

use super::exact;
use std::sync::Arc;

/// A token, by its place in a [`Tokens`].
pub type Tok = u32;
/// No token.
pub const NONE: Tok = u32::MAX;

/// The source of an [`Kind::OpenPart`] that holds a type.
pub const TYPE_PART: u16 = 1;

/// What a token is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Name,
    Lifetime,
    Int,
    Float,
    Str,
    Bytes,
    CStr,
    Char,
    Byte,
    /// One character; [`Token::is_glued`] says whether the next one follows at once.
    Punct,
    Open,
    Close,
    /// Around what stood for a macro's variable: no bracket is written, but it is one expression or, with [`TYPE_PART`] as its source, one type.
    OpenPart,
    ClosePart,
    /// A documentation comment. It is an attribute, which matters only to the rules of a macro: it is a token only in a macro's brackets.
    Doc,
}

/// One token.
#[derive(Clone, Copy, Debug)]
pub struct Token {
    pub kind: Kind,
    /// What it is at a glance ([`Token::sign`] and the rest): the character of a sign, with a bit for one that the next follows at once; for a name whether it is a keyword.
    class: u8,
    /// Which of the texts it stands in.
    pub source: u16,
    /// The expansion that made it out of a macro's own text; two local names are one only if this is the same.
    pub mark: u32,
    pub start: u32,
    pub end: u32,
}

/// The bit of a sign that the next one follows at once.
const GLUED: u8 = 0x80;
/// The class of a word that names nothing.
const KEYWORD: u8 = 1;
/// That of a keyword that may be a segment of a path.
const PATH_WORD: u8 = 2;

impl Token {
    /// A bracket that nobody wrote. @param kind: which; @param source: the text it is said to stand in; @param at: where.
    pub fn unwritten(kind: Kind, source: u16, at: u32) -> Token {
        Token { kind, class: 0, source, mark: 0, start: at, end: at }
    }

    /// The same token in what a macro made. @param source: the text it stands in there; @param mark: the expansion.
    pub fn taken_from(self, source: u16, mark: u32) -> Token {
        Token { source, mark, ..self }
    }

    /// The name that begins here and has the next token in it: `$crate`. @param end: where it ends.
    pub fn as_name(self, end: u32) -> Token {
        Token { kind: Kind::Name, class: 0, end, ..self }
    }

    /// The character, if it is a sign.
    pub fn sign(self) -> Option<u8> {
        (self.kind == Kind::Punct).then_some(self.class & !GLUED)
    }

    /// Whether it is a sign that the next one follows at once.
    pub fn is_glued(self) -> bool {
        self.kind == Kind::Punct && self.class & GLUED != 0
    }

    /// Whether it is a word that can name something.
    pub fn is_name(self) -> bool {
        self.kind == Kind::Name && self.class == 0
    }

    /// Whether it is `crate`, `self`, `Self` or `super`.
    pub fn is_path_word(self) -> bool {
        self.kind == Kind::Name && self.class == PATH_WORD
    }

    /// Whether it is a word that names nothing.
    pub fn is_keyword(self) -> bool {
        self.kind == Kind::Name && self.class == KEYWORD
    }
}

/// The class of a word. @param word: the word, with its `r#`.
fn class_of(word: &str) -> u8 {
    match word {
        "as" | "async" | "await" | "break" | "const" | "continue" | "dyn" | "else" | "enum" | "extern" | "false" | "fn" | "for" | "if" | "impl" | "in" | "let" | "loop" | "match" | "mod" | "move" | "mut" | "pub"
        | "ref" | "return" | "static" | "struct" | "trait" | "true" | "type" | "unsafe" | "use" | "where" | "while" => KEYWORD,
        "crate" | "self" | "Self" | "super" => PATH_WORD,
        _ => 0,
    }
}

/// A text that tokens stand in.
#[derive(Clone)]
pub struct Source {
    /// The file, as whoever reads the tokens numbers it.
    pub file: u32,
    pub text: Arc<str>,
}

/// A run of tokens and the texts they stand in.
#[derive(Clone, Default)]
pub struct Tokens {
    pub sources: Vec<Source>,
    pub all: Vec<Token>,
    /// For each bracket the place of the other one.
    pub mates: Vec<Tok>,
}

impl Tokens {
    /// @param at: a token.
    pub fn text(&self, at: Tok) -> &str {
        let token = self.all[at as usize];
        self.written(token)
    }

    /// @param token: a token of these.
    pub fn written(&self, token: Token) -> &str {
        let text = self.raw(token);
        if token.kind == Kind::Name { text.strip_prefix("r#").unwrap_or(text) } else { text }
    }

    /// The text with the `r#` of a name that would be a keyword. @param token: a token of these.
    pub fn raw(&self, token: Token) -> &str {
        match token.kind {
            Kind::OpenPart | Kind::ClosePart => "",
            _ => &self.sources[token.source as usize].text[token.start as usize..token.end as usize],
        }
    }

    /// Finds the other bracket of each one; whether every bracket has one.
    pub fn pair(&mut self) -> bool {
        self.mates = vec![NONE; self.all.len()];
        let mut open: Vec<Tok> = Vec::new();
        let mut is_whole = true;
        for at in 0..self.all.len() as Tok {
            match self.all[at as usize].kind {
                Kind::Open | Kind::OpenPart => open.push(at),
                Kind::Close | Kind::ClosePart => {
                    let is_mate = open.last().is_some_and(|o| self.closes(*o, at));
                    let Some(mate) = open.pop().filter(|_| is_mate) else {
                        is_whole = false;
                        continue;
                    };
                    self.mates[mate as usize] = at;
                    self.mates[at as usize] = mate;
                }
                _ => {}
            }
        }
        is_whole && open.is_empty()
    }

    /// Whether two brackets belong together. @param open: the first; @param close: the second.
    fn closes(&self, open: Tok, close: Tok) -> bool {
        matches!((self.kind(open), self.text(open), self.text(close)), (Kind::OpenPart, ..) | (_, "(", ")") | (_, "[", "]") | (_, "{", "}") | (_, _, ""))
            && (self.kind(open) == Kind::OpenPart) == (self.kind(close) == Kind::ClosePart)
    }

    /// @param at: a token.
    pub fn kind(&self, at: Tok) -> Kind {
        self.all[at as usize].kind
    }

    /// Adds the brackets that close what does not end, and takes out those that close nothing. What is in a bracket is set in further than the line the bracket opens on, so a line that is not closes it; and a bracket that begins a line closes the one that opens on a line set in as far. An added bracket has no text.
    fn mend(&mut self) {
        let Some(text) = self.sources.first().map(|source| Arc::clone(&source.text)) else { return };
        let mut open: Vec<Opened> = Vec::new();
        let mut out: Vec<Token> = Vec::with_capacity(self.all.len() + 8);
        // @param out: the tokens so far; @param count: how many brackets end before the next one.
        let close = |out: &mut Vec<Token>, count: usize| {
            let at = out.last().map_or(0, |last| last.end);
            out.extend((0..count).map(|_| Token::unwritten(Kind::Close, 0, at)));
        };
        let (mut line, mut indent, mut before) = (0, None, 0);
        for token in &self.all {
            if let Some(at) = text[before..token.start as usize].rfind('\n') {
                (line, indent) = (before + at + 1, None);
            }
            before = token.start as usize;
            let indent = *indent.get_or_insert_with(|| text[line..].bytes().take_while(|b| matches!(b, b' ' | b'\t')).count());
            let is_first = line + indent == token.start as usize;
            let written = text.as_bytes()[token.start as usize];
            match token.kind {
                Kind::Close => {
                    // @param opened: a bracket that is open.
                    let mates = |opened: &Opened| matches!((opened.bracket, written), (b'(', b')') | (b'[', b']') | (b'{', b'}'));
                    let level = open.iter().rposition(|o| mates(o) && if is_first { o.indent == indent } else { o.line == line });
                    let nearest = open.last().filter(|o| mates(o) && (!is_first || o.indent > indent)).map(|_| open.len() - 1);
                    let Some(mate) = (if is_first { level.or(nearest) } else { nearest.or(level) }) else { continue };
                    close(&mut out, open.len() - 1 - mate);
                    open.truncate(mate);
                }
                kind => {
                    let kept = if is_first { open.iter().rposition(|o| o.indent < indent).map_or(0, |at| at + 1) } else { open.len() };
                    close(&mut out, open.len() - kept);
                    open.truncate(kept);
                    if kind == Kind::Open {
                        open.push(Opened { bracket: written, line, indent });
                    }
                }
            }
            out.push(*token);
        }
        close(&mut out, open.len());
        self.all = out;
    }
}

/// A bracket that is open, as [`Tokens::mend`] knows it.
struct Opened {
    bracket: u8,
    /// Where the line it stands on begins, and how far that is set in.
    line: usize,
    indent: usize,
}

/// Reads a text; nothing where a string or a comment does not end. @param text: the text; @param file: the number of its file.
pub fn tokens(text: &Arc<str>, file: u32) -> Option<Tokens> {
    lexed(text, file, false)
}

/// Reads a file, with every bracket paired. One that is being written may lack a quote or a bracket: then a string ends with its line, and what closes what is told by how far the lines are set in ([`Tokens::mend`]). @param text: the text; @param file: the number of its file.
pub fn mended(text: &Arc<str>, file: u32) -> Tokens {
    let mut out = tokens(text, file).or_else(|| lexed(text, file, true)).unwrap_or_default();
    if !out.pair() {
        out.mend();
        out.pair();
    }
    out.all = exact(out.all);
    out
}

/// @param text: the text; @param file: the number of its file; @param is_lenient: whether what does not end ends with its line.
fn lexed(text: &Arc<str>, file: u32, is_lenient: bool) -> Option<Tokens> {
    let mut out = Tokens { sources: vec![Source { file, text: Arc::clone(text) }], all: Vec::with_capacity(text.len() / 4), mates: Vec::new() };
    let bytes = text.as_bytes();
    let mut at = if text.starts_with("#!") && !text[2..].trim_start().starts_with('[') { text.find('\n').unwrap_or(text.len()) } else { 0 };
    let mut depth = 0;
    let mut line_end = 0;
    while at < bytes.len() {
        let start = at;
        let next = bytes.get(at + 1).copied().unwrap_or(0);
        if at >= line_end {
            line_end = memchr(bytes, at, b'\n');
        }
        // @param end: where something ends, if it does; @param is_one_line: whether it is rarely longer than its line.
        let ended = |end: Option<usize>, is_one_line: bool| match end {
            Some(end) if end <= bytes.len() && !(is_lenient && is_one_line && end > line_end && bytes[line_end - 1] != b'\\') => Some(end),
            _ => is_lenient.then_some(line_end),
        };
        let kind = match bytes[at] {
            b if b.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            b'/' if matches!(next, b'/' | b'*') => {
                at = if next == b'/' { line_end } else { ended(comment_end(bytes, at), false)? };
                if depth == 0 || !is_documentation(&bytes[start..at]) {
                    continue;
                }
                Kind::Doc
            }
            b'"' => {
                at = ended(quote_end(bytes, at), true)?;
                Kind::Str
            }
            b'r' | b'b' | b'c' if prefixed(bytes, at) => {
                let (kind, end) = prefixed_string(bytes, at);
                at = ended(end, false)?;
                kind
            }
            b'\'' => {
                let (kind, end) = quoted(text, at);
                at = ended(end, true)?;
                kind
            }
            b if b.is_ascii_digit() => number(bytes, &mut at),
            b'(' | b'[' | b'{' => {
                at += 1;
                depth += (depth > 0 || is_macro(&out)) as u32;
                Kind::Open
            }
            b')' | b']' | b'}' => {
                at += 1;
                depth = depth.saturating_sub(1);
                Kind::Close
            }
            b if is_name_byte(b) => {
                if b == b'r' && next == b'#' {
                    at += 2;
                }
                name_end(text, &mut at);
                if at == start {
                    at += text[at..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                Kind::Name
            }
            _ => {
                at += 1;
                Kind::Punct
            }
        };
        let class = match kind {
            Kind::Punct if bytes.get(at).is_some_and(|b| b.is_ascii_punctuation() && !matches!(b, b'"' | b'(' | b')' | b'[' | b']' | b'{' | b'}' | b'_')) => bytes[start] | GLUED,
            Kind::Punct => bytes[start],
            Kind::Name => class_of(&text[start..at]),
            _ => 0,
        };
        out.all.push(Token { kind, class, source: 0, mark: 0, start: start as u32, end: at as u32 });
    }
    Some(out)
}

/// Whether a comment documents what follows it. @param comment: the comment.
fn is_documentation(comment: &[u8]) -> bool {
    matches!(comment.get(2), Some(b'/' | b'*')) && comment.get(3) != comment.get(2) && comment.len() > 4 - (comment[1] == b'/') as usize
}

/// Whether a bracket that comes next holds a macro's rules or its input: after `name!` or `macro_rules! name`. @param tokens: what is before it.
fn is_macro(tokens: &Tokens) -> bool {
    let mut before = tokens.all.iter().rev();
    let last = before.next().map(|t| if t.kind == Kind::Name { before.next() } else { Some(t) });
    let is_sign = last.flatten().is_some_and(|t| t.kind == Kind::Punct && tokens.raw(*t) == "!");
    is_sign && before.next().is_some_and(|t| t.kind == Kind::Name && !matches!(tokens.raw(*t), "if" | "while" | "match" | "return" | "in" | "else" | "break"))
}

/// The place of a byte, or the end. @param bytes: the text; @param from: where to begin; @param byte: the byte.
fn memchr(bytes: &[u8], from: usize, byte: u8) -> usize {
    bytes[from..].iter().position(|b| *b == byte).map_or(bytes.len(), |n| from + n)
}

/// @param byte: a byte that may be part of a name.
fn is_name_byte(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphanumeric() || byte >= 0x80
}

/// Goes to the end of a name. @param text: the text; @param at: where.
fn name_end(text: &str, at: &mut usize) {
    *at += text.as_bytes()[*at..].iter().take_while(|b| **b == b'_' || b.is_ascii_alphanumeric()).count();
    while let Some(c) = text[*at..].chars().next().filter(|c| *c == '_' || c.is_alphanumeric()) {
        *at += c.len_utf8();
    }
}

/// The end of a comment, which may have others in it. @param bytes: the text; @param at: where it begins.
fn comment_end(bytes: &[u8], mut at: usize) -> Option<usize> {
    let mut depth = 0;
    loop {
        match bytes.get(at..at + 2)? {
            b"/*" => {
                depth += 1;
                at += 2;
            }
            b"*/" => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => at += 1,
        }
    }
}

/// Whether a letter begins a string and not a name. @param bytes: the text; @param at: where the letter is.
fn prefixed(bytes: &[u8], at: usize) -> bool {
    let letters = bytes[at..].iter().take(3).take_while(|b| b.is_ascii_alphabetic()).count();
    if !matches!(&bytes[at..at + letters], b"r" | b"b" | b"br" | b"c" | b"cr") {
        return false;
    }
    let is_raw = bytes[at + letters - 1] == b'r';
    let hashes = if is_raw { bytes[at + letters..].iter().take_while(|b| **b == b'#').count() } else { 0 };
    match bytes.get(at + letters + hashes) {
        Some(b'"') => true,
        Some(b'\'') => bytes[at] == b'b' && letters == 1,
        _ => false,
    }
}

/// What `r"…"`, `b"…"`, `b'…'` and the like are, and where they end if they do. @param bytes: the text; @param at: where.
fn prefixed_string(bytes: &[u8], mut at: usize) -> (Kind, Option<usize>) {
    let kind = match bytes[at] {
        b'b' => Kind::Bytes,
        b'c' => Kind::CStr,
        _ => Kind::Str,
    };
    while bytes[at].is_ascii_alphabetic() {
        at += 1;
    }
    if bytes[at] == b'\'' {
        return (Kind::Byte, quote_end(bytes, at));
    }
    if bytes[at - 1] != b'r' {
        return (kind, quote_end(bytes, at));
    }
    let hashes = bytes[at..].iter().take_while(|b| **b == b'#').count();
    at += hashes + 1;
    loop {
        at = memchr(bytes, at, b'"') + 1;
        if at > bytes.len() {
            return (kind, None);
        }
        if bytes[at..].iter().take(hashes).filter(|b| **b == b'#').count() == hashes {
            return (kind, Some(at + hashes));
        }
    }
}

/// Where what is quoted ends, with escapes in it. @param bytes: the text; @param at: where its first quote is.
fn quote_end(bytes: &[u8], at: usize) -> Option<usize> {
    let quote = bytes[at];
    let mut at = at + 1;
    loop {
        match bytes.get(at)? {
            b'\\' => at += 2,
            byte if *byte == quote => return Some(at + 1),
            _ => at += 1,
        }
    }
}

/// Whether a character or a lifetime begins, and where it ends if it does. @param text: the text; @param at: where its quote is.
fn quoted(text: &str, at: usize) -> (Kind, Option<usize>) {
    let mut chars = text[at + 1..].char_indices();
    let (Some((_, first)), Some((after, second))) = (chars.next(), chars.next()) else { return (Kind::Lifetime, None) };
    if first == '\\' {
        return (Kind::Char, quote_end(text.as_bytes(), at));
    }
    if second == '\'' {
        return (Kind::Char, Some(at + 1 + after + 1));
    }
    let mut end = at + 1;
    name_end(text, &mut end);
    (Kind::Lifetime, Some(end))
}

/// Reads a number: in `1..2` and `1.max(2)` the dot is not its. @param bytes: the text; @param at: where.
fn number(bytes: &[u8], at: &mut usize) -> Kind {
    let start = *at;
    // @param at: where to look.
    let byte = |at: usize| bytes.get(at).copied().unwrap_or(0);
    let is_plain = !(byte(start) == b'0' && matches!(byte(start + 1), b'x' | b'o' | b'b'));
    let mut kind = Kind::Int;
    while is_name_byte(byte(*at)) {
        if is_plain && matches!(byte(*at), b'e' | b'E') && matches!(byte(*at + 1), b'+' | b'-') {
            kind = Kind::Float;
            *at += 1;
        }
        *at += 1;
        if is_plain && kind == Kind::Int && byte(*at) == b'.' && byte(*at + 1) != b'.' && (byte(*at + 1).is_ascii_digit() || !is_name_byte(byte(*at + 1))) {
            kind = Kind::Float;
            *at += 1;
        }
    }
    let text = &bytes[start..*at];
    let is_float = is_plain && (text.ends_with(b"f32") || text.ends_with(b"f64") || text.iter().any(|b| matches!(b, b'e' | b'E')) && !text.ends_with(b"size"));
    if is_float { Kind::Float } else { kind }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @param text: some code.
    fn read(text: &str) -> Vec<(Kind, String)> {
        let tokens = tokens(&Arc::from(text), 0).unwrap();
        tokens.all.iter().map(|t| (t.kind, tokens.written(*t).to_string())).collect()
    }

    #[test]
    fn tells_what_begins_alike_apart() {
        use Kind::*;
        for (text, kinds) in [
            ("'a' 'a '\\'' '\\u{41}' 'é'", vec![Char, Lifetime, Char, Char, Char]),
            ("b'x' b\"x\" br#\"a\"b\"# r\"\\\" c\"x\" r#type b r", vec![Byte, Bytes, Bytes, Str, CStr, Name, Name, Name]),
            ("1.max(2)", vec![Int, Punct, Name, Open, Int, Close]),
            ("1..2 1. 1.5e-3 2f64 0xFFe+1 1usize", vec![Int, Punct, Punct, Int, Float, Float, Float, Int, Punct, Int, Int]),
            ("/* /* */ */ a // b\n/// c\nd", vec![Name, Name]),
            ("a! { /// b\n//// c\n// d\n /** e */ /**/ /*** f */ }", vec![Name, Punct, Open, Doc, Doc, Close]),
            ("macro_rules! a { (/// b\n) }\n/// c\nif !b { /// d\n}", vec![Name, Punct, Name, Open, Open, Doc, Close, Close, Name, Punct, Name, Open, Close]),
            ("t.0.1", vec![Name, Punct, Float]),
        ] {
            assert_eq!(read(text).into_iter().map(|t| t.0).collect::<Vec<_>>(), kinds, "{text}");
        }
        assert_eq!(read("r#type")[0].1, "type");
        assert!(tokens(&Arc::from("\"a"), 0).is_none() && tokens(&Arc::from("/* a"), 0).is_none());
    }

    #[test]
    fn a_file_that_is_being_written_is_mended() {
        for (text, whole) in [
            ("impl A for B {\nimpl A for B {\n    fn a() {}\n}\nfn b() {}\n", "impl A for B { \u{7d} impl A for B { fn a ( ) { } } fn b ( ) { }"),
            ("mod m {\n    fn a() {\n        if x {\n        b(1);\n    }\n    fn c() {}\n}", "mod m { fn a ( ) { if x { } b ( 1 ) ; } fn c ( ) { } }"),
            ("fn a() {\n    }\n    b();\n}\nfn c() {}", "fn a ( ) { b ( ) ; } fn c ( ) { }"),
            ("fn a() {\n    b(c(1);\n    d();\n}", "fn a ( ) { b ( c ( 1 ) ; ) d ( ) ; }"),
            ("fn a() {\n    b(1));\n}\n}\nfn c() {}", "fn a ( ) { b ( 1 ) ; } fn c ( ) { }"),
            ("fn a() {\n    b(\"c);\n}\nfn d() {}\n", "fn a ( ) { b ( \"c); ) } fn d ( ) { }"),
            ("fn a() {}\n/* b\nfn c() {}", "fn a ( ) { } fn c ( ) { }"),
            ("fn a() {}\nlet b = '", "fn a ( ) { } let b = '"),
            ("fn a(", "fn a ( )"),
        ] {
            let tokens = mended(&Arc::from(text), 0);
            // @param at: a token.
            let shown = |at: usize| match (tokens.all[at].kind, tokens.text(at as Tok)) {
                (Kind::Close, "") => match tokens.text(tokens.mates[at]) {
                    "(" => ")",
                    "[" => "]",
                    _ => "}",
                },
                (_, text) => text,
            };
            let read: Vec<&str> = (0..tokens.all.len()).map(shown).collect();
            assert_eq!(read.join(" "), whole, "{text}");
            assert!((0..tokens.all.len()).all(|at| !matches!(tokens.all[at].kind, Kind::Open | Kind::Close) || tokens.mates[at] != NONE), "{text}");
        }
    }

    #[test]
    fn pairs_brackets() {
        let mut all = tokens(&Arc::from("f(a[1]) {}"), 0).unwrap();
        assert!(all.pair());
        assert_eq!(all.mates[1], 6);
        assert!(!tokens(&Arc::from("f(]"), 0).unwrap().pair());
    }
}
