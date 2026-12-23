//! What other files can read a type from in a TypeScript or JavaScript file: for each declaration the hash of its name and that of what a type is read from, which leaves out the body of a function that says what it returns.
//! Two shapes of a file differ in exactly the names whose types may have moved. A member goes by its class (`docs/design/type-aware-sync.md`).

use crate::tsast::{Ast, Field, Id, K};
use std::collections::HashSet;

/// What `import x from`, `require` and `import * as x` take from a module without naming it.
const DEFAULT: &str = "default";

/// The hash a name is kept as (FNV-1a). @param text: the name.
pub fn hash_of(text: &str) -> u64 {
    mixed(0xcbf2_9ce4_8422_2325, text.as_bytes())
}

/// The hashes a name goes by: its own, and the one with a small first letter, for a value is often named after its class. @param name: the name.
pub(crate) fn spellings(name: &str) -> impl Iterator<Item = u64> {
    let mut rest = name.chars();
    let small = rest.next().filter(|c| c.is_uppercase()).map(|c| hash_of(&c.to_lowercase().chain(rest).collect::<String>()));
    std::iter::once(hash_of(name)).chain(small)
}

/// @param hash: the hash so far; @param bytes: what to add.
pub(crate) fn mixed(hash: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(hash, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// A declaration other files can see: the names its type is reached by, and its node.
struct Part<'a> {
    names: Vec<&'a str>,
    node: Id,
}

/// What the row of a file goes by whose names are seen without an import: no name holds a space.
const GLOBAL: &str = "a global scope";

/// Whether the names of a file are seen without an import, by its rows. @param rows: the rows.
pub fn is_global(rows: &[u8]) -> bool {
    declares(rows, hash_of(GLOBAL))
}

/// Whether a file declares a name, by its rows. @param rows: the rows; @param name: the name's hash.
pub(crate) fn declares(rows: &[u8], name: u64) -> bool {
    let name = name.to_le_bytes();
    rows.as_chunks::<16>().0.iter().any(|row| row.starts_with(&name))
}

/// The pairs of numbers that rows are. @param rows: the rows.
fn pairs(rows: &[u8]) -> impl Iterator<Item = (u64, u64)> + '_ {
    rows.as_chunks::<8>().0.as_chunks::<2>().0.iter().map(|[name, text]| (u64::from_le_bytes(*name), u64::from_le_bytes(*text)))
}

/// The hashes of the names a file declares, by its rows. @param rows: the rows.
pub fn names_of(rows: &[u8]) -> HashSet<u64> {
    pairs(rows).map(|(name, _)| name).collect()
}

/// The nodes whose own declarations every file sees without an import: the whole file when it is no module, or what `declare global` holds. @param ast: the file's tree.
pub fn global_scopes(ast: &Ast) -> Vec<Id> {
    let blocks = ast.children(0).filter(|s| ast.kind(*s) == K::AmbientDeclaration).filter_map(|s| ast.child_of(s, K::StatementBlock));
    let blocks: Vec<Id> = blocks.collect();
    if !blocks.is_empty() || ast.children(0).any(|s| matches!(ast.kind(s), K::ImportStatement | K::ExportStatement)) {
        return blocks;
    }
    let mut is_required = false;
    walk(ast, 0, &mut |id, _, leaf| is_required = is_required || leaf && matches!(ast.text(id), "exports" | "require" | "module"));
    if is_required { Vec::new() } else { vec![0] }
}

/// Whether a file declares names for other files that do not import it, `declare module "x"` included. @param ast: the file's tree.
fn declares_globals(ast: &Ast) -> bool {
    // @param s: a statement.
    let is_module = |s: Id| ast.kind(s) == K::AmbientDeclaration && ast.child_of(s, K::Module).is_some();
    ast.children(0).any(is_module) || !global_scopes(ast).is_empty()
}

/// The names a file declares and what their types are read from, as rows of two little-endian hashes.
/// @param ast: the file's tree.
pub fn rows(ast: &Ast) -> Vec<u8> {
    let mut found: Vec<(u64, u64)> = Vec::new();
    for part in parts(ast).into_iter().filter(|part| ast.kind(part.node) != K::ImportStatement) {
        let mut text = 0xcbf2_9ce4_8422_2325;
        walk(ast, part.node, &mut |id, depth, leaf| {
            text = mixed(text, &[ast.kind(id) as u8, ast.field_of(id) as u8, depth as u8]);
            if leaf {
                text = mixed(text, ast.text(id).as_bytes());
            }
        });
        found.extend(part.names.iter().flat_map(|name| spellings(name)).map(|name| (name, text)));
    }
    if declares_globals(ast) {
        found.push((hash_of(GLOBAL), 0));
    }
    found.sort_unstable();
    bytes_of(&found)
}

/// Rows as they are kept: little-endian. @param rows: a name's hash and what it is declared as, sorted.
pub(crate) fn bytes_of(rows: &[(u64, u64)]) -> Vec<u8> {
    rows.iter().flat_map(|(name, text)| name.to_le_bytes().into_iter().chain(text.to_le_bytes())).collect()
}

/// The hashes of the names whose rows differ. @param before: a file's rows; @param after: its rows now.
pub fn changed(before: &[u8], after: &[u8]) -> HashSet<u64> {
    let (before, after): (Vec<_>, Vec<_>) = (pairs(before).collect(), pairs(after).collect());
    let (mut a, mut b) = (0, 0);
    let mut names = HashSet::new();
    while a < before.len() || b < after.len() {
        match (before.get(a), after.get(b)) {
            (Some(x), Some(y)) if x == y => {
                a += 1;
                b += 1;
            }
            (Some(x), y) if y.is_none_or(|y| x < y) => {
                names.insert(x.0);
                a += 1;
            }
            (_, Some(y)) => {
                names.insert(y.0);
                b += 1;
            }
            (_, None) => break,
        }
    }
    names
}

/// The identifiers and keywords of a text, those in strings and comments too. @param source: the text.
fn words(source: &str) -> impl Iterator<Item = &str> {
    source.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).filter(|word| word.starts_with(|c: char| !c.is_ascii_digit()))
}

/// The names of a file's declarations whose types are read from one of `names`. @param ast: the file's tree; @param names: hashes of names.
pub fn dependents(ast: &Ast, names: &HashSet<u64>) -> HashSet<u64> {
    let takes_whole = names.contains(&hash_of(DEFAULT));
    let mut found = HashSet::new();
    for part in parts(ast) {
        let mut reads = takes_whole && imports_whole(ast, part.node);
        walk(ast, part.node, &mut |id, _, leaf| reads = reads || leaf && words(ast.text(id)).any(|word| names.contains(&hash_of(word))));
        if reads {
            found.extend(part.names.iter().flat_map(|name| spellings(name)));
        }
    }
    found
}

/// The lines of the statements at the top of a file that name one of `names`, functions inside included. @param ast: the file's tree; @param names: hashes of names.
pub fn statements_naming(ast: &Ast, names: &HashSet<u64>) -> Vec<(u32, u32)> {
    let mut found = Vec::new();
    for statement in ast.children(0) {
        if words(ast.text(statement)).any(|word| names.contains(&hash_of(word))) {
            let (start, end) = ast.range(statement);
            found.push((ast.line_of(start), ast.line_of(end)));
        }
    }
    found
}

/// Whether a declaration holds a module without naming what it takes from it. @param ast: the tree; @param node: the declaration.
fn imports_whole(ast: &Ast, node: Id) -> bool {
    let mut whole = false;
    walk(ast, node, &mut |id, _, leaf| {
        whole = whole
            || match ast.kind(id) {
                K::NamespaceImport | K::NamespaceExport | K::ImportRequire | K::Import => true,
                K::Identifier => leaf && (ast.text(id) == "require" || ast.kind(ast.parent(id)) == K::ImportClause),
                _ => false,
            }
    });
    whole
}

/// Every node a type is read from below a declaration, the declaration first: function bodies are left out where the function says what it returns.
/// @param ast: the tree; @param node: the declaration; @param visit: called with a node, how deep it is and whether it is a leaf.
fn walk(ast: &Ast, node: Id, visit: &mut dyn FnMut(Id, usize, bool)) {
    let end = ast.after(node);
    let mut open: Vec<Id> = Vec::new();
    let mut id = node;
    while id < end {
        while open.last().is_some_and(|end| *end <= id) {
            open.pop();
        }
        if id != node && is_left_out(ast, id) {
            id = ast.after(id);
            continue;
        }
        let leaf = ast.children(id).next().is_none();
        visit(id, open.len(), leaf);
        if !leaf {
            open.push(ast.after(id));
        }
        id += 1;
    }
}

/// Whether no type is read from a node: the body of a function that says what it returns, the value of a variable or field that says its type.
/// @param ast: the tree; @param node: the node.
fn is_left_out(ast: &Ast, node: Id) -> bool {
    let holder = ast.parent(node);
    match (ast.field_of(node), ast.kind(holder)) {
        (Field::Body, K::FunctionDeclaration | K::GeneratorDeclaration | K::FunctionExpression | K::GeneratorExpression | K::ArrowFunction | K::MethodDefinition) => {
            ast.child(holder, Field::ReturnType).is_some()
        }
        (Field::Value, K::Field | K::VariableDeclarator) => ast.child(holder, Field::Type).is_some(),
        _ => false,
    }
}

/// The declarations of a file. @param ast: the file's tree.
fn parts(ast: &Ast) -> Vec<Part<'_>> {
    let mut found = Vec::new();
    statements(ast, 0, &mut found);
    found
}

/// @param ast: the tree; @param holder: the node whose statements are read; @param found: the declarations.
fn statements<'a>(ast: &'a Ast, holder: Id, found: &mut Vec<Part<'a>>) {
    for statement in ast.children(holder) {
        let mut names = Vec::new();
        let mut node = statement;
        while matches!(ast.kind(node), K::ExportStatement | K::AmbientDeclaration) {
            let is_default = ast.has(node, K::WordDefault);
            if is_default {
                names.push(DEFAULT);
            }
            let inner = ast.child(node, Field::Declaration).or_else(|| ast.child(node, Field::Value)).or_else(|| ast.children(node).find(|c| is_declaration(ast.kind(*c))));
            match inner {
                Some(inner) => node = inner,
                None => break,
            }
        }
        declaration(ast, node, names, found);
    }
}

/// Whether a kind declares names in a statement of its own. @param kind: the kind.
fn is_declaration(kind: K) -> bool {
    matches!(
        kind,
        K::FunctionDeclaration | K::GeneratorDeclaration | K::FunctionSignature | K::ClassDeclaration | K::AbstractClass | K::InterfaceDeclaration | K::TypeAlias | K::EnumDeclaration
            | K::InternalModule | K::Module | K::LexicalDeclaration | K::UsingDeclaration | K::VariableDeclaration | K::StatementBlock
    )
}

/// @param ast: the tree; @param node: a statement without its `export`; @param names: the names it has already; @param found: the declarations.
fn declaration<'a>(ast: &'a Ast, node: Id, mut names: Vec<&'a str>, found: &mut Vec<Part<'a>>) {
    let own = ast.child(node, Field::Name).map(|n| plain(ast.text(n)));
    match ast.kind(node) {
        K::ClassDeclaration | K::AbstractClass | K::ClassExpression => {
            names.extend(own);
            class(ast, node, &names, found);
        }
        K::InternalModule | K::Module => {
            names.extend(own);
            found.push(Part { names, node: ast.child(node, Field::Name).unwrap_or(node) });
            if let Some(body) = ast.child(node, Field::Body) {
                statements(ast, body, found);
            }
        }
        K::StatementBlock => statements(ast, node, found),
        K::LexicalDeclaration | K::UsingDeclaration | K::VariableDeclaration => {
            for declarator in ast.children(node).filter(|c| ast.kind(*c) == K::VariableDeclarator) {
                let mut names = names.clone();
                if let Some(name) = ast.child(declarator, Field::Name) {
                    leaves(ast, name, &mut names);
                }
                found.push(Part { names, node: declarator });
            }
        }
        K::ImportStatement | K::ExportStatement => {
            for child in ast.children(node).filter(|c| ast.kind(*c) != K::Str) {
                leaves(ast, child, &mut names);
            }
            if names.is_empty() {
                names.push("*");
            }
            found.push(Part { names, node });
        }
        K::ExpressionStatement if ast.has(node, K::InternalModule) => ast.children(node).for_each(|inner| declaration(ast, inner, names.clone(), found)),
        K::ExpressionStatement => {
            let Some(assignment) = ast.children(node).find(|c| ast.kind(*c) == K::Assignment) else { return };
            if let Some(left) = ast.child(assignment, Field::Left) {
                leaves(ast, left, &mut names);
            }
            let before = names.len();
            names.retain(|n| !matches!(*n, "module" | "exports"));
            if names.len() < before {
                names.push(DEFAULT);
            }
            names.retain(|n| *n != "prototype");
            found.push(Part { names, node: assignment });
        }
        _ => {
            names.extend(own);
            if !names.is_empty() {
                found.push(Part { names, node });
            }
        }
    }
}

/// A class as its head and its members. @param ast: the tree; @param node: the class; @param names: its names; @param found: the declarations.
fn class<'a>(ast: &'a Ast, node: Id, names: &[&'a str], found: &mut Vec<Part<'a>>) {
    let body = ast.child(node, Field::Body);
    for child in ast.children(node).filter(|c| Some(*c) != body) {
        found.push(Part { names: names.to_vec(), node: child });
    }
    for member in body.into_iter().flat_map(|body| ast.children(body)) {
        found.push(Part { names: names.to_vec(), node: member });
    }
}

/// The identifiers below a node. @param ast: the tree; @param node: the node; @param names: where to add them.
fn leaves<'a>(ast: &'a Ast, node: Id, names: &mut Vec<&'a str>) {
    for id in (node..ast.after(node)).filter(|id| ast.children(*id).next().is_none()) {
        let text = plain(ast.text(id));
        if words(text).next() == Some(text) && !names.contains(&text) {
            names.push(text);
        }
    }
}

/// A name without its quotes. @param text: the name.
fn plain(text: &str) -> &str {
    text.trim_matches(['"', '\'', '`'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tsast::read;

    /// The names whose types an edit moves. @param before: the file; @param after: the edited file; @param names: names to look for.
    fn moved<'a>(before: &str, after: &str, names: &[&'a str]) -> Vec<&'a str> {
        // @param text: a script.
        let rows_of = |text: &str| rows(&read("typescript", text).unwrap());
        let found = changed(&rows_of(before), &rows_of(after));
        names.iter().filter(|n| found.contains(&hash_of(n))).copied().collect()
    }

    #[test]
    fn a_body_counts_only_where_a_type_is_read_from_it() {
        let all = ["a", "b", "C", "m", "n", "I", "x", "default", "N", "inner"];
        for (before, after, names) in [
            ("function a(): X { return 1 }", "function a(): X { return 2 }", vec![]),
            ("function a() { return 1 }", "function a() { return 2 }", vec!["a"]),
            ("function a(p: P): X {}", "function a(p: Q): X {}", vec!["a"]),
            ("const a: X = 1; const b = 1", "const a: X = 2; const b = 2", vec!["b"]),
            ("class C { m(): X { f() } n() { f() } }", "class C { m(): X { g() } n() { f() } }", vec![]),
            ("class C { m(): X { f() } n() { f() } }", "class C { m(): X { f() } n() { g() } }", vec!["C"]),
            ("class C extends B {}", "class C extends D {}", vec!["C"]),
            ("interface I { x: X }", "interface I { x: Y }", vec!["I"]),
            ("interface I { x: X }", "interface I { x: X } // note", vec![]),
            ("export default class { m(): X {} }", "export default class { m(): Y {} }", vec!["default"]),
            ("namespace N { export const inner = 1 }", "namespace N { export const inner = 2 }", vec!["inner"]),
            ("import { a } from './p'", "import { a } from './q'", vec![]),
            ("export { x as b } from './p'", "export { x as b } from './q'", vec!["b", "x"]),
            ("type I = X | Y", "type I = X & Y", vec!["I"]),
            ("", "export const x = 1", vec!["x"]),
        ] {
            assert_eq!(moved(before, after, &all), names, "{before} -> {after}");
        }
    }

    #[test]
    fn a_declaration_depends_on_the_names_it_reads_a_type_from() {
        let text = "import D from './d'; import { a } from './a'; const b = a(); function c(): X { return a() } export const e = b, f = 1; const g = D";
        let ast = read("typescript", text).unwrap();
        for (name, expected) in [("a", vec!["a", "b"]), ("b", vec!["e"]), ("X", vec!["c"]), ("default", vec!["D"])] {
            let found = dependents(&ast, &HashSet::from([hash_of(name)]));
            let expected: HashSet<u64> = expected.into_iter().chain((name == "b").then_some("b")).flat_map(spellings).collect();
            assert_eq!(found, expected, "{name}");
        }
    }
}
