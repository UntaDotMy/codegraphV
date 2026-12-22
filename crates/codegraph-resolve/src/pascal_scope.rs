//! Pascal scope resolution — port of `src/resolution/pascal-scope.ts`.
//!
//! A parameterless routine is called without parentheses in Delphi (`Before;`,
//! `Result := FProvider.Value + 1`), and the same spelling reads a field, a property, a variable
//! or a constant. The extractor records such a name as a `references` ref named `{mode}.Name` or
//! `{mode}.Receiver.Name` (`{call}` a statement, `{read}` a value, `{ref}` a method pointer,
//! `{recv}` a receiver), the routine's class after an `@`, and a receiver the routine declares
//! itself as its type after a `:`.
//!
//! Such a ref links only to a method or function the name reaches by Delphi's scope rules — the
//! routine's class and its ancestors, then the unit, then the units it uses, last first — or,
//! through a receiver, a method of the receiver's declared type. The first declaration of the
//! name in that order decides: data there links nothing. The same lookup gates calls to the
//! System unit's names, calls to routines nested in others, and calls another strategy resolved
//! to data.

use crate::ctx::{js_lower, Ctx};
use crate::name_matcher::members::declared_supertypes;
use crate::name_matcher::util::{after_col, before_col, lines_of};
use crate::types::{NodeRef, ResolvedBy, ResolvedRef, UnresolvedRef};
use codegraph_jsre::{escape_regex, re, Re};
use codegraph_types::jscompat::{is_js_space, js_trim, js_trim_start, utf16_len};
use codegraph_types::{EdgeKind, Language, NodeKind, ReferenceKind};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Call,
    Read,
    Ref,
    Recv,
    Args,
}

#[derive(Clone)]
struct Found {
    node: NodeRef,
    resolved_by: ResolvedBy,
    confidence: f64,
}

fn parenless() -> &'static Re {
    re!(r"^\{(call|read|ref|recv|args)(?:=([^@}]+))?(?:@([^}]+))?\}\.(.+)$")
}

fn is_class_kind(k: NodeKind) -> bool {
    matches!(k, NodeKind::Class | NodeKind::Struct | NodeKind::Interface)
}

/// What a unit declares by name at its top level.
fn is_unit_kind(k: NodeKind) -> bool {
    matches!(
        k,
        NodeKind::Function
            | NodeKind::Variable
            | NodeKind::Constant
            | NodeKind::Class
            | NodeKind::Struct
            | NodeKind::Interface
            | NodeKind::Enum
            | NodeKind::TypeAlias
            | NodeKind::EnumMember
    )
}

/// What a class declares as its members.
fn is_member_kind(k: NodeKind) -> bool {
    matches!(
        k,
        NodeKind::Method
            | NodeKind::Field
            | NodeKind::Property
            | NodeKind::Constant
            | NodeKind::Variable
    )
}

/// Declarations that hold a value rather than run code.
fn is_data_kind(k: NodeKind) -> bool {
    matches!(
        k,
        NodeKind::Field
            | NodeKind::Property
            | NodeKind::Variable
            | NodeKind::Constant
            | NodeKind::EnumMember
    )
}

/// The RTL's routine types whose names don't say so (`TProc`, `TFunc<T>`), lowercased.
fn is_rtl_procedural_type(lower: &str) -> bool {
    matches!(
        lower,
        "tproc"
            | "tfunc"
            | "tpredicate"
            | "tcomparison"
            | "tthreadprocedure"
            | "tlistsortcompare"
            | "tstringlistsortcompare"
    )
}

/// The System unit's value types, lowercased. None of them holds a routine.
fn is_system_value_type(lower: &str) -> bool {
    matches!(
        lower,
        "boolean"
            | "bytebool"
            | "wordbool"
            | "longbool"
            | "integer"
            | "cardinal"
            | "shortint"
            | "smallint"
            | "longint"
            | "longword"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "byte"
            | "word"
            | "dword"
            | "nativeint"
            | "nativeuint"
            | "single"
            | "double"
            | "extended"
            | "real"
            | "currency"
            | "comp"
            | "char"
            | "ansichar"
            | "widechar"
            | "string"
            | "ansistring"
            | "widestring"
            | "unicodestring"
            | "shortstring"
            | "rawbytestring"
            | "utf8string"
            | "pchar"
            | "pansichar"
            | "pwidechar"
            | "pointer"
            | "variant"
            | "olevariant"
            | "tdatetime"
            | "tdate"
            | "ttime"
    )
}

const MAX_HIERARCHY_DEPTH: usize = 8;

fn is_routine(n: &NodeRef) -> bool {
    matches!(n.kind, NodeKind::Method | NodeKind::Function)
}

// ---------------------------------------------------------------------------
// `with` statements
// ---------------------------------------------------------------------------

/// A `with` statement of a file: its subjects as written (`with A, B do` has two) and the span of
/// its body, as UTF-16 offsets into the file's lines joined by `\n`.
struct WithStatement {
    subjects: Vec<String>,
    /// Just after its `do`.
    start: usize,
    /// Where its statement ends: its `;`, or the `end`, `until`, `except`, `finally` or `else`
    /// after it.
    end: usize,
    /// The `with` statement whose body holds this one.
    parent: Option<usize>,
}

/// A file's `with` statements (see scan_with_statements), and where each of its lines starts in
/// its text.
struct WithOutline {
    statements: Vec<WithStatement>,
    line_starts: Vec<usize>,
}

/// One subject of a `with` statement: statement `.0`'s `.1`-th.
type Subject = (usize, usize);

/// The routine member a bare call in a `with` body reaches as a member of a subject (Delphi looks
/// a name up in the subjects first, the innermost one first, before the routine, its class or its
/// units): in `with TJsonWriter.CreateOwnedStream(tmp) do SetText(result)`, the writer's `SetText`
/// (see with_subject_type). The member may be data. None when no subject's type declares the name,
/// and when a subject nearer the call than one that does has a type the project doesn't declare
/// whole (an RTL class, a class with an ancestor outside the project, a type the subject's text
/// doesn't say), whose members aren't known.
fn with_subject_member(lower: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    let outline = with_outline_of(&r.file_path, ctx);
    let statements = with_statements_at(&outline, r);
    if statements.is_empty() {
        return None;
    }
    let cls = class_of_call(r, ctx);
    // The subjects in the order a name is looked up in them: `with A, B do` is `with A do with B do`.
    let mut subjects: Vec<Subject> = Vec::new();
    for &s in &statements {
        for k in (0..outline.statements[s].subjects.len()).rev() {
            subjects.push((s, k));
        }
    }
    for p in 0..subjects.len() {
        let ty = with_subject_type(&outline, &subjects, p, cls.as_ref(), r, ctx)?;
        if let Some(member) = member_of_value(&ty, lower, &r.file_path, ctx) {
            return Some(member);
        }
        if !hierarchy_in_project(&ty, ctx) {
            return None;
        }
    }
    None
}

/// The `with` statements whose bodies hold a reference, the innermost first.
fn with_statements_at(outline: &WithOutline, r: &UnresolvedRef) -> Vec<usize> {
    let statements = &outline.statements;
    if statements.is_empty() {
        return Vec::new();
    }
    let Some(&line_start) = (r.line as usize).checked_sub(1).and_then(|i| outline.line_starts.get(i)) else {
        return Vec::new();
    };
    let at = line_start + r.column as usize;
    // The last statement whose body starts at or before the reference; the statements holding the
    // reference are it or the ones around it.
    let mut k = statements.partition_point(|s| s.start <= at).checked_sub(1);
    let mut holding = Vec::new();
    while let Some(i) = k {
        if statements[i].end > at {
            holding.push(i);
        }
        k = statements[i].parent;
    }
    holding
}

fn with_outline_of(file_path: &str, ctx: &Ctx) -> Rc<WithOutline> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.with_outlines, file_path) {
        return hit;
    }
    let lines = lines_of(ctx, file_path);
    let mut line_starts = Vec::with_capacity(lines.len());
    let mut offset = 0;
    for line in lines.iter() {
        line_starts.push(offset);
        offset += utf16_len(line) + 1;
    }
    let joined = lines.join("\n");
    let mut statements = Vec::new();
    if re!(r"\bwith\b", "i").is_match(&joined) {
        let text: Vec<u16> = joined.encode_utf16().collect();
        // What a routine header at the start of a line follows is over, however the blocks before
        // it balanced (see header_class_at).
        let resets: Vec<usize> = header_classes(file_path, ctx)
            .iter()
            .map(|h| (h.line as usize).checked_sub(1).and_then(|i| line_starts.get(i).copied()).unwrap_or(text.len()))
            .collect();
        statements = scan_with_statements(&text, &resets);
    }
    let outline = Rc::new(WithOutline { statements, line_starts });
    put(&m.with_outlines, file_path.to_string(), Rc::clone(&outline));
    outline
}

const U_TAB: u16 = 9;
const U_LF: u16 = 10;
const U_CR: u16 = 13;
const U_SPACE: u16 = 32;
const U_AMP: u16 = 38;
const U_QUOTE: u16 = 39;
const U_LPAREN: u16 = 40;
const U_RPAREN: u16 = 41;
const U_STAR: u16 = 42;
const U_COMMA: u16 = 44;
const U_DOT: u16 = 46;
const U_SLASH: u16 = 47;
const U_SEMI: u16 = 59;
const U_LBRACKET: u16 = 91;
const U_RBRACKET: u16 = 93;
const U_LBRACE: u16 = 123;
const U_RBRACE: u16 = 125;
const U_DOLLAR: u16 = 36;

fn is_word_start(c: u16) -> bool {
    (65..=90).contains(&c) || (97..=122).contains(&c) || c == 95
}

fn is_word_part(c: u16) -> bool {
    is_word_start(c) || (48..=57).contains(&c)
}

fn index_of_units(text: &[u16], token: &[u16], from: usize) -> Option<usize> {
    let last = text.len().checked_sub(token.len())?;
    (from..=last).find(|&i| text[i..i + token.len()] == *token)
}

/// The offset after the comment or string that starts at `i` (`{…}`, directives too, `(*…*)`,
/// `//…`, `'…'` with `''` for a quote, ending at its line's end when unterminated), or `i` when
/// none does.
fn trivia_end(text: &[u16], i: usize) -> usize {
    let at = |j: usize| text.get(j).copied().unwrap_or(0);
    let c = at(i);
    if c == U_LBRACE {
        return text[i + 1..].iter().position(|&d| d == U_RBRACE).map_or(text.len(), |e| i + 1 + e + 1);
    }
    if c == U_LPAREN && at(i + 1) == U_STAR {
        return index_of_units(text, &[U_STAR, U_RPAREN], i + 2).map_or(text.len(), |e| e + 2);
    }
    if c == U_SLASH && at(i + 1) == U_SLASH {
        return text[i + 2..].iter().position(|&d| d == U_LF).map_or(text.len(), |e| i + 2 + e);
    }
    if c == U_QUOTE {
        let mut j = i + 1;
        while j < text.len() {
            let d = text[j];
            if d == U_QUOTE {
                if at(j + 1) != U_QUOTE {
                    return j + 1;
                }
                j += 2;
            } else if d == U_LF {
                return j;
            } else {
                j += 1;
            }
        }
        return j;
    }
    i
}

struct OpenWith {
    index: usize,
    depth: usize,
    parens: usize,
    ifs: usize,
}

/// The `with` statements of a Pascal text, in the order they start. A statement's body runs from
/// its `do` to the `;` that ends the statement, or to the `end`, `until`, `except` or `finally` of
/// the block it is in, or to an `else` that isn't one of its own `if`s'. `begin`, `try`, `case`,
/// `asm` and `repeat` open blocks; a block's `end` with none open (a record's, a class's) is passed
/// over. At each offset in `resets` (the routine headers at the start of a line) every open
/// statement and block ends.
fn scan_with_statements(text: &[u16], resets: &[usize]) -> Vec<WithStatement> {
    let mut statements: Vec<WithStatement> = Vec::new();
    let mut blocks: Vec<String> = Vec::new();
    let mut open: Vec<OpenWith> = Vec::new();
    let mut parens = 0usize;
    fn close_while(
        statements: &mut [WithStatement],
        open: &mut Vec<OpenWith>,
        at: usize,
        ends: impl Fn(&OpenWith) -> bool,
    ) {
        while open.last().is_some_and(&ends) {
            let o = open.pop().unwrap();
            statements[o.index].end = at;
        }
    }
    let mut reset = 0;
    let n = text.len();
    let mut i = 0;
    while i < n {
        if reset < resets.len() && i >= resets[reset] {
            close_while(&mut statements, &mut open, resets[reset], |_| true);
            blocks.clear();
            parens = 0;
            while reset < resets.len() && resets[reset] <= i {
                reset += 1;
            }
        }
        let c = text[i];
        if matches!(c, U_SPACE | U_TAB | U_LF | U_CR) {
            i += 1;
            continue;
        }
        let skip = trivia_end(text, i);
        if skip > i {
            i = skip;
            continue;
        }
        if !is_word_start(c) {
            if c == U_LPAREN || c == U_LBRACKET {
                parens += 1;
            } else if c == U_RPAREN || c == U_RBRACKET {
                parens = parens.saturating_sub(1);
                close_while(&mut statements, &mut open, i, |o| o.parens > parens);
            } else if c == U_SEMI {
                let depth = blocks.len();
                close_while(&mut statements, &mut open, i, |o| o.depth >= depth && o.parens >= parens);
            }
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < n && is_word_part(text[j]) {
            j += 1;
        }
        let top = blocks.last().cloned();
        let before = if i > 0 { text[i - 1] } else { 0 };
        // A keyword written as a name (`&begin`, `Foo.End`) is a name, and an assembler block is
        // over only at its `end`.
        let word = if before == U_AMP || before == U_DOT {
            String::new()
        } else {
            String::from_utf16_lossy(&text[i..j]).to_ascii_lowercase()
        };
        if top.as_deref() == Some("asm") && word != "end" {
            i = j;
            continue;
        }
        let depth = blocks.len();
        match word.as_str() {
            "begin" | "try" | "case" | "asm" | "repeat" => blocks.push(word.clone()),
            "end" => {
                close_while(&mut statements, &mut open, i, |o| o.depth >= depth);
                blocks.pop();
            }
            "until" => {
                if top.as_deref() == Some("repeat") {
                    close_while(&mut statements, &mut open, i, |o| o.depth >= depth);
                    blocks.pop();
                }
            }
            "except" | "finally" => close_while(&mut statements, &mut open, i, |o| o.depth >= depth),
            "if" => {
                if let Some(o) = open.last_mut() {
                    if o.depth == depth && o.parens == parens {
                        o.ifs += 1;
                    }
                }
            }
            "else" => {
                // The `else` of an `if` in a statement's body, else the statement's end.
                while let Some(o) = open.last_mut() {
                    if o.depth < depth || o.parens != parens {
                        break;
                    }
                    if o.ifs > 0 {
                        o.ifs -= 1;
                        break;
                    }
                    let o = open.pop().unwrap();
                    statements[o.index].end = i;
                }
            }
            "with" => {
                if let Some((subjects, end)) = with_subjects_at(text, j) {
                    statements.push(WithStatement { subjects, start: end, end: n, parent: open.last().map(|o| o.index) });
                    open.push(OpenWith { index: statements.len() - 1, depth, parens, ifs: 0 });
                    j = end;
                }
            }
            _ => {}
        }
        i = j;
    }
    statements
}

/// A `with` statement's subjects, from just after its `with` to its `do`, and the offset after
/// the `do`; None when no `do` closes them within a couple of thousand characters.
fn with_subjects_at(text: &[u16], from: usize) -> Option<(Vec<String>, usize)> {
    let mut subjects = Vec::new();
    let clean = |s: &[u16]| -> String {
        let s = String::from_utf16_lossy(s);
        let s = re!(r"\{[^}]*\}|\(\*[\s\S]*?\*\)|\/\/[^\n]*", "g").replace_all_str(&s, " ");
        js_trim(&re!(r"\s+", "g").replace_all_str(&s, " ")).to_string()
    };
    let mut depth: i64 = 0;
    let mut part_start = from;
    let limit = text.len().min(from + 2000);
    let mut i = from;
    while i < limit {
        let c = text[i];
        let skip = trivia_end(text, i);
        if skip > i {
            i = skip;
            continue;
        }
        if is_word_start(c) {
            let mut j = i + 1;
            while j < text.len() && is_word_part(text[j]) {
                j += 1;
            }
            if depth == 0
                && j - i == 2
                && String::from_utf16_lossy(&text[i..j]).eq_ignore_ascii_case("do")
                && (i == 0 || text[i - 1] != U_AMP)
            {
                subjects.push(clean(&text[part_start..i]));
                return Some((subjects, j));
            }
            i = j;
            continue;
        }
        if c == U_LPAREN || c == U_LBRACKET {
            depth += 1;
        } else if c == U_RPAREN || c == U_RBRACKET {
            depth -= 1;
            if depth < 0 {
                return None;
            }
        } else if c == U_COMMA && depth == 0 {
            subjects.push(clean(&text[part_start..i]));
            part_start = i + 1;
        } else if c == U_SEMI && depth == 0 {
            return None;
        }
        i += 1;
    }
    None
}

/// One link of a `with` subject: `Items[I]` is `Items`, indexed; `TFoo.Create(Self)` two, the
/// second called.
struct SubjectLink {
    name: String,
    called: bool,
    indexed: bool,
}

/// The class (or record or interface) the project declares that a `with` statement's subject is a
/// value of, read as Delphi reads it: `Self`; a local or parameter of the calling routine, by its
/// declared type; a member of the routine's class, its unit or the units it uses, by its declared
/// type or its result's; then member by member through a chain (`Owner.Items[I]`, an indexed
/// array or generic list giving its element). A class's constructor gives an instance of the
/// class, a typecast (`TFoo(Sender)`, `Sender as TFoo`) its type, a class's name the class. A
/// subject's first name is first a member of a subject around it, as any name in a `with` body
/// is. None when the type is one the project doesn't declare, or the text doesn't say.
///
/// `subjects` are the subjects around a reference, the innermost first; the one typed is the
/// `p`-th, and the ones after it are around it.
fn with_subject_type(
    outline: &WithOutline,
    subjects: &[Subject],
    p: usize,
    cls: Option<&NodeRef>,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<NodeRef> {
    let (s, k) = subjects[p];
    let statement = &outline.statements[s];
    let m = memos(ctx);
    let key = format!("{}|{}|{}", r.file_path, statement.start, k);
    if let Some(hit) = get(&m.subject_types, &key) {
        return hit;
    }
    // Guards a cycle while the subjects around it are typed.
    put(&m.subject_types, key.clone(), None);
    let mut text: Vec<u16> = statement.subjects[k].encode_utf16().collect();
    while text.first() == Some(&U_LPAREN) && closing_bracket(&text, 0) == Some(text.len() - 1) {
        let inner = String::from_utf16_lossy(&text[1..text.len() - 1]);
        text = js_trim(&inner).encode_utf16().collect();
    }
    let text = String::from_utf16_lossy(&text);
    let ty = if let Some(cast) = re!(r"^(?:.*\S)\s+as\s+&?([A-Za-z_][\w.]*)$", "i").captures(&text) {
        class_named(cast.text(1).unwrap_or(""), &r.file_path, ctx)
    } else {
        // A member of a subject around this one, the innermost first.
        let outer = |lower: &str| -> Option<NodeRef> {
            (p + 1..subjects.len()).find_map(|q| {
                let around = with_subject_type(outline, subjects, q, cls, r, ctx)?;
                member_of_value(&around, lower, &r.file_path, ctx)
            })
        };
        subject_links(&text).and_then(|links| type_of_links(&links, cls, r, ctx, &outer))
    };
    put(&m.subject_types, key, ty.clone());
    ty
}

/// The offset of the bracket that closes the one at `open` (`(`/`[`).
fn closing_bracket(text: &[u16], open: usize) -> Option<usize> {
    let mut depth = 0i64;
    let mut i = open;
    while i < text.len() {
        let skip = trivia_end(text, i);
        if skip > i {
            i = skip;
            continue;
        }
        let c = text[i];
        if c == U_LPAREN || c == U_LBRACKET {
            depth += 1;
        } else if c == U_RPAREN || c == U_RBRACKET {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// The links of a `with` subject (see SubjectLink), or None for any other expression.
fn subject_links(text: &str) -> Option<Vec<SubjectLink>> {
    let text: Vec<u16> = text.encode_utf16().collect();
    let mut links = Vec::new();
    let mut i = 0;
    let blanks = |i: &mut usize| {
        while *i < text.len() && char::from_u32(u32::from(text[*i])).is_some_and(is_js_space) {
            *i += 1;
        }
    };
    loop {
        blanks(&mut i);
        let mut j = i;
        if text.get(j) == Some(&U_AMP) {
            j += 1;
        }
        if !text.get(j).is_some_and(|&c| is_word_start(c)) {
            return None;
        }
        let name_start = j;
        while j < text.len() && is_word_part(text[j]) {
            j += 1;
        }
        let mut link = SubjectLink { name: String::from_utf16_lossy(&text[name_start..j]), called: false, indexed: false };
        i = j;
        blanks(&mut i);
        // A generic type's arguments: `TList<TFoo>.Create`.
        if text.get(i) == Some(&u16::from(b'<')) {
            i = index_of_units(&text, &[u16::from(b'>')], i)? + 1;
        }
        loop {
            blanks(&mut i);
            match text.get(i).copied() {
                Some(c) if c == U_LPAREN || c == U_LBRACKET => {
                    let close = closing_bracket(&text, i)?;
                    if c == U_LPAREN {
                        link.called = true;
                    } else {
                        link.indexed = true;
                    }
                    i = close + 1;
                }
                // Delphi reaches a pointer's members through it: `P^.Name` is `P.Name`.
                Some(c) if c == u16::from(b'^') => i += 1,
                _ => break,
            }
        }
        links.push(link);
        blanks(&mut i);
        if i >= text.len() {
            return Some(links);
        }
        if text[i] != U_DOT {
            return None;
        }
        i += 1;
    }
}

/// What a `with` subject's links reach (see with_subject_type).
fn type_of_links(
    links: &[SubjectLink],
    cls: Option<&NodeRef>,
    r: &UnresolvedRef,
    ctx: &Ctx,
    outer: &dyn Fn(&str) -> Option<NodeRef>,
) -> Option<NodeRef> {
    let head = &links[0];
    let lower = js_lower(&head.name);
    let mut rest = &links[1..];
    let mut ty: Option<NodeRef>;
    // A class written as a value (`TFoo.Create`), whose members are its class's.
    let mut class_ref = false;
    let around = if lower == "self" || lower == "result" { None } else { outer(&lower) };
    if lower == "self" {
        ty = cls.cloned();
    } else if lower == "result" {
        // A function's result, of the type the function declares.
        ty = type_of_text(&result_type_text(r, ctx).unwrap_or_default(), &r.file_path, head.indexed, ctx, 0);
    } else if let Some(around) = around {
        (ty, class_ref) = value_of_declaration(&around, head, ctx);
    } else {
        let local = if head.called { None } else { local_type_text(&lower, r, ctx) };
        if let Some(local) = local {
            ty = type_of_text(&local, &r.file_path, head.indexed, ctx, 0);
        } else {
            let decl = nested_routine_in_scope(&lower, r, ctx)
                .map(|f| f.node)
                .or_else(|| cls.and_then(|c| member_of_self(c, &lower, &r.file_path, ctx)))
                .or_else(|| own_unit_declaration(&r.file_path, &lower, ctx))
                .or_else(|| {
                    used_unit_files(&r.file_path, ctx).iter().rev().find_map(|file| unit_declaration(file, &lower, ctx, &r.file_path))
                });
            let unit_file = if decl.is_some() { None } else { unit_file_named(&lower, &r.file_path, ctx) };
            if let Some(decl) = decl {
                (ty, class_ref) = value_of_declaration(&decl, head, ctx);
            } else if let (Some(unit_file), Some(first)) = (unit_file, rest.first()) {
                // `UnitName.Name`: what the unit declares.
                let in_unit = unit_declaration(&unit_file, &js_lower(&first.name), ctx, &r.file_path)?;
                (ty, class_ref) = value_of_declaration(&in_unit, first, ctx);
                rest = &rest[1..];
            } else {
                // A class the unit's `uses` don't show, by its name alone.
                ty = if re!(r"^T[A-Z]").is_match(&head.name) { class_named(&head.name, &r.file_path, ctx) } else { None };
                class_ref = !head.called;
            }
        }
    }
    for link in rest {
        let current = ty.as_ref()?;
        let name = js_lower(&link.name);
        let member = member_of_value(current, &name, &r.file_path, ctx);
        // A constructor called on a class gives an instance of it: one the class declares, or
        // `Create`, which every class inherits.
        let constructs = match &member {
            Some(member) => routine_keyword(member, ctx).as_deref() == Some("constructor"),
            None => name == "create",
        };
        if class_ref && constructs {
            class_ref = false;
            continue;
        }
        let member = member?;
        ty = value_type_of(&member, link.indexed, ctx);
        class_ref = false;
    }
    ty
}

/// What a subject's first link is when it names a declaration: a class (a value of it when
/// called, a typecast), or a value of a type.
fn value_of_declaration(decl: &NodeRef, link: &SubjectLink, ctx: &Ctx) -> (Option<NodeRef>, bool) {
    if is_class_kind(decl.kind) {
        return (Some(Rc::clone(decl)), !link.called);
    }
    if decl.kind == NodeKind::TypeAlias {
        return (class_named(&decl.name, &decl.file_path, ctx), !link.called);
    }
    (value_type_of(decl, link.indexed, ctx), false)
}

/// The class a member's value is of: a field's, a variable's or a property's declared type, a
/// function's result; indexed, the element of an array or a generic list, or what an array
/// property gives.
fn value_type_of(member: &NodeRef, indexed: bool, ctx: &Ctx) -> Option<NodeRef> {
    if is_routine(member) {
        let result = member.return_type.clone().or_else(|| {
            re!(r"(?:^|\))\s*:\s*([^;]+?)\s*;?\s*$")
                .captures(member.signature.as_deref().unwrap_or(""))
                .and_then(|c| c.text(1).map(str::to_string))
        })?;
        return type_of_text(&result, &member.file_path, indexed, ctx, 0);
    }
    // An array property's declared type is its element's: `property Items[I: Integer]: TItem`.
    let array_property = indexed && member.kind == NodeKind::Property && {
        let lines = lines_of(ctx, &member.file_path);
        let line = (member.start_line as usize).checked_sub(1).and_then(|i| lines.get(i)).map_or("", String::as_str);
        Re::cached(&format!(r"\bproperty\s+{}\s*\[", escape_regex(&member.name)), "i").is_match(line)
    };
    type_of_text(&declared_type_text(member, ctx), &member.file_path, indexed && !array_property, ctx, 0)
}

/// The class a written type names (through its aliases, see class_named); for an indexed value,
/// the element of an array (`array of TFoo`, an alias of one like `TFooDynArray = array of
/// TFoo;`), of a generic collection (`TObjectList<TFoo>`, a dictionary's value) or what a class's
/// default array property gives.
fn type_of_text(text: &str, from_file: &str, indexed: bool, ctx: &Ctx, depth: u32) -> Option<NodeRef> {
    // Delphi reaches a pointer's members through it (`F: ^TRec`).
    let t = re!(r"^\^\s*").replace_all_str(js_trim(text), "");
    // The type's name, which a property's `read`/`write` may follow; a generic instance's
    // (`TList<TFoo>`) is no class the project declares by that name.
    let name = re!(r"^&?([A-Za-z_][\w.]*)(?![\w.]|\s*<)").captures(&t).and_then(|c| c.text(1).map(str::to_string));
    if !indexed {
        return class_named(&name?, from_file, ctx);
    }
    let element = re!(r"^(?:packed\s+)?array\s*(?:\[[^\]]*\]\s*)?of\s+&?([A-Za-z_][\w.]*)", "i")
        .captures(&t)
        .and_then(|c| c.text(1).map(str::to_string))
        .or_else(|| {
            re!(r"^[A-Za-z_][\w.]*\s*<\s*(?:[^<>]*,\s*)?&?([A-Za-z_][\w.]*)\s*>")
                .captures(&t)
                .and_then(|c| c.text(1).map(str::to_string))
        });
    if let Some(element) = element {
        return class_named(&element, from_file, ctx);
    }
    let name = name?;
    if depth > 3 {
        return None;
    }
    let simple = js_lower(name.rsplit('.').next().unwrap_or(&name));
    for alias in types_named(&simple, ctx) {
        if alias.kind != NodeKind::TypeAlias {
            continue;
        }
        if let Some(ty) = type_of_text(&aliased_type_text(&alias, ctx), &alias.file_path, true, ctx, depth + 1) {
            return Some(ty);
        }
    }
    let cls = class_named(&name, from_file, ctx)?;
    default_property_type(&cls, ctx)
}

/// What a class's default array property gives (`property Items[I: Integer]: TFoo …; default;`).
fn default_property_type(cls: &NodeRef, ctx: &Ctx) -> Option<NodeRef> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.default_properties, &cls.id) {
        return hit;
    }
    put(&m.default_properties, cls.id.clone(), None);
    let mut ty = None;
    for c in ancestors_of(cls, ctx).iter() {
        let owner = js_lower(&c.qualified_name);
        let property = ctx.get_nodes_in_file(&c.file_path).iter().find(|n| {
            if n.kind != NodeKind::Property || owner_of(n) != owner {
                return false;
            }
            let lines = lines_of(ctx, &n.file_path);
            let at = n.start_line as usize;
            let both = format!(
                "{} {}",
                at.checked_sub(1).and_then(|i| lines.get(i)).map_or("", String::as_str),
                lines.get(at).map_or("", String::as_str)
            );
            let text = re!(r"\/\/.*$|\{[^}]*\}", "gm").replace_all_str(&both, " ");
            re!(r"\bproperty\s+\w+\s*\[[^\]]*\][^;]*;\s*default\s*;", "i").is_match(&text)
        }).cloned();
        if let Some(property) = property {
            ty = value_type_of(&property, false, ctx);
            break;
        }
    }
    put(&m.default_properties, cls.id.clone(), ty.clone());
    ty
}

/// The result type, as written, of the function making a call: the routine the reference comes
/// from, or, for code the graph gives to the file (a helper's method), the one whose header is
/// above it.
fn result_type_text(r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    let routine = routine_node(&r.from_node_id, ctx);
    let signature = match &routine {
        Some(routine) => routine.signature.clone().unwrap_or_default(),
        None => {
            let lines = lines_of(ctx, &r.file_path);
            let from = routine_header_at(&r.file_path, r.line, ctx) as usize;
            // A header's parameters may go on over a few lines.
            let mut text = String::new();
            let mut i = from;
            while i <= r.line as usize && i < from + 6 && i <= lines.len() {
                if let Some(line) = i.checked_sub(1).and_then(|k| lines.get(k)) {
                    text.push(' ');
                    text.push_str(&re!(r"\/\/.*$|\{[^}]*\}", "g").replace_all_str(line, " "));
                }
                if re!(r";\s*$").is_match(&text) && text.split('(').count() <= text.split(')').count() {
                    break;
                }
                i += 1;
            }
            re!(r"^\s*(?:class\s+)?function\s+[\w.<>, ]*?(?=[(:])", "i").replace_all_str(&text, "")
        }
    };
    if let Some(ty) = routine.as_ref().and_then(|r| r.return_type.clone()) {
        return Some(ty);
    }
    re!(r"(?:^|\))\s*:\s*([^;]+?)\s*;?\s*$")
        .captures(js_trim(&signature))
        .and_then(|c| c.text(1).map(str::to_string))
}

/// The declared type, as written, of a parameter or a local the calling routine declares above a
/// reference, the nearest one (`Writer: TWriter;`, `A, Writer: TWriter`, `var Writer :=
/// TWriter.Create;`); not one a routine nested in it declares for itself. None when it declares
/// none.
fn local_type_text(lower: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<String> {
    let lines = lines_of(ctx, &r.file_path);
    let from = routine_header_at(&r.file_path, r.line, ctx);
    let name = escape_regex(lower);
    let mentions = Re::cached(&format!(r"\b{name}\b"), "i");
    let declares = Re::cached(&format!(r"(?:^|[^.\w]){name}(?:\s*,\s*&?[A-Za-z_]\w*)*\s*:(?!=)\s*([^;=)]*)"), "i");
    let created = Re::cached(&format!(r"\bvar\s+{name}\s*:=\s*&?([A-Za-z_][\w.]*)\s*\.\s*create\b"), "i");
    let elsewhere: Vec<(u32, u32)> =
        nested_routine_spans(&r.file_path, ctx).iter().copied().filter(|&(start, end)| r.line < start || r.line > end).collect();
    let mut found = None;
    let mut i = from.max(1);
    while i <= r.line && i as usize <= lines.len() {
        let raw = &lines[i as usize - 1];
        if mentions.is_match(raw) && !elsewhere.iter().any(|&(start, end)| i >= start && i <= end) {
            let text = re!(r"\/\/.*$|\{[^}]*\}|\(\*.*?\*\)|'(?:[^']|'')*'", "g").replace_all_str(raw, " ");
            let m = declares.captures(&text).or_else(|| created.captures(&text));
            if let Some(ty) = m.and_then(|m| m.text(1).map(|t| js_trim(t).to_string())).filter(|t| !t.is_empty()) {
                found = Some(ty);
            }
        }
        i += 1;
    }
    found
}

/// The lines (first, last) of the routines a file nests in others.
fn nested_routine_spans(file_path: &str, ctx: &Ctx) -> Rc<Vec<(u32, u32)>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.nested_spans, file_path) {
        return hit;
    }
    let spans: Vec<(u32, u32)> = ctx
        .get_nodes_in_file(file_path)
        .iter()
        .filter(|n| is_nested_routine(n, ctx))
        .map(|n| (n.start_line, n.end_line))
        .collect();
    let spans = Rc::new(spans);
    put(&m.nested_spans, file_path.to_string(), Rc::clone(&spans));
    spans
}

/// Roots every class or interface has, whose members a call by name doesn't reach in the project.
const IMPLICIT_ROOTS: [&str; 5] = ["tobject", "tinterfacedobject", "iinterface", "iunknown", "idispatch"];

/// Whether the project declares a class's whole hierarchy, so a name its classes don't declare
/// isn't its member (save TObject's): no ancestor is outside the project (for a helper, nor the
/// type it helps), and it is no old-style object or interface with an ancestor of its own, whose
/// ancestors aren't read.
fn hierarchy_in_project(cls: &NodeRef, ctx: &Ctx) -> bool {
    let m = memos(ctx);
    if let Some(hit) = get(&m.whole_hierarchies, &cls.id) {
        return hit;
    }
    let mut whole = true;
    for c in ancestors_of(cls, ctx).iter() {
        if helper_head(c).is_some() {
            if supertypes_of(c, ctx).iter().any(|name| visible_class_named(name, &c.file_path, ctx).is_none()) {
                whole = false;
                break;
            }
            continue;
        }
        let lines = lines_of(ctx, &c.file_path);
        let first = (c.start_line as usize).saturating_sub(1);
        let head = lines.iter().skip(first).take(2).cloned().collect::<Vec<_>>().join(" ");
        let head = re!(r"\{[^}]*\}|\/\/.*$", "gm").replace_all_str(&head, " ");
        let parent_interface = re!(r"=\s*(?:disp)?interface\s*\(\s*&?([A-Za-z_][\w.]*)", "i")
            .captures(&head)
            .and_then(|c| c.text(1).map(|t| js_lower(t.rsplit('.').next().unwrap_or(t))));
        if re!(r"=\s*(?:packed\s+)?object\s*\(", "i").is_match(&head)
            || parent_interface.is_some_and(|p| !IMPLICIT_ROOTS.contains(&p.as_str()))
        {
            whole = false;
            break;
        }
        // A class's first supertype is its ancestor; the others are interfaces it implements.
        if let Some(base) = declared_supertypes(c, ctx).first() {
            if !re!(r"^I[A-Z]").is_match(base)
                && !IMPLICIT_ROOTS.contains(&js_lower(base).as_str())
                && class_named(base, &c.file_path, ctx).is_none()
            {
                whole = false;
                break;
            }
        }
    }
    put(&m.whole_hierarchies, cls.id.clone(), whole);
    whole
}

// ---------------------------------------------------------------------------
// Memos (one per context view; dropped with the context's caches)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Header {
    line: u32,
    class_qn: Option<String>,
    routine: bool,
    /// The routine the header names (`TFoo::Bar`), None for a line that ends routines.
    qn: Option<String>,
}

struct Outline {
    classes: Vec<NodeRef>,
    imports: Vec<NodeRef>,
    /// `None` = no limit (TS `Infinity`).
    routine_column: Option<u32>,
}

struct ProjectFiles {
    by_name: HashMap<String, Vec<String>>,
    pascal: Vec<String>,
}

type Map<V> = RefCell<HashMap<String, V>>;
type FilesByUnit = HashMap<String, Vec<String>>;
type NodesByName = HashMap<String, Vec<NodeRef>>;

#[derive(Default)]
struct Memos {
    routine_names: RefCell<Option<Rc<HashSet<String>>>>,
    named: Map<Rc<Vec<NodeRef>>>,
    in_scope: Map<Option<Found>>,
    class_of_routine: Map<Option<NodeRef>>,
    class_by_qn: Map<Option<NodeRef>>,
    ancestors: Map<Rc<Vec<NodeRef>>>,
    inherited_chains: Map<Rc<Vec<NodeRef>>>,
    used_files: Map<Rc<Vec<String>>>,
    class_by_name: Map<Option<NodeRef>>,
    units_by_name: RefCell<Option<Rc<FilesByUnit>>>,
    generic_types: RefCell<Option<Rc<NodesByName>>>,
    project_files: RefCell<Option<Rc<ProjectFiles>>>,
    includes: Map<Rc<Vec<String>>>,
    includers: Map<Option<String>>,
    own_files: Map<Rc<Vec<String>>>,
    unit_file_sets: Map<Rc<Vec<String>>>,
    unit_files: Map<Option<String>>,
    hierarchy: Map<Option<NodeRef>>,
    member_types: Map<Option<NodeRef>>,
    keywords: Map<Option<String>>,
    procedural: Map<bool>,
    header_classes: Map<Rc<Vec<Header>>>,
    outlines: Map<Rc<Outline>>,
    condition_depths: Map<Rc<Vec<u32>>>,
    nested_in_scope: Map<Option<Found>>,
    routine_nodes: Map<Option<NodeRef>>,
    routine_qns: Map<bool>,
    with_outlines: Map<Rc<WithOutline>>,
    subject_types: Map<Option<NodeRef>>,
    nested_spans: Map<Rc<Vec<(u32, u32)>>>,
    whole_hierarchies: Map<bool>,
    helper_members: Map<Option<NodeRef>>,
    helpers: RefCell<Option<Rc<NodesByName>>>,
    helper_names: RefCell<Option<Rc<HashSet<String>>>>,
    interface_names: Map<Option<Rc<HashSet<String>>>>,
    default_properties: Map<Option<NodeRef>>,
    uses_includes: Map<Rc<Vec<String>>>,
}

fn memos(ctx: &Ctx) -> Rc<Memos> {
    ctx.memo::<Memos>()
}

fn get<V: Clone>(map: &Map<V>, key: &str) -> Option<V> {
    map.borrow().get(key).cloned()
}

fn put<V>(map: &Map<V>, key: String, value: V) {
    map.borrow_mut().insert(key, value);
}

// ---------------------------------------------------------------------------
// Entry points
// ---------------------------------------------------------------------------

/// Whether `r` is a paren-less Pascal name, which only this module resolves.
pub fn is_pascal_parenless_ref(r: &UnresolvedRef) -> bool {
    r.language == Language::Pascal
        && r.reference_kind == ReferenceKind::Edge(EdgeKind::References)
        && parenless().is_match(&r.reference_name)
}

/// The routine a paren-less Pascal name reaches in its scope, or None.
pub fn match_pascal_parenless_ref(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let m = parenless().captures(&r.reference_name)?;
    let mut mode = match m.text(1)? {
        "call" => Mode::Call,
        "read" => Mode::Read,
        "ref" => Mode::Ref,
        "args" => Mode::Args,
        _ => Mode::Recv,
    };
    let target = m.text(2);
    let path: Vec<&str> = m.text(4)?.split('.').collect();
    // Most such names read data, often the framework's: a name no Pascal routine has is settled
    // here, before any lookup in scope. Called with its arguments, a chain may end at data that
    // holds a routine.
    if mode != Mode::Args {
        if let Some(names) = routine_names(ctx) {
            if !names.contains(&js_lower(path[path.len() - 1])) {
                return None;
            }
        }
    }
    let cls = match m.text(3) {
        Some(qn) => class_by_qualified_name(qn, &r.file_path, ctx),
        None => ctx
            .node_by_id(&r.from_node_id)
            .and_then(|routine| class_of_routine(&routine, ctx)),
    };
    let found = if path.len() == 1 {
        name_in_scope(path[0], cls.as_ref(), r, ctx)
    } else {
        member_through_path(&path, cls.as_ref(), r, ctx, mode == Mode::Args)
    }?;
    let mut edge_kind = EdgeKind::Calls;
    // Written with its arguments, the routine runs, or the routine the data holds.
    if mode != Mode::Args {
        if let Some(target) = target {
            // Given to a target, a method is a method pointer when the target's declared type is
            // a routine type, and a value otherwise. A function whose result is a routine type
            // is called for it.
            if let Some(routine_typed) = assigned_routine_type(target, cls.as_ref(), r, ctx) {
                mode = if routine_typed { Mode::Ref } else { Mode::Read };
            }
            if mode == Mode::Ref && returns_routine_type(&found.node, ctx) {
                mode = Mode::Read;
            }
        }
        // Written without arguments, a routine that needs some can only be a method pointer —
        // save a constructor, whose name then means an inherited one outside the project — and
        // so is a procedure read for a value, and an event's method; any other runs.
        let needs_args = needs_arguments(&found.node);
        if needs_args && routine_keyword(&found.node, ctx).as_deref() == Some("constructor") {
            return None;
        }
        let pointer = mode == Mode::Ref
            || needs_args
            || (mode != Mode::Call && !yields_value(&found.node, ctx));
        // A statement runs its routine, and a receiver is a routine's value.
        if pointer && (mode == Mode::Call || mode == Mode::Recv) {
            return None;
        }
        edge_kind = if pointer {
            EdgeKind::References
        } else {
            EdgeKind::Calls
        };
    }
    let mut res = ResolvedRef::new(
        r,
        found.node.id.clone(),
        found.confidence,
        found.resolved_by,
    );
    res.edge_kind = Some(edge_kind);
    if edge_kind == EdgeKind::References {
        // A method pointer is a function used as a value, as `@Handler` is (#756).
        let mut md = codegraph_types::Metadata::new();
        md.insert("fnRef".to_string(), true.into());
        res.metadata = Some(md);
    }
    Some(res)
}

/// Whether `r` is a bare Pascal call to one of the System unit's names.
pub fn is_pascal_system_call(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    r.language == Language::Pascal
        && r.reference_kind == ReferenceKind::Edge(EdgeKind::Calls)
        && codegraph_extract::is_pascal_system_name(&js_lower(&r.reference_name))
        && is_bare_call(r, ctx)
}

/// Whether a Pascal call named by a bare name is written bare: its expression starts with the name.
fn is_bare_call(r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if !re!(r"^[A-Za-z_]\w*$").is_match(&r.reference_name) {
        return false;
    }
    let lines = lines_of(ctx, &r.file_path);
    let line = (r.line as usize)
        .checked_sub(1)
        .and_then(|i| lines.get(i))
        .map(String::as_str)
        .unwrap_or("");
    re!(r"^[A-Za-z_]\w*")
        .find(after_col(line, r.column))
        .is_some_and(|w| js_lower(w.as_str()) == js_lower(&r.reference_name))
}

/// A call to one of the System unit's names is the System unit's unless a declaration in the
/// call's scope shadows it (see the TS module).
pub fn match_pascal_system_call(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let cls = class_of_call(r, ctx);
    let decl = declaration_in_scope(&js_lower(&r.reference_name), cls.as_ref(), r, ctx)?;
    if is_data_kind(decl.node.kind) && !is_procedural_data(&decl.node, ctx) {
        return None;
    }
    if !decl.node.qualified_name.contains("::") && declared_under_condition(&decl.node, ctx) {
        return None;
    }
    Some(ResolvedRef::new(
        r,
        decl.node.id.clone(),
        decl.confidence,
        decl.resolved_by,
    ))
}

/// A Pascal `inherited` call as the extractor records it: `{inherited@TChild}.Run` for `inherited
/// Run(N)`, and `{inherited/1@TChild}.Run` for a bare `inherited;` in a method of one parameter,
/// which passes its own.
const INHERITED: &str = r"^\{inherited(?:\/(\d+))?@([^}]+)\}\.([A-Za-z_]\w*)$";

/// Whether `r` is a Pascal `inherited` call (see INHERITED), which only this module resolves.
pub fn is_pascal_inherited_call(r: &UnresolvedRef) -> bool {
    r.language == Language::Pascal
        && r.reference_kind == ReferenceKind::Edge(EdgeKind::Calls)
        && re!(INHERITED).is_match(&r.reference_name)
}

/// The method a Pascal `inherited` call runs: of the name it is written with, or a bare
/// `inherited`'s own routine's, the one the nearest ancestor of the calling method's class
/// declares (see inherited_ancestry), never the class's own. Of that ancestor's overloads, one the
/// call's arguments fit (a bare call passes its routine's parameters, so one of the same types
/// first), and when none does, one an ancestor further up declares, as an `overload` set reaches
/// them. None when the nearest declaration of the name is data (a property, a field), when none of
/// the project's ancestors declares it (the RTL's `TComponent.Create`), or when no overload takes
/// the arguments.
pub fn match_pascal_inherited_call(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    let m = re!(INHERITED).captures(&r.reference_name)?;
    let cls = class_by_qualified_name(m.text(2)?, &r.file_path, ctx)?;
    let lower = js_lower(m.text(3)?);
    let bare = m.text(1);
    let count = match bare {
        Some(n) => n.parse::<usize>().ok(),
        None => pascal_call_argument_count(r, ctx),
    };
    let caller = routine_node(&r.from_node_id, ctx);
    if caller.as_ref().is_some_and(|c| class_initializer(c, ctx)) {
        return None;
    }
    // A bare call passes the routine's own parameters: an override's match the method it
    // overrides, types and all.
    let own = match &caller {
        Some(c) if bare.is_some() && js_lower(&c.name) == lower => pascal_parameter_types(c.signature.as_deref()),
        _ => None,
    };
    let named = pascal_named(&lower, ctx);
    for c in inherited_ancestry(&cls, ctx).iter() {
        let owner = js_lower(&c.qualified_name);
        let members: Vec<&NodeRef> = named
            .iter()
            .filter(|n| is_member_kind(n.kind) && n.file_path == c.file_path && owner_of(n) == owner)
            .collect();
        if members.is_empty() {
            continue;
        }
        if !members.iter().any(|n| is_routine(n)) {
            return None;
        }
        let fitting: Vec<&NodeRef> = members
            .into_iter()
            .filter(|n| is_routine(n) && !class_initializer(n, ctx))
            .filter(|n| match (count, pascal_parameter_range(n.signature.as_deref())) {
                (Some(count), Some((least, most))) => count >= least && count <= most,
                _ => true,
            })
            .collect();
        if fitting.is_empty() {
            continue;
        }
        let exact = |n: &&&NodeRef| count.is_some() && pascal_parameter_range(n.signature.as_deref()).map(|(_, most)| most) == count;
        let same_types = |n: &&&NodeRef| own.is_some() && pascal_parameter_types(n.signature.as_deref()) == own;
        let chosen = fitting
            .iter()
            .find(same_types)
            .or_else(|| match count {
                None => fitting.iter().find(|n| !needs_arguments(n)),
                Some(_) => fitting.iter().find(exact),
            })
            .unwrap_or(&fitting[0]);
        return Some(ResolvedRef::new(r, chosen.id.clone(), 0.9, ResolvedBy::InstanceMethod));
    }
    None
}

/// Whether a routine is a class constructor or destructor (`class constructor Create;`), which
/// only the runtime runs: no `inherited Create` reaches one, and an `inherited` written in one
/// links nothing.
fn class_initializer(routine: &NodeRef, ctx: &Ctx) -> bool {
    if routine.is_static != Some(true) {
        return false;
    }
    matches!(routine_keyword(routine, ctx).as_deref(), Some("constructor" | "destructor"))
}

/// The classes an `inherited` call made in a method of `cls` looks in, nearest first: the class it
/// descends from, then that one's, as far as the project declares them where each class can see
/// them; never an interface it implements, whose methods have no body. A helper's method looks in
/// the helpers it descends from, then in the type it helps, then in that type's ancestors.
fn inherited_ancestry(cls: &NodeRef, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.inherited_chains, &cls.id) {
        return hit;
    }
    let mut order: Vec<NodeRef> = Vec::new();
    let mut seen: HashSet<String> = HashSet::from([cls.id.clone()]);
    let mut add = |next: Option<NodeRef>, order: &mut Vec<NodeRef>| -> Option<NodeRef> {
        let next = next?;
        if next.kind != NodeKind::Class || seen.contains(&next.id) || order.len() >= MAX_HIERARCHY_DEPTH {
            return None;
        }
        seen.insert(next.id.clone());
        order.push(Rc::clone(&next));
        Some(next)
    };
    let mut c = Some(Rc::clone(cls));
    if let Some(helper) = helper_head(cls) {
        let mut h = Some(Rc::clone(cls));
        while let Some(cur) = h {
            let parent = helper_head(&cur).and_then(|head| head.parent);
            h = add(parent.and_then(|p| visible_class_named(&p, &cur.file_path, ctx)), &mut order);
        }
        c = add(visible_class_named(&helper.helped, &cls.file_path, ctx), &mut order);
    }
    while let Some(cur) = c {
        // A class's first supertype is the class it descends from; the others are interfaces.
        let base = declared_supertypes(&cur, ctx).first().cloned();
        c = add(base.and_then(|b| visible_class_named(&b, &cur.file_path, ctx)), &mut order);
    }
    let order = Rc::new(order);
    put(&m.inherited_chains, cls.id.clone(), Rc::clone(&order));
    order
}

/// What a Pascal call another strategy resolved stands for, when it landed on data or on a
/// routine nested in another.
pub fn gate_pascal_call(result: ResolvedRef, r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    // An `inherited` call is settled where it is matched, overload included.
    if is_pascal_inherited_call(r) {
        return Some(result);
    }
    let Some(target) = ctx.node_by_id(&result.target_node_id) else {
        return Some(result);
    };
    let bare = is_bare_call(r, ctx);
    if bare {
        if let Some(member) = with_subject_member(&js_lower(&r.reference_name), r, ctx) {
            // A subject's data runs only when it holds a routine.
            if !is_routine(&member) && !(is_data_kind(member.kind) && is_procedural_data(&member, ctx)) {
                return None;
            }
            // An overload of it the strategy chose stands: the arguments' count decides between
            // them, not the order they are declared in.
            if member.id == target.id
                || (member.qualified_name == target.qualified_name
                    && member.kind == target.kind
                    && member.file_path == target.file_path)
            {
                return Some(pascal_overload_for(result, r, ctx));
            }
            let mut result = result;
            result.target_node_id = member.id.clone();
            result.confidence = 0.9;
            result.resolved_by = ResolvedBy::InstanceMethod;
            return Some(pascal_overload_for(result, r, ctx));
        }
    }
    if is_data_kind(target.kind) {
        return gate_pascal_data_call(&target, result, r, ctx);
    }
    if is_nested_routine(&target, ctx) {
        return gate_pascal_nested_target(result, r, ctx).map(|nested| pascal_overload_for(nested, r, ctx));
    }
    // A helper's method is callable only where the helper is in scope: never from a unit that
    // neither declares nor uses it (SynEdit's VCL `Canvas.FillRect(R)` is no FireMonkey canvas
    // helper's).
    if is_routine(&target) && helper_owned(&target, ctx) {
        if let Some(helper) = class_of_routine(&target, ctx) {
            if !helper_visible(&helper, &r.file_path, ctx) {
                return None;
            }
        }
    }
    if bare && is_routine(&target) {
        let lower = js_lower(&r.reference_name);
        let Some(decl) = declaration_in_scope(&lower, class_of_call(r, ctx).as_ref(), r, ctx) else {
            return if scope_known(&r.file_path, ctx) { None } else { Some(pascal_overload_for(result, r, ctx)) };
        };
        // What the scope declares first is what the name means, whatever namesake the strategy
        // chose: a routine; data that runs the routine it holds; never a type (`TFoo(X)` is a
        // typecast) nor other data; and a parameter or local of the calling routine before any of
        // them (DelphiMVCFramework's `Log('…')` on a `Log: TProc<string>`).
        let declared = if is_routine(&decl.node) {
            Rc::clone(&decl.node)
        } else {
            routine_alternative(&decl.node, ctx).unwrap_or_else(|| Rc::clone(&decl.node))
        };
        if same_routine(&declared, &target, ctx) {
            return Some(pascal_overload_for(result, r, ctx));
        }
        if !is_nested_routine(&declared, ctx) && declared_as_local(&lower, r, ctx) {
            return None;
        }
        if !is_routine(&declared) && !(is_data_kind(declared.kind) && is_procedural_data(&declared, ctx)) {
            return None;
        }
        // Routines of one name in several units the code sees are one set of overloads (mORMot's
        // `ConsoleWrite(Text, Color)` in mormot.core.os and `ConsoleWrite(Fmt, Args)` in
        // mormot.core.text): the strategy's choice among them stands while the call's arguments fit
        // it, else the one taking them exactly, else one they fit.
        let mut chosen = Rc::clone(&declared);
        if is_routine(&declared) && !declared.qualified_name.contains("::") {
            let overloads: Vec<NodeRef> = pascal_named(&lower, ctx)
                .iter()
                .filter(|n| {
                    n.kind == NodeKind::Function
                        && !n.qualified_name.contains("::")
                        && unit_routine_in_scope(n, &r.file_path, ctx)
                })
                .cloned()
                .collect();
            if overloads.iter().any(|n| n.id == target.id) && fits_arguments(&target, r, ctx) {
                return Some(pascal_overload_for(result, r, ctx));
            }
            let fitting: Vec<&NodeRef> = overloads.iter().filter(|n| fits_arguments(n, r, ctx)).collect();
            chosen = fitting
                .iter()
                .find(|n| takes_exactly(n, r, ctx))
                .or_else(|| fitting.iter().find(|n| n.id == declared.id))
                .or_else(|| fitting.first())
                .map(|n| Rc::clone(n))
                .unwrap_or_else(|| Rc::clone(&declared));
            if same_routine(&chosen, &target, ctx) {
                return Some(pascal_overload_for(result, r, ctx));
            }
        }
        let mut result = result;
        result.target_node_id = chosen.id.clone();
        result.confidence = decl.confidence;
        result.resolved_by = decl.resolved_by;
        return Some(pascal_overload_for(result, r, ctx));
    }
    Some(pascal_overload_for(result, r, ctx))
}

/// Whether the routine making a call declares the called name as a parameter or a local of its
/// own, or one of the routines it is nested in does, above the call (`procedure Show(Log:
/// TProc<string>)`): not a routine's header (`function Max: Integer`), nor what a routine nested
/// beside it declares.
fn declared_as_local(lower: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let lines = lines_of(ctx, &r.file_path);
    let from = routine_header_at(&r.file_path, r.line, ctx);
    let name = escape_regex(lower);
    let mentions = Re::cached(&format!(r"\b{name}\b"), "i");
    // Upstream's pattern puts the routine header in an unbounded lookbehind (`(?<!\b(?:procedure|…)
    // \s+(?:[\w<>]+\s*\.\s*)*)`), which PCRE2 does not compile: each match is tried as JavaScript
    // would, and one the header pattern ends right before is passed over (see declares_at).
    let declares = Re::cached(&format!(r"(?<![.\w]){name}(?:\s*,\s*&?[A-Za-z_]\w*)*\s*:(?!=)"), "i");
    let elsewhere: Vec<(u32, u32)> =
        nested_routine_spans(&r.file_path, ctx).iter().copied().filter(|&(start, end)| r.line < start || r.line > end).collect();
    let mut i = from.max(1);
    while i <= r.line && i as usize <= lines.len() {
        let raw = &lines[i as usize - 1];
        if mentions.is_match(raw) && !elsewhere.iter().any(|&(start, end)| i >= start && i <= end) {
            let text = re!(r"\/\/.*$|\{[^}]*\}|\(\*.*?\*\)|'(?:[^']|'')*'", "g").replace_all_str(raw, " ");
            if declares_at(&declares, &text) {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Whether `declares` matches a line at a start no routine header (`function Max`, `procedure
/// TFoo.Bar`) ends right before: JavaScript's `(?<!\b(?:procedure|function|constructor|destructor|
/// operator)\s+(?:[\w<>]+\s*\.\s*)*)` before it, tried at every start as `RegExp.test` does.
fn declares_at(declares: &Re, text: &str) -> bool {
    let header = re!(r"\b(?:procedure|function|constructor|destructor|operator)\s+(?:[\w<>]+\s*\.\s*)*$", "i");
    let mut pos = 0;
    while let Some(m) = declares.captures_at(text, pos).and_then(|c| c.get(0)) {
        let start = m.start();
        if !header.is_match(&text[..start]) {
            return true;
        }
        pos = start + text[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Whether a unit's routine is one a file sees: its own unit's, or one a unit it uses declares in
/// its interface.
fn unit_routine_in_scope(routine: &NodeRef, from_file: &str, ctx: &Ctx) -> bool {
    let unit = unit_files_of(&routine.file_path, ctx).first().cloned();
    let own = own_unit_files(from_file, ctx);
    if unit.as_ref().is_some_and(|u| own.contains(u)) || own.contains(&routine.file_path) {
        return true;
    }
    unit.as_ref().is_some_and(|u| used_unit_files(from_file, ctx).contains(u)) && exported_routine(routine, ctx)
}

/// Whether a call's argument count fits a routine's parameters; true when either can't be read.
fn fits_arguments(routine: &NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    match (pascal_call_argument_count(r, ctx), pascal_parameter_range(routine.signature.as_deref())) {
        (Some(count), Some((least, most))) => count >= least && count <= most,
        _ => true,
    }
}

/// Whether a routine takes exactly a call's argument count, none of them left to a default.
fn takes_exactly(routine: &NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    matches!(
        (pascal_call_argument_count(r, ctx), pascal_parameter_range(routine.signature.as_deref())),
        (Some(count), Some((least, most))) if least == count && most == count
    )
}

/// Whether two routine nodes are the same routine, or overloads of it: the same node, or of one
/// qualified name (whatever its case) in one unit. A routine declared in a unit's file and
/// implemented in one of its include files is two nodes (mORMot's `mormot.core.base.pas` and
/// `mormot.core.base.asmx64.inc`).
fn same_routine(a: &NodeRef, b: &NodeRef, ctx: &Ctx) -> bool {
    if a.id == b.id {
        return true;
    }
    if !is_routine(a) || !is_routine(b) || js_lower(&a.qualified_name) != js_lower(&b.qualified_name) {
        return false;
    }
    a.file_path == b.file_path || unit_files_of(&a.file_path, ctx).first() == unit_files_of(&b.file_path, ctx).first()
}

/// A routine of a unit's declaration's name that its unit declares too: two declarations of one
/// name in one unit are `{$ifdef}` alternatives, and the routine is the one with a body to read
/// (mORMot's `MoveFast`, a variable holding `Move` or the asm procedure
/// `mormot.core.base.asmx64.inc` implements, and `ToByte`, a type or an inline function).
fn routine_alternative(decl: &NodeRef, ctx: &Ctx) -> Option<NodeRef> {
    if decl.qualified_name.contains("::") {
        return None;
    }
    let unit = unit_files_of(&decl.file_path, ctx).first().cloned();
    let qn = js_lower(&decl.qualified_name);
    pascal_named(&js_lower(&decl.name), ctx)
        .iter()
        .find(|n| {
            n.kind == NodeKind::Function
                && js_lower(&n.qualified_name) == qn
                && unit_files_of(&n.file_path, ctx).first() == unit.as_ref()
        })
        .cloned()
}

/// Whether a member is a helper's (`TFooHelper = class helper for TFoo`).
fn helper_owned(member: &NodeRef, ctx: &Ctx) -> bool {
    class_of_routine(member, ctx).is_some_and(|owner| helper_head(&owner).is_some())
}

/// Whether a helper is in scope in a file: its unit is the file's or one it uses, or a helper in
/// scope there descends from it.
fn helper_visible(helper: &NodeRef, from_file: &str, ctx: &Ctx) -> bool {
    let own = own_unit_files(from_file, ctx);
    let used = used_unit_files(from_file, ctx);
    let sees = |file: &str| own.iter().any(|f| f == file) || used.iter().any(|f| f == file);
    if sees(&helper.file_path) {
        return true;
    }
    for list in helpers_by_type(ctx).values() {
        for h in list {
            if !sees(&h.file_path) {
                continue;
            }
            let mut p = Some(Rc::clone(h));
            let mut depth = 0;
            while let Some(cur) = p {
                if depth >= MAX_HIERARCHY_DEPTH {
                    break;
                }
                if cur.id == helper.id {
                    return true;
                }
                p = helper_head(&cur)
                    .and_then(|head| head.parent)
                    .and_then(|parent| visible_class_named(&parent, &cur.file_path, ctx));
                depth += 1;
            }
        }
    }
    false
}

/// Of the overloads of a routine a call reached through its receiver's type (see
/// match_pascal_helper_call), one taking exactly the call's argument count, none of them left to a
/// default, before the one reached: member_of_value takes an overload callable without arguments
/// first, which suits a paren-less name. HeidiSQL's `Result.Add(Node)` is `Add(Value: TXmlNode)`,
/// not `Add(NodeType: TXmlNodeType = ntElement)`.
fn overload_by_arity(member: NodeRef, r: &UnresolvedRef, ctx: &Ctx) -> NodeRef {
    let Some(count) = pascal_call_argument_count(r, ctx) else {
        return member;
    };
    let exact = ctx
        .get_nodes_by_qualified_name(&member.qualified_name)
        .iter()
        .find(|n| {
            n.kind == member.kind
                && n.language == Language::Pascal
                && n.file_path == member.file_path
                && pascal_parameter_range(n.signature.as_deref()) == Some((count, count))
        })
        .cloned();
    exact.unwrap_or(member)
}

/// Of the overloads of the routine a call reached (the routines of its qualified name and kind in
/// its file), one the call's argument count fits, when the reached one does not fit it (#3453). The
/// name strategies choose among overloads by where they are, and a routine is where its body is:
/// HeidiSQL's `SetRedraw(False)` reached the two-parameter `SetRedraw(AHandle: HWND; const Value:
/// Boolean)` implemented nearer the call than `SetRedraw(const Value: Boolean)`. Of several that
/// fit, one taking exactly that many, else the first.
fn pascal_overload_for(result: ResolvedRef, r: &UnresolvedRef, ctx: &Ctx) -> ResolvedRef {
    let Some(target) = ctx.node_by_id(&result.target_node_id) else {
        return result;
    };
    if target.language != Language::Pascal || !matches!(target.kind, NodeKind::Method | NodeKind::Function) {
        return result;
    }
    let overloads: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(&target.qualified_name)
        .iter()
        .filter(|n| {
            n.id != target.id && n.kind == target.kind && n.language == Language::Pascal && n.file_path == target.file_path
        })
        .cloned()
        .collect();
    if overloads.is_empty() {
        return result;
    }
    let Some(count) = pascal_call_argument_count(r, ctx) else {
        return result;
    };
    let range = |n: &NodeRef| pascal_parameter_range(n.signature.as_deref());
    let fits = |n: &NodeRef| range(n).is_some_and(|(min, max)| count >= min && count <= max);
    if fits(&target) {
        return result;
    }
    let fitting: Vec<&NodeRef> = overloads.iter().filter(|n| fits(n)).collect();
    let Some(&first) = fitting.first() else {
        return result;
    };
    let choice = fitting.iter().copied().find(|n| range(n).is_some_and(|(_, max)| max == count)).unwrap_or(first);
    let mut result = result;
    result.target_node_id = choice.id.clone();
    result
}

/// The text after a called name, read on a line at a time (pascalCallArgumentCount's `more`).
struct CallText<'a> {
    lines: &'a [String],
    text: Vec<char>,
    next: usize,
    limit: usize,
}

impl CallText<'_> {
    fn more(&mut self) -> bool {
        if self.next >= self.lines.len() || self.next >= self.limit {
            return false;
        }
        self.text.push('\n');
        self.text.extend(self.lines[self.next].chars());
        self.next += 1;
        true
    }

    /// Where `token` is from `from` on, reading more lines until it is found or there are none.
    fn find(&mut self, token: &str, from: usize) -> Option<usize> {
        let token: Vec<char> = token.chars().collect();
        loop {
            let found = self
                .text
                .len()
                .checked_sub(token.len())
                .and_then(|last| (from..=last).find(|&i| self.text[i..i + token.len()] == token[..]));
            if found.is_some() || !self.more() {
                return found;
            }
        }
    }

    fn skip_blanks(&mut self, i: &mut usize) {
        loop {
            while *i < self.text.len() && is_js_space(self.text[*i]) {
                *i += 1;
            }
            if *i < self.text.len() || !self.more() {
                return;
            }
        }
    }
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// How many arguments a Pascal call passes: the list in parentheses after the called name, from the
/// reference's column on and across lines; 0 for a call written without one. None when the name is
/// not there, or is indexed.
fn pascal_call_argument_count(r: &UnresolvedRef, ctx: &Ctx) -> Option<usize> {
    let lines = lines_of(ctx, &r.file_path);
    let line: &str = lines.get((r.line as usize).checked_sub(1)?)?;
    let name = r.reference_name.rsplit('.').next().unwrap_or("");
    let mut name_chars = name.chars();
    if !name_chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') || !name_chars.all(is_ascii_word) {
        return None;
    }
    // The name's first mention from the reference on that a `.` does not follow: mORMot's
    // `log.Log(sllWarning, …)` calls `Log` on a local `log`.
    let bytes = line.as_bytes();
    let mut from = line.len() - after_col(line, r.column).len();
    let found_end = loop {
        let at = (from..=line.len().saturating_sub(name.len())).find(|&i| {
            bytes[i..i + name.len()].eq_ignore_ascii_case(name.as_bytes())
                && (i == 0 || !is_ascii_word(bytes[i - 1] as char))
                && (i + name.len() == bytes.len() || !is_ascii_word(bytes[i + name.len()] as char))
        })?;
        let end = at + name.len();
        let rest = js_trim_start(&line[end..]);
        let rest = rest.strip_prefix('^').map_or(rest, js_trim_start);
        if !rest.starts_with('.') {
            break end;
        }
        from = end;
    };
    // The text after the name, a line more at a time while the call runs on (40 at most).
    let mut call = CallText { lines: &lines, text: line[found_end..].chars().collect(), next: r.line as usize, limit: r.line as usize + 40 };
    let mut i = 0;
    call.skip_blanks(&mut i);
    // Explicit generic arguments: `Make<TFoo>(…)`.
    if call.text.get(i) == Some(&'<') {
        i = call.find(">", i)? + 1;
        call.skip_blanks(&mut i);
    }
    match call.text.get(i) {
        Some('[') => return None,
        Some('(') => {}
        _ => return Some(0),
    }
    // Inside the call's own parentheses.
    i += 1;
    let mut depth = 1usize;
    let mut commas = 0usize;
    let mut any = false;
    loop {
        while i >= call.text.len() {
            if !call.more() {
                return None;
            }
        }
        let text = &call.text;
        let c = text[i];
        if c == '\'' {
            // A string, on its line; '' is a quote inside it.
            i += 1;
            while i < text.len() && !(text[i] == '\'' && text.get(i + 1) != Some(&'\'')) {
                i += if text[i] == '\'' { 2 } else { 1 };
            }
            any = true;
            i += 1;
            continue;
        }
        let next_c = text.get(i + 1).copied();
        if c == '{' || (c == '(' && next_c == Some('*')) || (c == '/' && next_c == Some('/')) {
            let end = match c {
                '{' => call.find("}", i),
                '(' => call.find("*)", i + 2),
                _ => call.find("\n", i),
            }?;
            i = end + if c == '(' { 2 } else { 1 };
            continue;
        }
        if c == '(' || c == '[' {
            depth += 1;
        } else if c == ')' || c == ']' {
            depth -= 1;
            if depth == 0 {
                return Some(if any { commas + 1 } else { 0 });
            }
        } else if c == ',' && depth == 1 {
            commas += 1;
        }
        if !is_js_space(c) {
            any = true;
        }
        i += 1;
    }
}

/// The fewest and most arguments a Pascal routine takes, from its signature (`(const A, B:
/// Integer; C: string = ''): Boolean`): a parameter with a default may be left out. (0, 0) for a
/// routine with no parameter list.
fn pascal_parameter_range(signature: Option<&str>) -> Option<(usize, usize)> {
    let groups = pascal_parameter_groups(signature)?;
    let (mut min, mut max) = (0, 0);
    for group in &groups {
        let colon = group.find(':');
        let names = parameter_names(colon.map_or(group.as_str(), |at| &group[..at]));
        max += names;
        if colon.is_none_or(|at| !group[at..].contains('=')) {
            min += names;
        }
    }
    Some((min, max))
}

/// The type of each of a Pascal routine's parameters, with how it is passed (`const integer`,
/// `var tstrings`), from its signature (`(const A, B: Integer; var L: TStrings)`); empty for none,
/// None when the signature can't be read.
fn pascal_parameter_types(signature: Option<&str>) -> Option<Vec<String>> {
    let groups = pascal_parameter_groups(signature)?;
    let mut types = Vec::new();
    for group in &groups {
        let colon = group.find(':');
        let passed = re!(r"^\s*(?:\[[^\]]*\]\s*)*(const|constref|var|out)\b", "i")
            .captures(group)
            .and_then(|c| c.text(1).map(js_lower))
            .unwrap_or_default();
        let ty = match colon {
            None => String::new(),
            Some(at) => {
                let ty = re!(r"=[\s\S]*$").replace_all_str(&group[at + 1..], "");
                js_lower(js_trim(&re!(r"\s+", "g").replace_all_str(&ty, " ")))
            }
        };
        for _ in 0..parameter_names(colon.map_or(group.as_str(), |at| &group[..at])) {
            types.push(format!("{passed} {ty}"));
        }
    }
    Some(types)
}

/// A Pascal signature's parameter groups, the text between its parentheses split at the `;`s
/// outside brackets and strings; empty when it has no parameter list, None when the list doesn't
/// close.
fn pascal_parameter_groups(signature: Option<&str>) -> Option<Vec<String>> {
    let text: Vec<char> = signature.unwrap_or("").chars().collect();
    let Some(open) = text.iter().position(|&c| c == '(') else {
        return Some(Vec::new());
    };
    let mut groups: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut start = open + 1;
    let mut i = open;
    while i < text.len() {
        let c = text[i];
        if c == '\'' {
            i += 1;
            while i < text.len() && !(text[i] == '\'' && text.get(i + 1) != Some(&'\'')) {
                i += if text[i] == '\'' { 2 } else { 1 };
            }
        } else if c == '(' || c == '[' {
            depth += 1;
        } else if c == ')' || c == ']' {
            depth -= 1;
            if depth == 0 {
                groups.push(text[start..i].iter().collect());
                return Some(groups);
            }
        } else if c == ';' && depth == 1 {
            groups.push(text[start..i].iter().collect());
            start = i + 1;
        }
        i += 1;
    }
    None
}

/// How many names a parameter group's names part declares: attributes (`[ref]`) and modifiers
/// (`const`, `constref`, `var`, `out`) aside.
fn parameter_names(names: &str) -> usize {
    let mut cleaned = String::with_capacity(names.len());
    let mut in_attribute = false;
    for c in names.chars() {
        match c {
            '[' if !in_attribute => in_attribute = true,
            ']' if in_attribute => {
                in_attribute = false;
                cleaned.push(' ');
                continue;
            }
            _ => {}
        }
        if !in_attribute {
            cleaned.push(c);
        }
    }
    if in_attribute {
        // An unclosed `[` is text, as the regex leaves it.
        cleaned = names.to_string();
    }
    let mut out = String::with_capacity(cleaned.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        if matches!(word.to_ascii_lowercase().as_str(), "const" | "constref" | "var" | "out") {
            out.push(' ');
        } else {
            out.push_str(word);
        }
        word.clear();
    };
    for c in cleaned.chars() {
        if is_ascii_word(c) {
            word.push(c);
        } else {
            flush(&mut word, &mut out);
            out.push(c);
        }
    }
    flush(&mut word, &mut out);
    out.split(',').filter(|n| !js_trim(n).is_empty()).count()
}

fn retarget(mut result: ResolvedRef, found: &Found) -> ResolvedRef {
    result.target_node_id = found.node.id.clone();
    result.confidence = found.confidence;
    result.resolved_by = found.resolved_by;
    result
}

fn gate_pascal_data_call(
    target: &NodeRef,
    result: ResolvedRef,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<ResolvedRef> {
    if !is_bare_call(r, ctx) {
        return (target.language == Language::Pascal && is_procedural_data(target, ctx))
            .then_some(result);
    }
    let lower = js_lower(&r.reference_name);
    if declared_in_routine(&lower, r, ctx) {
        return None;
    }
    let cls = class_of_call(r, ctx);
    let Some(decl) = declaration_in_scope(&lower, cls.as_ref(), r, ctx) else {
        let only = target.language == Language::Pascal
            && pascal_named(&lower, ctx)
                .iter()
                .all(|n| n.id == target.id || n.kind == NodeKind::Import);
        return (only && is_procedural_data(target, ctx)).then_some(result);
    };
    if !is_routine(&decl.node)
        && !(is_data_kind(decl.node.kind) && is_procedural_data(&decl.node, ctx))
    {
        return None;
    }
    if decl.node.id == target.id {
        return Some(result);
    }
    Some(retarget(result, &decl))
}

/// Whether the routine making a call declares the called name itself, as a parameter, a local
/// or a nested routine: from the routine's header down to the call.
fn declared_in_routine(lower: &str, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    let lines = lines_of(ctx, &r.file_path);
    let from = routine_header_at(&r.file_path, r.line, ctx);
    let name = escape_regex(lower);
    let mentions = Re::cached(&format!(r"\b{name}\b"), "i");
    let declares = Re::cached(
        &format!(r"\b(?:procedure|function)\s+{name}\b|\b{name}\s*(?:,\s*[A-Za-z_]\w*\s*)*:(?!=)"),
        "i",
    );
    let mut i = from.max(1);
    while i <= r.line && (i as usize) <= lines.len() {
        let text = &lines[i as usize - 1];
        if mentions.is_match(text) && declares.is_match(&strip_comments_and_strings(text)) {
            return true;
        }
        i += 1;
    }
    false
}

fn strip_comments_and_strings(text: &str) -> String {
    re!(r"//.*$|\{[^}]*\}|'[^']*'", "g").replace_all(text, |_| Some(" ".to_string()))
}

fn strip_comments(text: &str) -> String {
    re!(r"//.*$|\{[^}]*\}|\(\*.*?\*\)", "g").replace_all(text, |_| Some(" ".to_string()))
}

/// The line of the nearest routine header at column 0 at or above a line, else the line itself.
fn routine_header_at(file_path: &str, line: u32, ctx: &Ctx) -> u32 {
    let headers = header_classes(file_path, ctx);
    let mut found = line;
    for h in headers.iter() {
        if h.line > line {
            break;
        }
        if h.routine {
            found = h.line;
        }
    }
    found
}

/// Whether a declaration is inside an `{$IFDEF}`-family block, or its `{$ELSE}`.
fn declared_under_condition(node: &NodeRef, ctx: &Ctx) -> bool {
    let m = memos(ctx);
    let lines = lines_of(ctx, &node.file_path);
    let depths = match get(&m.condition_depths, &node.file_path) {
        Some(d) => d,
        None => {
            let mut depths = Vec::with_capacity(lines.len());
            let mut depth = 0;
            for text in lines.iter() {
                depths.push(depth);
                if text.contains("{$") {
                    depth = condition_depth_after(text, depth);
                }
            }
            let d = Rc::new(depths);
            put(&m.condition_depths, node.file_path.clone(), Rc::clone(&d));
            d
        }
    };
    let idx = (node.start_line as usize).wrapping_sub(1);
    let line = lines.get(idx).map(String::as_str).unwrap_or("");
    condition_depth_after(
        before_col(line, node.start_column),
        depths.get(idx).copied().unwrap_or(0),
    ) > 0
}

/// The depth of conditional blocks after a line's directives.
fn condition_depth_after(text: &str, mut depth: u32) -> u32 {
    for m in re!(r"\{\$(ifdef|ifndef|ifopt|ifend|endif|if)\b", "gi").captures_iter(text) {
        let directive = js_lower(m.text(1).unwrap_or(""));
        depth = if directive == "endif" || directive == "ifend" {
            depth.saturating_sub(1)
        } else {
            depth + 1
        };
    }
    depth
}

/// The class whose method makes a call: the one the nearest method header above the call names
/// in the source text, else the reference's method's class.
fn class_of_call(r: &UnresolvedRef, ctx: &Ctx) -> Option<NodeRef> {
    if let Some(qn) = header_class_at(&r.file_path, r.line, ctx) {
        if let Some(cls) = class_by_qualified_name(&qn, &r.file_path, ctx) {
            return Some(cls);
        }
    }
    let routine = ctx.node_by_id(&r.from_node_id)?;
    if routine.kind == NodeKind::Method {
        class_of_routine(&routine, ctx)
    } else {
        None
    }
}

/// Whether what a file's code sees is known: a unit's or a program's file, or an include file
/// whose unit includes it. One no file of the project includes with `{$I}` (an Inno Setup
/// script's, pulled in by `#include`) may see declarations its includer's other files make.
fn scope_known(file_path: &str, ctx: &Ctx) -> bool {
    !re!(r"\.inc$", "i").is_match(file_path) || unit_files_of(file_path, ctx).first().is_none_or(|f| f.as_str() != file_path)
}

fn header_classes(file_path: &str, ctx: &Ctx) -> Rc<Vec<Header>> {
    let m = memos(ctx);
    if let Some(h) = get(&m.header_classes, file_path) {
        return h;
    }
    let mut headers = Vec::new();
    let lines = lines_of(ctx, file_path);
    let header = re!(
        r"^(?:class\s+)?(?:procedure|function|constructor|destructor|operator)\s+([A-Za-z_][\w.<>, ]*?)\s*[(:;]",
        "i"
    );
    for (i, text) in lines.iter().enumerate() {
        // Each starts its line with one of c, d, e, f, i, o, p (either case).
        let first = text.encode_utf16().next().map_or(0x20, |u| u | 0x20);
        if !matches!(first, 0x63 | 0x64 | 0x65 | 0x66 | 0x69 | 0x6f | 0x70) {
            continue;
        }
        if re!(r"^(?:end;|(?:initialization|finalization)\b)", "i").is_match(text) {
            headers.push(Header {
                line: i as u32 + 1,
                class_qn: None,
                routine: false,
                qn: None,
            });
            continue;
        }
        let Some(c) = header.captures(text) else {
            continue;
        };
        let raw = c.text(1).unwrap_or("");
        let cleaned =
            re!(r"\s+", "g").replace_all_str(&re!(r"<[^>]*>", "g").replace_all_str(raw, ""), "");
        let parts: Vec<&str> = cleaned.split('.').collect();
        let class_qn = (parts.len() > 1).then(|| parts[..parts.len() - 1].join("::"));
        headers.push(Header {
            line: i as u32 + 1,
            class_qn,
            routine: true,
            qn: Some(parts.join("::")),
        });
    }
    let h = Rc::new(headers);
    put(&m.header_classes, file_path.to_string(), Rc::clone(&h));
    h
}

/// The class the nearest routine header at or above a line names, or None when it is a free
/// routine's, or the unit's code resumes there.
fn header_class_at(file_path: &str, line: u32, ctx: &Ctx) -> Option<String> {
    header_at(&header_classes(file_path, ctx), line)?.class_qn.clone()
}

/// The qualified name of the routine the nearest routine header at or above a line names
/// (`TFoo::Bar`), or None as for header_class_at.
fn header_routine_at(file_path: &str, line: u32, ctx: &Ctx) -> Option<String> {
    header_at(&header_classes(file_path, ctx), line)?.qn.clone()
}

/// The last of a file's header lines (see header_class_at) at or above a line.
fn header_at(headers: &[Header], line: u32) -> Option<&Header> {
    let idx = headers.partition_point(|h| h.line <= line);
    idx.checked_sub(1).map(|i| &headers[i])
}

// ---------------------------------------------------------------------------
// Scope lookup
// ---------------------------------------------------------------------------

fn name_in_scope(name: &str, cls: Option<&NodeRef>, r: &UnresolvedRef, ctx: &Ctx) -> Option<Found> {
    declaration_in_scope(&js_lower(name), cls, r, ctx).filter(|d| is_routine(&d.node))
}

/// The routine nested in the calling routine, or in one around it, that a bare name there names:
/// the innermost one declared above the call.
fn nested_routine_in_scope(lower: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Found> {
    let named = pascal_named(lower, ctx);
    if !named
        .iter()
        .any(|n| n.kind == NodeKind::Function && n.qualified_name.contains("::"))
    {
        return None;
    }
    let caller = routine_node(&r.from_node_id, ctx);
    let from_header = if caller.is_some() { None } else { header_routine_at(&r.file_path, r.line, ctx) };
    let m = memos(ctx);
    let key = format!("{}|{}|{}", r.from_node_id, from_header.as_deref().unwrap_or(""), lower);
    if let Some(hit) = get(&m.nested_in_scope, &key) {
        return hit;
    }
    let mut found = None;
    let chain = match (&caller, &from_header) {
        (Some(caller), _) if caller.language == Language::Pascal => Some(js_lower(&caller.qualified_name)),
        (None, Some(header)) => Some(js_lower(header)),
        _ => None,
    };
    if let Some(chain) = chain {
        {
            let mut best: Option<NodeRef> = None;
            let mut depth: i64 = -1;
            for n in named.iter() {
                // A routine whose header is above the code is no node: what is nested in it is one
                // by its name alone.
                let nested = if caller.is_some() {
                    is_nested_routine(n, ctx)
                } else {
                    n.kind == NodeKind::Function && n.language == Language::Pascal && n.qualified_name.contains("::")
                };
                if n.file_path != r.file_path || !nested {
                    continue;
                }
                // A body that starts after the call is still in scope when it was
                // declared `forward` above the call.
                if n.start_line > r.line && !declared_forward(n, r.line, ctx) {
                    continue;
                }
                let outer = owner_of(n);
                if chain != outer && !chain.starts_with(&format!("{outer}::")) {
                    continue;
                }
                let len = outer.encode_utf16().count() as i64;
                if len > depth
                    || (len == depth && best.as_ref().is_some_and(|b| n.start_line < b.start_line))
                {
                    best = Some(Rc::clone(n));
                    depth = len;
                }
            }
            found = best.map(|node| Found {
                node,
                resolved_by: ResolvedBy::ExactMatch,
                confidence: 0.95,
            });
        }
    }
    put(&m.nested_in_scope, key, found.clone());
    found
}

/// Whether a routine nested in another is declared `forward` above `line`.
/// A header of its name, indented as its own body is, that ends in `forward;`,
/// between the line and the less-indented header of the routine both sit in.
fn declared_forward(routine: &NodeRef, line: u32, ctx: &Ctx) -> bool {
    let lines = lines_of(ctx, &routine.file_path);
    if lines.is_empty() {
        return false;
    }
    let name = js_lower(&routine.name);
    let header = re!(
        r"^(\s*)(?:class\s+)?(?:procedure|function|constructor|destructor)\s+([A-Za-z_]\w*)",
        "i"
    );
    let mut i = (line as usize).min(lines.len());
    while i > 0 {
        i -= 1;
        let Some(c) = header.captures(&lines[i]) else {
            continue;
        };
        let indent = utf16_len(c.text(1).unwrap_or("")) as u32;
        if indent < routine.start_column {
            return false;
        }
        if indent != routine.start_column || js_lower(c.text(2).unwrap_or("")) != name {
            continue;
        }
        // Parameters may continue for a few lines.
        let mut text = strip_comments(&lines[i]);
        let mut j = i + 1;
        while j < lines.len() && j <= i + 4 && text.matches('(').count() > text.matches(')').count()
        {
            text.push(' ');
            text.push_str(&strip_comments(&lines[j]));
            j += 1;
        }
        if re!(r"\bforward\s*;", "i").is_match(&text) {
            return true;
        }
    }
    false
}

/// Whether a node is a Pascal function qualified under a routine.
fn is_nested_routine(node: &NodeRef, ctx: &Ctx) -> bool {
    if node.kind != NodeKind::Function || node.language != Language::Pascal {
        return false;
    }
    let Some(cut) = node.qualified_name.rfind("::") else {
        return false;
    };
    let outer = &node.qualified_name[..cut];
    let m = memos(ctx);
    if let Some(hit) = get(&m.routine_qns, outer) {
        return hit;
    }
    let routine = ctx
        .get_nodes_by_qualified_name(outer)
        .iter()
        .any(|n| n.language == Language::Pascal && is_routine(n));
    put(&m.routine_qns, outer.to_string(), routine);
    routine
}

fn routine_node(id: &str, ctx: &Ctx) -> Option<NodeRef> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.routine_nodes, id) {
        return hit;
    }
    let routine = ctx.node_by_id(id).filter(is_routine);
    put(&m.routine_nodes, id.to_string(), routine.clone());
    routine
}

/// A bare Pascal call to a routine nested where the call is; made inside a nested routine, it
/// reaches the rest of that routine's scope. None when that scope holds no routine of the name,
/// for the other strategies to resolve.
pub fn match_pascal_nested_call(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    if r.language != Language::Pascal
        || r.reference_kind != ReferenceKind::Edge(EdgeKind::Calls)
        || !is_bare_call(r, ctx)
    {
        return None;
    }
    let lower = js_lower(&r.reference_name);
    let found = match nested_routine_in_scope(&lower, r, ctx) {
        Some(f) => f,
        None => {
            let caller = routine_node(&r.from_node_id, ctx)?;
            if !is_nested_routine(&caller, ctx) {
                return None;
            }
            let cls = class_of_call(r, ctx);
            let decl = declaration_in_scope(&lower, cls.as_ref(), r, ctx)?;
            if !(is_routine(&decl.node)
                || (is_data_kind(decl.node.kind) && is_procedural_data(&decl.node, ctx)))
            {
                return None;
            }
            decl
        }
    };
    Some(ResolvedRef::new(
        r,
        found.node.id.clone(),
        found.confidence,
        found.resolved_by,
    ))
}

fn gate_pascal_nested_target(
    result: ResolvedRef,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<ResolvedRef> {
    if !is_bare_call(r, ctx) {
        return None;
    }
    let lower = js_lower(&r.reference_name);
    let cls = class_of_call(r, ctx);
    let decl = declaration_in_scope(&lower, cls.as_ref(), r, ctx)?;
    if !is_routine(&decl.node)
        && !(is_data_kind(decl.node.kind) && is_procedural_data(&decl.node, ctx))
    {
        return None;
    }
    if decl.node.id == result.target_node_id {
        return Some(result);
    }
    Some(retarget(result, &decl))
}

/// The first declaration a bare name reaches from a routine of class `cls` (None: a free
/// routine), whatever it declares.
fn declaration_in_scope(
    lower: &str,
    cls: Option<&NodeRef>,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<Found> {
    if let Some(nested) = nested_routine_in_scope(lower, r, ctx) {
        return Some(nested);
    }
    let m = memos(ctx);
    let key = format!(
        "{}|{}|{}",
        cls.map_or("", |c| c.id.as_str()),
        r.file_path,
        lower
    );
    if let Some(hit) = get(&m.in_scope, &key) {
        return hit;
    }
    let mut found = None;
    if let Some(member) = cls.and_then(|c| member_of_self(c, lower, &r.file_path, ctx)) {
        found = Some(Found {
            node: member,
            resolved_by: ResolvedBy::InstanceMethod,
            confidence: 0.9,
        });
    } else if let Some(own) = own_unit_declaration(&r.file_path, lower, ctx) {
        found = Some(Found {
            node: own,
            resolved_by: ResolvedBy::ExactMatch,
            confidence: 0.9,
        });
    } else {
        let used = used_unit_files(&r.file_path, ctx);
        for file in used.iter().rev() {
            if let Some(decl) = unit_declaration(file, lower, ctx, &r.file_path) {
                found = Some(Found {
                    node: decl,
                    resolved_by: ResolvedBy::Import,
                    confidence: 0.85,
                });
                break;
            }
        }
    }
    put(&m.in_scope, key, found.clone());
    found
}

struct Head {
    ty: Option<NodeRef>,
    /// The head names the class itself (`TLog.Create`), not a value of it.
    class_ref: bool,
    unit_file: Option<String>,
}

struct AtPath {
    node: NodeRef,
    /// The last link is a declaration the unit's name qualifies.
    unit: bool,
}

/// A dotted name: the method its receiver's declared type has. With
/// `holds_routine`, the last link may be data that holds a routine
/// (`Owner.Events.FOnChange(Self)`).
fn member_through_path(
    path: &[&str],
    cls: Option<&NodeRef>,
    r: &UnresolvedRef,
    ctx: &Ctx,
    holds_routine: bool,
) -> Option<Found> {
    let last = member_at_path(path, cls, r, ctx)?;
    let procedural =
        holds_routine && is_data_kind(last.node.kind) && is_procedural_data(&last.node, ctx);
    if !is_routine(&last.node) && !procedural {
        return None;
    }
    Some(Found {
        node: last.node,
        resolved_by: if last.unit {
            ResolvedBy::Import
        } else {
            ResolvedBy::InstanceMethod
        },
        confidence: 0.9,
    })
}

/// What a dotted name's last link is declared as. A constructor called on a
/// class, or `Create` inherited from outside the project, gives an instance of
/// that class (`TLog.Create.Write('x')`). A dotted unit name is the longest
/// prefix that names one (`mormot.core.os.GetTickCount64`).
fn member_at_path(
    path: &[&str],
    cls: Option<&NodeRef>,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<AtPath> {
    let mut head = head_of(path[0], cls, r, ctx);
    let mut rest_from = 1usize;
    if head.is_none() {
        let mut k = path.len().saturating_sub(1);
        while head.is_none() && k >= 2 {
            let unit_name = js_lower(&path[..k].join("."));
            if let Some(unit_file) = unit_file_named(&unit_name, &r.file_path, ctx) {
                head = Some(Head {
                    ty: None,
                    class_ref: false,
                    unit_file: Some(unit_file),
                });
                rest_from = k;
            }
            k -= 1;
        }
    }
    let head = head?;
    let mut ty = head.ty;
    let mut class_ref = head.class_ref;
    let mut rest: Vec<&str> = path[rest_from..].to_vec();
    if let Some(unit_file) = head.unit_file {
        let decl = unit_declaration(&unit_file, &js_lower(rest[0]), ctx, &r.file_path)?;
        if rest.len() == 1 {
            return Some(AtPath {
                node: decl,
                unit: true,
            });
        }
        class_ref = is_class_kind(decl.kind);
        ty = if class_ref {
            Some(decl)
        } else {
            type_of_member(&decl, ctx)
        };
        rest = rest[1..].to_vec();
    }
    let mut i = 0;
    while i < rest.len() && ty.is_some() {
        let lower = js_lower(rest[i]);
        let member = member_of_value(ty.as_ref()?, &lower, &r.file_path, ctx);
        if i + 1 == rest.len() {
            return member.map(|node| AtPath { node, unit: false });
        }
        // `TLog.Create` is the instance even when `Create` is inherited.
        if class_ref
            && (member
                .as_ref()
                .is_some_and(|m| routine_keyword(m, ctx).as_deref() == Some("constructor"))
                || lower == "create")
        {
            class_ref = false;
            i += 1;
            continue;
        }
        ty = type_of_member(&member?, ctx);
        class_ref = false;
        i += 1;
    }
    None
}

/// What a dotted name's first link is: a value of a known class (a local's
/// declared type, written `:TFoo`), a class itself (`class_ref`), or a unit.
/// A `:Type` head is returned even when the project declares no such class, so
/// a chain through an outside type links nothing.
fn head_of(name: &str, cls: Option<&NodeRef>, r: &UnresolvedRef, ctx: &Ctx) -> Option<Head> {
    if let Some(type_name) = name.strip_prefix(':') {
        return Some(Head {
            ty: class_named(type_name, &r.file_path, ctx),
            class_ref: false,
            unit_file: None,
        });
    }
    let lower = js_lower(name);
    if lower == "self" {
        return cls.map(|c| Head {
            ty: Some(Rc::clone(c)),
            class_ref: false,
            unit_file: None,
        });
    }
    if let Some(c) = cls {
        if let Some(member) = member_of_self(c, &lower, &r.file_path, ctx) {
            return Some(Head {
                ty: type_of_member(&member, ctx),
                class_ref: false,
                unit_file: None,
            });
        }
    }
    let decl = own_unit_declaration(&r.file_path, &lower, ctx).or_else(|| {
        used_unit_files(&r.file_path, ctx)
            .iter()
            .rev()
            .find_map(|file| unit_declaration(file, &lower, ctx, &r.file_path))
    });
    if let Some(decl) = decl {
        if is_class_kind(decl.kind) {
            return Some(Head {
                ty: Some(decl),
                class_ref: true,
                unit_file: None,
            });
        }
        return Some(Head {
            ty: type_of_member(&decl, ctx),
            class_ref: false,
            unit_file: None,
        });
    }
    let unit_file = unit_file_named(&lower, &r.file_path, ctx)?;
    Some(Head {
        ty: None,
        class_ref: false,
        unit_file: Some(unit_file),
    })
}

/// Whether the target a value is assigned to is declared with a routine type.
/// None when the declaration, or what its type is, cannot be read.
fn assigned_routine_type(
    target: &str,
    cls: Option<&NodeRef>,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> Option<bool> {
    let links: Vec<&str> = target.split('.').collect();
    if links.len() == 1 && links[0].starts_with(':') {
        return routine_type_verdict(&links[0][1..], ctx, 0);
    }
    let node = if links.len() == 1 {
        declaration_in_scope(&js_lower(links[0]), cls, r, ctx).map(|found| found.node)
    } else {
        member_at_path(&links, cls, r, ctx).map(|found| found.node)
    }?;
    if !is_data_kind(node.kind) || node.kind == NodeKind::EnumMember {
        return None;
    }
    let text = declared_type_text(&node, ctx);
    if text.is_empty() {
        None
    } else {
        routine_type_verdict(&text, ctx, 0)
    }
}

/// Whether a function's result is of a routine type (`function MakeHandler: TNotifyEvent`).
fn returns_routine_type(routine: &NodeRef, ctx: &Ctx) -> bool {
    if !is_routine(routine) {
        return false;
    }
    let type_name = routine.return_type.clone().or_else(|| {
        re!(r":\s*([A-Za-z_][\w.]*)\s*;?\s*$")
            .captures(routine.signature.as_deref().unwrap_or(""))
            .and_then(|c| c.text(1).map(str::to_string))
    });
    type_name
        .as_deref()
        .is_some_and(|t| routine_type_verdict(t, ctx, 0) == Some(true))
}

// ---------------------------------------------------------------------------
// Classes, units and declarations
// ---------------------------------------------------------------------------

/// Every Pascal method's and function's name, lowercased.
fn routine_names(ctx: &Ctx) -> Option<Rc<HashSet<String>>> {
    let m = memos(ctx);
    if let Some(hit) = m.routine_names.borrow().as_ref() {
        return Some(Rc::clone(hit));
    }
    let names: HashSet<String> = ctx
        .get_node_names_of_kinds(Language::Pascal, &[NodeKind::Method, NodeKind::Function])
        .iter()
        .map(|n| js_lower(n))
        .collect();
    let names = Rc::new(names);
    *m.routine_names.borrow_mut() = Some(Rc::clone(&names));
    Some(names)
}

/// The Pascal nodes a name names, whatever their case.
fn pascal_named(lower: &str, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.named, lower) {
        return hit;
    }
    let nodes: Vec<NodeRef> = ctx
        .get_nodes_by_lower_name(lower)
        .iter()
        .filter(|n| n.language == Language::Pascal)
        .cloned()
        .collect();
    let nodes = Rc::new(nodes);
    put(&m.named, lower.to_string(), Rc::clone(&nodes));
    nodes
}

fn strip_generics(s: &str) -> String {
    re!(r"<[^>]*>", "g").replace_all_str(s, "")
}

/// The class (or record) an implementation header names: the one `file_path` declares, whatever
/// its case or parameters, else one the file sees.
fn class_by_qualified_name(qualified_name: &str, file_path: &str, ctx: &Ctx) -> Option<NodeRef> {
    let m = memos(ctx);
    let key = format!("{file_path}|{qualified_name}");
    if let Some(hit) = get(&m.class_by_qn, &key) {
        return hit;
    }
    let exact: Vec<NodeRef> = ctx
        .get_nodes_by_qualified_name(qualified_name)
        .iter()
        .filter(|n| n.language == Language::Pascal && is_class_kind(n.kind))
        .cloned()
        .collect();
    let lower = js_lower(qualified_name);
    let mut cls = None;
    for file in own_unit_files(file_path, ctx).iter() {
        let own: Vec<NodeRef> = exact
            .iter()
            .filter(|n| &n.file_path == file)
            .cloned()
            .collect();
        cls = declaration_of(&own).or_else(|| {
            let outline = outline_of(file, ctx);
            let same: Vec<NodeRef> = outline
                .classes
                .iter()
                .filter(|n| js_lower(&strip_generics(&n.qualified_name)) == lower)
                .cloned()
                .collect();
            declaration_of(&same)
        });
        if cls.is_some() {
            break;
        }
    }
    let cls = cls.or_else(|| declaration_of(&exact)).or_else(|| {
        class_named(
            qualified_name.rsplit("::").next().unwrap_or(qualified_name),
            file_path,
            ctx,
        )
    });
    put(&m.class_by_qn, key, cls.clone());
    cls
}

/// The class declaration among same-named nodes, not a forward declaration: the longest one.
fn declaration_of(classes: &[NodeRef]) -> Option<NodeRef> {
    let mut best: Option<&NodeRef> = None;
    for c in classes {
        let span = |n: &NodeRef| n.end_line as i64 - n.start_line as i64;
        if best.is_none_or(|b| span(c) > span(b)) {
            best = Some(c);
        }
    }
    best.cloned()
}

/// The class a method belongs to: its qualified name's owner, declared in the method's own file.
fn class_of_routine(routine: &NodeRef, ctx: &Ctx) -> Option<NodeRef> {
    if routine.kind != NodeKind::Method {
        return None;
    }
    let m = memos(ctx);
    if let Some(hit) = get(&m.class_of_routine, &routine.id) {
        return hit;
    }
    let owner = routine
        .qualified_name
        .rfind("::")
        .map_or("", |cut| &routine.qualified_name[..cut]);
    let candidates: Vec<NodeRef> = if owner.is_empty() {
        Vec::new()
    } else {
        ctx.get_nodes_by_qualified_name(owner)
            .iter()
            .filter(|n| n.language == Language::Pascal && is_class_kind(n.kind))
            .cloned()
            .collect()
    };
    let same_file: Vec<NodeRef> = candidates
        .iter()
        .filter(|n| n.file_path == routine.file_path)
        .cloned()
        .collect();
    let cls = declaration_of(&same_file).or_else(|| declaration_of(&candidates));
    put(&m.class_of_routine, routine.id.clone(), cls.clone());
    cls
}

/// A class and its ancestors the project declares, nearest first. A helper's are the helper it
/// descends from, then the type it helps and that type's, whose members its methods reach by name
/// as their own.
fn ancestors_of(cls: &NodeRef, ctx: &Ctx) -> Rc<Vec<NodeRef>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.ancestors, &cls.id) {
        return hit;
    }
    let mut order: Vec<NodeRef> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut frontier = vec![Rc::clone(cls)];
    let mut depth = 0;
    while depth < MAX_HIERARCHY_DEPTH && !frontier.is_empty() {
        let mut next = Vec::new();
        for c in &frontier {
            if !seen.insert(c.id.clone()) {
                continue;
            }
            order.push(Rc::clone(c));
            // What a helper names is a class its unit sees (see visible_class_named).
            let helper = helper_head(c).is_some();
            for name in supertypes_of(c, ctx).iter() {
                let sup = if helper {
                    visible_class_named(name, &c.file_path, ctx)
                } else {
                    class_named(name, &c.file_path, ctx)
                };
                if let Some(sup) = sup {
                    next.push(sup);
                }
            }
        }
        frontier = next;
        depth += 1;
    }
    let order = Rc::new(order);
    put(&m.ancestors, cls.id.clone(), Rc::clone(&order));
    order
}

/// The class a name means in a file, when the file's unit declares it or a unit it uses does: not
/// the one class of that name anywhere in the project (class_named's last resort), which an outside
/// type sharing the name isn't.
fn visible_class_named(type_name: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    let cls = class_named(type_name, from_file, ctx)?;
    (own_unit_files(from_file, ctx).contains(&cls.file_path) || used_unit_files(from_file, ctx).contains(&cls.file_path))
        .then_some(cls)
}

/// What a helper's head says (`class helper(TBaseHelper) for TFoo`, kept as the helper's
/// signature).
struct HelperHead {
    /// The helper it descends from.
    parent: Option<String>,
    /// The type it helps.
    helped: String,
}

/// A helper's head (see HelperHead); None for any other class.
fn helper_head(cls: &NodeRef) -> Option<HelperHead> {
    let caps = re!(r"^(?:class|record)\s+helper\s*(?:\(\s*&?([A-Za-z_][\w.]*)\s*\))?\s*for\s+&?([A-Za-z_][\w.]*)", "i")
        .captures(cls.signature.as_deref().unwrap_or(""))?;
    Some(HelperHead {
        parent: caps.text(1).map(str::to_string),
        helped: caps.text(2)?.to_string(),
    })
}

/// The names of the types a class's members come from after its own (see ancestors_of).
fn supertypes_of(cls: &NodeRef, ctx: &Ctx) -> Rc<Vec<String>> {
    match helper_head(cls) {
        None => declared_supertypes(cls, ctx),
        Some(HelperHead { parent: Some(parent), helped }) => Rc::new(vec![parent, helped]),
        Some(HelperHead { parent: None, helped }) => Rc::new(vec![helped]),
    }
}

/// The member a name reaches on a value of a type: one the helper in scope for the type adds
/// (`TFooHelper = class helper for TFoo`, see nearest_helper), which hides one the type declares of
/// that name (Delphi's documentation calls the helper's `MyFunc` for `X.MyFunc` where the class
/// declares one too), else the type's own; then the same for each ancestor.
fn member_of_value(ty: &NodeRef, lower: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    // A helper's own methods see its scope: its members, the helpers it descends from, then the
    // type it helps (see ancestors_of).
    if helper_head(ty).is_some() || helpers_by_type(ctx).is_empty() {
        return member_in_hierarchy(ty, lower, ctx);
    }
    let m = memos(ctx);
    let key = format!("value|{}|{}|{}", ty.id, from_file, lower);
    if let Some(hit) = get(&m.helper_members, &key) {
        return hit;
    }
    // Class by class from the type up, the helper in scope for each before the class itself: a
    // class's own method comes before a helper for its ancestor (DWScript's
    // `TdwsLLVMCodeGen(Self).TypeSymbolToLLVMType(…)`, inside the helper for `TdwsCodeGen` that
    // declares it too, calls the class's).
    let found = ancestors_of(ty, ctx).iter().find_map(|c| {
        helper_chain_member(nearest_helper(c, from_file, ctx), lower, ctx).or_else(|| own_member(c, lower, ctx))
    });
    put(&m.helper_members, key, found.clone());
    found
}

/// The member a bare name reaches in a method of `cls` (an implicit `Self`): one the class or its
/// ancestors declare, else one the helper in scope adds.
fn member_of_self(cls: &NodeRef, lower: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    member_in_hierarchy(cls, lower, ctx).or_else(|| {
        if helper_head(cls).is_some() {
            None
        } else {
            helper_member(cls, lower, from_file, ctx)
        }
    })
}

/// A member the helper in scope adds to a type's values, the type's own aside: Delphi applies the
/// nearest helper for a type that the code's unit declares or uses (its own unit's, else the unit
/// it uses last) and a helper for an ancestor to its descendants.
fn helper_member(ty: &NodeRef, lower: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    if helpers_by_type(ctx).is_empty() {
        return None;
    }
    let m = memos(ctx);
    let key = format!("helper|{}|{}|{}", ty.id, from_file, lower);
    if let Some(hit) = get(&m.helper_members, &key) {
        return hit;
    }
    let found = ancestors_of(ty, ctx)
        .iter()
        .find_map(|c| helper_chain_member(nearest_helper(c, from_file, ctx), lower, ctx));
    put(&m.helper_members, key, found.clone());
    found
}

/// The helper for a class that applies in a file: of those its unit declares or uses, its own
/// unit's, else the one of the unit it uses last, the one declared last of them. None when none
/// does.
fn nearest_helper(cls: &NodeRef, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    let helpers = helpers_by_type(ctx);
    let list = helpers.get(&cls.id)?;
    let own = own_unit_files(from_file, ctx);
    let used = used_unit_files(from_file, ctx);
    // How near a helper's unit is: its own unit's nearest, then the units used last.
    let rank = |file: &str| -> Option<usize> {
        if own.iter().any(|f| f == file) {
            Some(usize::MAX)
        } else {
            used.iter().position(|f| f == file)
        }
    };
    let mut best: Option<(&NodeRef, usize)> = None;
    for h in list {
        let Some(r) = rank(&h.file_path) else {
            continue;
        };
        if best.is_none_or(|(b, br)| (r, h.start_line) > (br, b.start_line)) {
            best = Some((h, r));
        }
    }
    best.map(|(h, _)| Rc::clone(h))
}

/// A member a helper declares, or one of the helpers it descends from.
fn helper_chain_member(helper: Option<NodeRef>, lower: &str, ctx: &Ctx) -> Option<NodeRef> {
    let mut h = helper;
    let mut depth = 0;
    while let Some(cur) = h {
        if depth >= MAX_HIERARCHY_DEPTH {
            break;
        }
        if let Some(member) = own_member(&cur, lower, ctx) {
            return Some(member);
        }
        h = helper_head(&cur)
            .and_then(|head| head.parent)
            .and_then(|parent| visible_class_named(&parent, &cur.file_path, ctx));
        depth += 1;
    }
    None
}

/// A member a class declares itself; a parameterless overload before the others.
fn own_member(cls: &NodeRef, lower: &str, ctx: &Ctx) -> Option<NodeRef> {
    let owner = js_lower(&cls.qualified_name);
    let named = pascal_named(lower, ctx);
    let members: Vec<&NodeRef> = named
        .iter()
        .filter(|n| is_member_kind(n.kind) && n.file_path == cls.file_path && owner_of(n) == owner)
        .collect();
    members.iter().find(|n| !needs_arguments(n)).or(members.first()).map(|n| Rc::clone(n))
}

/// A Pascal call through a receiver (`R.Total(3)`, `DataGrid.TrySetFocus`) to a method of a name
/// some helper declares (`TRecordHelper = class helper for TRecord`): a guess by name can't tell
/// the helper's from its namesakes, a method of the type's own among them, so the receiver's type
/// decides: the method the helper in scope for it adds, which hides one of the type's own of that
/// name, else the type's own (see member_of_value). HeidiSQL declares `TrySetFocus` in a helper for
/// the VCL's `TWinControl` and in its virtual tree. None for any other call, which the other
/// strategies resolve as before: a name no helper declares, a receiver whose type isn't read, a
/// method its type doesn't reach.
pub fn match_pascal_helper_call(r: &UnresolvedRef, ctx: &Ctx) -> Option<ResolvedRef> {
    if r.language != Language::Pascal || r.reference_kind != ReferenceKind::Edge(EdgeKind::Calls) {
        return None;
    }
    let dot = r.reference_name.rfind('.').filter(|&d| d > 0)?;
    let method = js_lower(&r.reference_name[dot + 1..]);
    // Most names no helper declares: settled before the receiver is read.
    if !helper_member_names(ctx).contains(&method) {
        return None;
    }
    let links = subject_links(&r.reference_name[..dot])?;
    let cls = class_of_call(r, ctx);
    // The receiver's first name may be a member of a `with` subject around the call.
    let outline = with_outline_of(&r.file_path, ctx);
    let mut subjects: Vec<Subject> = Vec::new();
    for &s in &with_statements_at(&outline, r) {
        for k in (0..outline.statements[s].subjects.len()).rev() {
            subjects.push((s, k));
        }
    }
    let outer = |lower: &str| -> Option<NodeRef> {
        (0..subjects.len()).find_map(|p| {
            let ty = with_subject_type(&outline, &subjects, p, cls.as_ref(), r, ctx)?;
            member_of_value(&ty, lower, &r.file_path, ctx)
        })
    };
    let ty = type_of_links(&links, cls.as_ref(), r, ctx, &outer)?;
    // A type a lone name gives is one the file sees, not the project namesake of an outside type
    // (swagdoc's `System.JSON` `TJSONObject`, which JsonDataObjects' `TJsonObject` is not; see
    // visible_class_named).
    if links.len() == 1
        && !(own_unit_files(&r.file_path, ctx).contains(&ty.file_path)
            || used_unit_files(&r.file_path, ctx).contains(&ty.file_path))
    {
        return None;
    }
    let reached = member_of_value(&ty, &method, &r.file_path, ctx)?;
    if !is_routine(&reached) {
        return None;
    }
    let member = overload_by_arity(reached, r, ctx);
    Some(pascal_overload_for(ResolvedRef::new(r, member.id.clone(), 0.9, ResolvedBy::InstanceMethod), r, ctx))
}

/// The names of the routines the project's helpers declare, lowercased, whatever type each helps.
fn helper_member_names(ctx: &Ctx) -> Rc<HashSet<String>> {
    let m = memos(ctx);
    if let Some(hit) = m.helper_names.borrow().as_ref() {
        return Rc::clone(hit);
    }
    let mut names = HashSet::new();
    for helper in ctx.get_nodes_by_kind(NodeKind::Class).iter() {
        if helper.language != Language::Pascal || helper_head(helper).is_none() {
            continue;
        }
        let owner = js_lower(&helper.qualified_name);
        for n in ctx.get_nodes_in_file(&helper.file_path).iter() {
            if is_routine(n) && owner_of(n) == owner {
                names.insert(js_lower(&n.name));
            }
        }
    }
    let names = Rc::new(names);
    *m.helper_names.borrow_mut() = Some(Rc::clone(&names));
    names
}

/// The project's helpers by the id of the class each helps: a class the helper's unit declares or
/// uses. A helper for a type outside the project helps none of the project's classes, though one
/// shares its name (swagdoc's `class helper for TJsonObject`, under `uses System.JSON`, is not for
/// JsonDataObjects' `TJsonObject`).
fn helpers_by_type(ctx: &Ctx) -> Rc<HashMap<String, Vec<NodeRef>>> {
    let m = memos(ctx);
    if let Some(hit) = m.helpers.borrow().as_ref() {
        return Rc::clone(hit);
    }
    let mut helpers: HashMap<String, Vec<NodeRef>> = HashMap::new();
    for n in ctx.get_nodes_by_kind(NodeKind::Class).iter() {
        if n.language != Language::Pascal {
            continue;
        }
        let Some(head) = helper_head(n) else {
            continue;
        };
        let Some(helped) = visible_class_named(&head.helped, &n.file_path, ctx) else {
            continue;
        };
        helpers.entry(helped.id.clone()).or_default().push(Rc::clone(n));
    }
    let helpers = Rc::new(helpers);
    *m.helpers.borrow_mut() = Some(Rc::clone(&helpers));
    helpers
}

/// The qualified name of what declares a node (`TFoo::Bar` → `tfoo`), lowercased.
fn owner_of(node: &NodeRef) -> String {
    js_lower(
        node.qualified_name
            .rfind("::")
            .map_or("", |cut| &node.qualified_name[..cut]),
    )
}

/// The member a name reaches in a class or, failing that, in its ancestors, nearest first; a
/// parameterless overload before the others.
fn member_in_hierarchy(cls: &NodeRef, lower: &str, ctx: &Ctx) -> Option<NodeRef> {
    let m = memos(ctx);
    let key = format!("{}|{}", cls.id, lower);
    if let Some(hit) = get(&m.hierarchy, &key) {
        return hit;
    }
    let mut found = None;
    let candidates: Vec<NodeRef> = pascal_named(lower, ctx)
        .iter()
        .filter(|n| is_member_kind(n.kind))
        .cloned()
        .collect();
    if !candidates.is_empty() {
        for c in ancestors_of(cls, ctx).iter() {
            let owner = js_lower(&c.qualified_name);
            let members: Vec<&NodeRef> = candidates
                .iter()
                .filter(|n| n.file_path == c.file_path && owner_of(n) == owner)
                .collect();
            if !members.is_empty() {
                found = Some(Rc::clone(
                    members
                        .iter()
                        .find(|n| !needs_arguments(n))
                        .unwrap_or(&members[0]),
                ));
                break;
            }
        }
    }
    put(&m.hierarchy, key, found.clone());
    found
}

/// A unit's top-level declaration of a name (its enum values included), as code in `from_file`
/// sees it.
fn unit_declaration(file_path: &str, lower: &str, ctx: &Ctx, from_file: &str) -> Option<NodeRef> {
    // Another unit sees only the routines a unit's interface section declares.
    let other_unit = from_file != file_path && !own_unit_files(from_file, ctx).iter().any(|f| f == file_path);
    let named = pascal_named(lower, ctx);
    let decls: Vec<&NodeRef> = named
        .iter()
        .filter(|n| {
            n.file_path == file_path
                && is_unit_kind(n.kind)
                && (n.kind == NodeKind::EnumMember || !n.qualified_name.contains("::"))
                && !(from_file != file_path
                    && n.kind == NodeKind::Function
                    && unit_routine_column(file_path, ctx).is_some_and(|col| n.start_column > col))
                && !(other_unit && n.kind == NodeKind::Function && !exported_routine(n, ctx))
        })
        .collect();
    decls
        .iter()
        .find(|n| !is_routine(n))
        .or_else(|| decls.iter().find(|n| !needs_arguments(n)))
        .or_else(|| decls.first())
        .map(|n| Rc::clone(n))
}

/// Whether other units see a unit's routine: one its unit's interface section declares
/// (`function Foo…` above `implementation`), whatever file implements it. One its implementation
/// alone declares is the unit's own (mORMot's `IdemPChar` in `mormot.core.os.posix.inc`, which
/// `mormot.core.os`'s implementation includes). A file without sections (a program, a script)
/// hides nothing.
fn exported_routine(routine: &NodeRef, ctx: &Ctx) -> bool {
    let Some(unit) = unit_files_of(&routine.file_path, ctx).first().cloned() else {
        return true;
    };
    interface_routine_names(&unit, ctx).is_none_or(|names| names.contains(&js_lower(&routine.name)))
}

/// The names of the routines a unit file's interface section declares, lowercased, the include
/// files it pulls in there too; None when it has no implementation section. Only code counts (a
/// comment may start a line with "implementation"), and a `{$ifdef}` branch that starts the
/// implementation starts it for that branch alone: mORMot's `mormot.lib.sspi.pas` is `{$ifdef
/// OSPOSIX} implementation {$else} …its interface… implementation … {$endif}`. A name any branch
/// declares there counts.
fn interface_routine_names(unit_file: &str, ctx: &Ctx) -> Option<Rc<HashSet<String>>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.interface_names, unit_file) {
        return hit;
    }
    let mut names = HashSet::new();
    let (_, implementation) = scan_interface(unit_file, true, &mut names, ctx, 0);
    let result = implementation.then(|| Rc::new(names));
    put(&m.interface_names, unit_file.to_string(), result.clone());
    result
}

/// An open `{$if…}` while scan_interface reads: the section it opened in, whether a branch of it
/// so far ended in the interface, and whether it has an `{$else}`.
struct OpenCondition {
    from: bool,
    any_interface: bool,
    has_else: bool,
}

/// Adds the routine names a Pascal file declares while in an interface section to `names` (see
/// interface_routine_names), starting in one or not; whether it ends in one, and whether it starts
/// an implementation.
fn scan_interface(
    file_path: &str,
    mut in_interface: bool,
    names: &mut HashSet<String>,
    ctx: &Ctx,
    depth: u32,
) -> (bool, bool) {
    let text: Vec<u16> = lines_of(ctx, file_path).join("\n").encode_utf16().collect();
    let mut implementation = false;
    let mut open: Vec<OpenCondition> = Vec::new();
    // After `procedure` or `function` in the interface, the next word is a routine's name,
    // whatever comments and directives come between: mORMot's `{$ifdef OSLINUXANDROID} function
    // {$endif} CpuThreads: cardinal;`.
    let mut name_due = false;
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        let end = trivia_end(&text, i);
        if end > i {
            if c == U_LBRACE && text.get(i + 1) == Some(&U_DOLLAR) {
                let directive = String::from_utf16_lossy(&text[i..end.min(i + 400)]);
                let word = re!(r"^\{\$(\w+)").captures(&directive).and_then(|m| m.text(1).map(str::to_ascii_lowercase));
                match word.as_deref() {
                    Some("if" | "ifdef" | "ifndef" | "ifopt") => {
                        open.push(OpenCondition { from: in_interface, any_interface: false, has_else: false });
                    }
                    Some(w @ ("else" | "elseif")) if !open.is_empty() => {
                        let top = open.last_mut().unwrap();
                        top.any_interface |= in_interface;
                        top.has_else |= w == "else";
                        in_interface = top.from;
                    }
                    Some("endif" | "ifend") if !open.is_empty() => {
                        let top = open.pop().unwrap();
                        in_interface = top.any_interface || in_interface || (!top.has_else && top.from);
                    }
                    _ if in_interface && depth < 3 => {
                        if let Some(inc) = re!(r#"^\{\$(?:I|INCLUDE)\s+['"]?([^'"}\s*]+)"#, "i").captures(&directive) {
                            let written = inc.text(1).unwrap_or("").replace('\\', "/");
                            let mut name = js_lower(written.rsplit('/').next().unwrap_or(&written));
                            if !name.contains('.') {
                                name.push_str(".inc");
                            }
                            let files = project_files(ctx);
                            let file = nearest(files.by_name.get(&name).map_or(&[][..], Vec::as_slice), file_path);
                            if let Some(file) = file.filter(|f| f != file_path) {
                                let (after, implements) = scan_interface(&file, in_interface, names, ctx, depth + 1);
                                in_interface = after;
                                implementation |= implements;
                            }
                        }
                    }
                    _ => {}
                }
            }
            i = end;
            continue;
        }
        if !is_word_start(c) {
            // Blanks and an identifier's `&` keep a name due; anything else ends it.
            if !matches!(c, U_SPACE | U_TAB | U_LF | U_CR | U_AMP) {
                name_due = false;
            }
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < text.len() && is_word_part(text[j]) {
            j += 1;
        }
        let word = String::from_utf16_lossy(&text[i..j]).to_ascii_lowercase();
        if name_due {
            names.insert(word);
            name_due = false;
        } else if word == "implementation" {
            in_interface = false;
            implementation = true;
            // Outside any `{$if…}`, the rest is the implementation.
            if open.is_empty() {
                break;
            }
        } else if in_interface && (word == "procedure" || word == "function") {
            name_due = true;
        }
        i = j;
    }
    (in_interface, implementation)
}

fn unit_routine_column(file_path: &str, ctx: &Ctx) -> Option<u32> {
    outline_of(file_path, ctx).routine_column
}

/// What scope lookups need of a file's nodes, read once.
fn outline_of(file_path: &str, ctx: &Ctx) -> Rc<Outline> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.outlines, file_path) {
        return hit;
    }
    let nodes = ctx.get_nodes_in_file(file_path);
    let mut routine_column: Option<u32> = None;
    if !nodes.iter().any(|n| n.kind == NodeKind::Module) {
        for n in nodes.iter() {
            if n.kind == NodeKind::Function && !n.qualified_name.contains("::") {
                routine_column =
                    Some(routine_column.map_or(n.start_column, |c| c.min(n.start_column)));
            }
        }
    }
    let mut imports: Vec<NodeRef> = nodes
        .iter()
        .filter(|n| n.kind == NodeKind::Import && n.language == Language::Pascal)
        .cloned()
        .collect();
    imports.sort_by(|a, b| {
        a.start_line
            .cmp(&b.start_line)
            .then(a.start_column.cmp(&b.start_column))
    });
    let outline = Rc::new(Outline {
        classes: nodes
            .iter()
            .filter(|n| is_class_kind(n.kind))
            .cloned()
            .collect(),
        imports,
        routine_column,
    });
    put(&m.outlines, file_path.to_string(), Rc::clone(&outline));
    outline
}

/// The files of the units a file uses, in the order its `uses` clauses name them.
fn used_unit_files(from_file: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.used_files, from_file) {
        return hit;
    }
    let unit = unit_files_of(from_file, ctx);
    let mut files: Vec<String> = Vec::new();
    let mut add = |name: &str, own: &str| {
        if let Some(file) = unit_file_named(&js_lower(name), own, ctx) {
            if !unit.contains(&file) && !files.contains(&file) {
                files.push(file);
            }
        }
    };
    for own in unit.iter() {
        // What an include file in a clause lists comes first: `uses {$I mormot.uses.inc}
        // mormot.core.base, …`.
        for name in units_included_in_uses(own, ctx).iter() {
            add(name, own);
        }
        for imp in outline_of(own, ctx).imports.iter() {
            add(&imp.name, own);
        }
    }
    let files = Rc::new(files);
    put(&m.used_files, from_file.to_string(), Rc::clone(&files));
    files
}

/// The units an include file in one of a file's `uses` clauses lists (`uses {$I
/// mormot.uses.inc} …`), which the parse doesn't see: every name its text lists, whatever
/// conditions it is under.
fn units_included_in_uses(file_path: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.uses_includes, file_path) {
        return hit;
    }
    let mut names = Vec::new();
    let text = lines_of(ctx, file_path).join("\n");
    if re!(r"\{\$I(?:NCLUDE)?\s", "i").is_match(&text) {
        for clause in re!(r"\buses\b([^;]*);", "gi").captures_iter(&text) {
            let clause = clause.text(1).unwrap_or("");
            for directive in re!(r#"\{\$I(?:NCLUDE)?\s+['"]?([^'"}\s*]+)"#, "gi").captures_iter(clause) {
                let written = directive.text(1).unwrap_or("").replace('\\', "/");
                let mut name = js_lower(written.rsplit('/').next().unwrap_or(&written));
                if !name.contains('.') {
                    name.push_str(".inc");
                }
                let files = project_files(ctx);
                let Some(inc) = nearest(files.by_name.get(&name).map_or(&[][..], Vec::as_slice), file_path) else {
                    continue;
                };
                let listed = re!(r"\{[^}]*\}|\(\*[\s\S]*?\*\)|\/\/[^\n]*", "g")
                    .replace_all_str(&lines_of(ctx, &inc).join("\n"), " ");
                for part in listed.split(',') {
                    let part = js_trim(part);
                    if re!(r"^[A-Za-z_][\w.]*$").is_match(part) {
                        names.push(part.to_string());
                    }
                }
            }
        }
    }
    let names = Rc::new(names);
    put(&m.uses_includes, file_path.to_string(), Rc::clone(&names));
    names
}

fn own_unit_declaration(from_file: &str, lower: &str, ctx: &Ctx) -> Option<NodeRef> {
    own_unit_files(from_file, ctx)
        .iter()
        .find_map(|file| unit_declaration(file, lower, ctx, file))
}

/// The files whose declarations are a file's unit's own, the file first.
fn own_unit_files(file_path: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.own_files, file_path) {
        return hit;
    }
    let unit = unit_files_of(file_path, ctx);
    let own = if unit.first().map(String::as_str) == Some(file_path) {
        unit
    } else {
        let mut v = vec![file_path.to_string()];
        v.extend(unit.iter().filter(|f| f.as_str() != file_path).cloned());
        Rc::new(v)
    };
    put(&m.own_files, file_path.to_string(), Rc::clone(&own));
    own
}

fn is_inc(path: &str) -> bool {
    re!(r"\.inc$", "i").is_match(path)
}

fn is_pascal_source(path: &str) -> bool {
    re!(r"\.(?:pas|dpr|dpk|lpr|inc)$", "i").is_match(path)
}

/// The files one unit is made of: its own file, then the include files it pulls in.
fn unit_files_of(file_path: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.unit_file_sets, file_path) {
        return hit;
    }
    let mut root = file_path.to_string();
    let mut i = 0;
    while i < 3 && is_inc(&root) {
        match includer_of(&root, ctx) {
            Some(up) if up != file_path => root = up,
            _ => break,
        }
        i += 1;
    }
    let mut files = vec![root];
    let mut i = 0;
    while i < files.len() && files.len() < 32 {
        let incs = includes_of(&files[i].clone(), ctx);
        for inc in incs.iter() {
            if !files.contains(inc) {
                files.push(inc.clone());
            }
        }
        i += 1;
    }
    if !files.iter().any(|f| f == file_path) {
        files.push(file_path.to_string());
    }
    let files = Rc::new(files);
    put(&m.unit_file_sets, file_path.to_string(), Rc::clone(&files));
    files
}

/// The include files a Pascal file pulls in, each the one of that name nearest it.
fn includes_of(file_path: &str, ctx: &Ctx) -> Rc<Vec<String>> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.includes, file_path) {
        return hit;
    }
    let mut includes: Vec<String> = Vec::new();
    if is_pascal_source(file_path) {
        for text in lines_of(ctx, file_path).iter() {
            if !text.contains("{$") || !re!(r"\{\$i(?:nclude)?\s", "i").is_match(text) {
                continue;
            }
            for c in re!(r#"\{\$(?:I|INCLUDE)\s+['"]?([^'"}\s*]+)"#, "gi").captures_iter(text) {
                let raw = c.text(1).unwrap_or("").replace('\\', "/");
                let mut name = js_lower(raw.rsplit('/').next().unwrap_or(""));
                if !name.contains('.') {
                    name.push_str(".inc");
                }
                let pf = project_files(ctx);
                let inc = nearest(
                    pf.by_name.get(&name).map(Vec::as_slice).unwrap_or(&[]),
                    file_path,
                );
                if let Some(inc) = inc {
                    if inc != file_path && !includes.contains(&inc) {
                        includes.push(inc);
                    }
                }
            }
        }
    }
    let includes = Rc::new(includes);
    put(&m.includes, file_path.to_string(), Rc::clone(&includes));
    includes
}

/// The Pascal file that includes an include file: of the forty nearest it, the nearest whose text does.
/// @param inc_file: the include file's path; @param ctx: the resolver's context.
fn includer_of(inc_file: &str, ctx: &Ctx) -> Option<String> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.includers, inc_file) {
        return hit;
    }
    let inc_units: Vec<u16> = inc_file.encode_utf16().collect();
    let shared = |f: &str| -> i64 {
        let fu: Vec<u16> = f.encode_utf16().collect();
        let mut n = 0usize;
        while n < fu.len() && n < inc_units.len() && fu[n] == inc_units[n] {
            n += 1;
        }
        // `f.lastIndexOf('/', n - 1)`: a negative start searches from 0.
        let from = n.saturating_sub(1).min(fu.len().saturating_sub(1));
        let slash = if fu.is_empty() {
            -1
        } else {
            (0..=from)
                .rev()
                .find(|&i| fu[i] == b'/' as u16)
                .map_or(-1, |i| i as i64)
        };
        slash * 1000 + n as i64
    };
    let pf = project_files(ctx);
    let mut candidates: Vec<(String, i64)> = pf
        .pascal
        .iter()
        .filter(|f| f.as_str() != inc_file)
        .map(|f| (f.clone(), shared(f)))
        .collect();
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.1));
    candidates.truncate(40);
    let includer = candidates
        .into_iter()
        .map(|(f, _)| f)
        .find(|f| includes_of(f, ctx).iter().any(|i| i == inc_file));
    put(&m.includers, inc_file.to_string(), includer.clone());
    includer
}

/// The project's files by lowercased name, and its Pascal sources.
fn project_files(ctx: &Ctx) -> Rc<ProjectFiles> {
    let m = memos(ctx);
    if let Some(hit) = m.project_files.borrow().as_ref() {
        return Rc::clone(hit);
    }
    let mut by_name: HashMap<String, Vec<String>> = HashMap::new();
    let mut pascal = Vec::new();
    for file in ctx.get_all_files() {
        let base = js_lower(file.rsplit('/').next().unwrap_or(&file));
        by_name.entry(base).or_default().push(file.clone());
        if is_pascal_source(&file) {
            pascal.push(file);
        }
    }
    let pf = Rc::new(ProjectFiles { by_name, pascal });
    *m.project_files.borrow_mut() = Some(Rc::clone(&pf));
    pf
}

/// The file of the unit a name names, nearest to `from_file` when several units share it.
fn unit_file_named(lower: &str, from_file: &str, ctx: &Ctx) -> Option<String> {
    let m = memos(ctx);
    let key = format!("{from_file}|{lower}");
    if let Some(hit) = get(&m.unit_files, &key) {
        return hit;
    }
    let units = {
        let cached = m.units_by_name.borrow().as_ref().map(Rc::clone);
        match cached {
            Some(u) => u,
            None => {
                let mut units: HashMap<String, Vec<String>> = HashMap::new();
                let mut headed: HashSet<String> = HashSet::new();
                for n in ctx.get_nodes_by_kind(NodeKind::Module).iter() {
                    if n.language != Language::Pascal {
                        continue;
                    }
                    units
                        .entry(js_lower(&n.name))
                        .or_default()
                        .push(n.file_path.clone());
                    headed.insert(n.file_path.clone());
                }
                // A unit's file is named after it: one whose `unit` header the parser lost is
                // the unit its file names.
                for file in ctx.get_all_files() {
                    if headed.contains(&file) || !re!(r"\.pas$", "i").is_match(&file) {
                        continue;
                    }
                    let base = file.rsplit('/').next().unwrap_or(&file);
                    let stem = &base[..base.len() - 4];
                    units.entry(js_lower(stem)).or_default().push(file.clone());
                }
                let u = Rc::new(units);
                *m.units_by_name.borrow_mut() = Some(Rc::clone(&u));
                u
            }
        }
    };
    let file = nearest(
        units.get(lower).map(Vec::as_slice).unwrap_or(&[]),
        from_file,
    );
    put(&m.unit_files, key, file.clone());
    file
}

/// A class (or record or interface) a type name names, seen from `from_file`.
fn class_named(type_name: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    let simple = js_lower(type_name.rsplit('.').next().unwrap_or(type_name));
    let m = memos(ctx);
    let key = format!("{from_file}|{simple}");
    if let Some(hit) = get(&m.class_by_name, &key) {
        return hit;
    }
    let cls = class_through_aliases(&simple, from_file, ctx);
    put(&m.class_by_name, key, cls.clone());
    cls
}

/// The steps an alias walk takes at most: well past any real chain. The walk reads no memo, so
/// where it stops depends on where it started alone (upstream 329dd12).
const MAX_ALIAS_WALK: usize = 1000;

/// The class `simple` names from `from_file`, through its type aliases: a depth-first walk, since a
/// name can be an alias several times over (once in each branch of an `{$IFDEF}`), and the first
/// of them that leads to a class is the answer. `seen` ends a cycle. An explicit stack rather than
/// recursion, so a chain thousands of aliases long cannot run the stack out.
fn class_through_aliases(simple: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::from([format!("{from_file}|{simple}")]);
    let mut stack: Vec<std::vec::IntoIter<(String, String)>> = Vec::new();
    match class_or_aliases(simple, from_file, ctx) {
        Ok(cls) => return Some(cls),
        Err(targets) => stack.push(targets.into_iter()),
    }
    while let Some(top) = stack.last_mut() {
        let Some((target, file)) = top.next() else {
            stack.pop();
            continue;
        };
        let key = format!("{file}|{target}");
        if seen.contains(&key) {
            continue;
        }
        if seen.len() >= MAX_ALIAS_WALK {
            return None;
        }
        seen.insert(key);
        match class_or_aliases(&target, &file, ctx) {
            Ok(cls) => return Some(cls),
            Err(targets) => stack.push(targets.into_iter()),
        }
    }
    None
}

/// The class `simple` names from `from_file`, or else the (lower-cased simple name, file) each of
/// its type aliases names, in declaration order.
fn class_or_aliases(simple: &str, from_file: &str, ctx: &Ctx) -> Result<NodeRef, Vec<(String, String)>> {
    let simple = simple.to_owned();
    let named = pascal_named(&simple, ctx);
    let visible = |want: fn(NodeKind) -> bool| -> Vec<NodeRef> {
        let candidates: Vec<NodeRef> = named.iter().filter(|n| want(n.kind)).cloned().collect();
        for file in own_unit_files(from_file, ctx).iter() {
            let own: Vec<NodeRef> = candidates
                .iter()
                .filter(|n| &n.file_path == file)
                .cloned()
                .collect();
            if !own.is_empty() {
                return own;
            }
        }
        let used = used_unit_files(from_file, ctx);
        for file in used.iter().rev() {
            let there: Vec<NodeRef> = candidates
                .iter()
                .filter(|n| &n.file_path == file)
                .cloned()
                .collect();
            if !there.is_empty() {
                return there;
            }
        }
        if !candidates.is_empty()
            && candidates
                .iter()
                .all(|n| n.file_path == candidates[0].file_path)
        {
            candidates
        } else {
            Vec::new()
        }
    };
    if let Some(cls) = declaration_of(&visible(is_class_kind)) {
        return Ok(cls);
    }
    // A type alias names the class it stands for: `TVTAncestor = TVTAncestorVcl;`.
    let mut targets = Vec::new();
    for alias in visible(|k| k == NodeKind::TypeAlias) {
        let lines = lines_of(ctx, &alias.file_path);
        let raw = (alias.start_line as usize)
            .checked_sub(1)
            .and_then(|i| lines.get(i))
            .map(String::as_str)
            .unwrap_or("");
        let line = re!(r"//.*$|\{[^}]*\}", "g").replace_all_str(raw, "");
        // A pointer and a class reference reach the class they name
        // (`PVirtualNode = ^TVirtualNode`, `TSynLogClass = class of TSynLog`).
        let target = re!(r"=\s*(?:\^|class\s+of\b)?\s*([A-Za-z_][\w.]*)\s*;", "i")
            .captures(&line)
            .and_then(|c| c.text(1).map(str::to_string));
        if let Some(target) = target {
            targets.push((js_lower(target.rsplit('.').next().unwrap_or(&target)), alias.file_path.clone()));
        }
    }
    Err(targets)
}

/// The file whose path shares the longest directory prefix with `from`.
fn nearest(files: &[String], from: &str) -> Option<String> {
    if files.len() <= 1 {
        return files.first().cloned();
    }
    let dirs: Vec<&str> = from.split('/').collect();
    let mut best: Option<&String> = None;
    let mut best_score: i64 = -1;
    for f in files {
        let parts: Vec<&str> = f.split('/').collect();
        let mut score = 0usize;
        while score < parts.len() && score < dirs.len() && parts[score] == dirs[score] {
            score += 1;
        }
        if score as i64 > best_score {
            best = Some(f);
            best_score = score as i64;
        }
    }
    best.cloned()
}

// ---------------------------------------------------------------------------
// Declared types
// ---------------------------------------------------------------------------

/// The class a member's value has: a field's or variable's declared type, a property's, a
/// function's result.
fn type_of_member(member: &NodeRef, ctx: &Ctx) -> Option<NodeRef> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.member_types, &member.id) {
        return hit;
    }
    let type_name: Option<String> = if is_routine(member) {
        member.return_type.clone().or_else(|| {
            re!(r":\s*([A-Za-z_][\w.]*)\s*;?\s*$")
                .captures(member.signature.as_deref().unwrap_or(""))
                .and_then(|c| c.text(1).map(str::to_string))
        })
    } else {
        let text = declared_type_text(member, ctx);
        re!(r"^([A-Za-z_][\w.]*)")
            .captures(&text)
            .and_then(|c| c.text(1).map(str::to_string))
    };
    let ty = type_name
        .as_deref()
        .and_then(|t| class_named(t, &member.file_path, ctx));
    put(&m.member_types, member.id.clone(), ty.clone());
    ty
}

/// The text of the type a field, variable, constant or property declares, from its declaration on.
fn declared_type_text(node: &NodeRef, ctx: &Ctx) -> String {
    let lines = lines_of(ctx, &node.file_path);
    let name = escape_regex(&node.name);
    let property = node.kind == NodeKind::Property;
    let re = if property {
        Re::cached(
            &format!(r"\bproperty\s+{name}\s*(?:\[[^\]]*\])?\s*:\s*(.*)$"),
            "i",
        )
    } else {
        Re::cached(
            &format!(r"\b{name}\b(?:\s*,\s*[A-Za-z_]\w*)*\s*,?\s*:(?!=)\s*(.*)$"),
            "i",
        )
    };
    let mut text = String::new();
    let start = node.start_line as usize;
    let mut i = start.wrapping_sub(1);
    while i < start + 5 && i < lines.len() {
        text.push(' ');
        text.push_str(&strip_comments(&lines[i]));
        if let Some(c) = re.captures(&text) {
            return js_trim(c.text(1).unwrap_or("")).to_string();
        }
        // A list goes on only after a comma.
        if property || !re!(r",\s*$").is_match(&text) {
            break;
        }
        i += 1;
    }
    String::new()
}

/// Whether data holds a routine, by its declared type.
fn is_procedural_data(node: &NodeRef, ctx: &Ctx) -> bool {
    let m = memos(ctx);
    if let Some(hit) = get(&m.procedural, &node.id) {
        return hit;
    }
    let procedural = is_procedural_type_text(&declared_type_text(node, ctx), ctx, 0);
    put(&m.procedural, node.id.clone(), procedural);
    procedural
}

/// Whether a written type is a routine's: written out, or named, with the name's declaration
/// saying so, through an alias to another such name; a name the project doesn't declare when the
/// RTL's names say so. Unknown names and System value types are not.
fn is_procedural_type_text(text: &str, ctx: &Ctx, depth: u32) -> bool {
    routine_type_verdict(text, ctx, depth) == Some(true)
}

/// Whether a written type is a routine's. `Some(false)` for a System value type
/// or a project type that is not a routine type. None when nothing says
/// (`TStringList` the project does not declare, `array of TFoo`).
fn routine_type_verdict(text: &str, ctx: &Ctx, depth: u32) -> Option<bool> {
    if re!(r"^(?:reference\s+to\s+)?(?:procedure|function)\b", "i").is_match(text) {
        return Some(true);
    }
    let type_name = re!(r"^(?:type\s+)?([A-Za-z_][\w.]*)", "i")
        .captures(text)
        .and_then(|c| {
            c.text(1)
                .map(|t| js_lower(t.rsplit('.').next().unwrap_or(t)))
        })?;
    if depth > 3 {
        return None;
    }
    let types = types_named(&type_name, ctx);
    if types.is_empty() {
        if is_rtl_procedural_type(&type_name)
            || re!(r"^t\w*(?:event|proc|method|callback)$").is_match(&type_name)
        {
            return Some(true);
        }
        return if is_system_value_type(&type_name) {
            Some(false)
        } else {
            None
        };
    }
    Some(types.iter().any(|t| {
        t.kind == NodeKind::TypeAlias
            && is_procedural_type_text(&aliased_type_text(t, ctx), ctx, depth + 1)
    }))
}

/// The project's Pascal types a name names, generic ones by the name before their parameters.
fn types_named(lower: &str, ctx: &Ctx) -> Vec<NodeRef> {
    let m = memos(ctx);
    let generic = {
        let cached = m.generic_types.borrow().as_ref().map(Rc::clone);
        match cached {
            Some(g) => g,
            None => {
                let mut generic: HashMap<String, Vec<NodeRef>> = HashMap::new();
                let kinds = [
                    NodeKind::TypeAlias,
                    NodeKind::Class,
                    NodeKind::Struct,
                    NodeKind::Interface,
                ];
                let mut seen: HashSet<String> = HashSet::new();
                for name in ctx.get_node_names_of_kinds(Language::Pascal, &kinds) {
                    if !name.contains('<') || !seen.insert(name.clone()) {
                        continue;
                    }
                    for n in ctx.get_nodes_by_name(&name).iter() {
                        let Some(open) = n.name.find('<') else {
                            continue;
                        };
                        if n.language != Language::Pascal
                            || open == 0
                            || !(n.kind == NodeKind::TypeAlias || is_class_kind(n.kind))
                        {
                            continue;
                        }
                        let base = js_lower(js_trim(&n.name[..open]));
                        generic.entry(base).or_default().push(Rc::clone(n));
                    }
                }
                let g = Rc::new(generic);
                *m.generic_types.borrow_mut() = Some(Rc::clone(&g));
                g
            }
        }
    };
    let mut out: Vec<NodeRef> = pascal_named(lower, ctx)
        .iter()
        .filter(|t| t.kind == NodeKind::TypeAlias || is_class_kind(t.kind))
        .cloned()
        .collect();
    if let Some(more) = generic.get(lower) {
        out.extend(more.iter().cloned());
    }
    out
}

/// What a type declaration says after its `=`, which may start on the next line.
fn aliased_type_text(alias: &NodeRef, ctx: &Ctx) -> String {
    let lines = lines_of(ctx, &alias.file_path);
    let mut text = String::new();
    let start = alias.start_line as usize;
    let mut i = start.wrapping_sub(1);
    while i < start + 2 && i < lines.len() {
        text.push(' ');
        text.push_str(&strip_comments(&lines[i]));
        if let Some(eq) = text.find('=') {
            let after = js_trim(&text[eq + 1..]);
            if !after.is_empty() {
                return after.to_string();
            }
        }
        i += 1;
    }
    String::new()
}

/// Whether a routine has a parameter without a default value, which a call must pass.
fn needs_arguments(routine: &NodeRef) -> bool {
    let Some(signature) = routine.signature.as_deref().map(js_trim) else {
        return false;
    };
    if !signature.starts_with('(') {
        return false;
    }
    let mut depth = 0i32;
    let mut end = signature.len();
    for (i, ch) in signature.char_indices() {
        if ch == '(' {
            depth += 1;
        } else if ch == ')' {
            depth -= 1;
            if depth == 0 {
                end = i;
                break;
            }
        }
    }
    signature[1..end]
        .split(';')
        .any(|param| !js_trim(param).is_empty() && !param.contains('='))
}

/// Whether a routine gives a value — a function or a constructor — rather than a procedure.
fn yields_value(routine: &NodeRef, ctx: &Ctx) -> bool {
    if routine
        .return_type
        .as_deref()
        .is_some_and(|t| !t.is_empty())
    {
        return true;
    }
    matches!(
        routine_keyword(routine, ctx).as_deref(),
        Some("function" | "constructor")
    )
}

/// The keyword that declares a routine, lowercased, or None.
fn routine_keyword(routine: &NodeRef, ctx: &Ctx) -> Option<String> {
    let m = memos(ctx);
    if let Some(hit) = get(&m.keywords, &routine.id) {
        return hit;
    }
    let lines = lines_of(ctx, &routine.file_path);
    let line = (routine.start_line as usize)
        .checked_sub(1)
        .and_then(|i| lines.get(i))
        .map(String::as_str)
        .unwrap_or("");
    let keyword = re!(
        r"\b(function|procedure|constructor|destructor|operator)\s",
        "i"
    )
    .captures(line)
    .and_then(|c| c.text(1).map(js_lower));
    put(&m.keywords, routine.id.clone(), keyword.clone());
    keyword
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_types::Node;

    fn routine(signature: Option<&str>) -> NodeRef {
        let mut n = Node::new(
            "id",
            NodeKind::Function,
            "F",
            "F",
            "a.pas",
            Language::Pascal,
            1,
            1,
            0,
            0,
            0,
        );
        n.signature = signature.map(str::to_string);
        Rc::new(n)
    }

    #[test]
    fn declares_at_passes_over_a_routine_header_as_the_lookbehind_did() {
        let declares = Re::cached(r"(?<![.\w])log(?:\s*,\s*&?[A-Za-z_]\w*)*\s*:(?!=)", "i");
        // A parameter or a local declares the name.
        assert!(declares_at(&declares, "procedure Show(Log: TProc<string>);"));
        assert!(declares_at(&declares, "  A, Log: Integer;"));
        // A routine's header does not, qualified or generic.
        assert!(!declares_at(&declares, "function Log: Integer;"));
        assert!(!declares_at(&declares, "function TFoo.Log: Integer;"));
        assert!(!declares_at(&declares, "class function TList<T>.Log: Integer;"));
        // A later start on the line is still tried, as `RegExp.test` tries every start.
        assert!(declares_at(&declares, "function Log: Integer; var Log: Integer;"));
        // An assignment is no declaration.
        assert!(!declares_at(&declares, "Log := nil;"));
    }

    #[test]
    fn needs_arguments_reads_defaults_and_empty_lists() {
        assert!(!needs_arguments(&routine(None)));
        assert!(!needs_arguments(&routine(Some(": Integer"))));
        assert!(!needs_arguments(&routine(Some("()"))));
        assert!(!needs_arguments(&routine(Some(
            "(const A: string = 'x'; B: Integer = 1)"
        ))));
        assert!(needs_arguments(&routine(Some(
            "(A: Integer; B: Integer = 1)"
        ))));
        assert!(needs_arguments(&routine(Some("  (Sender: TObject)"))));
    }

    #[test]
    fn parenless_names_and_condition_depths() {
        let c = parenless().captures("{call@TConsumer}.Before").unwrap();
        assert_eq!(
            (c.text(1), c.text(2), c.text(3), c.text(4)),
            (Some("call"), None, Some("TConsumer"), Some("Before"))
        );
        let c = parenless().captures("{read}.:TProvider.Value").unwrap();
        assert_eq!(
            (c.text(1), c.text(2), c.text(3), c.text(4)),
            (Some("read"), None, None, Some(":TProvider.Value"))
        );
        let c = parenless()
            .captures("{read=Callback}.FProvider.Value")
            .unwrap();
        assert_eq!(
            (c.text(1), c.text(2), c.text(3), c.text(4)),
            (
                Some("read"),
                Some("Callback"),
                None,
                Some("FProvider.Value")
            )
        );
        assert!(parenless().captures("{x}.Name").is_none());
        assert_eq!(condition_depth_after("{$IFDEF A}{$IFNDEF B}", 0), 2);
        assert_eq!(condition_depth_after("{$ENDIF}{$endif}{$IFEND}", 1), 0);
        assert_eq!(
            nearest(&["a/x/u.pas".into(), "b/u.pas".into()], "b/c.pas").as_deref(),
            Some("b/u.pas")
        );
        assert_eq!(strip_comments_and_strings("A := 'x'; // c"), "A :=  ;  ");
    }
}
