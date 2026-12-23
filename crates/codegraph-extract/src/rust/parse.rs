//! Reads tokens into a [`Tree`]: items, types, patterns and expressions as `rustc` has them, in every edition.
//! It never stops at an error: what is not understood becomes an [`N::Error`], and the tree says where.

use super::exact;
use super::lex::{Kind, Tok, Token, Tokens, NONE, TYPE_PART};
use super::tree::{Builder, Id, Tree, N};
use std::sync::Arc;

/// The attributes that mean something to a reader.
const ATTRIBUTES: [&str; 15] = ["derive_const", "pin_project", "pin", "project", "project_ref", "project_replace", "cfg", "cfg_attr", "path", "derive", "macro_use", "macro_export", "test", "proc_macro_derive", "unstable"];
/// Operators with two sides: how many characters, how tightly they hold.
const OPERATORS: [(&str, u8); 18] = [
    ("||", 3), ("&&", 4), ("==", 5), ("!=", 5), ("<=", 5), (">=", 5), ("<<", 9), (">>", 9), ("<", 5), (">", 5), ("|", 6), ("^", 7), ("&", 8), ("+", 10), ("-", 10), ("*", 11), ("/", 11), ("%", 11),
];
const ASSIGN: u8 = 1;
const RANGE: u8 = 2;
const CAST: u8 = 12;
const PREFIX: u8 = 13;

/// What a run of tokens is to be read as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Read {
    /// The items of a file or a module.
    Items,
    /// The items of an `impl` or a `trait`.
    Members,
    /// An expression, or statements as in a block.
    Statements,
    /// The expressions of a macro's input, each after a comma or a semicolon.
    List,
    /// The arms of `select!`: `pattern = future, if condition => expression`.
    Select,
    Expression,
    Type,
    Pattern,
}

/// What one of a macro's variables stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Part {
    Expression,
    Type,
    Pattern,
    Path,
    Item,
    Statement,
    Block,
    Visibility,
    Meta,
    Token,
    Name,
    Lifetime,
    Literal,
}

/// Where the part of a macro's input that begins here ends; nothing where no such part is. @param tokens: the tokens, paired; @param range: from where, and how far at most; @param part: what is asked for.
pub fn part_end(tokens: &Tokens, range: (Tok, Tok), part: Part) -> Option<Tok> {
    let mut parser = Parser { tokens, at: range.0, end: range.1, out: Builder { nodes: Vec::new() }, is_brief: true, fault: NONE, is_bare: false };
    let kind = parser.kind(0);
    match part {
        Part::Visibility => parser.visibility(&mut Vec::new()),
        _ if kind.is_none() || matches!(kind, Some(Kind::Close | Kind::ClosePart)) => return None,
        Part::Expression if parser.starts_expr() && !parser.is("let") => _ = parser.expr(0),
        Part::Expression => return None,
        Part::Type => _ = parser.ty(),
        Part::Pattern => _ = parser.pattern(),
        Part::Path => _ = parser.path(true),
        Part::Item => _ = parser.item()?,
        Part::Statement => {
            let is_let = parser.is("let");
            parser.statement();
            let ends = parser.tokens.raw(parser.tokens.all[parser.at as usize - 1]) == ";";
            parser.at -= (is_let && ends) as Tok;
        }
        Part::Block => _ = parser.block(),
        Part::Meta if kind == Some(Kind::Doc) => parser.at += 1,
        Part::Meta => {
            parser.path(false);
            if parser.eat("=") {
                parser.expr(0);
            } else if parser.opens(0) {
                parser.group();
            }
        }
        Part::Token if matches!(kind, Some(Kind::Open | Kind::OpenPart)) => parser.at = parser.mate() + 1,
        Part::Token => parser.at += 1,
        Part::Name if kind == Some(Kind::Name) && !parser.is("_") => parser.at += 1,
        Part::Lifetime if kind == Some(Kind::Lifetime) => parser.at += 1,
        Part::Literal if parser.starts_literal() => parser.at += 1 + parser.sees("-") as Tok,
        Part::Name | Part::Lifetime | Part::Literal => return None,
    }
    (parser.fault == NONE && parser.at <= range.1).then_some(parser.at)
}

/// Reads a run of tokens. @param tokens: the tokens, paired; @param range: which of them; @param read: what they are; @param is_brief: whether the blocks of functions are left unread.
pub fn parse(tokens: &Arc<Tokens>, range: (Tok, Tok), read: Read, is_brief: bool) -> Tree {
    let mut parser = Parser { tokens, at: range.0, end: range.1, out: Builder { nodes: Vec::with_capacity((range.1 - range.0) as usize) }, is_brief, fault: NONE, is_bare: false };
    let children = match read {
        Read::Items | Read::Members => parser.items(),
        Read::Statements => parser.statements(),
        Read::List => parser.list(),
        Read::Select => vec![parser.select()],
        Read::Expression => vec![parser.expr(0)],
        Read::Type => vec![parser.ty()],
        Read::Pattern => vec![parser.pattern()],
    };
    if parser.at < range.1 {
        parser.fail();
    }
    let kind = if read == Read::Statements { N::Block } else { N::File };
    let root = parser.out.node(kind, NONE, range, &children);
    Tree { tokens: Arc::clone(tokens), nodes: exact(parser.out.nodes), root, fault: parser.fault }
}

/// The tokens left to read, and the nodes made so far.
struct Parser<'t> {
    tokens: &'t Tokens,
    at: Tok,
    end: Tok,
    out: Builder,
    is_brief: bool,
    /// The first token that was not understood.
    fault: Tok,
    /// Whether a `{` after a path begins a block, as in `if x {`, and not a struct.
    is_bare: bool,
}

impl Parser<'_> {
    /// Notes that what stands here was not understood.
    fn fail(&mut self) {
        if self.fault == NONE {
            self.fault = self.at;
        }
    }

    /// A token ahead. @param n: how far.
    fn token(&self, n: Tok) -> Option<Token> {
        (self.at + n < self.end).then(|| self.tokens.all[(self.at + n) as usize])
    }

    /// The kind of a token ahead. @param n: how far.
    fn kind(&self, n: Tok) -> Option<Kind> {
        self.token(n).map(|token| token.kind)
    }

    /// The text of a token ahead, with the `r#` of a name. @param n: how far.
    fn raw(&self, n: Tok) -> &str {
        self.token(n).map_or("", |token| self.tokens.raw(token))
    }

    /// Whether signs stand next, without a space in them. @param signs: the signs.
    fn sees(&self, signs: &str) -> bool {
        self.sees_at(0, signs)
    }

    /// @param n: how far ahead; @param signs: the signs.
    fn sees_at(&self, n: Tok, signs: &str) -> bool {
        let (at, last) = ((self.at + n) as usize, signs.len() - 1);
        let ahead = self.tokens.all.get(at..self.end as usize).unwrap_or_default();
        ahead.len() > last && signs.bytes().zip(ahead).enumerate().all(|(i, (sign, token))| token.sign() == Some(sign) && (i == last || token.is_glued()))
    }

    /// @param word: a keyword.
    fn is(&self, word: &str) -> bool {
        self.token(0).is_some_and(|token| (token.end - token.start) as usize == word.len() && self.tokens.raw(token) == word)
    }

    /// Goes past signs if they are next. @param signs: the signs.
    fn eat(&mut self, signs: &str) -> bool {
        let is_there = self.sees(signs);
        if is_there {
            self.at += signs.len() as Tok;
        }
        is_there
    }

    /// Goes past a word if it is next. @param word: the word.
    fn eat_word(&mut self, word: &str) -> bool {
        let is_there = self.is(word);
        self.at += is_there as Tok;
        is_there
    }

    /// Goes past signs that must be there. @param signs: the signs.
    fn expect(&mut self, signs: &str) {
        if !self.eat(signs) {
            self.fail();
        }
    }

    /// Whether a token ahead is a name. @param n: how far.
    fn is_name(&self, n: Tok) -> bool {
        self.token(n).is_some_and(|token| token.is_name())
    }

    /// A name that must be there.
    fn name(&mut self) -> Tok {
        if self.kind(0) == Some(Kind::Name) {
            self.at += 1;
            return self.at - 1;
        }
        self.fail();
        NONE
    }

    /// The other bracket of the one that is next.
    fn mate(&self) -> Tok {
        match self.tokens.mates[self.at as usize] {
            mate if mate != NONE && mate < self.end => mate,
            _ => self.end,
        }
    }

    /// Whether a bracket or a group of a macro's variable begins here. @param n: how far ahead.
    fn opens(&self, n: Tok) -> bool {
        self.kind(n) == Some(Kind::Open)
    }

    /// Reads what is between the bracket that is next and its other one. @param work: reads it.
    fn within<R>(&mut self, work: impl FnOnce(&mut Self) -> R) -> R {
        let (close, end, is_bare) = (self.mate(), self.end, self.is_bare);
        self.at += 1;
        self.end = close;
        self.is_bare = false;
        let out = work(self);
        if self.at < close {
            self.fail();
        }
        self.end = end;
        self.is_bare = is_bare;
        self.at = (close + 1).min(end);
        out
    }

    /// Reads things with commas between them, to the end. @param one: reads one.
    fn separated(&mut self, mut one: impl FnMut(&mut Self) -> Id) -> Vec<Id> {
        let mut out = Vec::new();
        while self.at < self.end {
            let before = self.at;
            out.push(one(self));
            if self.at < self.end && !self.eat(",") {
                self.fail();
            }
            if self.at == before {
                self.at += 1;
            }
        }
        out
    }

    /// @param kind: what it is; @param tok: its token; @param from: its first token; @param children: its children.
    fn node(&mut self, kind: N, tok: Tok, from: Tok, children: &[Id]) -> Id {
        self.out.node(kind, tok, (from, self.at), children)
    }

    /// Goes past a token that means nothing here.
    fn error(&mut self) -> Id {
        self.fail();
        let from = self.at;
        self.at = if self.opens(0) { self.mate() + 1 } else { self.at + 1 }.min(self.end);
        self.node(N::Error, from, from, &[])
    }

    /// The bracket group that is next, unread.
    fn group(&mut self) -> Id {
        let from = self.at;
        self.at = (self.mate() + 1).min(self.end);
        self.node(N::Group, from, from, &[])
    }

    /// The attributes that are next. @param out: where they go.
    fn attributes(&mut self, out: &mut Vec<Id>) {
        loop {
            if self.kind(0) == Some(Kind::Doc) {
                self.at += 1;
            } else if self.sees("#") && self.opens(1) {
                self.at += 1;
                self.attribute(out);
            } else {
                return;
            }
        }
    }

    /// One attribute from its bracket on. @param out: where it goes.
    fn attribute(&mut self, out: &mut Vec<Id>) {
        let from = self.at;
        let close = self.mate();
        let is_unsafe = self.raw(1) == "unsafe" && self.opens(2);
        let name = from + if is_unsafe { 3 } else { 1 };
        self.at = (close + 1).min(self.end);
        if name < close && ATTRIBUTES.contains(&self.tokens.text(name)) {
            out.push(self.node(N::Attr, name, name, &[]));
        }
    }

    /// The items to the end.
    fn items(&mut self) -> Vec<Id> {
        let mut out = Vec::new();
        while self.at < self.end {
            let before = self.at;
            if self.sees("#!") && self.opens(2) {
                self.at += 2;
                self.attribute(&mut out);
                continue;
            }
            match self.item() {
                Some(item) => out.push(item),
                None if self.eat(";") => {}
                None => out.push(self.error()),
            }
            debug_assert!(self.at > before);
        }
        out
    }

    /// The item that is next, if one is.
    fn item(&mut self) -> Option<Id> {
        let from = self.at;
        let fault = self.fault;
        let mut head = Vec::new();
        self.attributes(&mut head);
        self.visibility(&mut head);
        let item = self.item_of(from, head);
        if item.is_none() {
            self.at = from;
            self.fault = fault;
        }
        item
    }

    /// A visibility, and who may implement a trait: `pub impl(self) trait T`. @param out: where a visibility goes.
    fn visibility(&mut self, out: &mut Vec<Id>) {
        let from = self.at;
        if self.eat_word("pub") {
            let is_scope = self.raw(0) == "(" && (matches!(self.raw(1), "crate" | "self" | "super") && self.raw(2) == ")" || self.raw(1) == "in");
            if is_scope {
                self.at = (self.mate() + 1).min(self.end);
            }
            out.push(self.node(N::Vis, from, from, &[]));
        }
        if self.raw(0) == "impl" && self.raw(1) == "(" {
            let after = self.tokens.mates[self.at as usize + 1].saturating_add(1);
            let is_restriction = after < self.end && matches!(self.tokens.raw(self.tokens.all[after as usize]), "trait" | "unsafe" | "const" | "auto");
            self.at = if is_restriction { after } else { self.at };
        }
    }

    /// The words before `fn`, `impl`, `trait` and the like: how many, if one of them follows.
    fn qualifiers(&self) -> Tok {
        let mut n = 0;
        while matches!(self.raw(n), "const" | "async" | "unsafe" | "safe" | "default" | "final" | "extern" | "auto" | "gen") {
            n += 1;
            n += (self.raw(n - 1) == "extern" && self.kind(n) == Some(Kind::Str)) as Tok;
        }
        n
    }

    /// The item after its attributes and its visibility. @param from: where it begins; @param head: those.
    fn item_of(&mut self, from: Tok, mut head: Vec<Id>) -> Option<Id> {
        let before = self.qualifiers();
        match self.raw(before) {
            "fn" if self.kind(before + 1) == Some(Kind::Name) => {
                self.at += before + 1;
                return Some(self.function(from, head));
            }
            "impl" if self.at + before + 1 < self.end => {
                self.at += before + 1;
                return Some(self.implementation(from, head));
            }
            "trait" if self.is_name(before + 1) => {
                self.at += before + 1;
                return Some(self.trait_(from, head));
            }
            "mod" | "static" | "type" if before > 0 && self.kind(before + 1) == Some(Kind::Name) => self.at += before,
            "{" if before > 0 && (0..before).any(|n| self.raw(n) == "extern") => {
                self.at += before;
                let items = self.within(Self::items);
                head.extend(items);
                return Some(self.node(N::ExternBlock, NONE, from, &head));
            }
            _ => {}
        }
        match self.raw(0) {
            "struct" | "enum" if self.is_name(1) => Some(self.data(from, head)),
            "union" if self.is_name(1) && matches!(self.raw(2), "{" | "<" | "where") => Some(self.data(from, head)),
            "mod" if self.kind(1) == Some(Kind::Name) => {
                self.at += 1;
                let name = self.name();
                if self.eat(";") {
                    return Some(self.node(N::ModFile, name, from, &head));
                }
                let items = if self.opens(0) { self.within(Self::items) } else { vec![self.error()] };
                head.extend(items);
                Some(self.node(N::Mod, name, from, &head))
            }
            "use" if self.at + 1 < self.end => {
                self.at += 1;
                head.push(self.use_tree());
                self.expect(";");
                Some(self.node(N::Use, NONE, from, &head))
            }
            "extern" if self.raw(1) == "crate" => {
                self.at += 2;
                let name = self.name();
                if self.eat_word("as") {
                    let to = self.name();
                    head.push(self.node(N::Rename, to, to, &[]));
                }
                self.expect(";");
                Some(self.node(N::ExternCrate, name, from, &head))
            }
            "type" if self.kind(1) == Some(Kind::Name) => {
                self.at += 1;
                Some(self.alias(from, head))
            }
            "const" | "static" => self.constant(from, head),
            "macro_rules" if self.sees_at(1, "!") && self.kind(2) == Some(Kind::Name) && self.opens(3) => {
                self.at += 2;
                let name = self.name();
                let is_block = self.raw(0) == "{";
                head.push(self.group());
                if !is_block {
                    self.expect(";");
                }
                Some(self.node(N::MacroRules, name, from, &head))
            }
            "macro" if self.is_name(1) && self.opens(2) => {
                self.at += 1;
                let name = self.name();
                head.push(self.group());
                if self.opens(0) {
                    head.push(self.group());
                }
                Some(self.node(N::MacroRules, name, from, &head))
            }
            _ => self.macro_item(from, head),
        }
    }

    /// `path! { … }` as an item. @param from: where it begins; @param head: its attributes.
    fn macro_item(&mut self, from: Tok, mut head: Vec<Id>) -> Option<Id> {
        let start = self.at;
        let is_path = self.is_name(0) || self.sees("::") || matches!(self.raw(0), "crate" | "self" | "super");
        if !is_path {
            return None;
        }
        let path = self.path(false);
        if !self.sees("!") || !(self.opens(1)) {
            self.at = start;
            return None;
        }
        self.at += 1;
        let is_block = self.raw(0) == "{";
        head.push(path);
        head.push(self.group());
        if !is_block && self.at < self.end {
            self.expect(";");
        }
        Some(self.node(N::MacroCall, NONE, from, &head))
    }

    /// `X<T>: Bounds = T;` after `type`. @param from: where it begins; @param out: what it has already.
    fn alias(&mut self, from: Tok, mut out: Vec<Id>) -> Id {
        let name = self.name();
        self.generics(&mut out);
        if self.eat(":") {
            out.push(self.bounds());
        }
        self.conditions(&mut out);
        if self.eat("=") {
            out.push(self.ty());
        }
        self.conditions(&mut out);
        self.expect(";");
        self.node(N::Alias, name, from, &out)
    }

    /// A constant or a static. @param from: where it begins; @param out: what it has already.
    fn constant(&mut self, from: Tok, mut out: Vec<Id>) -> Option<Id> {
        let kind = if self.is("const") { N::Const } else { N::Static };
        let skip = 1 + (self.raw(1) == "mut") as Tok;
        if self.kind(skip) != Some(Kind::Name) || !self.sees_at(skip + 1, ":") && !self.sees_at(skip + 1, "=") {
            return None;
        }
        self.at += skip;
        let name = self.name();
        if self.eat(":") {
            out.push(self.ty());
        }
        if self.eat("=") {
            out.push(if self.is_brief { self.unread_value() } else { self.expr(0) });
        }
        if self.at < self.end {
            self.expect(";");
        }
        Some(self.node(kind, name, from, &out))
    }

    /// The value of a constant, left for later.
    fn unread_value(&mut self) -> Id {
        let from = self.at;
        while self.at < self.end && !self.sees(";") {
            self.at = if self.opens(0) { self.mate() + 1 } else { self.at + 1 };
        }
        self.at = self.at.min(self.end);
        self.node(N::Unread, NONE, from, &[])
    }

    /// The part of a use after `use`, or one in its braces.
    fn use_tree(&mut self) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        if self.eat("::") {
            out.push(self.node(N::Root, NONE, from, &[]));
        }
        loop {
            if self.sees("*") {
                self.at += 1;
                out.push(self.node(N::UseStar, NONE, from, &[]));
                break;
            }
            if self.raw(0) == "{" {
                let start = self.at;
                let trees = self.within(|p| p.separated(Self::use_tree));
                out.push(self.node(N::UseGroup, NONE, start, &trees));
                break;
            }
            let start = self.at;
            let name = self.name();
            if name == NONE {
                break;
            }
            out.push(self.node(N::Seg, name, start, &[]));
            if !self.eat("::") {
                break;
            }
        }
        if self.eat_word("as") {
            let to = self.name();
            out.push(self.node(N::Rename, to, to, &[]));
        }
        self.node(N::UseTree, NONE, from, &out)
    }

    /// A function after `fn`. @param from: where it begins; @param out: what it has already.
    fn function(&mut self, from: Tok, mut out: Vec<Id>) -> Id {
        let name = self.name();
        self.generics(&mut out);
        let start = self.at;
        if self.raw(0) == "(" {
            let params = self.within(|p| p.separated(Self::param));
            out.push(self.node(N::Params, NONE, start, &params));
        } else {
            self.fail();
        }
        self.returns(&mut out);
        self.conditions(&mut out);
        if self.raw(0) == "{" {
            out.push(if self.is_brief { self.unread_block() } else { self.block() });
        } else {
            self.expect(";");
        }
        self.node(N::Fn, name, from, &out)
    }

    /// A block, left for later.
    fn unread_block(&mut self) -> Id {
        let from = self.at;
        self.at = (self.mate() + 1).min(self.end);
        self.node(N::Unread, NONE, from, &[])
    }

    /// `-> T`, if it is next. @param out: where it goes.
    fn returns(&mut self, out: &mut Vec<Id>) {
        let from = self.at;
        if self.eat("->") {
            let ty = self.ty();
            out.push(self.node(N::Ret, NONE, from, &[ty]));
        }
    }

    /// One parameter of a function.
    fn param(&mut self) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        self.attributes(&mut out);
        let start = self.at;
        if self.eat("...") {
            return self.node(N::Error, start, from, &out);
        }
        let mut skip = self.sees("&") as Tok;
        skip += (skip == 1 && self.kind(skip) == Some(Kind::Lifetime)) as Tok;
        skip += (self.raw(skip) == "mut") as Tok;
        if self.raw(skip) == "self" && !self.sees_at(skip + 1, "::") {
            self.at += skip + 1;
            let is_typed = self.eat(":");
            if is_typed {
                out.push(self.ty());
            }
            return self.node(N::SelfParam, start + skip, start, &out);
        }
        if self.is_untyped_param() {
            out.push(self.ty());
            return self.node(N::Param, NONE, from, &out);
        }
        out.push(self.pattern_one());
        self.expect(":");
        out.push(self.ty());
        self.node(N::Param, NONE, from, &out)
    }

    /// Whether a parameter has a type and no name, as in a trait of the first edition.
    fn is_untyped_param(&self) -> bool {
        let mut n = 0;
        while self.at + n < self.end && !self.sees_at(n, ",") {
            if self.sees_at(n, "::") {
                n += 2;
                continue;
            }
            if self.sees_at(n, ":") {
                return false;
            }
            n = if self.opens(n) { self.tokens.mates[(self.at + n) as usize].saturating_sub(self.at) + 1 } else { n + 1 };
        }
        true
    }

    /// `<…>` after a name, if it is there. @param out: where it goes.
    fn generics(&mut self, out: &mut Vec<Id>) {
        let from = self.at;
        if !self.eat("<") {
            return;
        }
        let mut params = Vec::new();
        while self.at < self.end && !self.sees(">") {
            let start = self.at;
            let mut own = Vec::new();
            self.attributes(&mut own);
            if self.kind(0) == Some(Kind::Lifetime) {
                self.at += 1;
                if self.eat(":") {
                    self.bounds();
                }
            } else if self.eat_word("const") {
                let name = self.name();
                self.expect(":");
                own.push(self.ty());
                if self.eat("=") {
                    self.const_value();
                }
                params.push(self.node(N::ConstParam, name, start, &own));
            } else {
                let name = self.name();
                if self.eat(":") {
                    own.push(self.bounds());
                }
                if self.eat("=") {
                    own.push(self.ty());
                }
                params.push(self.node(N::TypeParam, name, start, &own));
            }
            if !self.eat(",") && !self.sees(">") {
                self.fail();
                self.at += 1;
            }
        }
        self.expect(">");
        out.push(self.node(N::Generics, NONE, from, &params));
    }

    /// `where …`, if it is next. @param out: where it goes.
    fn conditions(&mut self, out: &mut Vec<Id>) {
        let from = self.at;
        if !self.eat_word("where") {
            return;
        }
        let mut preds = Vec::new();
        while self.at < self.end && !self.sees(";") && !self.sees("=") && self.raw(0) != "{" {
            let start = self.at;
            if self.kind(0) == Some(Kind::Lifetime) {
                self.at += 1;
                self.expect(":");
                self.bounds();
            } else {
                self.binder();
                let ty = self.ty();
                self.expect(":");
                let bounds = self.bounds();
                preds.push(self.node(N::WherePred, NONE, start, &[ty, bounds]));
            }
            if !self.eat(",") {
                break;
            }
        }
        out.push(self.node(N::Where, NONE, from, &preds));
    }

    /// Goes past `for<'a>`.
    fn binder(&mut self) {
        if self.is("for") && self.sees_at(1, "<") {
            self.at += 1;
            self.generics(&mut Vec::new());
        }
    }

    /// Bounds with `+` between them.
    fn bounds(&mut self) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        loop {
            let start = self.at;
            if self.kind(0) == Some(Kind::Lifetime) {
                self.at += 1;
            } else if self.raw(0) == "(" {
                let inner = self.within(Self::bounds);
                out.push(inner);
            } else if self.is("use") && self.sees_at(1, "<") {
                self.at += 1;
                self.generics(&mut Vec::new());
            } else {
                self.binder();
                let is_maybe = self.eat("?");
                if self.sees("~") || self.raw(0) == "[" {
                    self.at += 1 + if self.opens(0) { 2 } else { 0 };
                }
                self.eat_word("const");
                self.eat_word("async");
                self.binder();
                if !self.starts_path() {
                    break;
                }
                let path = self.path(true);
                out.push(if is_maybe { self.node(N::MaybeBound, NONE, start, &[path]) } else { path });
            }
            if !self.eat("+") {
                break;
            }
        }
        self.node(N::Bounds, NONE, from, &out)
    }

    /// An `impl` after the word. @param from: where it begins; @param out: what it has already.
    fn implementation(&mut self, from: Tok, mut out: Vec<Id>) -> Id {
        if self.sees("<") && !self.is_qualified_self() {
            self.generics(&mut out);
        }
        self.eat_word("const");
        if self.eat("!") {
            out.push(self.node(N::Negative, NONE, from, &[]));
        }
        out.push(self.ty());
        if self.eat_word("for") {
            out.push(self.ty());
        }
        self.conditions(&mut out);
        self.members(&mut out);
        self.node(N::Impl, NONE, from, &out)
    }

    /// Whether the `<` that is next begins `<T as Trait>::Name` and not parameters.
    fn is_qualified_self(&self) -> bool {
        let is_params = self.sees_at(1, ">") || self.sees_at(1, "#") || self.kind(1) == Some(Kind::Lifetime) || self.raw(1) == "const" || self.is_name(1) && ["," , ">", ":", "="].iter().any(|s| self.sees_at(2, s)) && !self.sees_at(2, "::");
        !is_params
    }

    /// The items between the braces that are next. @param out: where they go.
    fn members(&mut self, out: &mut Vec<Id>) {
        if self.raw(0) == "{" {
            let items = self.within(Self::items);
            out.extend(items);
        } else {
            self.expect(";");
        }
    }

    /// A trait after the word. @param from: where it begins; @param out: what it has already.
    fn trait_(&mut self, from: Tok, mut out: Vec<Id>) -> Id {
        let name = self.name();
        self.generics(&mut out);
        if self.eat(":") {
            out.push(self.bounds());
        }
        self.conditions(&mut out);
        if self.eat("=") {
            out.push(self.bounds());
            self.conditions(&mut out);
        }
        self.members(&mut out);
        self.node(N::Trait, name, from, &out)
    }

    /// A struct, an enum or a union. @param from: where it begins; @param out: what it has already.
    fn data(&mut self, from: Tok, mut out: Vec<Id>) -> Id {
        let kind = match self.raw(0) {
            "struct" => N::Struct,
            "enum" => N::Enum,
            _ => N::Union,
        };
        self.at += 1;
        let name = self.name();
        self.generics(&mut out);
        self.conditions(&mut out);
        if kind == N::Enum {
            if self.raw(0) == "{" {
                let variants = self.within(|p| p.separated(Self::variant));
                out.extend(variants);
            } else {
                self.fail();
            }
            return self.node(kind, name, from, &out);
        }
        let is_block = self.raw(0) == "{";
        self.fields(&mut out);
        self.conditions(&mut out);
        if !is_block {
            self.expect(";");
        }
        self.node(kind, name, from, &out)
    }

    /// The fields in the brackets that are next, if some are. @param out: where they go.
    fn fields(&mut self, out: &mut Vec<Id>) {
        let start = self.at;
        match self.raw(0) {
            "{" => {
                let fields = self.within(|p| {
                    p.separated(|p| {
                        let from = p.at;
                        let mut own = Vec::new();
                        p.attributes(&mut own);
                        p.visibility(&mut own);
                        let name = p.name();
                        p.expect(":");
                        own.push(p.ty());
                        if p.eat("=") {
                            p.expr(0);
                        }
                        p.node(N::Field, name, from, &own)
                    })
                });
                out.push(self.node(N::Fields, NONE, start, &fields));
            }
            "(" => {
                let fields = self.within(|p| {
                    p.separated(|p| {
                        let from = p.at;
                        let mut own = Vec::new();
                        p.attributes(&mut own);
                        p.visibility(&mut own);
                        own.push(p.ty());
                        p.node(N::Field, NONE, from, &own)
                    })
                });
                out.push(self.node(N::TupleFields, NONE, start, &fields));
            }
            _ => {}
        }
    }

    /// One variant of an enum.
    fn variant(&mut self) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        self.attributes(&mut out);
        self.visibility(&mut out);
        let name = self.name();
        self.fields(&mut out);
        if self.eat("=") {
            self.expr(0);
        }
        self.node(N::Variant, name, from, &out)
    }

    /// Whether a path begins here.
    fn starts_path(&self) -> bool {
        self.is_name(0) || self.token(0).is_some_and(|token| token.is_path_word()) || self.sees("::") || self.sees("<") || self.is_part(true)
    }

    /// Whether what stood for a macro's variable begins here. @param is_type: whether it is a type.
    fn is_part(&self, is_type: bool) -> bool {
        self.kind(0) == Some(Kind::OpenPart) && (self.tokens.all[self.at as usize].source == TYPE_PART) == is_type
    }

    /// A type.
    fn ty(&mut self) -> Id {
        let from = self.at;
        if self.is_part(true) {
            let after = self.mate() + 1;
            let is_prefix = after + 1 < self.end && self.sees_at(after - self.at, "::");
            if !is_prefix {
                return self.within(Self::ty);
            }
        }
        if self.eat("&") {
            self.eat("&");
            let is_double = self.at == from + 2;
            if self.kind(0) == Some(Kind::Lifetime) {
                self.at += 1;
            }
            let kind = if self.eat_word("mut") { N::TRefMut } else { N::TRef };
            let inner = self.ty();
            let out = self.node(kind, NONE, from + is_double as Tok, &[inner]);
            return if is_double { self.node(N::TRef, NONE, from, &[out]) } else { out };
        }
        if self.eat("*") {
            let kind = if self.eat_word("mut") { N::TPtrMut } else { N::TPtr };
            self.eat_word("const");
            let inner = self.ty();
            return self.node(kind, NONE, from, &[inner]);
        }
        if self.eat("!") {
            return self.node(N::TNever, NONE, from, &[]);
        }
        if self.is("_") {
            self.at += 1;
            return self.node(N::TInfer, NONE, from, &[]);
        }
        if self.raw(0) == "[" {
            return self.within(|p| {
                let inner = p.ty();
                if p.eat(";") {
                    let len = p.expr(0);
                    return p.node(N::TArray, NONE, from, &[inner, len]);
                }
                p.node(N::TSlice, NONE, from, &[inner])
            });
        }
        if self.raw(0) == "(" {
            let close = self.mate();
            let is_tuple = close == self.at + 1 || self.has_comma(close);
            let parts = self.within(|p| p.separated(Self::ty));
            return if is_tuple || parts.len() != 1 { self.node(N::TTuple, NONE, from, &parts) } else { parts[0] };
        }
        self.binder();
        if self.is("dyn") && !self.sees_at(1, "::") || self.is("impl") {
            let kind = if self.is("dyn") { N::TDyn } else { N::TImpl };
            self.at += 1;
            let bounds = self.bounds();
            return self.node(kind, NONE, from, &[bounds]);
        }
        let before = self.qualifiers();
        if self.raw(before) == "fn" {
            self.at += before + 1;
            let start = self.at;
            let mut out = Vec::new();
            if self.raw(0) == "(" {
                let params = self.within(|p| p.separated(Self::fn_type_param));
                out.push(self.node(N::Params, NONE, start, &params));
            }
            self.returns(&mut out);
            return self.node(N::TFn, NONE, from, &out);
        }
        if !self.starts_path() {
            return self.error();
        }
        let path = self.path(true);
        if self.sees("!") && self.opens(1) {
            self.at += 1;
            let group = self.group();
            return self.node(N::TMacro, NONE, from, &[path, group]);
        }
        path
    }

    /// Whether a comma stands between here and a bracket, outside of others. @param close: the bracket.
    fn has_comma(&self, close: Tok) -> bool {
        let (mut at, mut depth) = (self.at + 1, 0);
        while at < close {
            match self.tokens.raw(self.tokens.all[at as usize]) {
                "," if depth == 0 => return true,
                "<" => depth += 1,
                ">" if depth > 0 && self.tokens.raw(self.tokens.all[at as usize - 1]) != "-" => depth -= 1,
                _ => {}
            }
            at = match self.tokens.kind(at) {
                Kind::Open | Kind::OpenPart => self.tokens.mates[at as usize].saturating_add(1),
                _ => at + 1,
            };
        }
        false
    }

    /// One parameter of a function's type, maybe with a name.
    fn fn_type_param(&mut self) -> Id {
        self.attributes(&mut Vec::new());
        if self.eat("...") {
            return self.node(N::Error, NONE, self.at - 3, &[]);
        }
        if self.kind(0) == Some(Kind::Name) && self.sees_at(1, ":") && !self.sees_at(1, "::") {
            self.at += 2;
            if self.eat("...") {
                return self.node(N::Error, NONE, self.at - 3, &[]);
            }
        }
        self.ty()
    }

    /// A path. @param is_type: whether `<` begins arguments without `::` before it.
    fn path(&mut self, is_type: bool) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        if self.is_part(true) {
            let ty = self.within(Self::ty);
            out.push(self.node(N::QSelf, NONE, from, &[ty]));
            self.expect("::");
        } else if self.eat("<") {
            let mut own = vec![self.ty()];
            if self.eat_word("as") {
                own.push(self.ty());
            }
            self.expect(">");
            out.push(self.node(N::QSelf, NONE, from, &own));
            self.expect("::");
        } else if self.eat("::") {
            out.push(self.node(N::Root, NONE, from, &[]));
        }
        loop {
            let start = self.at;
            let name = self.name();
            let mut args = Vec::new();
            if name != NONE {
                let has_colons = self.sees("::") && (self.sees_at(2, "<") || is_type && self.kind(2) == Some(Kind::Open) && self.raw(2) == "(");
                if has_colons {
                    self.at += 2;
                }
                if (has_colons || is_type) && self.sees("<") && !self.sees("<=") {
                    args.push(self.generic_args());
                } else if is_type && self.raw(0) == "(" {
                    args.push(self.fn_args());
                }
            }
            out.push(self.node(N::Seg, name, start, &args));
            let goes_on = name != NONE && self.sees("::") && self.kind(2) == Some(Kind::Name);
            if !goes_on {
                break;
            }
            self.at += 2;
        }
        self.node(N::Path, NONE, from, &out)
    }

    /// `(A, B) -> C` after `Fn`.
    fn fn_args(&mut self) -> Id {
        let from = self.at;
        let mut out = self.within(|p| p.separated(Self::ty));
        self.returns(&mut out);
        self.node(N::FnArgs, NONE, from, &out)
    }

    /// `<A, 'b, C = D, 3>`
    fn generic_args(&mut self) -> Id {
        let from = self.at;
        self.expect("<");
        let mut out = Vec::new();
        while self.at < self.end && !self.sees(">") {
            let start = self.at;
            if self.kind(0) == Some(Kind::Lifetime) {
                self.at += 1;
            } else if self.is_const_arg() {
                let value = self.const_value();
                out.push(self.node(N::ConstArg, NONE, start, &[value]));
            } else {
                let arg = self.type_arg();
                out.push(arg);
            }
            if !self.eat(",") && !self.sees(">") {
                self.fail();
                self.at += 1;
            }
        }
        self.expect(">");
        self.node(N::GenericArgs, NONE, from, &out)
    }

    /// A type among arguments, or what a name of the trait is there.
    fn type_arg(&mut self) -> Id {
        let start = self.at;
        let ty = self.ty();
        let last = self.out.nodes[ty as usize];
        let is_plain = last.kind == N::Path && self.at > start;
        if is_plain && (self.sees("=") || self.sees(":") && !self.sees("::")) {
            let is_bound = self.sees(":");
            self.at += 1;
            let value = match is_bound {
                true => self.bounds(),
                false if self.is_const_arg() => {
                    let value = self.const_value();
                    self.node(N::ConstArg, NONE, start, &[value])
                }
                false => self.ty(),
            };
            return self.node(N::AssocArg, start, start, &[ty, value]);
        }
        if is_plain && self.sees("+") {
            self.at += 1;
            let more = self.bounds();
            let bounds = self.node(N::Bounds, NONE, start, &[ty, more]);
            return self.node(N::TDyn, NONE, start, &[bounds]);
        }
        ty
    }

    /// Whether an argument that is a value and no type is next.
    fn is_const_arg(&self) -> bool {
        self.raw(0) == "{" || self.sees("-") || matches!(self.raw(0), "true" | "false") || matches!(self.kind(0), Some(Kind::Int | Kind::Char | Kind::Str | Kind::Byte | Kind::Float)) || self.is_part(false)
    }

    /// A value among arguments: a block, or a literal.
    fn const_value(&mut self) -> Id {
        if self.raw(0) == "{" { self.block() } else { self.expr(PREFIX) }
    }

    /// A pattern, maybe with `|`.
    fn pattern(&mut self) -> Id {
        let from = self.at;
        self.eat("|");
        let mut out = vec![self.pattern_one()];
        while self.sees("|") && !self.sees("||") {
            self.at += 1;
            out.push(self.pattern_one());
        }
        if out.len() == 1 { out[0] } else { self.node(N::POr, NONE, from, &out) }
    }

    /// The patterns between the brackets that are next.
    fn patterns(&mut self) -> Vec<Id> {
        self.within(|p| p.separated(Self::pattern))
    }

    /// A pattern without `|`.
    fn pattern_one(&mut self) -> Id {
        let from = self.at;
        if self.kind(0) == Some(Kind::OpenPart) && !self.is_part(true) {
            return self.within(Self::pattern);
        }
        if self.is("_") {
            self.at += 1;
            return self.node(N::PWild, NONE, from, &[]);
        }
        if self.sees("..") && !self.sees("..=") {
            self.at += 2;
            if self.starts_literal() || self.starts_path() {
                self.expr(PREFIX);
                return self.node(N::PLit, NONE, from, &[]);
            }
            return self.node(N::PRest, NONE, from, &[]);
        }
        if self.eat("&") {
            let is_double = self.eat("&");
            self.eat_word("mut");
            let inner = self.pattern_one();
            let out = self.node(N::PRef, NONE, from, &[inner]);
            return if is_double { self.node(N::PRef, NONE, from, &[out]) } else { out };
        }
        match self.raw(0) {
            "(" => {
                let close = self.mate();
                let is_tuple = close == self.at + 1 || self.has_comma(close) || self.sees_at(1, "..");
                let parts = self.patterns();
                return if is_tuple || parts.len() != 1 { self.node(N::PTuple, NONE, from, &parts) } else { parts[0] };
            }
            "[" => {
                let parts = self.patterns();
                return self.node(N::PSlice, NONE, from, &parts);
            }
            "ref" | "mut" => return self.binding(),
            "box" if self.is_name(1) || self.opens(1) => {
                self.at += 1;
                return self.pattern_one();
            }
            "const" if self.raw(1) == "{" => {
                self.at += 1;
                self.block();
                return self.node(N::PLit, NONE, from, &[]);
            }
            _ => {}
        }
        if self.starts_literal() || self.sees("..=") {
            self.range_pattern();
            return self.node(N::PLit, from, from, &[]);
        }
        if !self.starts_path() {
            return self.error();
        }
        let is_binding = self.is_name(0) && !self.sees_at(1, "::") && !matches!(self.raw(1), "(" | "{") && !(self.sees_at(1, "!") && self.opens(2)) && !self.sees_at(1, "..");
        if is_binding {
            return self.binding();
        }
        let path = self.path(false);
        if self.sees("!") && self.opens(1) {
            self.at += 1;
            let group = self.group();
            return self.node(N::PMacro, NONE, from, &[path, group]);
        }
        match self.raw(0) {
            "(" => {
                let mut out = vec![path];
                out.extend(self.patterns());
                self.node(N::PTupleStruct, NONE, from, &out)
            }
            "{" => {
                let mut out = vec![path];
                let fields = self.within(|p| p.separated(Self::field_pattern));
                out.extend(fields);
                self.node(N::PStruct, NONE, from, &out)
            }
            _ if self.sees("..") => {
                self.range_pattern();
                self.node(N::PLit, NONE, from, &[path])
            }
            _ => self.node(N::PPath, NONE, from, &[path]),
        }
    }

    /// Whether a literal is next.
    fn starts_literal(&self) -> bool {
        let is_minus = self.sees("-") as Tok;
        matches!(self.kind(is_minus), Some(Kind::Int | Kind::Float | Kind::Str | Kind::Bytes | Kind::CStr | Kind::Char | Kind::Byte | Kind::Doc)) || matches!(self.raw(0), "true" | "false")
    }

    /// Goes past a literal, a range of them, or the rest of one.
    fn range_pattern(&mut self) {
        if self.starts_literal() {
            self.at += 1 + self.sees("-") as Tok;
        }
        if self.eat("..=") || self.eat("...") || self.eat("..") {
            if self.starts_literal() {
                self.at += 1 + self.sees("-") as Tok;
            } else if self.starts_path() {
                self.path(false);
            } else if self.kind(0) == Some(Kind::OpenPart) {
                self.within(|p| p.expr(0));
            }
        }
    }

    /// `ref mut x @ p`
    fn binding(&mut self) -> Id {
        let from = self.at;
        self.eat_word("ref");
        self.eat_word("mut");
        let name = self.name();
        let mut out = Vec::new();
        if self.eat("@") {
            out.push(self.pattern_one());
        }
        self.node(N::PBind, name, from, &out)
    }

    /// `x: p`, `x`, `ref x` or `..` in a struct's pattern.
    fn field_pattern(&mut self) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        self.attributes(&mut out);
        if self.eat("..") {
            return self.node(N::PRest, NONE, from, &out);
        }
        let is_named = matches!(self.kind(0), Some(Kind::Name | Kind::Int)) && self.sees_at(1, ":") && !self.sees_at(1, "::");
        if is_named {
            let name = self.at;
            self.at += 2;
            out.push(self.pattern());
            return self.node(N::PField, name, from, &out);
        }
        let inner = self.binding();
        let name = self.out.nodes[inner as usize].tok;
        out.push(inner);
        self.node(N::PField, name, from, &out)
    }

    /// The block that is next.
    fn block(&mut self) -> Id {
        let from = self.at;
        if self.kind(0) == Some(Kind::OpenPart) {
            return self.within(|p| p.expr(0));
        }
        if self.raw(0) != "{" {
            return self.error();
        }
        let out = self.within(Self::statements);
        self.node(N::Block, NONE, from, &out)
    }

    /// The statements to the end; the last is what the block gives if it is an expression without a semicolon.
    fn statements(&mut self) -> Vec<Id> {
        let mut out = Vec::new();
        self.attributes_within();
        while self.at < self.end {
            let before = self.at;
            if self.eat(";") {
                continue;
            }
            out.push(self.statement());
            if self.at == before {
                out.push(self.error());
            }
        }
        out
    }

    /// Goes past the attributes that a block has within itself.
    fn attributes_within(&mut self) {
        while self.sees("#!") && self.opens(2) {
            self.at += 2;
            self.at = (self.mate() + 1).min(self.end);
        }
    }

    /// One statement.
    fn statement(&mut self) -> Id {
        let from = self.at;
        let mut head = Vec::new();
        self.attributes(&mut head);
        if self.eat_word("let") {
            head.push(self.pattern());
            if self.eat(":") {
                head.push(self.ty());
            }
            if self.eat("=") {
                head.push(self.expr(0));
                let start = self.at;
                if self.eat_word("else") {
                    let block = self.block();
                    head.push(self.node(N::Else, NONE, start, &[block]));
                }
            }
            if self.at < self.end {
                self.expect(";");
            }
            return self.node(N::Let, NONE, from, &head);
        }
        self.at = from;
        if self.starts_item() {
            if let Some(item) = self.item() {
                return item;
            }
        }
        self.attributes(&mut Vec::new());
        let is_block = self.is_block_like();
        let expr = if is_block { self.block_statement() } else { self.expr(0) };
        if self.eat(";") {
            head.push(expr);
            return self.node(N::Semi, NONE, from, &head);
        }
        let is_macro_block = self.out.nodes[expr as usize].kind == N::MacroCall && self.tokens.raw(self.tokens.all[self.at as usize - 1]) == "}";
        if self.at < self.end && !is_block && !is_macro_block {
            self.fail();
        }
        if head.is_empty() {
            return expr;
        }
        head.push(expr);
        let kind = if self.at < self.end { N::Semi } else { N::Block };
        self.node(kind, NONE, from, &head)
    }

    /// Whether an item and no expression is next, after attributes.
    fn starts_item(&self) -> bool {
        let mut n = 0;
        while self.sees_at(n, "#") && self.opens(n + 1) {
            n = self.tokens.mates[(self.at + n + 1) as usize].saturating_sub(self.at) + 1;
        }
        let next = self.raw(n + 1);
        match self.raw(n) {
            "pub" | "fn" | "struct" | "enum" | "trait" | "use" | "mod" | "type" | "impl" | "static" if next != "move" && next != "|" => true,
            "union" | "macro" => self.is_name(n + 1),
            "macro_rules" => next == "!",
            "const" => next != "{" && next != "|",
            "unsafe" => matches!(next, "fn" | "impl" | "trait" | "extern" | "mod"),
            "extern" => true,
            "async" => next == "fn" || next == "unsafe",
            _ => false,
        }
    }

    /// Whether an expression that needs no semicolon is next.
    fn is_block_like(&self) -> bool {
        let n = if self.kind(0) == Some(Kind::Lifetime) && self.sees_at(1, ":") { 2 } else { 0 };
        match self.raw(n) {
            "{" | "if" | "match" | "loop" | "while" => true,
            "for" => !self.sees_at(n + 1, "<"),
            "unsafe" | "const" => self.raw(n + 1) == "{",
            _ => false,
        }
    }

    /// An expression that ends with its block, unless `.` or `?` follows.
    fn block_statement(&mut self) -> Id {
        let from = self.at;
        let first = self.primary();
        if (self.sees(".") && !self.sees("..")) || self.sees("?") {
            let first = self.postfix(from, first);
            return self.infix(from, first, 0);
        }
        first
    }

    /// An expression. @param min: how tightly an operator has to hold.
    fn expr(&mut self, min: u8) -> Id {
        let from = self.at;
        self.attributes(&mut Vec::new());
        let first = self.prefix();
        self.infix(from, first, min)
    }

    /// An expression in which `{` begins a block.
    fn condition(&mut self) -> Id {
        let is_bare = std::mem::replace(&mut self.is_bare, true);
        let out = self.expr(0);
        self.is_bare = is_bare;
        out
    }

    /// Whether an expression begins here.
    fn starts_expr(&self) -> bool {
        match self.kind(0) {
            None | Some(Kind::Close | Kind::ClosePart) => false,
            Some(Kind::Open) => self.raw(0) != "{" || !self.is_bare,
            Some(Kind::Punct) => matches!(self.raw(0), "-" | "!" | "&" | "*" | "|" | "<" | "#") || self.sees("::") || self.sees(".."),
            Some(Kind::Name) => !matches!(self.raw(0), "else" | "as" | "in" | "where"),
            _ => true,
        }
    }

    /// The operators after an expression. @param from: where it begins; @param first: the expression; @param min: how tightly an operator has to hold.
    fn infix(&mut self, from: Tok, mut first: Id, min: u8) -> Id {
        loop {
            let at = self.at;
            if self.is("as") && min <= CAST {
                self.at += 1;
                let ty = self.ty();
                first = self.node(N::Cast, at, from, &[first, ty]);
                continue;
            }
            if self.kind(0) != Some(Kind::Punct) || self.sees("=>") {
                return first;
            }
            if self.sees("..") {
                if min > RANGE {
                    return first;
                }
                self.at += 2 + self.sees_at(2, "=") as Tok;
                let mut out = vec![first];
                if self.starts_expr() {
                    out.push(self.expr(RANGE + 1));
                }
                first = self.node(N::Range, at, from, &out);
                continue;
            }
            let operator = OPERATORS.iter().find(|(signs, _)| self.sees(signs));
            let is_assign = match operator {
                Some((signs, 6..)) => self.sees_at(signs.len() as Tok, "=") && self.tokens.all[(self.at + signs.len() as Tok - 1) as usize].is_glued(),
                _ => false,
            };
            if is_assign || operator.is_none() && self.sees("=") {
                if min > ASSIGN {
                    return first;
                }
                self.at += if is_assign { operator.map_or(0, |(signs, _)| signs.len() as Tok) + 1 } else { 1 };
                let value = self.expr(ASSIGN);
                first = self.node(if is_assign { N::AssignOp } else { N::Assign }, at, from, &[first, value]);
                continue;
            }
            let Some((signs, tightness)) = operator.filter(|(_, tightness)| *tightness >= min) else { return first };
            self.at += signs.len() as Tok;
            let second = self.expr(tightness + 1);
            first = self.node(N::Binary, at, from, &[first, second]);
        }
    }

    /// An expression with what stands before it.
    fn prefix(&mut self) -> Id {
        let from = self.at;
        if self.sees("..") {
            self.at += 2 + self.sees_at(2, "=") as Tok;
            let out: Vec<Id> = if self.starts_expr() { vec![self.expr(RANGE + 1)] } else { Vec::new() };
            return self.node(N::Range, from, from, &out);
        }
        let kind = match self.raw(0) {
            "-" => N::Neg,
            "!" => N::Not,
            "*" => N::Deref,
            "&" => {
                let is_double = self.sees("&&");
                self.at += 1 + is_double as Tok;
                let is_raw = self.is("raw") && matches!(self.raw(1), "const" | "mut") && !self.sees_at(2, ".");
                self.at += is_raw as Tok;
                let kind = if self.eat_word("mut") { N::AddrOfMut } else { N::AddrOf };
                if is_raw {
                    self.eat_word("const");
                }
                let inner = self.expr(PREFIX);
                let out = self.node(kind, from, from + is_double as Tok, &[inner]);
                return if is_double { self.node(N::AddrOf, from, from, &[out]) } else { out };
            }
            _ => {
                let first = self.primary();
                return self.postfix(from, first);
            }
        };
        self.at += 1;
        let inner = self.expr(PREFIX);
        self.node(kind, from, from, &[inner])
    }

    /// What follows an expression directly. @param from: where it begins; @param first: the expression.
    fn postfix(&mut self, from: Tok, mut first: Id) -> Id {
        loop {
            let at = self.at;
            if self.eat("?") {
                first = self.node(N::Try, at, from, &[first]);
            } else if self.raw(0) == "(" {
                let mut out = vec![first];
                out.extend(self.arguments());
                first = self.node(N::Call, at, from, &out);
            } else if self.raw(0) == "[" {
                let index = self.within(|p| p.expr(0));
                first = self.node(N::Index, at, from, &[first, index]);
            } else if self.sees(".") && !self.sees("..") {
                self.at += 1;
                first = self.member(from, first);
            } else {
                return first;
            }
        }
    }

    /// The arguments between the brackets that are next.
    fn arguments(&mut self) -> Vec<Id> {
        self.within(|p| p.separated(|p| p.expr(0)))
    }

    /// What follows a dot. @param from: where the expression begins; @param base: what is before the dot.
    fn member(&mut self, from: Tok, base: Id) -> Id {
        let at = self.at;
        if self.eat_word("await") {
            return self.node(N::Await, at, from, &[base]);
        }
        match self.kind(0) {
            Some(Kind::Float) => {
                self.at += 1;
                let has_two = self.tokens.text(at).split_once('.').is_some_and(|(_, second)| !second.is_empty());
                let first = self.node(N::FieldOf, at, from, &[base]);
                if has_two { self.node(N::FieldOf, at, from, &[first]) } else { first }
            }
            Some(Kind::Int) => {
                self.at += 1;
                self.node(N::FieldOf, at, from, &[base])
            }
            Some(Kind::Name) => {
                self.at += 1;
                let mut out = vec![base];
                if self.sees("::") && self.sees_at(2, "<") {
                    self.at += 2;
                    out.push(self.generic_args());
                }
                if self.raw(0) == "(" {
                    out.extend(self.arguments());
                    return self.node(N::Method, at, from, &out);
                }
                self.node(N::FieldOf, at, from, &[base])
            }
            _ => {
                self.fail();
                base
            }
        }
    }

    /// Expressions after one another, with commas or semicolons between them.
    fn list(&mut self) -> Vec<Id> {
        let mut out = Vec::new();
        while self.at < self.end {
            let before = self.at;
            let is_named = self.kind(0) == Some(Kind::Name) && self.sees_at(1, "=") && !self.sees_at(1, "==") && !self.sees_at(1, "=>");
            if is_named {
                self.at += 2;
            }
            out.push(self.expr(0));
            if self.at < self.end && !self.eat(",") && !self.eat(";") {
                self.fail();
                self.at = self.at.max(before + 1);
            }
        }
        out
    }

    /// An expression without anything before or after it.
    fn primary(&mut self) -> Id {
        let from = self.at;
        match self.kind(0) {
            None => return self.error(),
            Some(Kind::OpenPart) if !self.is_part(true) => return self.within(|p| p.expr(0)),
            Some(Kind::Lifetime) if self.sees_at(1, ":") => {
                self.at += 2;
                return self.labelled(from);
            }
            Some(Kind::Int | Kind::Float | Kind::Str | Kind::Bytes | Kind::CStr | Kind::Char | Kind::Byte | Kind::Doc) => {
                self.at += 1;
                return self.node(N::Lit, from, from, &[]);
            }
            _ => {}
        }
        if self.sees("|") {
            return self.closure(from);
        }
        match self.raw(0) {
            "(" => {
                let close = self.mate();
                let is_tuple = close == self.at + 1 || self.tokens.raw(self.tokens.all[close as usize - 1]) == ",";
                let parts = self.arguments();
                if is_tuple || parts.len() != 1 { self.node(N::Tuple, from, from, &parts) } else { parts[0] }
            }
            "[" => self.within(|p| {
                let mut out = Vec::new();
                while p.at < p.end {
                    let before = p.at;
                    out.push(p.expr(0));
                    if p.eat(";") {
                        out.push(p.expr(0));
                        return p.node(N::Repeat, from, from, &out);
                    }
                    if p.at < p.end {
                        p.expect(",");
                    }
                    p.at = p.at.max(before + 1);
                }
                p.node(N::Array, from, from, &out)
            }),
            "{" => self.block(),
            "true" | "false" => {
                self.at += 1;
                self.node(N::Lit, from, from, &[])
            }
            "if" | "match" | "loop" | "while" | "for" => self.labelled(from),
            "unsafe" | "const" if self.raw(1) == "{" => {
                self.at += 1;
                self.block()
            }
            "async" | "gen" if self.raw(1) == "{" || self.raw(1) == "move" && self.raw(2) == "{" => {
                self.at += 1;
                self.eat_word("move");
                let block = self.block();
                self.node(N::AsyncBlock, from, from, &[block])
            }
            "move" | "static" | "async" | "const" => {
                self.at += 1;
                self.primary_after_word(from)
            }
            "return" | "break" | "continue" | "yield" | "become" if !self.is_name_here() => self.jump(from),
            "let" => {
                self.at += 1;
                let pattern = self.pattern();
                self.expect("=");
                let value = self.expr(CAST - 7);
                self.node(N::LetCond, from, from, &[pattern, value])
            }
            "_" => {
                self.at += 1;
                self.node(N::Underscore, from, from, &[])
            }
            _ if self.starts_path() => self.path_expr(from),
            _ => self.error(),
        }
    }

    /// Whether `yield` or `become` is a name after all.
    fn is_name_here(&self) -> bool {
        matches!(self.raw(0), "yield" | "become") && (self.kind(1) == Some(Kind::Punct) || self.opens(1) || self.kind(1).is_none())
    }

    /// A closure after one of its words. @param from: where it begins.
    fn primary_after_word(&mut self, from: Tok) -> Id {
        while self.eat_word("move") || self.eat_word("async") || self.eat_word("static") {}
        if self.sees("|") { self.closure(from) } else { self.error() }
    }

    /// `return e`, `break 'a e`, `continue 'a`. @param from: where it begins.
    fn jump(&mut self, from: Tok) -> Id {
        let kind = match self.raw(0) {
            "break" => N::Break,
            "continue" => N::Continue,
            _ => N::Return,
        };
        self.at += 1;
        let mut tok = NONE;
        if self.kind(0) == Some(Kind::Lifetime) && !self.sees_at(1, ":") {
            tok = self.at;
            self.at += 1;
        }
        let out: Vec<Id> = if kind != N::Continue && self.starts_expr() { vec![self.expr(0)] } else { Vec::new() };
        self.node(kind, tok, from, &out)
    }

    /// `|a, b: T| -> R { … }`. @param from: where it begins.
    fn closure(&mut self, from: Tok) -> Id {
        let start = self.at;
        let mut params = Vec::new();
        if !self.eat("||") {
            self.at += 1;
            while self.at < self.end && !self.sees("|") {
                let begin = self.at;
                let mut own = Vec::new();
                self.attributes(&mut own);
                own.push(self.pattern_one());
                if self.eat(":") {
                    own.push(self.ty());
                }
                params.push(self.node(N::Param, NONE, begin, &own));
                if !self.eat(",") && !self.sees("|") {
                    self.fail();
                    self.at += 1;
                }
            }
            self.expect("|");
        }
        let mut out = vec![self.node(N::Params, NONE, start, &params)];
        self.returns(&mut out);
        let body = self.expr(0);
        out.push(body);
        self.node(N::Closure, start, from, &out)
    }

    /// `if`, `match`, a loop or a block, after its label. @param from: where it begins.
    fn labelled(&mut self, from: Tok) -> Id {
        let tok = if self.at > from { from } else { NONE };
        match self.raw(0) {
            "if" => {
                self.at += 1;
                let cond = self.condition();
                let block = self.block();
                let mut out = vec![cond, block];
                if self.eat_word("else") {
                    let start = self.at;
                    out.push(if self.is("if") { self.labelled(start) } else { self.block() });
                }
                self.node(N::If, tok, from, &out)
            }
            "match" => {
                self.at += 1;
                let mut out = vec![self.condition()];
                if self.raw(0) == "{" {
                    let arms = self.within(Self::arms);
                    out.extend(arms);
                } else {
                    self.fail();
                }
                self.node(N::Match, tok, from, &out)
            }
            "loop" => {
                self.at += 1;
                let block = self.block();
                self.node(N::Loop, tok, from, &[block])
            }
            "while" => {
                self.at += 1;
                let cond = self.condition();
                let block = self.block();
                self.node(N::While, tok, from, &[cond, block])
            }
            "for" => {
                if self.sees_at(1, "<") {
                    self.binder();
                    return self.primary_after_word(from);
                }
                self.at += 1;
                let pattern = self.pattern();
                if !self.eat_word("in") {
                    self.fail();
                }
                let iter = self.condition();
                let block = self.block();
                self.node(N::For, tok, from, &[pattern, iter, block])
            }
            _ => {
                let block = self.block();
                self.out.nodes[block as usize].tok = tok;
                block
            }
        }
    }

    /// The arms of `select!`, each as a match on what its future gives.
    fn select(&mut self) -> Id {
        let (start, mut out) = (self.at, Vec::new());
        if self.is("biased") && self.eat_word("biased") {
            self.expect(";");
        }
        while self.at < self.end {
            let from = self.at;
            if self.is_name(0) && self.sees_at(1, "=>") || self.is("else") {
                self.at += 1;
            } else {
                let pattern = self.pattern();
                self.expect("=");
                let value = self.expr(0);
                let mut own = vec![pattern];
                if self.sees(",") && self.raw(1) == "if" {
                    self.at += 2;
                    let cond = self.expr(0);
                    out.push(cond);
                }
                let value = self.node(N::Await, NONE, from, &[value]);
                self.expect("=>");
                let is_block = self.raw(0) == "{";
                own.push(if is_block { self.block_statement() } else { self.expr(0) });
                let arm = self.node(N::Arm, NONE, from, &own);
                out.push(self.node(N::Match, NONE, from, &[value, arm]));
                self.end_arm(is_block);
                self.at = self.at.max(from + 1);
                continue;
            }
            self.expect("=>");
            let is_block = self.raw(0) == "{";
            out.push(if is_block { self.block_statement() } else { self.expr(0) });
            self.end_arm(is_block);
            self.at = self.at.max(from + 1);
        }
        self.node(N::Select, NONE, start, &out)
    }

    /// What stands after an arm. @param is_block: whether it ends with a block.
    fn end_arm(&mut self, is_block: bool) {
        if !self.eat(",") && self.at < self.end && !is_block {
            self.fail();
        }
    }

    /// The arms of a match, to the end.
    fn arms(&mut self) -> Vec<Id> {
        let mut out = Vec::new();
        while self.at < self.end {
            let from = self.at;
            let mut own = Vec::new();
            self.attributes(&mut own);
            if self.at >= self.end {
                break;
            }
            own.push(self.pattern());
            let start = self.at;
            if self.eat_word("if") {
                let cond = self.expr(0);
                own.push(self.node(N::Guard, NONE, start, &[cond]));
            }
            self.expect("=>");
            let is_block = self.raw(0) == "{";
            own.push(if is_block { self.block_statement() } else { self.expr(0) });
            out.push(self.node(N::Arm, NONE, from, &own));
            self.end_arm(is_block);
            self.at = self.at.max(from + 1);
        }
        out
    }

    /// A path as an expression, with a macro's input or a struct's fields. @param from: where it begins.
    fn path_expr(&mut self, from: Tok) -> Id {
        let path = self.path(false);
        if self.sees("!") && self.opens(1) {
            self.at += 1;
            let group = self.group();
            return self.node(N::MacroCall, NONE, from, &[path, group]);
        }
        if self.raw(0) == "{" && !self.is_bare && self.is_struct_body() {
            let mut out = vec![path];
            let fields = self.within(|p| p.separated(Self::field_init));
            out.extend(fields);
            return self.node(N::StructLit, NONE, from, &out);
        }
        path
    }

    /// Whether the braces that are next hold a struct's fields.
    fn is_struct_body(&self) -> bool {
        let is_named = matches!(self.kind(1), Some(Kind::Name | Kind::Int)) && (self.sees_at(2, ":") && !self.sees_at(2, "::") || self.sees_at(2, ",") || self.raw(2) == "}");
        self.raw(1) == "}" || self.sees_at(1, "..") || self.sees_at(1, "#") || is_named
    }

    /// `x: e`, `x` or `..e` in a struct.
    fn field_init(&mut self) -> Id {
        let from = self.at;
        let mut out = Vec::new();
        self.attributes(&mut out);
        if self.eat("..") {
            if self.at < self.end {
                out.push(self.expr(0));
            }
            return self.node(N::Base, NONE, from, &out);
        }
        let name = self.at;
        self.at += 1;
        if self.eat(":") {
            out.push(self.expr(0));
        }
        self.node(N::FieldInit, name, from, &out)
    }
}
