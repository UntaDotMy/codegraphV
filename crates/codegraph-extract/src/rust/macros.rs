//! Macros by example: what `macro_rules!` makes of its input. Every token that comes out still says where it was written.

use super::exact;
use super::lex::{Kind, Source, Tok, Token, Tokens, NONE, TYPE_PART};
use super::parse::{part_end, Part};
use std::collections::HashSet;
use std::sync::Arc;

/// The most tokens one macro may make.
const LIMIT: usize = 400_000;

/// A run of tokens.
type Run = (Tok, Tok);

/// A macro's rules.
#[derive(Clone)]
pub struct Rules {
    pub tokens: Arc<Tokens>,
    /// For each rule its pattern and what it gives.
    rules: Vec<(Run, Run)>,
}

/// What a variable of a macro stands for.
#[derive(Clone)]
enum Bound {
    One(Part, Run),
    Many(Vec<Bound>),
}

/// The variables of a macro: the token that names each, and what it stands for.
type Bounds = Vec<(Tok, Bound)>;

/// A piece of a pattern or of what a macro gives.
enum Piece {
    /// `$x:expr`, or `$x`
    Variable(Tok, Part),
    /// `$( … ) , *`: what is repeated, the sign between, and `*`, `+` or `?`.
    Repeated(Run, Option<Run>, u8),
    /// `$crate`
    Crate,
    Plain,
}

impl Rules {
    /// @param tokens: the tokens it is written in; @param groups: its brackets: one with all rules, or, for `macro`, a pattern and what it gives.
    pub fn new(tokens: &Arc<Tokens>, groups: &[Run]) -> Rules {
        // @param run: a bracket with what is in it.
        let inside = |run: Run| (run.0 + 1, run.1 - 1);
        let mut rules = Vec::new();
        match groups {
            [pattern, body] => rules.push((inside(*pattern), inside(*body))),
            [all] => {
                let (mut at, end) = inside(*all);
                while at < end && tokens.kind(at) == Kind::Open {
                    let pattern = (at, tokens.mates[at as usize] + 1);
                    let body = pattern.1 + 2;
                    if body >= end || tokens.kind(body) != Kind::Open {
                        break;
                    }
                    let after = tokens.mates[body as usize] + 1;
                    rules.push((inside(pattern), inside((body, after))));
                    at = after + (after < end && tokens.text(after) == ";") as Tok;
                }
            }
            _ => {}
        }
        Rules { tokens: Arc::clone(tokens), rules }
    }

    /// What the macro gives for an input; nothing where no rule fits. @param input: the tokens the input stands in; @param range: which of them; @param mark: the number of this expansion.
    pub fn expand(&self, input: &Tokens, range: Run, mark: u32) -> Option<Tokens> {
        self.rules.iter().find_map(|(pattern, body)| {
            let mut bounds = Vec::new();
            let end = Matcher { rules: &self.tokens, input }.sequence(*pattern, range, &mut bounds)?;
            if end != range.1 {
                return None;
            }
            let mut writer = Writer::new(&self.tokens, input, mark);
            writer.write(*body, &bounds)?;
            writer.out.all = exact(writer.out.all);
            writer.out.pair().then_some(writer.out)
        })
    }
}

/// The piece that begins at a token, and where the next one does. @param tokens: the tokens; @param at: where; @param end: where the run ends.
fn piece(tokens: &Tokens, at: Tok, end: Tok) -> (Piece, Tok) {
    let is_variable = tokens.kind(at) == Kind::Punct && tokens.text(at) == "$" && at + 1 < end;
    if !is_variable {
        return (Piece::Plain, at + 1);
    }
    let next = at + 1;
    if tokens.kind(next) == Kind::Open && tokens.text(next) == "(" {
        let close = tokens.mates[next as usize];
        // @param at: a token.
        let sign = |at: Tok| if at < end { tokens.text(at).as_bytes()[0] } else { 0 };
        let mut after = close + 1;
        let is_sign = matches!(sign(after), b'*' | b'+' | b'?') && !matches!(sign(after + 1), b'*' | b'+');
        let mut between = None;
        if !is_sign {
            let start = after;
            while after < end && !(after > start && matches!(sign(after), b'*' | b'+' | b'?')) {
                after += 1;
            }
            between = Some((start, after));
        }
        return (Piece::Repeated((next + 1, close), between, sign(after)), (after + 1).min(end));
    }
    if tokens.kind(next) != Kind::Name {
        return (Piece::Plain, at + 1);
    }
    if tokens.text(next) == "crate" {
        return (Piece::Crate, next + 1);
    }
    let part = if next + 2 < end && tokens.text(next + 1) == ":" { part_of(tokens.text(next + 2)) } else { None };
    match part {
        Some(part) => (Piece::Variable(next, part), next + 3),
        None => (Piece::Variable(next, Part::Token), next + 1),
    }
}

/// @param word: the word after the colon of a variable.
fn part_of(word: &str) -> Option<Part> {
    Some(match word {
        "expr" | "expr_2021" => Part::Expression,
        "ty" => Part::Type,
        "pat" | "pat_param" => Part::Pattern,
        "path" => Part::Path,
        "item" => Part::Item,
        "stmt" => Part::Statement,
        "block" => Part::Block,
        "vis" => Part::Visibility,
        "meta" => Part::Meta,
        "tt" => Part::Token,
        "ident" => Part::Name,
        "lifetime" => Part::Lifetime,
        "literal" => Part::Literal,
        _ => return None,
    })
}

/// Holds a macro's input against a pattern.
struct Matcher<'t> {
    rules: &'t Tokens,
    input: &'t Tokens,
}

impl Matcher<'_> {
    /// Where the input that fits ends. @param pattern: the pattern; @param input: the input; @param bounds: what its variables stand for.
    fn sequence(&self, pattern: Run, input: Run, bounds: &mut Bounds) -> Option<Tok> {
        let (mut at, mut here) = (pattern.0, input.0);
        while at < pattern.1 {
            if here < input.1 && self.input.kind(here) == Kind::Doc && self.rules.text(at) == "#" && at + 1 < pattern.1 && self.rules.text(at + 1) == "[" {
                let close = self.rules.mates[at as usize + 1];
                bounds.push(self.documentation((at + 2, close), here)?);
                here += 1;
                at = close + 1;
                continue;
            }
            let (piece, next) = piece(self.rules, at, pattern.1);
            match piece {
                Piece::Variable(name, part) => {
                    let end = part_end(self.input, (here, input.1), part)?;
                    bounds.push((name, Bound::One(part, (here, end))));
                    here = end;
                }
                Piece::Repeated(inner, between, sign) => here = self.repeated(inner, between, sign, (here, input.1), bounds)?,
                Piece::Plain | Piece::Crate => {
                    let is_same = here < input.1 && self.is_same(at, here);
                    if !is_same {
                        return None;
                    }
                    if self.rules.kind(at) == Kind::Open {
                        let (close, end) = (self.rules.mates[at as usize], self.input.mates[here as usize]);
                        let inner = self.sequence((at + 1, close), (here + 1, end), bounds)?;
                        if inner != end {
                            return None;
                        }
                        here = end + 1;
                        at = close + 1;
                        continue;
                    }
                    here += 1;
                }
            }
            at = next;
        }
        Some(here)
    }

    /// What the variable of an attribute stands for where a comment is, which is `#[doc = "…"]`. @param pattern: what the attribute's brackets hold; @param here: the comment.
    fn documentation(&self, pattern: Run, here: Tok) -> Option<(Tok, Bound)> {
        // @param part: what the comment stands for.
        let whole = |part| Bound::One(part, (here, here + 1));
        let is_named = pattern.0 + 2 < pattern.1 && self.rules.text(pattern.0) == "doc" && self.rules.text(pattern.0 + 1) == "=";
        match piece(self.rules, if is_named { pattern.0 + 2 } else { pattern.0 }, pattern.1) {
            (Piece::Variable(name, Part::Expression | Part::Literal | Part::Token), end) if is_named && end == pattern.1 => Some((name, whole(Part::Literal))),
            (Piece::Variable(name, Part::Meta), end) if end == pattern.1 => Some((name, whole(Part::Meta))),
            (Piece::Repeated(inner, None, _), end) if end == pattern.1 => match piece(self.rules, inner.0, inner.1) {
                (Piece::Variable(name, Part::Token), end) if end == inner.1 => Some((name, Bound::Many(vec![whole(Part::Token)]))),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether a token of the pattern is the one of the input. @param at: the first; @param here: the second.
    fn is_same(&self, at: Tok, here: Tok) -> bool {
        self.rules.text(at) == self.input.text(here) && !matches!(self.input.kind(here), Kind::OpenPart | Kind::ClosePart)
    }

    /// Where a repeated part of the input ends. @param pattern: what is repeated; @param between: the sign between two; @param sign: how often it may be; @param input: the input; @param bounds: what the variables stand for.
    fn repeated(&self, pattern: Run, between: Option<Run>, sign: u8, input: Run, bounds: &mut Bounds) -> Option<Tok> {
        if let (Some((name, part)), None, b'*' | b'+') = (only_variable(self.rules, pattern), between, sign) {
            let mut all = Vec::with_capacity(if part == Part::Token { (input.1 - input.0) as usize } else { 0 });
            let mut here = input.0;
            while let Some(end) = part_end(self.input, (here, input.1), part).filter(|end| here < input.1 && *end > here) {
                all.push(Bound::One(part, (here, end)));
                here = end;
            }
            if sign == b'+' && all.is_empty() {
                return None;
            }
            bounds.push((name, Bound::Many(all)));
            return Some(here);
        }
        let mut found: Vec<Bounds> = Vec::new();
        let mut here = input.0;
        loop {
            let mut start = here;
            if let Some((from, to)) = between.filter(|_| !found.is_empty()) {
                let is_there = (from..to).all(|at| start + (at - from) < input.1 && self.is_same(at, start + (at - from)));
                if !is_there {
                    break;
                }
                start += to - from;
            }
            if start >= input.1 {
                break;
            }
            let mut own = Vec::new();
            let Some(end) = self.sequence(pattern, (start, input.1), &mut own) else { break };
            if end == here {
                break;
            }
            here = end;
            found.push(own);
            if sign == b'?' {
                break;
            }
        }
        if sign == b'+' && found.is_empty() {
            return None;
        }
        for name in variables(self.rules, pattern) {
            let text = self.rules.text(name);
            let all = found.iter().filter_map(|own| own.iter().find(|(n, _)| self.rules.text(*n) == text).map(|(_, bound)| bound.clone()));
            bounds.push((name, Bound::Many(all.collect())));
        }
        Some(here)
    }
}

/// The variable that a run is, if it is nothing more. @param tokens: the tokens; @param run: which of them.
fn only_variable(tokens: &Tokens, run: Run) -> Option<(Tok, Part)> {
    match (run.0 < run.1).then(|| piece(tokens, run.0, run.1))? {
        (Piece::Variable(name, part), end) if end == run.1 => Some((name, part)),
        _ => None,
    }
}

/// The variables in a run, also the ones in brackets. @param tokens: the tokens; @param run: which of them.
fn variables(tokens: &Tokens, run: Run) -> Vec<Tok> {
    (run.0..run.1).filter(|at| *at + 1 < run.1 && tokens.text(*at) == "$" && tokens.kind(*at + 1) == Kind::Name).map(|at| at + 1).collect()
}

/// Writes what a macro gives.
struct Writer<'t> {
    rules: &'t Tokens,
    input: &'t Tokens,
    out: Tokens,
    /// Where the rules' texts are among the sources of what is written.
    sources: Vec<u16>,
    mark: u32,
}

impl Writer<'_> {
    /// @param rules: the macro's tokens; @param input: the input's; @param mark: the number of this expansion.
    fn new<'t>(rules: &'t Tokens, input: &'t Tokens, mark: u32) -> Writer<'t> {
        let mut out = Tokens { sources: input.sources.clone(), ..Tokens::default() };
        // @param source: a text that tokens are of.
        let mut place = |source: &Source| match out.sources.iter().position(|s| s.file == source.file && Arc::ptr_eq(&s.text, &source.text)) {
            Some(at) => at as u16,
            None => {
                out.sources.push(source.clone());
                out.sources.len() as u16 - 1
            }
        };
        let sources = rules.sources.iter().map(&mut place).collect();
        Writer { rules, input, out, sources, mark }
    }

    /// @param body: what the macro gives; @param bounds: what its variables stand for.
    fn write(&mut self, body: Run, bounds: &[(Tok, Bound)]) -> Option<()> {
        let mut at = body.0;
        while at < body.1 {
            let (found, next) = piece(self.rules, at, body.1);
            match found {
                Piece::Variable(name, _) => {
                    let text = self.rules.text(name);
                    match bounds.iter().rev().find(|(n, _)| self.rules.text(*n) == text) {
                        Some((_, Bound::One(part, run))) => self.part(*part, *run),
                        Some((_, Bound::Many(_))) => return None,
                        None => (at..=name).for_each(|at| self.plain(at)),
                    }
                    at = name + 1;
                    continue;
                }
                Piece::Repeated(inner, None, _) if self.write_all(inner, bounds) => {}
                Piece::Repeated(inner, between, _) => {
                    let used: HashSet<&str> = variables(self.rules, inner).into_iter().map(|name| self.rules.text(name)).collect();
                    let many: Vec<(Tok, &Vec<Bound>)> = bounds
                        .iter()
                        .filter_map(|(name, bound)| match bound {
                            Bound::Many(all) if used.contains(self.rules.text(*name)) => Some((*name, all)),
                            _ => None,
                        })
                        .collect();
                    let count = many.iter().map(|(_, all)| all.len()).max()?;
                    for turn in 0..count {
                        if let Some(between) = between.filter(|_| turn > 0) {
                            (between.0..between.1).for_each(|at| self.plain(at));
                        }
                        let mut own: Bounds = bounds.iter().filter(|(_, bound)| matches!(bound, Bound::One(..))).cloned().collect();
                        own.extend(many.iter().filter_map(|(name, all)| Some((*name, all.get(turn)?.clone()))));
                        self.write(inner, &own)?;
                    }
                }
                Piece::Crate => {
                    let end = self.rules.all[at as usize + 1].end;
                    self.plain(at);
                    let last = self.out.all.last_mut()?;
                    *last = last.as_name(end);
                }
                Piece::Plain => self.plain(at),
            }
            if self.out.all.len() > LIMIT {
                return None;
            }
            at = next;
        }
        Some(())
    }

    /// Writes all that a variable stands for, if a repeated part is nothing more than that; whether it is. @param inner: what is repeated; @param bounds: what the macro's variables stand for.
    fn write_all(&mut self, inner: Run, bounds: &[(Tok, Bound)]) -> bool {
        let Some((name, _)) = only_variable(self.rules, inner) else { return false };
        let text = self.rules.text(name);
        let Some((_, Bound::Many(all))) = bounds.iter().rev().find(|(n, _)| self.rules.text(*n) == text) else { return false };
        if !all.iter().all(|bound| matches!(bound, Bound::One(..))) {
            return false;
        }
        for bound in all {
            if let Bound::One(part, run) = bound {
                self.part(*part, *run);
            }
        }
        true
    }

    /// Writes a token of the macro itself. @param at: the token.
    fn plain(&mut self, at: Tok) {
        let token = self.rules.all[at as usize];
        let source = if matches!(token.kind, Kind::OpenPart | Kind::ClosePart) { token.source } else { self.sources[token.source as usize] };
        let mark = if token.mark == 0 { self.mark } else { token.mark };
        self.out.all.push(token.taken_from(source, mark));
    }

    /// Writes what a variable stands for. @param part: what it is; @param run: its tokens in the input.
    fn part(&mut self, part: Part, run: Run) {
        let tokens = &self.input.all[run.0 as usize..run.1 as usize];
        let is_closed = !matches!(part, Part::Expression | Part::Type) || run.1 - run.0 == 1 && part == Part::Expression || run.0 < run.1 && self.input.kind(run.0) == Kind::OpenPart && self.input.mates[run.0 as usize] == run.1 - 1;
        if is_closed {
            self.out.all.extend_from_slice(tokens);
            return;
        }
        let source = if part == Part::Type { TYPE_PART } else { 0 };
        let first = tokens.first().map_or(0, |t| t.start);
        let bracket = Token::unwritten(Kind::OpenPart, source, first);
        self.out.all.push(bracket);
        self.out.all.extend_from_slice(tokens);
        self.out.all.push(Token::unwritten(Kind::ClosePart, source, first));
    }
}

impl Tokens {
    /// The run as text, with a space between tokens: for tests and messages. @param run: which tokens.
    pub fn joined(&self, run: Run) -> String {
        let mut out = String::new();
        for at in run.0..run.1 {
            let token = self.all[at as usize];
            out.push_str(match token.kind {
                Kind::OpenPart => "«",
                Kind::ClosePart => "»",
                _ => self.raw(token),
            });
            if !token.is_glued() && at + 1 < run.1 {
                out.push(' ');
            }
        }
        out
    }

    /// The whole run.
    pub fn run(&self) -> Run {
        (0, self.all.len() as Tok)
    }

    /// Whether a run is not empty and no bracket in it lacks its other one. @param at: a token.
    pub fn mate(&self, at: Tok) -> Option<Tok> {
        self.mates.get(at as usize).copied().filter(|mate| *mate != NONE)
    }
}

#[cfg(test)]
mod tests {
    use super::super::lex::tokens;
    use super::*;

    /// What a macro makes of an input. @param rules: its rules in brackets; @param input: the input.
    fn expand(rules: &str, input: &str) -> Option<String> {
        let mut rules = tokens(&Arc::from(format!("macro_rules! x {rules}")), 1)?;
        rules.pair().then_some(())?;
        let rules = Arc::new(rules);
        let mut input = tokens(&Arc::from(format!("x! {{ {input}\n}}")), 2)?;
        input.pair().then_some(())?;
        let out = Rules::new(&rules, &[(3, rules.run().1)]).expand(&input, (3, input.run().1 - 1), 1)?;
        Some(out.joined(out.run()))
    }

    #[test]
    fn rules_are_followed() {
        for (rules, input, out) in [
            ("{ ($e:expr) => { f($e) }; }", "1 + 2", Some("f ( « 1 + 2 » )")),
            ("{ ($($k:ident = $v:expr),* $(,)?) => { [$(($k, $v)),*] } }", "a = 1, b = g(2, 3),", Some("[ ( a , 1 ) , ( b , « g ( 2 , 3 ) » ) ]")),
            ("{ (a $x:tt) => { 1 }; (b $($x:tt)*) => { 2 $($x)* } }", "b c [d]", Some("2 c [ d ]")),
            ("{ ($t:ty, $n:ident) => { fn $n() -> $t { $crate::x::<$t>() } } }", "Vec<Vec<u8>>, r#in", Some("fn r#in ( )-> « Vec < Vec < u8 >> » { $crate::x::< « Vec < Vec < u8 >> » >() }")),
            ("{ ($($a:ident: [$($b:expr),*]);*) => { $($a($($b + $a),*))* } }", "x: [1, 2]; y: []", Some("x ( 1 + x , 2 + x ) y ( )")),
            ("{ ($v:vis fn $n:ident) => { $v struct $n; } }", "fn a", Some("struct a ;")),
            ("{ ($($x:tt)+) => { 1 } }", "", None),
            ("{ ($(#[$m:meta])+ $n:ident) => { $(#[$m])+ fn $n() {} }; ($n:ident) => { x!(/// a\n $n) } }", "/// b\n a", Some("#[/// b] fn a() {}")),
            ("{ ($(#[$m:meta])+ $n:ident) => { $(#[$m])+ fn $n() {} }; ($n:ident) => { x!(/// a\n $n) } }", "a", Some("x ! ( /// a a )")),
            ("{ ($(#[doc = $d:expr])* $(#[$($a:tt)*])* $n:ident) => { [$($d)*] $n } }", "/// b\n a", Some("[/// b] a")),
            ("{ (#[$m:meta] $($i:item)*) => { $(#[cfg($m)] $i)* } }", "#[all(any(a = \"b\", c), d,)] mod x; fn y() {}", Some("#[cfg(all(any(a = \"b\", c), d,))] mod x; #[cfg(all(any(a = \"b\", c), d,))] fn y() {}")),
            ("{ ($a:literal $b:lifetime $p:pat => $s:block) => { match $a { $p => $s } } }", "-1 'a Some(x) | None => { 2 }", Some("match - 1 { Some ( x ) | None => { 2 } }")),
        ] {
            let found = expand(rules, input).map(|text| text.replace(' ', ""));
            assert_eq!(found, out.map(|text| text.replace(' ', "")), "{rules} of {input}");
        }
    }
}
