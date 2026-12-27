//! What `pin_project!` and `#[pin_project]` add to a type, written as the Rust code they give: the type that `project()` hands out and the methods that do so.

use codegraph_extract::rust::lex::Kind;
use codegraph_extract::rust::tree::{Id, Tree, N};
use std::fmt::Write;

/// The three ways to look into a pinned value: the method, what it takes, how a pinned field and how another one is seen.
const WAYS: [(&str, &str, [&str; 2], [&str; 2]); 3] = [
    ("project", "&mut Self", ["::core::pin::Pin<&mut ", ">"], ["&mut ", ""]),
    ("project_ref", "&Self", ["::core::pin::Pin<&", ">"], ["&", ""]),
    ("project_replace", "&mut Self", ["::core::marker::PhantomData<", ">"], ["", ""]),
];

/// The code that is added for a type. @param tree: the tree; @param item: the struct or enum; @param is_lite: whether the names of the new types are in attributes of their own, as `pin_project_lite` has them.
pub fn written(tree: &Tree, item: Id, is_lite: bool) -> String {
    let own = tree.name(item);
    let (mut params, mut names) = (String::new(), String::new());
    for param in tree.child(item, N::Generics).into_iter().flat_map(|all| tree.children(all)) {
        let node = tree.node(param);
        _ = write!(params, "{}, ", text(tree, node.from, node.to));
        _ = write!(names, "{}, ", tree.name(param));
    }
    let conditions = tree.child(item, N::Where).map_or_else(String::new, |of| text(tree, tree.node(of).from, tree.node(of).to));
    let (mut types, mut methods) = (String::new(), String::new());
    for (way, takes, pinned, plain) in WAYS {
        let given = given_name(tree, item, way, is_lite);
        if given.is_none() && way == "project_replace" {
            continue;
        }
        let name = given.unwrap_or_else(|| format!("__{own}_{way}"));
        let word = if tree.kind(item) == N::Enum { "enum" } else { "struct" };
        let body = if tree.kind(item) == N::Enum {
            let all = tree.children(item).filter(|c| tree.kind(*c) == N::Variant);
            let all = all.map(|variant| format!("{} {}, ", tree.name(variant), fields(tree, variant, pinned, plain, "")));
            format!("{{ {} }}", all.collect::<String>())
        } else {
            fields(tree, item, pinned, plain, "pub(crate) ")
        };
        let end = if word == "struct" && !body.starts_with('{') { ";" } else { "" };
        _ = write!(types, "pub(crate) {word} {name}<{params}> {body}{end} ");
        _ = write!(methods, "pub(crate) fn {way}(self: ::core::pin::Pin<{takes}>) -> {name}<{names}> {{ }} ");
    }
    format!("{types} impl<{params}> {own}<{names}> {conditions} {{ {methods} }}")
}

/// The name that is asked for one of the new types. @param tree: the tree; @param item: the type; @param way: the method that gives it; @param is_lite: whether it has an attribute of its own.
fn given_name(tree: &Tree, item: Id, way: &str, is_lite: bool) -> Option<String> {
    let tokens = &tree.tokens;
    tree.children(item).filter(|c| tree.kind(*c) == N::Attr).find_map(|attr| {
        let tok = tree.node(attr).tok;
        if is_lite {
            return (tokens.text(tok) == way && tokens.text(tok + 1) == "=").then(|| tokens.text(tok + 2).to_string());
        }
        let end = tokens.mate(tok + 1).filter(|_| tokens.text(tok) == "pin_project")?;
        (tok + 2..end).find(|at| tokens.text(*at) == way && tokens.text(at + 1) == "=").map(|at| tokens.text(at + 2).to_string())
    })
}

/// The fields of a struct or a variant as the new type has them. @param tree: the tree; @param of: the struct or variant; @param pinned: what stands around the type of a pinned field; @param plain: the same for another one; @param vis: who may see them.
fn fields(tree: &Tree, of: Id, pinned: [&str; 2], plain: [&str; 2], vis: &str) -> String {
    let Some(list) = tree.children(of).find(|c| matches!(tree.kind(*c), N::Fields | N::TupleFields)) else { return String::new() };
    let is_named = tree.kind(list) == N::Fields;
    let mut out = String::from(if is_named { "{ " } else { "( " });
    for field in tree.children(list).filter(|c| tree.kind(*c) == N::Field) {
        let is_pinned = tree.children(field).any(|c| tree.kind(c) == N::Attr && tree.name(c) == "pin");
        let [before, after] = if is_pinned { pinned } else { plain };
        let Some(ty) = tree.children(field).filter(|c| !matches!(tree.kind(*c), N::Attr | N::Vis)).last() else { continue };
        let ty = text(tree, tree.node(ty).from, tree.node(ty).to);
        out.push_str(vis);
        if is_named {
            _ = write!(out, "{}: ", tree.name(field));
        }
        _ = write!(out, "{before}{ty}{after}, ");
    }
    out.push_str(if is_named { "}" } else { ")" });
    out
}

/// Some tokens as code. @param tree: the tree; @param from: the first; @param to: the one after the last.
fn text(tree: &Tree, from: u32, to: u32) -> String {
    let mut out = String::new();
    for at in from..to {
        let token = tree.tokens.all[at as usize];
        out.push_str(match token.kind {
            Kind::OpenPart => "(",
            Kind::ClosePart => ")",
            Kind::Doc => "",
            _ => tree.tokens.raw(token),
        });
        if !token.is_glued() {
            out.push(' ');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_extract::rust::lex::{tokens, NONE};
    use codegraph_extract::rust::parse::{parse, Read};
    use std::sync::Arc;

    /// @param text: some items.
    fn read(text: &str) -> Tree {
        let mut all = tokens(&Arc::from(text), 0).unwrap();
        assert!(all.pair());
        let all = Arc::new(all);
        let tree = parse(&all, all.run(), Read::Items, true);
        assert_eq!(tree.fault, NONE, "{text}");
        tree
    }

    #[test]
    fn a_type_gets_what_projects_it() {
        for (text, is_lite, parts) in [
            (
                "struct A<'a, T: B<'a>> where T: C { #[pin] a: Vec<Vec<T>>, pub b: &'a u8 }",
                true,
                vec!["struct __A_project<T : B < 'a >, >", "a: ::core::pin::Pin<&mut Vec<Vec<T >> >, pub(crate) b: &mut &'a u8", "a: ::core::pin::Pin<&Vec", "impl<T : B < 'a >, > A<T, > where T : C"],
            ),
            ("#[project(!Unpin)] #[project = P] #[project_replace = R] enum A<T> { B { #[pin] b: T }, C(u8), D }", true, vec!["enum P<T, > { B { b: ::core::pin::Pin<&mut T >, }, C ( &mut u8 , ), D ,  }", "enum R<T, > { B { b: ::core::marker::PhantomData<T >, }, C ( u8 , )"]),
            ("#[pin_project(project = P, project_ref = Q)] struct A(#[pin] u8, u8);", false, vec!["struct P<> ( pub(crate) ::core::pin::Pin<&mut u8 >, pub(crate) &mut u8 , );", "-> Q<>"]),
        ] {
            let tree = read(text);
            let item = tree.children(tree.root).next().unwrap();
            let out = written(&tree, item, is_lite);
            read(&out);
            // @param text: some code.
            let plain = |text: &str| text.split_whitespace().collect::<String>();
            for part in parts {
                assert!(plain(&out).contains(&plain(part)), "{part} in {out}");
            }
        }
    }
}
