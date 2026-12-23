//! The types that JSDoc comments write, put where TypeScript has them: `/** @param {Suite} suite */ function run(suite) {}` reads as `function run(suite: Suite) {}`.
//! No line moves: what is added to a line is kept as a range of its own, and the types that `@typedef` and `@import` name go behind the last line.

use crate::tsast::{self, Ast, Field, Id, K};

/// One tag of a comment.
struct Tag {
    name: String,
    body: String,
}

/// A parameter or a property.
struct Named {
    /// `options.depth` for a property of a parameter.
    path: String,
    ty: Option<String>,
    is_optional: bool,
    is_rest: bool,
}

/// What a comment says of a function.
#[derive(Default)]
struct Signature {
    templates: Vec<String>,
    this: Option<String>,
    params: Vec<Named>,
    returns: Option<String>,
}

/// What a comment says of the code after it.
#[derive(Default)]
struct Doc {
    own: Signature,
    overloads: Vec<Signature>,
    ty: Option<String>,
    satisfies: Option<String>,
    extends: Option<String>,
    /// The types it names.
    named: Vec<String>,
}

/// The table of a JavaScript file with the types of its comments written out; none when they write none.
/// @param ast: the table of the file as it is.
pub fn typed(ast: &Ast) -> Option<Ast> {
    let mut docs = docs_of(ast);
    // @param docs: the comments and where they are.
    let parsed = |docs: &[(usize, Doc)]| {
        let (text, ranges) = written_out(ast, docs)?;
        let table = ["typescript", "tsx"].into_iter().find_map(|language| tsast::read_whole(language, &text));
        Some(table.map(|table| table.with_added(ranges)))
    };
    parsed(&docs)?.or_else(|| {
        docs.iter_mut().for_each(|(_, doc)| doc.drop_what_is_no_type());
        parsed(&docs)?
    })
}

/// What the comments of a file say, each with the byte it ends at. @param ast: the table of the file.
fn docs_of(ast: &Ast) -> Vec<(usize, Doc)> {
    ast.docs().iter().map(|(start, end)| (*end as usize, read(ast.source.get(*start as usize..*end as usize).unwrap_or("")))).collect()
}

/// The text of a file with its types written out, and the ranges in it that the file itself does not have. @param ast: the table of the file; @param docs: what its comments say.
fn written_out(ast: &Ast, docs: &[(usize, Doc)]) -> Option<(String, Vec<(u32, u32)>)> {
    let source = &*ast.source;
    let mut out = Writer { ast, added: Vec::new() };
    let mut named: Vec<String> = Vec::new();
    for (i, (end, doc)) in docs.iter().enumerate() {
        named.extend(doc.named.iter().cloned());
        let at = after_blanks(source, *end);
        let is_last = docs.get(i + 1).is_none_or(|(_, next)| next.is_empty()) || ast.docs().get(i + 1).is_none_or(|(start, _)| *start as usize > at);
        if !doc.is_empty() && is_last {
            out.write(doc, &ast.starting_at(at));
        }
    }
    if out.added.is_empty() && named.is_empty() {
        return None;
    }
    let is_module = ["import ", "export ", "module.exports", "exports.", "require("].iter().any(|mark| source.contains(mark));
    let behind: String = named.iter().map(|ty| if is_module && !ty.starts_with("import") { format!("\nexport {ty};") } else { format!("\n{ty};") }).collect();
    let mut added = out.added;
    added.sort_by_key(|(at, _)| *at);
    let mut text = String::with_capacity(source.len() + behind.len() + added.iter().map(|(_, t)| t.len()).sum::<usize>());
    let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(added.len());
    let mut from = 0;
    for (at, what) in &added {
        text.push_str(source.get(from..*at)?);
        ranges.push((text.len() as u32, (text.len() + what.len()) as u32));
        text.push_str(what);
        from = *at;
    }
    text.push_str(source.get(from..)?);
    text.push_str(&behind);
    Some((text, ranges))
}

/// Where the code after a comment starts: past blanks and further comments. @param source: the text; @param at: where the comment ends.
fn after_blanks(source: &str, mut at: usize) -> usize {
    loop {
        let rest = source.get(at..).unwrap_or("");
        let trimmed = rest.trim_start();
        at += rest.len() - trimmed.len();
        let skipped = match trimmed.get(..2) {
            Some("//") => trimmed.find('\n').unwrap_or(trimmed.len()),
            Some("/*") => trimmed.find("*/").map_or(trimmed.len(), |end| end + 2),
            _ => return at,
        };
        at += skipped;
    }
}

/// Writes types into a file.
struct Writer<'a> {
    ast: &'a Ast,
    /// What to add, and before which byte.
    added: Vec<(usize, String)>,
}

impl Writer<'_> {
    /// @param at: the byte it goes before; @param text: what to add.
    fn add(&mut self, at: usize, text: impl Into<String>) {
        self.added.push((at, text.into()));
    }

    /// Write out what a comment says. @param doc: the comment; @param nodes: what starts after it, the outermost first.
    fn write(&mut self, doc: &Doc, nodes: &[Id]) {
        let ast = self.ast;
        if let Some(cast) = nodes.iter().copied().find(|n| ast.kind(*n) == K::Paren) {
            if let Some((word, ty)) = doc.ty.as_ref().map(|t| ("as", t)).or_else(|| doc.satisfies.as_ref().map(|t| ("satisfies", t))) {
                let (start, end) = ast.range(cast);
                self.add(start + 1, "(");
                self.add(end - 1, format!(") {word} {ty}"));
                return;
            }
        }
        if let Some(function) = nodes.iter().find_map(|n| self.held(*n, tsfunction)) {
            if !doc.own.is_empty() {
                self.signature(&doc.own, function);
            }
            self.overloads(&doc.overloads, function, nodes);
        } else if let Some(class) = nodes.iter().find_map(|n| self.held(*n, |kind| matches!(kind, K::ClassDeclaration | K::ClassExpression))) {
            self.class(doc, class);
        }
        if let Some(ty) = &doc.ty {
            self.variable(ty, nodes);
        }
    }

    /// The function or class that a node is, declares or assigns. @param node: the node; @param is_wanted: tells by the kind.
    fn held(&self, node: Id, is_wanted: impl Fn(K) -> bool) -> Option<Id> {
        let ast = self.ast;
        let mut at = node;
        loop {
            let kind = ast.kind(at);
            if is_wanted(kind) {
                return Some(at);
            }
            at = match kind {
                K::ExportStatement => ast.child(at, Field::Declaration).or_else(|| ast.child(at, Field::Value))?,
                K::LexicalDeclaration | K::VariableDeclaration => ast.child_of(at, K::VariableDeclarator)?,
                K::VariableDeclarator | K::Pair | K::JsField => ast.child(at, Field::Value)?,
                K::ExpressionStatement | K::ReturnStatement | K::Paren => ast.children(at).next()?,
                K::Assignment => ast.child(at, Field::Right)?,
                _ => return None,
            };
        }
    }

    /// The types of a function's parameters and of what it returns. @param said: what the comment says; @param function: the function.
    fn signature(&mut self, said: &Signature, function: Id) {
        let ast = self.ast;
        let name = ast.child(function, Field::Name).map_or("", |n| ast.text(n));
        let returns = said.returns.as_ref().filter(|_| name != "constructor" && !ast.has(function, K::WordSet));
        let Some(list) = ast.child(function, Field::Parameters) else {
            let Some(only) = ast.child(function, Field::Parameter) else { return };
            let (start, end) = ast.range(only);
            self.add(start, format!("{}(", said.type_parameters()));
            let ty = said.type_of(ast.text(only), 0, false).map_or(String::new(), |(ty, mark)| format!("{mark}: {ty}"));
            self.add(end, format!("{ty}){}", returns.map_or(String::new(), |r| format!(": {r}"))));
            return;
        };
        let (start, end) = ast.range(list);
        let templates = said.type_parameters();
        if !templates.is_empty() {
            self.add(start, templates);
        }
        if let Some(this) = &said.this {
            let is_alone = ast.children(list).next().is_none();
            self.add(start + 1, format!("this: {this}{}", if is_alone { "" } else { ", " }));
        }
        for (index, param) in ast.children(list).enumerate() {
            let (inner, has_value) = match ast.kind(param) {
                K::AssignmentPattern => (ast.child(param, Field::Left).unwrap_or(param), true),
                K::RestPattern => (ast.children(param).next().unwrap_or(param), false),
                _ => (param, false),
            };
            let name = if ast.kind(inner) == K::Identifier { ast.text(inner) } else { "" };
            let Some((ty, mark)) = said.type_of(name, index, ast.kind(param) == K::RestPattern) else { continue };
            self.add(ast.range(inner).1, format!("{}: {ty}", if has_value || name.is_empty() { "" } else { mark }));
        }
        if let Some(returns) = returns {
            self.add(end, format!(": {returns}"));
        }
    }

    /// The signatures that `@overload` lists, before the function itself. @param overloads: the signatures; @param function: the function; @param nodes: what starts after the comment.
    fn overloads(&mut self, overloads: &[Signature], function: Id, nodes: &[Id]) {
        let ast = self.ast;
        let Some(name) = ast.child(function, Field::Name) else { return };
        let is_method = ast.kind(function) == K::MethodDefinition;
        if !is_method && ast.kind(function) != K::FunctionDeclaration {
            return;
        }
        let Some(first) = nodes.iter().copied().find(|n| *n == function || ast.kind(*n) == K::ExportStatement) else { return };
        let word = match (is_method, ast.kind(first)) {
            (true, _) if ast.has(function, K::WordStatic) => "static ",
            (true, _) => "",
            (false, K::ExportStatement) if ast.has(first, K::WordDefault) => "export default function ",
            (false, K::ExportStatement) => "export function ",
            (false, _) => "function ",
        };
        for said in overloads {
            let params: Vec<String> = said.this.iter().map(|this| format!("this: {this}")).chain(said.written_params()).collect();
            let returns = said.returns.as_deref().filter(|_| ast.text(name) != "constructor").map_or(String::new(), |r| format!(": {r}"));
            self.add(ast.range(first).0, format!("{word}{}{}({}){returns}; ", ast.text(name), said.type_parameters(), params.join(", ")));
        }
    }

    /// A class's type parameters, and the type arguments of the class it extends. @param doc: the comment; @param class: the class.
    fn class(&mut self, doc: &Doc, class: Id) {
        let ast = self.ast;
        let templates = doc.own.type_parameters();
        if !templates.is_empty() {
            let at = ast.child(class, Field::Name).map_or_else(|| ast.range(class).0 + "class".len(), |name| ast.range(name).1);
            self.add(at, templates);
        }
        let args = doc.extends.as_ref().and_then(|ty| ty.find('<').and_then(|at| ty.get(at..)));
        if let (Some(args), Some(heritage)) = (args, ast.child_of(class, K::ClassHeritage)) {
            self.add(ast.range(heritage).1, args);
        }
    }

    /// The type of a variable, a field, a property or a parameter. @param ty: the type; @param nodes: what starts after the comment.
    fn variable(&mut self, ty: &str, nodes: &[Id]) {
        let ast = self.ast;
        for node in nodes.iter().copied() {
            let node = if ast.kind(node) == K::ExportStatement { ast.child(node, Field::Declaration).unwrap_or(node) } else { node };
            match ast.kind(node) {
                K::LexicalDeclaration | K::VariableDeclaration => {
                    let name = ast.child_of(node, K::VariableDeclarator).and_then(|d| ast.child(d, Field::Name));
                    if let Some(name) = name {
                        self.add(ast.range(name).1, format!(": {ty}"));
                    }
                    return;
                }
                K::JsField => {
                    if let Some(name) = ast.child(node, Field::Property) {
                        self.add(ast.range(name).1, format!(": {ty}"));
                    }
                    return;
                }
                K::MethodDefinition if ast.has(node, K::WordGet) => {
                    if let Some(list) = ast.child(node, Field::Parameters) {
                        self.add(ast.range(list).1, format!(": {ty}"));
                    }
                    return;
                }
                K::ExpressionStatement => {
                    let Some(inner) = ast.children(node).next() else { return };
                    match ast.kind(inner) {
                        K::Assignment => {
                            if let Some(value) = ast.child(inner, Field::Right) {
                                self.cast(value, ty);
                            }
                        }
                        K::Member => self.add(ast.range(inner).1, format!(" = (undefined) as {ty}")),
                        _ => {}
                    }
                    return;
                }
                K::Pair => {
                    if let Some(value) = ast.child(node, Field::Value) {
                        self.cast(value, ty);
                    }
                    return;
                }
                K::Identifier if ast.kind(ast.parent(node)) == K::FormalParameters => {
                    self.add(ast.range(node).1, format!(": {ty}"));
                    return;
                }
                _ => {}
            }
        }
    }

    /// @param value: an expression; @param ty: the type it is said to have.
    fn cast(&mut self, value: Id, ty: &str) {
        if ty.strip_prefix("typeof ").is_some_and(|name| name.trim() == self.ast.text(value)) {
            return;
        }
        let (start, end) = self.ast.range(value);
        self.add(start, "(");
        self.add(end, format!(") as {ty}"));
    }
}

/// Whether a node is a function whose types a comment can say. @param kind: its kind.
fn tsfunction(kind: K) -> bool {
    matches!(kind, K::FunctionDeclaration | K::GeneratorDeclaration | K::FunctionExpression | K::GeneratorExpression | K::ArrowFunction | K::MethodDefinition)
}

impl Signature {
    fn is_empty(&self) -> bool {
        self.templates.is_empty() && self.this.is_none() && self.returns.is_none() && self.params.iter().all(|p| p.ty.is_none())
    }

    /// `<T, U extends V,>`, or nothing.
    fn type_parameters(&self) -> String {
        if self.templates.is_empty() { String::new() } else { format!("<{},>", self.templates.join(", ")) }
    }

    /// A parameter's type, and `?` if a call may leave it out. @param name: its name, empty for a pattern; @param index: its place; @param is_rest: whether it takes all that is left.
    fn type_of(&self, name: &str, index: usize, is_rest: bool) -> Option<(String, &'static str)> {
        let own: Vec<&Named> = self.params.iter().filter(|p| !p.path.contains('.')).collect();
        let param = own.iter().copied().find(|p| !name.is_empty() && p.path == name).or_else(|| own.get(index).copied().filter(|_| name.is_empty()))?;
        let ty = self.whole(param)?;
        if is_rest {
            return Some((if param.is_rest { format!("({ty})[]") } else { ty }, ""));
        }
        Some((ty, if param.is_optional { "?" } else { "" }))
    }

    /// A parameter's type with the properties that are listed for it. @param param: the parameter.
    fn whole(&self, param: &Named) -> Option<String> {
        let has_own = param.ty.as_deref().is_some_and(|ty| !matches!(ty, "any" | "object" | "any[]"));
        if has_own {
            return param.ty.clone();
        }
        let listed = members(&self.params, &param.path);
        match (listed, param.ty.as_deref()) {
            (Some(listed), Some("any[]")) => Some(format!("{listed}[]")),
            (Some(listed), _) => Some(listed),
            (None, ty) => ty.map(str::to_string),
        }
    }

    /// The parameters as TypeScript has them.
    fn written_params(&self) -> impl Iterator<Item = String> + '_ {
        self.params.iter().filter(|p| !p.path.contains('.')).map(|p| {
            let ty = self.whole(p).unwrap_or_else(|| "any".to_string());
            match (p.is_rest, p.is_optional) {
                (true, _) => format!("...{}: ({ty})[]", p.path),
                (false, true) => format!("{}?: {ty}", p.path),
                (false, false) => format!("{}: {ty}", p.path),
            }
        })
    }
}

/// `{ a: A, b?: B }` of the properties listed under a name, or none. @param all: the parameters or properties; @param under: the name.
fn members(all: &[Named], under: &str) -> Option<String> {
    // @param p: a name.
    let below = |p: &&Named| {
        let rest = if under.is_empty() { Some(p.path.as_str()) } else { p.path.strip_prefix(under).and_then(|r| r.strip_prefix("[]").unwrap_or(r).strip_prefix('.')) };
        rest.is_some_and(|r| !r.is_empty() && !r.contains('.'))
    };
    let listed: Vec<String> = all
        .iter()
        .filter(below)
        .map(|p| {
            let name = p.path.rsplit('.').next().unwrap_or("").trim_end_matches("[]");
            let nested = p.ty.as_deref().is_none_or(|ty| matches!(ty, "any" | "object")).then(|| members(all, &p.path)).flatten();
            let ty = nested.or_else(|| p.ty.clone()).unwrap_or_else(|| "any".to_string());
            format!("{name}{}: {ty}", if p.is_optional { "?" } else { "" })
        })
        .collect();
    (!listed.is_empty()).then(|| format!("{{ {} }}", listed.join(", ")))
}

impl Doc {
    /// Put `any` where a comment has something in a type's place that is no type. The names of its types stay.
    fn drop_what_is_no_type(&mut self) {
        for said in self.overloads.iter_mut().chain([&mut self.own]) {
            let params = said.params.iter_mut().filter_map(|p| p.ty.as_mut());
            params.chain(said.this.as_mut()).chain(said.returns.as_mut()).filter(|ty| !is_type(ty)).for_each(|ty| *ty = "any".to_string());
            for template in said.templates.iter_mut().filter(|t| !is_statement(&format!("type A<{t}> = any;"))) {
                template.truncate(template.find([' ', '=']).unwrap_or(template.len()));
            }
        }
        for ty in [&mut self.ty, &mut self.satisfies, &mut self.extends] {
            *ty = ty.take().filter(|ty| is_type(ty));
        }
        self.named = std::mem::take(&mut self.named).into_iter().filter_map(whole_or_any).collect();
    }

    /// Whether it says nothing of the code after it.
    fn is_empty(&self) -> bool {
        self.own.is_empty() && self.overloads.is_empty() && self.ty.is_none() && self.satisfies.is_none() && self.extends.is_none()
    }
}

/// @param ty: what stands in a type's place.
fn is_type(ty: &str) -> bool {
    is_statement(&format!("type A = {ty};"))
}

/// @param text: what is to be a TypeScript statement.
fn is_statement(text: &str) -> bool {
    tsast::read_whole("typescript", text).is_some()
}

/// A named type as it is if it can be read, else as `any`. @param named: `type A = …` or an import.
fn whole_or_any(named: String) -> Option<String> {
    if is_statement(&named) {
        return Some(named);
    }
    let name = named.strip_prefix("type ")?.split([' ', '<']).next()?;
    Some(format!("type {name} = any"))
}

/// Read a comment. @param comment: the comment as it stands.
fn read(comment: &str) -> Doc {
    let mut doc = Doc::default();
    let tags = tags(comment);
    let mut i = 0;
    while i < tags.len() {
        let tag = &tags[i];
        i += 1;
        match tag.name.as_str() {
            "typedef" | "callback" => {
                let mut said = Signature { templates: std::mem::take(&mut doc.own.templates), ..Signature::default() };
                while i < tags.len() && !matches!(tags[i].name.as_str(), "typedef" | "callback" | "import") {
                    said.take(&tags[i]);
                    i += 1;
                }
                doc.named.extend(named_type(tag, &said));
            }
            "import" => {
                let what = tag.body.split_whitespace().collect::<Vec<_>>().join(" ");
                let end = what.rfind(['"', '\'']).map_or(0, |at| at + 1);
                if end > 0 && what.contains("from") {
                    doc.named.push(format!("import type {}", what.get(..end).unwrap_or("")));
                }
            }
            "overload" => {
                let mut said = Signature::default();
                while i < tags.len() && tags[i].name != "overload" {
                    said.take(&tags[i]);
                    i += 1;
                }
                doc.overloads.push(said);
            }
            "type" => doc.ty = doc.ty.take().or_else(|| type_of(&tag.body).0.map(|t| t.text)),
            "satisfies" => doc.satisfies = type_of(&tag.body).0.map(|t| t.text),
            "extends" | "augments" => doc.extends = type_of(&tag.body).0.map(|t| t.text),
            _ => doc.own.take(tag),
        }
    }
    doc
}

impl Signature {
    /// @param tag: a tag that may say something of a function.
    fn take(&mut self, tag: &Tag) {
        match tag.name.as_str() {
            "param" | "arg" | "argument" | "property" | "prop" => {
                let (ty, rest) = type_of(&tag.body);
                let rest = rest.trim_start();
                let (name, in_brackets) = match rest.strip_prefix('[') {
                    Some(inner) => (inner.split([']', '=']).next().unwrap_or("").trim(), true),
                    None => (rest.split(|c: char| c.is_whitespace()).next().unwrap_or(""), false),
                };
                let is_path = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | '[' | ']'));
                if is_path {
                    let (is_optional, is_rest) = ty.as_ref().map_or((false, false), |t| (t.is_optional, t.is_rest));
                    self.params.push(Named { path: name.to_string(), ty: ty.map(|t| t.text), is_optional: is_optional || in_brackets, is_rest });
                }
            }
            "returns" | "return" => self.returns = self.returns.take().or_else(|| type_of(&tag.body).0.map(|t| t.text)),
            "this" => self.this = type_of(&tag.body).0.map(|t| t.text),
            "template" => self.templates.extend(templates(&tag.body)),
            _ => {}
        }
    }
}

/// The type that `@typedef` or `@callback` names. @param tag: the tag; @param said: the tags that belong to it.
fn named_type(tag: &Tag, said: &Signature) -> Option<String> {
    let (ty, rest) = type_of(&tag.body);
    let name: String = rest.trim_start().chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$')).collect();
    if name.is_empty() {
        return None;
    }
    let value = if tag.name == "callback" {
        format!("({}) => {}", said.written_params().collect::<Vec<_>>().join(", "), said.returns.as_deref().unwrap_or("any"))
    } else {
        let own = ty.map(|t| t.text);
        let is_open = own.as_deref().is_none_or(|t| matches!(t, "any" | "object" | "any[]"));
        match (is_open.then(|| members(&said.params, "")).flatten(), own.as_deref()) {
            (Some(listed), Some("any[]")) => format!("{listed}[]"),
            (Some(listed), _) => listed,
            (None, own) => own.unwrap_or("any").to_string(),
        }
    };
    Some(format!("type {name}{} = {value}", said.type_parameters()))
}

/// The names of `@template {string} T, [U=T] what they are for`. @param body: the tag's text.
fn templates(body: &str) -> Vec<String> {
    let (mut bound, rest) = type_of(body);
    let mut out = Vec::new();
    let mut rest = rest.trim_start();
    loop {
        let (inner, after) = match rest.strip_prefix('[') {
            Some(inside) => {
                let end = closing(inside, '[', ']').unwrap_or(inside.len());
                (inside.get(..end).unwrap_or(""), inside.get(end + 1..).unwrap_or(""))
            }
            None => {
                let word = rest.strip_prefix("const ").map_or(rest, str::trim_start);
                let end = word.find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).unwrap_or(word.len());
                (word.get(..end).unwrap_or(""), word.get(end..).unwrap_or(""))
            }
        };
        let (name, default) = inner.split_once('=').map_or((inner, None), |(name, value)| (name, Some(value)));
        let name = name.trim();
        if name.is_empty() {
            return out;
        }
        let limit = bound.take().map_or(String::new(), |t| format!(" extends {}", t.text));
        out.push(format!("{name}{limit}{}", default.map_or(String::new(), |d| format!(" = {}", converted(d).text))));
        match after.trim_start().strip_prefix(',') {
            Some(next) => rest = next.trim_start(),
            None => return out,
        }
    }
}

/// A type as TypeScript writes it.
struct Type {
    text: String,
    is_optional: bool,
    is_rest: bool,
}

/// The type in the braces a tag's text starts with, and what follows. @param body: the text.
fn type_of(body: &str) -> (Option<Type>, &str) {
    let Some(inside) = body.trim_start().strip_prefix('{') else { return (None, body) };
    match closing(inside, '{', '}') {
        Some(end) => (Some(converted(inside.get(..end).unwrap_or(""))), inside.get(end + 1..).unwrap_or("")),
        None => (None, body),
    }
}

/// Where the bracket that is open at the start closes. @param text: what follows it; @param open: the bracket; @param close: its other half.
fn closing(text: &str, open: char, close: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    for (at, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'' | '`') => quote = Some(c),
            None if c == open => depth += 1,
            None if c == close && depth == 0 => return Some(at),
            None if c == close => depth -= 1,
            None => {}
        }
    }
    None
}

/// A JSDoc type in TypeScript's words. @param written: the type.
fn converted(written: &str) -> Type {
    let mut text = written.trim();
    let mut is_optional = false;
    let mut is_rest = false;
    let mut is_nullable = false;
    if let Some(rest) = text.strip_suffix('=') {
        (text, is_optional) = (rest.trim_end(), true);
    }
    if let Some(rest) = text.strip_prefix("...") {
        (text, is_rest) = (rest.trim_start(), true);
    }
    if let Some(rest) = text.strip_prefix('?').or_else(|| text.strip_suffix('?')) {
        (text, is_nullable) = (rest.trim(), true);
    }
    let mut open: Vec<char> = Vec::new();
    let mut is_old_function = false;
    let mut out = String::with_capacity(text.len() + 8);
    let mut before = ' ';
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let word: usize = rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '$')).map(char::len_utf8).sum();
        if word > 0 {
            let (name, after) = rest.split_at(word);
            is_old_function = is_old_function || name == "function" && before != '.' && after.starts_with('(');
            out.push_str(in_typescript(name, before, after));
            before = 'a';
            rest = after;
            continue;
        }
        if matches!(c, '"' | '\'' | '`') {
            let end = rest.get(1..).and_then(|r| r.find(c)).map_or(rest.len(), |end| end + 2);
            let (literal, after) = rest.split_at(end);
            out.push_str(&literal.replace('\n', " "));
            before = c;
            rest = after;
            continue;
        }
        match c {
            '.' if rest.starts_with(".<") => {}
            '\n' => out.push(if open.last() == Some(&'{') && ends_member(&out, rest) { ';' } else { ' ' }),
            '\r' => out.push(' '),
            '*' => out.push_str("any"),
            '!' => {}
            _ => out.push(c),
        }
        match c {
            '{' | '(' | '[' | '<' => open.push(c),
            '}' | ')' | ']' => drop(open.pop()),
            '>' if before != '=' => drop(open.pop()),
            _ => {}
        }
        if !c.is_whitespace() {
            before = c;
        }
        rest = rest.get(c.len_utf8()..).unwrap_or("");
    }
    if out.trim().is_empty() || is_old_function {
        out = "any".to_string();
    }
    if is_nullable {
        out = format!("({out}) | null");
    }
    Type { text: out, is_optional, is_rest }
}

/// Whether the end of a line ends a member of an object type that has no `;` of its own. @param out: what is written so far; @param rest: the text from the line's end on.
fn ends_member(out: &str, rest: &str) -> bool {
    let before = out.trim_end();
    let after = rest.trim_start();
    !before.ends_with("=>")
        && !before.ends_with(['{', ';', ',', '(', '[', '<', '|', '&', ':', '=', '?'])
        && !after.starts_with(['}', ')', ']', '>', '|', '&', ',', ';', ':', '=', '?', '.'])
        && !["extends", "is"].iter().any(|word| after.strip_prefix(word).is_some_and(|r| r.starts_with(char::is_whitespace)))
}

/// What a name means in a JSDoc type of a JavaScript file. @param name: the name; @param before: the character before it; @param after: the text after it.
fn in_typescript<'a>(name: &'a str, before: char, after: &str) -> &'a str {
    let after = after.trim_start();
    if before == '.' || after.starts_with(':') || after.starts_with("?:") {
        return name;
    }
    match (name, after.starts_with('<') || after.starts_with(".<")) {
        ("Object", true) => "Record",
        ("Object", false) => "any",
        ("Array", false) => "any[]",
        ("Promise", false) => "Promise<any>",
        ("String", false) => "string",
        ("Number", false) => "number",
        ("Boolean", false) => "boolean",
        _ => name,
    }
}

/// The tags of a comment, without the stars that its lines start with. @param comment: the comment.
fn tags(comment: &str) -> Vec<Tag> {
    let inner = comment.strip_prefix("/**").unwrap_or(comment);
    let inner = inner.strip_suffix("*/").unwrap_or(inner);
    let lines = inner.lines().map(|line| {
        let line = line.trim_start();
        line.strip_prefix('*').unwrap_or(line)
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    let mut out: Vec<Tag> = Vec::new();
    let mut depth = 0usize;
    let mut before = '\n';
    let mut from = None;
    for (at, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            '@' if depth == 0 && before.is_whitespace() => {
                finish(&mut out, from.and_then(|from| text.get(from..at)));
                from = Some(at + 1);
            }
            '\n' if text.get(at + 1..).is_some_and(|r| r.trim_start_matches(' ').starts_with('@')) && !is_open(from.and_then(|from| text.get(from..at))) => depth = 0,
            _ => {}
        }
        before = c;
    }
    finish(&mut out, from.and_then(|from| text.get(from..)));
    out
}

/// Whether a tag's text stands in a brace that it opened as its type. @param text: the text so far.
fn is_open(text: Option<&str>) -> bool {
    let body = text.unwrap_or("").trim_start_matches(|c: char| c.is_alphanumeric()).trim_start();
    body.strip_prefix('{').is_some_and(|inside| closing(inside, '{', '}').is_none())
}

/// @param out: the tags so far; @param text: the next one, from its name on.
fn finish(out: &mut Vec<Tag>, text: Option<&str>) {
    let Some(text) = text else { return };
    let end = text.find(|c: char| !c.is_alphanumeric()).unwrap_or(text.len());
    let (name, body) = text.split_at(end);
    if !name.is_empty() {
        out.push(Tag { name: name.to_string(), body: body.trim().to_string() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @param source: a JavaScript file.
    fn written(source: &str) -> String {
        typed(&tsast::read("javascript", source).unwrap()).map_or(String::new(), |ast| ast.source.to_string())
    }

    #[test]
    fn a_comment_gives_a_function_its_types() {
        let cases = [
            ("/** @param {Suite} a\n * @param {number} [b]\n * @returns {Promise<Suite>} */\nfunction f(a, b) {}", "function f(a: Suite, b?: number): Promise<Suite> {}"),
            ("/** @type {(a: A) => B} */\nconst f = x => x;", "const f: (a: A) => B = x => x;"),
            ("/** @param {A} x\n @return {B} */\nconst f = x => x;", "const f = (x: A): B => x;"),
            ("/** @template T, U\n * @param {T[]} xs @param {U} u */\nexports.f = function (xs, { a }) {};", "exports.f = function <T, U,>(xs: T[], { a }: U) {};"),
            ("class A {\n/** @param {...String} names\n * @this {B} */\nrun(...names) {} }", "run(this: B, ...names: (string)[]) {} }"),
            ("/** @param {Object} o the options\n * @param {A} o.a\n * @param {B=} o.b */\nfunction f(o = {}) {}", "function f(o: { a: A, b?: B } = {}) {}"),
        ];
        for (source, wanted) in cases {
            let text = written(source);
            assert!(text.ends_with(wanted), "{source}\n{text}");
            assert_eq!(text.lines().count(), source.lines().count(), "{text}");
        }
    }

    #[test]
    fn a_comment_gives_variables_fields_and_expressions_their_types() {
        let cases = [
            ("/** @type {Map<string, A>} */ let m = new Map();", "let m: Map<string, A> = new Map();"),
            ("class A { constructor() { /** @type {?B} */ this.b = null; } }", "this.b = (null) as (B) | null; } }"),
            ("class A { /** @type {B} */ b = 1 }", "b: B = 1 }"),
            ("run(/** @type {A} */ (x.y).go());", "((x.y) as A).go());"),
            ("/** @extends {Base<A>} */ class C extends Base {}", "class C extends Base<A> {}"),
            ("/** @template {string} T */ class C {}", "class C<T extends string,> {}"),
            ("/** @overload @param {A} a @returns {B} */\n/** @overload @param {B} a @returns {A} */ function f(a) {}", "function f(a: B): A; function f(a) {}"),
        ];
        for (source, wanted) in cases {
            let text = written(source);
            assert!(text.ends_with(wanted), "{source}\n{text}");
        }
    }

    #[test]
    fn the_types_a_comment_names_stand_behind_the_file() {
        let cases = [
            ("/** @typedef {import('./a').B} B */\nlet x;", "type B = import('./a').B;"),
            ("/** @import {A, B as C} from \"./a\" */\nlet x;", "import type {A, B as C} from \"./a\";"),
            ("/** @typedef {Object} P\n * @property {string} name its name\n * @property {number} [size] */\nmodule.exports = 1;", "export type P = { name: string, size?: number };"),
            ("/** @template T\n * @callback F\n * @param {T} a\n * @returns {void} */\nlet x;", "type F<T,> = (a: T) => void;"),
            ("/**\n * @typedef {A & {\n *   a: string\n *   b: Array.<!B>\n *   c(x: C):\n *     D | null\n *     | E\n * }} P\n */\nlet x;", "type P = A & {    a: string;   b: Array<B>;   c(x: C):      D | null      | E  };"),
            ("/**\n * @typedef {{\n *   a: string,\n *   b: number\n * }} P\n */\nlet x;", "type P = {    a: string,    b: number  };"),
        ];
        for (source, wanted) in cases {
            let text = written(source);
            assert_eq!(text, format!("{source}\n{wanted}"));
        }
    }

    #[test]
    fn what_is_no_type_takes_no_other_type_with_it() {
        let cases = [
            ("/** @param {A} a @param {Run~cb} b */ function f(a, b) {}", "function f(a: A, b: any) {}"),
            ("/** @type {external:x.Y} */ let a = 1; /** @type {A} */ let b;", "let a = 1; /** @type {A} */ let b: A;"),
            ("/** @typedef {module:x~y} T */ /** @type {T} */ let a = 1;", "let a: T = 1;\ntype T = any;"),
        ];
        for (source, wanted) in cases {
            let text = written(source);
            assert!(text.ends_with(wanted), "{source}\n{text}");
        }
    }

    #[test]
    fn a_column_of_the_file_leads_to_the_same_code() {
        let source = "/** @param {A} a */ function f(a) { return a.go() }";
        let ast = typed(&tsast::read("javascript", source).unwrap()).unwrap();
        let at = ast.byte_at(1, source.find("a.go").unwrap() as u32).unwrap();
        assert!(ast.source[at..].starts_with("a.go()"));
        assert!(ast.source.contains("(a: A)"));
    }
}
