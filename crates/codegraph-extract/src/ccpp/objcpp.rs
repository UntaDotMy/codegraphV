//! Objective-C++: the parts of a `.mm` file that are C++ — a port of upstream's
//! `src/extraction/languages/objcpp.ts` (#3505).
//!
//! A `.mm` file is read with the Objective-C grammar, which is C and Objective-C
//! and has no C++ in it. A C++ definition there is whatever error recovery makes
//! of it: `int Counter::increment() { … }` a function named `increment` with no
//! owner, a `namespace` or a `template` a function named after its keyword, and a
//! brace initializer in a body (`Block<int, 2> b{1, 2};`) a block that takes the
//! function's own `}`, so that every definition after it is read as nested in
//! that function.
//!
//! The C++ grammar reads those, and can't read an `@implementation`, a method or
//! a message send. So the file is split by its text into the declarations and
//! definitions written outside every `@interface` / `@implementation` /
//! `@protocol` block: a function, a class, a namespace, a variable, each up to
//! its `;` or to the `}` of its body. One written in C++ goes to the C++ grammar;
//! everything else stays with the Objective-C grammar, as before. Each grammar is
//! given the file with the other's parts blanked ([`ObjcppParts::cpp`],
//! [`without_objcpp_items`]), so offsets, lines and columns are the file's own,
//! and neither can run one part's mistake into the next.
//!
//! A C++ item is one that shows it: a `::`, a C++ keyword where the keyword can
//! stand (`[Foo new]`, `[self class]` and `x.class` are not), a brace
//! initializer, a lambda. A function of plain C and message sends shows none and
//! stays where it was. The `{` and the `}` of a namespace are items of their own,
//! and so is each declaration between them, all of them C++.
//!
//! In a C++ item, what only Objective-C has is rewritten for the C++ grammar, in
//! place and to the same length: a message send, a literal (`@[…]`, `@{…}`) and
//! `@selector(…)` become `(0 …)`, a block becomes a lambda, `@"…"` loses its `@`,
//! `@autoreleasepool {` its keyword. What the message sends call is read by the
//! Objective-C grammar from those expressions alone ([`ObjcppParts::sends`]) and
//! kept by where it is.
//!
//! The scan follows the braces as brace_scopes.rs does: comments, string and
//! character literals and preprocessor lines are skipped, and each branch of an
//! `#if` is read from the brackets open at the `#if`. Anything it can't place
//! stays with the Objective-C grammar: an item with an `#else` or an `#endif` of
//! a group it doesn't hold, one whose brackets don't pair, a file where a block
//! keyword turns up inside a body.
//!
//! Offsets count UTF-16 units, as upstream's and the walkers' columns do: the
//! scan reads [`Utf16Bytes`], one byte per unit.

use super::brace_scopes::{
    at as ch, find_bytes, is_blank, is_raw_prefix, is_word_char, is_word_start, line_comment_end_bytes as line_comment_end,
    quoted_end, skip_blank_bytes as skip_blank, word_end,
};
use regex::bytes::Regex;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::OnceLock;

/// The file as one byte per UTF-16 unit: an ASCII unit as itself, any other as
/// `0x80`, which the scan reads as a word character as upstream reads `c >= 128`.
/// (preparse's shadow writes `0x1F`, which no helper here takes for one.)
pub(crate) struct Utf16Bytes {
    pub bytes: Vec<u8>,
    /// The file's UTF-16 units; empty for an ASCII file, whose bytes are its units.
    units: Vec<u16>,
}

impl Utf16Bytes {
    pub fn of(source: &str) -> Self {
        if source.is_ascii() {
            return Self { bytes: source.as_bytes().to_vec(), units: Vec::new() };
        }
        let units: Vec<u16> = source.encode_utf16().collect();
        let bytes = units.iter().map(|&u| if u < 0x80 { u as u8 } else { 0x80 }).collect();
        Self { bytes, units }
    }

    /// `out`, a text of the file's length the split wrote, with the file's own
    /// characters back wherever it kept them (it writes only ASCII).
    pub fn restore(&self, out: &[u8]) -> String {
        if self.units.is_empty() {
            return String::from_utf8_lossy(out).into_owned();
        }
        let rebuilt: Vec<u16> =
            out.iter().zip(&self.bytes).zip(&self.units).map(|((&o, &b), &u)| if o == b { u } else { u16::from(o) }).collect();
        String::from_utf16_lossy(&rebuilt)
    }

    fn starts_with_bom(&self) -> bool {
        self.units.first() == Some(&0xfeff)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObjcppItem {
    /// Where the item's text starts, its leading comments included, and where it ends.
    pub start: usize,
    pub end: usize,
    /// Past the `}` of the function body the item ends with; None when it ends another way.
    pub body_end: Option<usize>,
    /// The item names nothing of its own: the `{` or the `}` of a namespace, a
    /// `using` declaration, a class's forward declaration. The C++ grammar is not
    /// expected to find a symbol in it.
    pub bare: bool,
}

pub(crate) struct ObjcppParts {
    /// For the C++ grammar: the C++ items, Objective-C expressions rewritten, and everything else blanked.
    pub cpp: Vec<u8>,
    /// The Objective-C expressions of the C++ items, each as written and ended
    /// with a `;`, and everything else blanked: what the Objective-C grammar reads
    /// their message sends from. None when there are none.
    pub sends: Option<Vec<u8>>,
    /// The C++ items, in order.
    pub items: Vec<ObjcppItem>,
    /// The Objective-C expressions rewritten whole in `cpp`, outermost only, in order: `[start, end)`.
    pub spans: Vec<(usize, usize)>,
}

/// What the last token at a bracket level was, when it ended a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    None,
    Word,
    Literal,
    Paren,
    Bracket,
    Brace,
}

/// What a `{` opened outside every other bracket holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Body {
    None,
    /// A function's body: the item ends at its `}`.
    Function,
    /// A namespace's or a linkage block's: the item ends at its `}`.
    Wrapper,
    /// A class's members, an initializer: the item runs on to its `;`.
    Data,
}

struct Frame {
    ch: u8,
    at: usize,
    /// An Objective-C expression (`@[`, `@{`, `@selector(`) runs from here to this bracket's close.
    span_start: Option<usize>,
    /// The last token at this level ended a value, and which kind.
    last: Value,
    /// `[`: two values in a row, so a message send.
    send: bool,
    /// `[`: a parenthesis and then a word, a send only where no value comes before the `[` (`a[(int)i]`).
    weak_send: bool,
    /// `[`: a value came right before it.
    subscript: bool,
    /// `(`: of a `for`.
    for_paren: bool,
    body: Body,
}

/// Frames are shared, as upstream's objects are: a stack copied at an `#if` holds
/// the same frames, and what the first branch records in them is seen after it.
type FrameRef = Rc<RefCell<Frame>>;

fn frame(ch: u8, at: usize) -> FrameRef {
    Rc::new(RefCell::new(Frame {
        ch,
        at,
        span_start: None,
        last: Value::None,
        send: false,
        weak_send: false,
        subscript: false,
        for_paren: false,
        body: Body::None,
    }))
}

/// Who an open `#if` group belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupItem {
    /// Inside an `@interface` / `@implementation` / `@protocol` block.
    AtBlock,
    /// Between items.
    Outside,
    /// The item of this index holds the `#if`.
    Item(usize),
}

/// An open `#if` group: the brackets open at the `#if`, those open after its first branch, and who holds it.
struct Group {
    at_if: Vec<FrameRef>,
    after_first: Option<Vec<FrameRef>>,
    item: GroupItem,
}

/// Words that are no value: no `[` after them is a subscript, no word after them a selector.
fn not_a_value(w: &[u8]) -> bool {
    matches!(
        w,
        b"return" | b"sizeof" | b"alignof" | b"case" | b"else" | b"do" | b"typedef" | b"static" | b"const" | b"unsigned"
            | b"signed" | b"struct" | b"union" | b"enum" | b"class" | b"new" | b"delete" | b"throw" | b"goto" | b"in"
            | b"typename" | b"extern" | b"inline" | b"volatile" | b"register" | b"co_return" | b"co_await" | b"co_yield"
    )
}

/// C++ keywords no Objective-C or C code spells as a name.
fn cpp_only_word(w: &[u8]) -> bool {
    matches!(
        w,
        b"nullptr" | b"constexpr" | b"consteval" | b"constinit" | b"noexcept" | b"decltype" | b"static_cast"
            | b"dynamic_cast" | b"reinterpret_cast" | b"const_cast" | b"static_assert" | b"alignas" | b"thread_local"
            | b"typename" | b"co_await" | b"co_return" | b"co_yield" | b"this"
    )
}

/// Words before a `{` that open a statement's block, not a brace initializer.
fn block_word(w: &[u8]) -> bool {
    matches!(
        w,
        b"else" | b"do" | b"try" | b"__try" | b"__finally" | b"finally" | b"autoreleasepool" | b"const" | b"noexcept"
            | b"override" | b"final" | b"mutable"
    )
}

/// Ownership and nullability qualifiers the C++ grammar has no place for; blanked in a C++ item.
fn objc_qualifier(w: &[u8]) -> bool {
    matches!(
        w,
        b"__bridge" | b"__bridge_transfer" | b"__bridge_retained" | b"__weak" | b"__strong" | b"__block"
            | b"__unsafe_unretained" | b"__autoreleasing" | b"__kindof" | b"_Nullable" | b"_Nonnull"
            | b"_Null_unspecified" | b"__nullable" | b"__nonnull" | b"__null_unspecified"
    )
}

fn at_block(w: &[u8]) -> bool {
    matches!(w, b"interface" | b"implementation" | b"protocol")
}
/// `@word(…)` expressions, rewritten whole.
fn at_call(w: &[u8]) -> bool {
    matches!(w, b"selector" | b"encode" | b"protocol" | b"available")
}
fn typeof_word(w: &[u8]) -> bool {
    matches!(w, b"typeof" | b"__typeof" | b"__typeof__")
}
fn conditional_open(w: &[u8]) -> bool {
    matches!(w, b"if" | b"ifdef" | b"ifndef")
}
fn conditional_next(w: &[u8]) -> bool {
    matches!(w, b"else" | b"elif" | b"elifdef" | b"elifndef")
}
/// `^[A-Z][A-Z0-9_]+$`: a macro's name.
fn is_macro_name(w: &[u8]) -> bool {
    w.len() >= 2 && w[0].is_ascii_uppercase() && w[1..].iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// A file with no `::`, no brace after a name and no C++ keyword has nothing to hand over.
fn may_hold_cpp() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?-u)::|[\w>]\{|\b(?:namespace|template|class|nullptr|constexpr|noexcept|decltype|operator|virtual|explicit|auto|using|new|delete|try|catch|throw|this|\w+_cast)\b").unwrap()
    })
}

/// What follows `operator` in a declaration: its symbol, `()`, `[]`, a literal suffix or a type, then `(`.
fn operator_name() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?-u)^\s*(?:(?:[\-+*/%^\&|\~!<>=,]|->)+|\(\s*\)|\[\s*\]|""\s*\w+|[\w:\s*\&<>]+?)\s*\("#).unwrap())
}

/// `text` blanked: every unit but a line break a space.
fn push_spaces(out: &mut Vec<u8>, text: &[u8]) {
    out.extend(text.iter().map(|&b| if b == b'\n' || b == b'\r' { b } else { b' ' }));
}
fn spaces(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    push_spaces(&mut out, text);
    out
}

/// `(0 … )` of the length of `text`, a bracketed expression, its line breaks kept.
fn push_placeholder(out: &mut Vec<u8>, text: &[u8]) {
    out.push(b'(');
    let mut placed = false;
    for &b in &text[1..text.len() - 1] {
        if b == b'\n' || b == b'\r' {
            out.push(b);
        } else if placed {
            out.push(b' ');
        } else {
            out.push(b'0');
            placed = true;
        }
    }
    out.push(b')');
}

/// The unit `back` before `end`, or 0 before the file's start (JS reads NaN there).
fn back(s: &[u8], end: usize, back: usize) -> u8 {
    end.checked_sub(back).map_or(0, |i| ch(s, i))
}

/// The end of the preprocessor line that starts at `i`, through `\` continuations and comments.
fn directive_end(s: &[u8], i: usize) -> usize {
    let n = s.len();
    let mut j = i + 1;
    while j < n {
        let d = s[j];
        if d == b'\n' {
            let mut k = j - 1;
            if s[k] == b'\r' && k > 0 {
                k -= 1;
            }
            if s[k] != b'\\' {
                break;
            }
            j += 1;
        } else if d == b'/' && ch(s, j + 1) == b'/' {
            j = line_comment_end(s, j + 2);
        } else if d == b'/' && ch(s, j + 1) == b'*' {
            j = find_bytes(s, j + 2, b"*/").map_or(n, |e| e + 2);
        } else if d == b'"' {
            j = quoted_end(s, j);
        } else {
            j += 1;
        }
    }
    j
}

/// The name of the directive whose `#` is at `i` (`if`, `import`, `endif`).
fn directive_name(s: &[u8], i: usize) -> &[u8] {
    let mut j = i + 1;
    while j < s.len() && is_blank(s[j]) {
        j += 1;
    }
    word_end(s, j).map_or(&[][..], |end| &s[j..end])
}

/// Past the bracket group opening at `i`, strings and comments inside skipped; None when it doesn't close.
fn group_end(s: &[u8], i: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut j = i;
    while j < s.len() {
        let c = s[j];
        if c == b'"' || c == b'\'' {
            j = quoted_end(s, j) - 1;
        } else if c == b'/' && ch(s, j + 1) == b'/' {
            j = line_comment_end(s, j + 2) - 1;
        } else if c == b'/' && ch(s, j + 1) == b'*' {
            j = find_bytes(s, j + 2, b"*/")? + 1;
        } else if c == open {
            depth += 1;
        } else if c == close {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(j + 1);
            }
        } else if c == b';' || c == b'{' {
            return None;
        }
        j += 1;
    }
    None
}

/// One item's scan state (upstream's locals of `scanItem`).
struct Item {
    index: usize,
    start: usize,
    edits_at: usize,
    spans_at: usize,
    stack: Vec<FrameRef>,
    root: FrameRef,
    tokens: usize,
    only_words: bool,
    cpp: bool,
    eligible: bool,
    saw_paren: bool,
    saw_assign: bool,
    aggregate: bool,
    paren_after_aggregate: bool,
    namespace_head: bool,
    using_head: bool,
    bare: bool,
    words_after_aggregate: i64,
    saw_brace: bool,
    after_operator: bool,
    pending_for: bool,
    body_end: Option<usize>,
    // The last two tokens: 0 none, 1 word, 2 literal, 3 anything else.
    prev_kind: u8,
    prev_start: usize,
    prev_end: usize,
    prev2_kind: u8,
    prev2_start: usize,
    prev2_end: usize,
    last_end: usize,
}

impl Item {
    fn top(&self) -> FrameRef {
        self.stack.last().unwrap_or(&self.root).clone()
    }
    fn token(&mut self, kind: u8, s: usize, e: usize) {
        self.prev2_kind = self.prev_kind;
        self.prev2_start = self.prev_start;
        self.prev2_end = self.prev_end;
        self.prev_kind = kind;
        self.prev_start = s;
        self.prev_end = e;
        self.tokens += 1;
        if kind != 1 {
            self.only_words = false;
        }
        self.last_end = e;
    }
    fn value(&mut self, kind: Value) {
        let f = self.top();
        let mut f = f.borrow_mut();
        if kind == Value::Word && f.ch == b'[' && f.last != Value::None {
            if f.last == Value::Paren {
                f.weak_send = true;
            } else {
                f.send = true;
            }
        }
        f.last = kind;
    }
    fn set_last(&self, last: Value) {
        self.top().borrow_mut().last = last;
    }
    fn prev_word<'s>(&self, s: &'s [u8]) -> &'s [u8] {
        if self.prev_kind == 1 {
            &s[self.prev_start..self.prev_end]
        } else {
            b""
        }
    }
    fn prev_char(&self, s: &[u8]) -> u8 {
        if self.prev_kind == 0 {
            0
        } else {
            back(s, self.prev_end, 1)
        }
    }
}

struct Split<'a> {
    s: &'a [u8],
    exclude: Option<&'a HashSet<usize>>,
    items: Vec<ObjcppItem>,
    edits: Vec<(usize, Vec<u8>)>,
    spans: Vec<(usize, usize)>,
    groups: Vec<Group>,
    /// The namespaces and linkage blocks open around the next item: whether each
    /// one's own braces went to the C++ grammar. What a namespace holds is C++.
    wrappers: Vec<bool>,
    item_count: usize,
    /// The C++ items that can name something.
    named: usize,
    failed: bool,
}

impl<'a> Split<'a> {
    /// The Objective-C block from the `@` at `at` through its `@end`; `#if` groups inside are counted.
    fn at_block_end(&mut self, at: usize) -> usize {
        let s = self.s;
        let n = s.len();
        let mut line_start = false;
        let mut j = at + 1;
        while j < n {
            let c = s[j];
            if c == b'\n' {
                line_start = true;
                j += 1;
            } else if is_blank(c) {
                j += 1;
            } else if c == b'/' && ch(s, j + 1) == b'/' {
                j = line_comment_end(s, j + 2);
            } else if c == b'/' && ch(s, j + 1) == b'*' {
                j = find_bytes(s, j + 2, b"*/").map_or(n, |e| e + 2);
            } else if c == b'#' && line_start {
                let name = directive_name(s, j);
                if conditional_open(name) {
                    self.groups.push(Group { at_if: Vec::new(), after_first: None, item: GroupItem::AtBlock });
                } else if name == b"endif" {
                    self.groups.pop();
                }
                j = directive_end(s, j);
            } else {
                line_start = false;
                if c == b'"' || c == b'\'' {
                    j = quoted_end(s, j);
                } else if c == b'@' && s[j + 1..].starts_with(b"end") && !is_word_char(ch(s, j + 4)) {
                    return j + 4;
                } else {
                    j += 1;
                }
            }
        }
        n
    }

    fn finish(&mut self, it: &mut Item, end: usize) -> usize {
        if !it.stack.is_empty() {
            it.eligible = false;
        }
        if self.groups.iter().any(|g| g.item == GroupItem::Item(it.index)) {
            it.eligible = false;
        }
        if it.cpp && it.eligible && it.tokens > 0 {
            // `using namespace std;`, `using std::string;`, `class Foo;`.
            if !it.saw_brace && !it.saw_paren && !it.saw_assign && (it.using_head || it.words_after_aggregate == 1) {
                it.bare = true;
            }
            self.items.push(ObjcppItem { start: it.start, end, body_end: it.body_end, bare: it.bare });
            if !it.bare {
                self.named += 1;
            }
        } else {
            self.edits.truncate(it.edits_at);
            self.spans.truncate(it.spans_at);
        }
        end
    }

    /// Read one item from `start`, its first comment or token; `line_start` says
    /// nothing but blanks comes before it on its line. Returns its end. A C++ one
    /// is added to `items`, with its edits and spans.
    fn scan_item(&mut self, start: usize, mut line_start: bool) -> usize {
        let s = self.s;
        let n = s.len();
        let mut it = Item {
            index: self.item_count,
            start,
            edits_at: self.edits.len(),
            spans_at: self.spans.len(),
            stack: Vec::new(),
            root: frame(0, start),
            tokens: 0,
            only_words: true,
            cpp: self.wrappers.contains(&true),
            eligible: !self.exclude.is_some_and(|e| e.contains(&start)),
            saw_paren: false,
            saw_assign: false,
            aggregate: false,
            paren_after_aggregate: false,
            namespace_head: false,
            using_head: false,
            bare: false,
            words_after_aggregate: -1,
            saw_brace: false,
            after_operator: false,
            pending_for: false,
            body_end: None,
            prev_kind: 0,
            prev_start: 0,
            prev_end: 0,
            prev2_kind: 0,
            prev2_start: 0,
            prev2_end: 0,
            last_end: start,
        };
        self.item_count += 1;

        let mut j = start;
        while j < n {
            let c = s[j];
            if c == b'\n' {
                line_start = true;
                j += 1;
                continue;
            }
            if is_blank(c) {
                j += 1;
                continue;
            }
            if c == b'/' && ch(s, j + 1) == b'/' {
                j = line_comment_end(s, j + 2);
                continue;
            }
            if c == b'/' && ch(s, j + 1) == b'*' {
                j = find_bytes(s, j + 2, b"*/").map_or(n, |e| e + 2);
                continue;
            }
            if c == b'#' && line_start {
                // A macro alone on its lines (`NS_ASSUME_NONNULL_BEGIN`) is an item of
                // its own: the directive under it is not part of a declaration.
                if it.tokens > 0 && it.stack.is_empty() && it.only_words {
                    let end = it.last_end;
                    return self.finish(&mut it, end);
                }
                let name = directive_name(s, j);
                let end = directive_end(s, j);
                let in_item = it.tokens > 0;
                if conditional_open(name) {
                    let item = if in_item { GroupItem::Item(it.index) } else { GroupItem::Outside };
                    self.groups.push(Group { at_if: it.stack.clone(), after_first: None, item });
                } else if conditional_next(name) && !self.groups.is_empty() {
                    let group = self.groups.last_mut().expect("a group is open");
                    if in_item && group.item != GroupItem::Item(it.index) {
                        it.eligible = false;
                    }
                    if group.item != GroupItem::AtBlock {
                        let first = std::mem::replace(&mut it.stack, group.at_if.clone());
                        if group.after_first.is_none() {
                            group.after_first = Some(first);
                        }
                    }
                } else if name == b"endif" && !self.groups.is_empty() {
                    let group = self.groups.pop().expect("a group is open");
                    if in_item && group.item != GroupItem::Item(it.index) {
                        it.eligible = false;
                    }
                    if group.item != GroupItem::AtBlock {
                        if let Some(after_first) = group.after_first {
                            it.stack = after_first;
                        }
                    }
                } else if conditional_next(name) || name == b"endif" {
                    it.eligible = false;
                } else if name == b"import" && in_item {
                    // `#import "x.h"` is an include the C++ grammar doesn't know by that name.
                    if let Some(word) = find_bytes(s, j, b"import") {
                        if is_blank(ch(s, word + 6)) {
                            self.edits.push((word, b"include".to_vec()));
                        }
                    }
                }
                if !in_item {
                    it.cpp = false;
                    return self.finish(&mut it, end);
                }
                j = end;
                continue;
            }
            line_start = false;

            if c == b'"' {
                // A raw string (`R"x(…)x"`) holds any bracket; its prefix ends at the quote.
                if it.prev_kind == 1 && it.prev_end == j && j - it.prev_start <= 3 && is_raw_prefix(&s[it.prev_start..j]) {
                    if let Some(paren) = find_bytes(s, j + 1, b"(") {
                        let delimiter = &s[j + 1..paren];
                        if delimiter.len() <= 16 {
                            let mut closing = Vec::with_capacity(delimiter.len() + 2);
                            closing.push(b')');
                            closing.extend_from_slice(delimiter);
                            closing.push(b'"');
                            if let Some(close) = find_bytes(s, paren + 1, &closing) {
                                it.cpp = true;
                                let end = close + delimiter.len() + 2;
                                it.token(2, j, end);
                                j = end;
                                continue;
                            }
                        }
                    }
                }
                let end = quoted_end(s, j);
                it.value(Value::Literal);
                it.token(2, j, end);
                j = end;
                continue;
            }
            if c == b'\'' {
                let end = quoted_end(s, j);
                it.value(Value::Literal);
                it.token(2, j, end);
                j = end;
                continue;
            }
            if c.is_ascii_digit() || (c == b'.' && ch(s, j + 1).is_ascii_digit()) {
                let mut end = j + 1;
                while end < n {
                    let d = s[end];
                    if is_word_char(d) || d == b'.' {
                        end += 1;
                    } else if d == b'\'' && is_word_char(ch(s, end + 1)) {
                        end += 2;
                    } else if (d == b'+' || d == b'-') && matches!(s[end - 1], b'e' | b'E' | b'p' | b'P') {
                        end += 1;
                    } else {
                        break;
                    }
                }
                it.value(Value::Literal);
                it.token(2, j, end);
                j = end;
                continue;
            }

            if is_word_start(c) {
                let end = word_end(s, j).unwrap_or(j + 1);
                let word = &s[j..end];
                let after = skip_blank(s, end);
                let next = ch(s, after);
                let f = it.top();
                let (f_ch, f_last, f_for) = {
                    let f = f.borrow();
                    (f.ch, f.last, f.for_paren)
                };
                // `[x class]`, `[db delete:row]`: a selector, whatever it spells.
                let selector = f_ch == b'[' && f_last != Value::None && (next == b']' || (next == b':' && ch(s, after + 1) != b':'));
                let before = it.prev_char(s);
                let member = it.prev_kind == 3 && (before == b'.' || (before == b'>' && back(s, it.prev_end, 2) == b'-'));
                let at_word = it.prev_kind == 3 && before == b'@' && it.prev_end == j;

                if objc_qualifier(word) {
                    self.edits.push((j, vec![b' '; end - j]));
                    j = end;
                    continue;
                }
                if typeof_word(word) && next == b'(' && !member {
                    // `typeof(self) weakSelf = self;`: `auto` is the C++ for it.
                    if let Some(close) = group_end(s, after, b'(', b')') {
                        let mut text = b"auto".to_vec();
                        text.extend(spaces(&s[j + 4..close]));
                        self.edits.push((j, text));
                        it.value(Value::Word);
                        it.token(1, j, close);
                        j = close;
                        continue;
                    }
                }
                if word == b"in" && f_for && f_last != Value::None {
                    // `for (id x in list)` is C++'s `for (id x : list)`.
                    self.edits.push((j, b": ".to_vec()));
                    f.borrow_mut().last = Value::None;
                    it.token(3, j, end);
                    j = end;
                    continue;
                }

                if !selector && !member && !at_word {
                    let next_is_word = is_word_start(next);
                    if cpp_only_word(word) {
                        it.cpp = true;
                    } else if word == b"namespace" {
                        if next_is_word || next == b'{' {
                            it.cpp = true;
                        }
                        if it.stack.is_empty() && !it.using_head {
                            it.namespace_head = true;
                        }
                    } else if word == b"template" {
                        if next == b'<' {
                            it.cpp = true;
                            // Its parameters may hold a `=` or a `(` that is no part of the declaration's shape.
                            let mut depth = 0i64;
                            let mut k = after;
                            while k < n {
                                let d = s[k];
                                if d == b'<' {
                                    depth += 1;
                                } else if d == b'>' {
                                    depth -= 1;
                                    if depth == 0 {
                                        break;
                                    }
                                } else if d == b'"' || d == b'\'' {
                                    k = quoted_end(s, k) - 1;
                                } else if d == b';' || d == b'{' {
                                    break;
                                }
                                k += 1;
                            }
                            if k < n && s[k] == b'>' {
                                it.token(1, j, end);
                                it.token(3, k, k + 1);
                                j = k + 1;
                                continue;
                            }
                        }
                    } else if word == b"class" {
                        if next_is_word {
                            it.cpp = true;
                        }
                    } else if word == b"using" {
                        if next_is_word {
                            it.cpp = true;
                        }
                        if it.stack.is_empty() {
                            it.using_head = true;
                        }
                    } else if word == b"new" {
                        if next_is_word || next == b'(' {
                            it.cpp = true;
                        }
                    } else if word == b"delete" {
                        if next_is_word || next == b'[' {
                            it.cpp = true;
                        }
                    } else if word == b"auto" {
                        if next_is_word || next == b'&' || next == b'*' || next == b'[' {
                            it.cpp = true;
                        }
                    } else if word == b"try" {
                        if next == b'{' {
                            it.cpp = true;
                        }
                    } else if word == b"catch" {
                        if next == b'(' {
                            it.cpp = true;
                        }
                    } else if word == b"throw" || word == b"mutable" {
                        if word == b"throw" || next_is_word || next == b'{' {
                            it.cpp = true;
                        }
                    } else if word == b"explicit" || word == b"friend" || word == b"virtual" {
                        if next_is_word || next == b'~' {
                            it.cpp = true;
                        }
                    } else if word == b"public" || word == b"private" || word == b"protected" {
                        if next == b':' || next_is_word {
                            it.cpp = true;
                        }
                    } else if word == b"override" {
                        if before == b')' {
                            it.cpp = true;
                        }
                    } else if word == b"operator" && operator_name().is_match(&s[end..(end + 64).min(n)]) {
                        it.cpp = true;
                        it.after_operator = true;
                    }
                }
                if it.stack.is_empty() && it.words_after_aggregate >= 0 {
                    it.words_after_aggregate += 1;
                }
                if it.stack.is_empty() && matches!(word, b"struct" | b"union" | b"enum" | b"class") {
                    it.aggregate = true;
                    it.paren_after_aggregate = false;
                    it.words_after_aggregate = 0;
                }
                if word == b"for" && next == b'(' {
                    it.pending_for = true;
                }
                if not_a_value(word) && !selector && !member {
                    f.borrow_mut().last = Value::None;
                } else {
                    it.value(Value::Word);
                }
                it.token(1, j, end);
                j = end;
                continue;
            }

            if c == b'@' {
                let next = ch(s, j + 1);
                if is_word_start(next) {
                    let end = word_end(s, j + 1).unwrap_or(j + 2);
                    let word = &s[j + 1..end];
                    let after = skip_blank(s, end);
                    if word == b"end" || (at_block(word) && !(word == b"protocol" && ch(s, after) == b'(')) {
                        let mut block = word != b"end";
                        if word == b"protocol" {
                            // `@protocol A, B;` declares names; a definition runs to its `@end`.
                            let mut k = after;
                            while let Some(e) = word_end(s, k) {
                                k = skip_blank(s, e);
                                if ch(s, k) != b',' {
                                    break;
                                }
                                k = skip_blank(s, k + 1);
                            }
                            block = ch(s, k) != b';';
                        }
                        if block {
                            // A block keyword inside a body: the braces before it were misread.
                            if !it.stack.is_empty() {
                                self.failed = true;
                                return n;
                            }
                            it.cpp = false;
                            it.eligible = false;
                            let end = self.at_block_end(j);
                            return self.finish(&mut it, end);
                        }
                        it.eligible = false;
                    }
                    if it.tokens == 0 {
                        it.eligible = false; // `@class Foo;`, `@import UIKit;`
                    }
                    if at_call(word) && ch(s, after) == b'(' {
                        // `@selector(a:b:)`: an expression of its own, rewritten whole.
                        let open = frame(b'(', after);
                        open.borrow_mut().span_start = Some(j);
                        it.stack.push(open);
                        it.token(3, j, after + 1);
                        j = after + 1;
                        continue;
                    }
                    if word == b"autoreleasepool" || word == b"finally" {
                        self.edits.push((j, vec![b' '; end - j]));
                        it.set_last(Value::None);
                        it.token(3, j, j + 1);
                        it.token(1, j + 1, end);
                        j = end;
                        continue;
                    }
                    if word == b"synchronized" {
                        let mut text = b"if".to_vec();
                        text.resize(end - j, b' ');
                        self.edits.push((j, text));
                        it.set_last(Value::None);
                        it.token(3, j, j + 1);
                        it.token(1, j + 1, end);
                        j = end;
                        continue;
                    }
                    // `@try`, `@catch`, `@throw`, `@YES`, and a macro written with an `@` (`@weakify(self)`).
                    self.edits.push((j, b" ".to_vec()));
                    it.set_last(Value::None);
                    it.token(3, j, j + 1);
                    j += 1;
                    continue;
                }
                if next == b'[' || next == b'{' {
                    // An array or a dictionary literal.
                    let open = frame(next, j + 1);
                    open.borrow_mut().span_start = Some(j);
                    it.stack.push(open);
                    it.token(3, j, j + 2);
                    j += 2;
                    continue;
                }
                // `@"…"`, `@(…)`, `@42`, `@'c'`.
                self.edits.push((j, b" ".to_vec()));
                it.token(3, j, j + 1);
                j += 1;
                continue;
            }

            // Punctuation.
            if c == b'(' || c == b'[' || c == b'{' {
                let parent = it.top();
                let open = frame(c, j);
                if c == b'(' {
                    open.borrow_mut().for_paren = it.pending_for;
                    it.pending_for = false;
                    if it.stack.is_empty() {
                        it.saw_paren = true;
                        if it.aggregate {
                            it.paren_after_aggregate = true;
                        }
                    }
                    it.after_operator = false;
                } else if c == b'[' {
                    open.borrow_mut().subscript = parent.borrow().last != Value::None;
                } else {
                    it.saw_brace = true;
                    let before = it.prev_char(s);
                    let word = it.prev_word(s);
                    if !word.is_empty() {
                        // `Pair p{1, 2}`, `return {1, 2}`, `Block<int> b{}`: a name and a brace with nothing between them.
                        let before_word = if it.prev2_kind == 0 { 0 } else { back(s, it.prev2_end, 1) };
                        let head: &[u8] = if it.prev2_kind == 1 { &s[it.prev2_start..it.prev2_end] } else { b"" };
                        let typed = matches!(head, b"struct" | b"union" | b"enum" | b"class" | b"namespace");
                        if word == b"return"
                            || (!block_word(word)
                                && !not_a_value(word)
                                && !is_macro_name(word)
                                && !typed
                                && before_word != b'^'
                                && before_word != b'@'
                                && before_word != b':'
                                && (!it.stack.is_empty() || !it.aggregate))
                        {
                            it.cpp = true;
                        }
                    } else if before == b'>' && back(s, it.prev_end, 2) != b'-' && back(s, it.prev_end, 2) != b'=' {
                        it.cpp = true; // `std::vector<int>{1, 2}`
                    }
                    if it.stack.is_empty() {
                        let linkage = it.prev_kind == 2 && it.prev2_kind == 1 && &s[it.prev2_start..it.prev2_end] == b"extern";
                        open.borrow_mut().body = if it.namespace_head || linkage {
                            Body::Wrapper
                        } else if it.saw_assign || (it.aggregate && !it.paren_after_aggregate) {
                            Body::Data
                        } else if it.saw_paren {
                            Body::Function
                        } else {
                            Body::Data
                        };
                    }
                }
                if open.borrow().body == Body::Wrapper {
                    // What it holds are items of their own, and so is its `}`.
                    it.token(3, j, j + 1);
                    it.bare = true;
                    let end = self.finish(&mut it, j + 1);
                    let went = self.items.last().is_some_and(|item| item.end == end);
                    self.wrappers.push(went);
                    return end;
                }
                it.stack.push(open);
                it.token(3, j, j + 1);
                j += 1;
                continue;
            }
            if c == b')' || c == b']' || c == b'}' {
                let want = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                let open = it.stack.last().filter(|o| o.borrow().ch == want).cloned();
                let Some(open) = open else {
                    if c == b'}' && it.stack.is_empty() && it.tokens == 0 && !self.wrappers.is_empty() {
                        // The `}` of a namespace or a linkage block goes where its `{` went.
                        it.cpp = self.wrappers.pop().unwrap_or(false);
                        it.bare = true;
                        it.token(3, j, j + 1);
                        return self.finish(&mut it, j + 1);
                    }
                    // Brackets that don't pair: nothing here can be placed.
                    it.eligible = false;
                    it.token(3, j, j + 1);
                    j += 1;
                    if it.stack.is_empty() && it.tokens == 1 {
                        return self.finish(&mut it, j);
                    }
                    continue;
                };
                it.stack.pop();
                let after = skip_blank(s, j + 1);
                let next = ch(s, after);
                let body = {
                    let o = open.borrow();
                    if let Some(span_start) = o.span_start {
                        self.spans.push((span_start, j + 1));
                    } else if c == b']' {
                        if o.send || (o.weak_send && !o.subscript) {
                            self.spans.push((o.at, j + 1));
                        } else if !o.subscript && !o.weak_send && (next == b'(' || next == b'{') && ch(s, o.at + 1) != b'[' {
                            // `[&](int x) { … }`, `[] { … }`: a lambda where an expression starts.
                            it.cpp = true;
                        }
                    }
                    o.body
                };
                // A value closed: `[(Foo *)x bar]` keeps `x` a word after a parenthesis.
                it.set_last(match c {
                    b')' => Value::Paren,
                    b']' => Value::Bracket,
                    _ => Value::Brace,
                });
                it.token(3, j, j + 1);
                j += 1;
                if c == b'}' && it.stack.is_empty() && body == Body::Function {
                    if next == b';' {
                        return self.finish(&mut it, after + 1);
                    }
                    // A constructor's initializers (`: a_{1}, b_(2) {`) and a function `try` block's handlers.
                    if next == b',' || next == b'{' {
                        continue;
                    }
                    if s[after..].starts_with(b"catch") && !is_word_char(ch(s, after + 5)) {
                        continue;
                    }
                    it.body_end = Some(j);
                    return self.finish(&mut it, j);
                }
                continue;
            }
            if c == b';' {
                it.token(3, j, j + 1);
                j += 1;
                if it.stack.is_empty() {
                    return self.finish(&mut it, j);
                }
                it.set_last(Value::None);
                continue;
            }
            if c == b':' && ch(s, j + 1) == b':' {
                it.cpp = true;
                it.set_last(Value::None);
                it.token(3, j, j + 2);
                j += 2;
                continue;
            }
            if c == b'^' && ch(s, j + 1) != b'=' && it.top().borrow().last == Value::None {
                // A block where an expression starts, or a block pointer's declarator.
                let after = skip_blank(s, j + 1);
                let next = ch(s, after);
                let blank_before = j > start && matches!(s[j - 1], b' ' | b'\t');
                if next == b')' {
                    self.edits.push((j, b"*".to_vec())); // `void (^)(void)`
                } else if next == b'{' || next == b'(' {
                    if blank_before {
                        self.edits.push((j - 1, b"[]".to_vec()));
                    } else if next == b'{' && after == j + 1 && matches!(ch(s, after + 1), b' ' | b'\t') {
                        self.edits.push((j, b"[]{".to_vec()));
                    }
                } else if is_word_start(next) {
                    // `(^name)(int)` is a declarator; `^BOOL(id x) { … }` a block with its return type.
                    let mut k = after;
                    loop {
                        if let Some(e) = word_end(s, k) {
                            k = skip_blank(s, e);
                        } else if ch(s, k) == b'*' {
                            k = skip_blank(s, k + 1);
                        } else {
                            break;
                        }
                    }
                    let stop = ch(s, k);
                    if stop != b'(' && stop != b'{' {
                        self.edits.push((j, b"*".to_vec()));
                    } else if after == j + 1 {
                        let mut text = b"[]".to_vec();
                        text.extend(spaces(&s[j + 2..k]));
                        self.edits.push((j, text));
                    }
                }
                it.token(3, j, j + 1);
                j += 1;
                continue;
            }
            if c == b'=' && ch(s, j + 1) == b'=' {
                it.set_last(Value::None);
                it.token(3, j, j + 2);
                j += 2;
                continue;
            }
            if c == b'=' && it.stack.is_empty() && !it.after_operator {
                let before = back(s, j, 1);
                // `<=`, `>=`, `!=` and the compound assignments are no initializer's `=`.
                if before != b'<' && before != b'>' && before != b'!' {
                    it.saw_assign = true;
                }
            }
            it.set_last(Value::None);
            it.token(3, j, j + 1);
            j += 1;
        }
        it.eligible = it.eligible && it.stack.is_empty();
        self.finish(&mut it, n)
    }
}

/// Split an Objective-C++ file into what the Objective-C grammar reads and what the C++ grammar reads. None when no part of it is C++, or when the file's blocks can't be told apart by its text. An item that starts at an offset in `exclude` stays with the Objective-C grammar whatever it holds.
/// @param source: the file's text; @param exclude: openings of blocks already found to belong to neither.
pub(crate) fn split_objcpp(source: &Utf16Bytes, exclude: Option<&HashSet<usize>>) -> Option<ObjcppParts> {
    let s = &source.bytes[..];
    // Most Objective-C files stop here.
    if !may_hold_cpp().is_match(s) {
        return None;
    }
    let n = s.len();
    let mut split = Split {
        s,
        exclude,
        items: Vec::new(),
        edits: Vec::new(),
        spans: Vec::new(),
        groups: Vec::new(),
        wrappers: Vec::new(),
        item_count: 0,
        named: 0,
        failed: false,
    };
    let mut i = usize::from(source.starts_with_bom());
    let mut first = true;
    loop {
        // A comment that ends the line of the item before it is that item's, not
        // the next one's to carry.
        let mut same_line = !first;
        first = false;
        loop {
            let c = ch(s, i);
            if c == b'\n' {
                same_line = false;
            } else if same_line && c == b'/' && ch(s, i + 1) == b'/' {
                i = line_comment_end(s, i + 2);
                continue;
            } else if !is_blank(c) {
                break;
            }
            i += 1;
        }
        if i >= n {
            break;
        }
        let end = split.scan_item(i, !same_line);
        if split.failed {
            return None;
        }
        i = if end > i { end } else { i + 1 };
    }
    if split.named == 0 {
        return None;
    }

    // Only the outermost of nested expressions is rewritten; they nest or lie apart.
    let mut all = std::mem::take(&mut split.spans);
    all.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for span in all {
        if spans.last().is_none_or(|last| span.0 >= last.1) {
            spans.push(span);
        }
    }
    let mut edits = std::mem::take(&mut split.edits);
    edits.sort_by_key(|a| a.0);
    let items = split.items;

    let mut cpp: Vec<u8> = Vec::with_capacity(n);
    let (mut at, mut edit, mut span) = (0usize, 0usize, 0usize);
    for item in &items {
        push_spaces(&mut cpp, &s[at..item.start]);
        // The item's text for the C++ grammar: spans whole, edits in place.
        let mut from = item.start;
        while edit < edits.len() && edits[edit].0 < item.start {
            edit += 1;
        }
        while span < spans.len() && spans[span].0 < item.start {
            span += 1;
        }
        loop {
            let next_edit = edits.get(edit).filter(|e| e.0 < item.end);
            let next_span = spans.get(span).copied().filter(|sp| sp.0 < item.end);
            if let Some(sp) = next_span.filter(|sp| next_edit.is_none_or(|e| sp.0 <= e.0)) {
                if sp.0 >= from {
                    cpp.extend_from_slice(&s[from..sp.0]);
                    push_placeholder(&mut cpp, &s[sp.0..sp.1]);
                    from = sp.1;
                }
                span += 1;
            } else if let Some((pos, text)) = next_edit {
                if *pos >= from {
                    cpp.extend_from_slice(&s[from..*pos]);
                    cpp.extend_from_slice(text);
                    from = pos + text.len();
                }
                edit += 1;
            } else {
                break;
            }
        }
        if from < item.end {
            cpp.extend_from_slice(&s[from..item.end]);
        }
        at = item.end;
    }
    push_spaces(&mut cpp, &s[at.min(n)..]);

    // Each expression is a statement of its own for the Objective-C grammar: a
    // `;` goes in the first blanked place after it.
    let sends = (!spans.is_empty()).then(|| {
        let mut sends: Vec<u8> = Vec::with_capacity(n);
        let mut at = 0usize;
        for (k, &(from, to)) in spans.iter().enumerate() {
            push_spaces(&mut sends, &s[at..from]);
            sends.extend_from_slice(&s[from..to]);
            at = to;
            let limit = spans.get(k + 1).map_or(n, |next| next.0);
            let mut semi = to;
            while semi < limit && (s[semi] == b'\n' || s[semi] == b'\r') {
                semi += 1;
            }
            if semi < limit {
                sends.extend_from_slice(&s[to..semi]);
                sends.push(b';');
                at = semi + 1;
            }
        }
        push_spaces(&mut sends, &s[at..]);
        sends
    });
    Some(ObjcppParts { cpp, sends, items, spans })
}

/// The file for the Objective-C grammar: `source` with `items`, in order,
/// blanked. Each leaves a `;` where it started, an empty declaration. Without
/// one, what the parser was still trying to finish before the item (an
/// `RCT_EXPORT_METHOD(…) {}` and its `@end`, say) ran on over the gap and took
/// the `@interface` after it; the item's own text used to stop it there.
pub(crate) fn without_objcpp_items(s: &[u8], items: &[ObjcppItem]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    let mut at = 0usize;
    for item in items {
        out.extend_from_slice(&s[at..item.start]);
        out.push(b';');
        push_spaces(&mut out, &s[item.start + 1..item.end]);
        at = item.end;
    }
    out.extend_from_slice(&s[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

const ISSUE: &str = r##"template <class T, int N> struct Block { T values[N]; };
struct Counter { int increment(); };
int prepare() { Block<int, 2> b{1, 2}; return b.values[1]; }
int Counter::increment() { return 1; }
int poll(Counter* c) { return c->increment(); }
"##;

const POOLED: &str = r##"template <class T, int N> struct Block { T values[N]; };
struct Counter { int increment(); };
int prepare() { @autoreleasepool { Block<int, 2> b{1, 2}; return b.values[1]; } }
int Counter::increment() { return 1; }
int poll(Counter* c) { return c->increment(); }
"##;

const MIXED: &str = r##"#import <Foundation/Foundation.h>
#include <vector>

@interface Greeter : NSObject
- (NSString *)greet:(NSString *)name;
+ (instancetype)shared;
@end

namespace app {

struct Point { int x; int y; };

class Tracker {
 public:
  explicit Tracker(int start);
  int bump();
  int total() const { return total_; }
 private:
  int total_;
};

Tracker::Tracker(int start) : total_{start} {}

int Tracker::bump() {
  Point p{1, 2};
  total_ += p.x;
  return total_;
}

static NSString *describe(Tracker *tracker) {
  NSString *name = [[Greeter shared] greet:@"tracker"];
  std::vector<int> seen{tracker->bump(), tracker->total()};
  return [name stringByAppendingFormat:@"%d", seen.front()];
}

}  // namespace app

@implementation Greeter
+ (instancetype)shared {
  static Greeter *g;
  return g;
}
- (NSString *)greet:(NSString *)name {
  return [@"hello " stringByAppendingString:name];
}
- (int)run:(app::Tracker *)tracker {
  return after(tracker);
}
@end

int after(app::Tracker *t) { return t->bump(); }
"##;

const SYNTAX: &str = r##"#import <Foundation/Foundation.h>
#include <string>

@interface Logger : NSObject
+ (void)log:(NSString *)line;
- (NSArray *)lines;
@end

@implementation Logger
+ (void)log:(NSString *)line {
}
- (NSArray *)lines {
  return nil;
}
@end

static int helper(int value) { return value + 1; }

static void later(const std::string &name) {
  dispatch_async(dispatch_get_main_queue(), ^{
    helper(1);
    [Logger log:@(name.c_str())];
  });
}

static int walk(Logger *logger, const std::string &prefix) {
  int count = 0;
  for (NSString *line in [logger lines]) {
    @try {
      count += helper((int)line.length);
    } @catch (NSException *error) {
      [Logger log:error.reason];
    } @finally {
      count++;
    }
  }
  @synchronized (logger) {
    SEL selector = @selector(lines);
    NSDictionary *seen = @{ @"count" : @(count), @"all" : @[ @1, @2 ] };
    __weak typeof(logger) weak = logger;
    count += helper((int)seen.count) + (weak != nil && [logger respondsToSelector:selector]);
  }
  return count;
}

static std::string last() { return std::string("end"); }
"##;

const CONSTANTS: &str = r##"#import <Foundation/Foundation.h>
#include <string>

using namespace std;
using std::string;
class Later;

constexpr NSInteger kLimit = 3;
static NSString *const kName = @"name";
static int kCount = 0;

static std::string title() { return std::string("t"); }
"##;

const BESIDE: &str = r##"#import <Foundation/Foundation.h>
#include <string>

@interface Store : NSObject
- (id)objectForKey:(NSString *)key;
@end

@implementation Store
- (id)objectForKey:(NSString *)key {
  return nil;
}
@end

static id lookup(Store *store, NSString *key) {
  return [store objectForKey:key];
}

static std::string spell(const std::string &word) { return word; }

static id both(Store *store) {
  return lookup(store, @(spell("k").c_str()));
}
"##;

const OBJC_ONLY: &str = r##"#import <Foundation/Foundation.h>

@interface Plain : NSObject
- (int)size;
@end

static int twice(int value) { return value * 2; }

@implementation Plain
- (int)size {
  return twice(2);
}
- (NSString *)name {
  return [NSString stringWithFormat:@"%d", [self size]];
}
@end

int total(Plain *plain) { return [plain size] + twice(1); }
"##;

const CONDITIONAL: &str = r##"#import <Foundation/Foundation.h>
#include <string>

#if DEBUG
static std::string mode() { return std::string("debug"); }
#else
static std::string mode() { return std::string("release"); }
#endif

static std::string pick(bool flag) {
#if DEBUG
  if (flag) { return mode(); }
#endif
  return std::string("none");
}

#if DEBUG
static int split(int a) {
#else
static int split(int a, int b = std::max(1, 2)) {
#endif
  return a;
}

static std::string tail() { return pick(true); }
"##;


    fn split(source: &str) -> Option<ObjcppParts> {
        split_objcpp(&Utf16Bytes::of(source), None)
    }

    fn text(bytes: &[u8]) -> String {
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[test]
    fn has_nothing_to_split_in_a_file_with_no_cpp() {
        assert!(split(OBJC_ONLY).is_none());
        assert!(split("#import <Foundation/Foundation.h>\nusing namespace std;\nclass Later;\n").is_none());
    }

    /// Each part is the file's length and breaks its lines where the file does.
    fn expect_same_shape(source: &str) {
        let parts = split(source).expect("the file has C++ in it");
        let newlines = |t: &[u8]| t.iter().enumerate().filter(|(_, &b)| b == b'\n').map(|(k, _)| k).collect::<Vec<_>>();
        let objc = without_objcpp_items(source.as_bytes(), &parts.items);
        for part in [&parts.cpp[..], &objc[..], parts.sends.as_deref().unwrap_or(source.as_bytes())] {
            assert_eq!(part.len(), source.len());
            assert_eq!(newlines(part), newlines(source.as_bytes()));
        }
    }

    #[test]
    fn keeps_every_offset_and_every_line_of_the_file_in_each_part() {
        for source in [ISSUE, POOLED, MIXED, SYNTAX, CONSTANTS, BESIDE, CONDITIONAL] {
            expect_same_shape(source);
        }
    }

    #[test]
    fn keeps_a_line_break_written_right_after_a_bracket_or_a_caret_and_a_carriage_return() {
        expect_same_shape(
            "#include <string>\nstatic std::string name(id thing) {\n  id made = [\n    thing description];\n  void (^done)(void) = ^\n    void (void) { };\n  done();\n  return std::string([made UTF8String]);\n}\n",
        );
        expect_same_shape(&ISSUE.replace('\n', "\r\n"));
        expect_same_shape(&SYNTAX.replace('\n', "\r\n"));
    }

    #[test]
    fn gives_each_character_of_the_file_to_one_grammar_only() {
        let parts = split(MIXED).unwrap();
        let objc = without_objcpp_items(MIXED.as_bytes(), &parts.items);
        for (k, (objc, cpp)) in objc.iter().zip(&parts.cpp).enumerate() {
            if parts.items.iter().any(|item| k >= item.start && k < item.end) {
                assert!(matches!(objc, b' ' | b'\n' | b';'), "offset {k}");
            } else {
                assert!(matches!(cpp, b' ' | b'\n'), "offset {k}");
            }
        }
    }

    #[test]
    fn takes_what_objc_calls_by_a_cpp_keyword_for_what_it_is() {
        // `[Foo new]`, `[self class]`, `x.class`, `[db delete:row]` and an `id operator` are no C++.
        let source = "#import <Foundation/Foundation.h>\nstatic id make(id db, id row) {\n  id made = [NSObject new];\n  Class cls = [made class];\n  NSString *operator = NSStringFromClass(made.class);\n  [db delete:row];\n  return [cls new];\n}\n";
        assert!(split(source).is_none());
    }

    #[test]
    fn rewrites_what_only_objc_writes_to_the_same_length_and_a_message_send_whole() {
        let parts = split(SYNTAX).unwrap();
        let cpp = text(&parts.cpp);
        // A block is a lambda, a loop over a collection a range-for, `typeof(x)` an `auto`.
        for want in [
            "dispatch_async(dispatch_get_main_queue(),[]{",
            "for (NSString *line :  (0           )) {",
            "     try {",
            "}  catch (NSException *error) {",
            "  if            (logger) {",
            "auto           weak = logger;",
            "SEL selector = (0             );",
        ] {
            assert!(cpp.contains(want), "{want:?} in\n{cpp}");
        }
        assert!(!cpp.contains('@') && !cpp.contains('^') && !cpp.contains("[Logger") && !cpp.contains("[logger"), "{cpp}");
        // The sends, each a statement of its own, and nothing else of the functions.
        let sends = text(parts.sends.as_deref().unwrap());
        for want in ["[logger lines];", "[Logger log:error.reason];", "[logger respondsToSelector:selector];"] {
            assert!(sends.contains(want), "{want:?} in\n{sends}");
        }
        assert!(!sends.contains("helper") && !sends.contains("walk") && !sends.contains("count +="), "{sends}");
    }

    #[test]
    fn counts_offsets_in_utf16_units_and_gives_each_grammar_the_files_own_characters() {
        // A BOM, a comment with an accent and a string with a character outside the BMP.
        let source = "\u{feff}// café\nnamespace app {\nstatic int név() { const char *s = \"😀\"; return Thing::size(); }\n}\n@interface Plain : NSObject\n@end\n";
        let units = Utf16Bytes::of(source);
        let parts = split_objcpp(&units, None).expect("the file has C++ in it");
        let cpp = units.restore(&parts.cpp);
        let objc = units.restore(&without_objcpp_items(&units.bytes, &parts.items));
        for part in [&cpp, &objc] {
            assert_eq!(part.encode_utf16().count(), source.encode_utf16().count());
            assert_eq!(part.lines().count(), source.lines().count());
        }
        assert!(cpp.contains("static int név() { const char *s = \"😀\"; return Thing::size(); }"), "{cpp}");
        assert!(objc.contains("@interface Plain : NSObject") && !objc.contains("név"), "{objc}");
    }

    /// A file of about `bytes`: C++ functions in a namespace, each with a brace initializer and two message sends.
    fn big_file(bytes: usize) -> String {
        let mut out = String::from("#import <Foundation/Foundation.h>\n#include <vector>\n\nnamespace app {\n");
        let mut size = 0;
        let mut functions = 0;
        while size < bytes {
            let text = format!(
                "static NSString *label{functions}(const std::string &name, int count) {{\n  std::vector<int> seen{{count, {functions}}};\n  NSString *text = [NSString stringWithUTF8String:name.c_str()];\n  return [text stringByAppendingFormat:@\"%d\", seen.front()];\n}}\n\n"
            );
            size += text.len();
            out.push_str(&text);
            functions += 1;
        }
        out.push_str("}\n");
        out
    }

    #[test]
    fn takes_a_file_of_sixteen_thousand_items_in_the_time_its_size_asks_for() {
        let time = |source: &str| {
            let mut best = f64::INFINITY;
            for _ in 0..3 {
                let started = std::time::Instant::now();
                assert!(split(source).unwrap().items.len() > 1000);
                best = best.min(started.elapsed().as_secs_f64() * 1000.0);
            }
            best
        };
        let small = time(&big_file(1024 * 1024));
        let large = time(&big_file(4 * 1024 * 1024));
        // Four times the size is about four times the time; the square would be sixteen.
        assert!(large < (small * 8.0).max(3000.0), "1 MB took {small} ms, 4 MB {large} ms");
    }

}
