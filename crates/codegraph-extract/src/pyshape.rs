//! What other files can read a type from in a Python file, as `shape` has it for scripts. Most functions do not say what they return, so of the body of one that does not, only what its result is read from counts: what it returns, and what gives a value to a name in that.
//! What gives an object's attributes a value counts in any function (`docs/design/type-aware-sync.md`).

use crate::pyast::{Ast, P};
use crate::shape::{bytes_of, declares, hash_of, mixed, spellings};
use crate::tsast::{Field, Id};
use std::collections::HashSet;

/// What a file goes by that hands on every name of another one.
const STAR: &str = "*";

/// The variable that says which names `*` stands for.
const ALL: &str = "__all__";

/// A declaration other files can see: the names it is reached by, and what says what it is.
struct Part<'a> {
    names: Vec<&'a str>,
    said: Vec<Said>,
}

/// A node that says what a declaration is.
struct Said {
    node: Id,
    /// How many statements of a function it stands in.
    depth: u8,
    /// Whether what is in it counts, and not only that it is there.
    is_read: bool,
}

/// Nodes that count whole. @param nodes: the nodes.
fn read(nodes: impl IntoIterator<Item = Id>) -> impl Iterator<Item = Said> {
    nodes.into_iter().map(|node| Said { node, depth: 0, is_read: true })
}

/// Whether a file hands on every name of another one, by its rows. @param rows: the rows.
pub fn hands_on(rows: &[u8]) -> bool {
    declares(rows, hash_of(STAR))
}

/// Whether one of some names is what a file goes by that hands on every name of another one. @param names: hashes of names.
pub fn is_star_among(names: &HashSet<u64>) -> bool {
    names.contains(&hash_of(STAR))
}

/// The names a file declares and what their types are read from, as rows of two little-endian hashes. @param ast: the file's tree.
pub fn rows(ast: &Ast) -> Vec<u8> {
    let mut found: Vec<(u64, u64)> = Vec::new();
    for part in parts(ast) {
        let mut text = hash_of("");
        for said in &part.said {
            text = mixed(text, &[said.depth, u8::from(said.is_read), ast.kind(said.node) as u8]);
            if said.is_read {
                walk(ast, said.node, &mut |id, depth, leaf| {
                    text = mixed(text, &[ast.kind(id) as u8, ast.field_of(id) as u8, depth as u8]);
                    if leaf {
                        text = mixed(text, ast.text(id).as_bytes());
                    }
                });
            }
        }
        found.extend(part.names.iter().flat_map(|name| spellings(name)).map(|name| (name, text)));
    }
    found.sort_unstable();
    bytes_of(&found)
}

/// The names of a file's declarations whose types are read from one of `names`. @param ast: the file's tree; @param names: hashes of names.
pub fn dependents(ast: &Ast, names: &HashSet<u64>) -> HashSet<u64> {
    let mut found = HashSet::new();
    for part in parts(ast) {
        let mut reads = false;
        for said in part.said.iter().filter(|said| said.is_read) {
            walk(ast, said.node, &mut |id, _, leaf| reads = reads || leaf && words(ast.text(id)).any(|word| names.contains(&hash_of(word))));
        }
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

/// The identifiers and keywords of a text, those in strings too. @param text: the text.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|word| word.starts_with(|c: char| !c.is_ascii_digit()))
}

/// Every node below one, itself first, but for the texts that only describe. @param ast: the tree; @param node: the node; @param visit: called with a node, how deep it is and whether it is a leaf.
fn walk(ast: &Ast, node: Id, visit: &mut dyn FnMut(Id, usize, bool)) {
    let end = ast.after(node);
    let mut open: Vec<Id> = Vec::new();
    let mut id = node;
    while id < end {
        while open.last().is_some_and(|end| *end <= id) {
            open.pop();
        }
        if is_note(ast, id) {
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

/// Whether a statement is only a text. @param ast: the tree; @param node: the statement.
fn is_note(ast: &Ast, node: Id) -> bool {
    ast.kind(node) == P::ExpressionStatement && ast.children(node).all(|child| matches!(ast.kind(child), P::Str | P::Concatenated))
}

/// The declarations of a file. @param ast: the file's tree.
fn parts(ast: &Ast) -> Vec<Part<'_>> {
    let mut found = Vec::new();
    statements(ast, 0, &[], &mut found);
    found
}

/// @param ast: the tree; @param holder: the node whose statements are read; @param class: the names of the class it is the body of; @param found: the declarations.
fn statements<'a>(ast: &'a Ast, holder: Id, class: &[&'a str], found: &mut Vec<Part<'a>>) {
    for statement in ast.children(holder) {
        declaration(ast, statement, class, found);
    }
}

/// A fixture of pytest may go by a name that its decorator gives. @param ast: the tree; @param statement: a statement; @param class: the names of the class it stands in, by which its members go; @param found: the declarations.
fn declaration<'a>(ast: &'a Ast, statement: Id, class: &[&'a str], found: &mut Vec<Part<'a>>) {
    let mut names = class.to_vec();
    let node = ast.child(statement, Field::Definition).unwrap_or(statement);
    let body = ast.child(node, Field::Body);
    let decorators: Vec<Id> = ast.children(statement).filter(|child| node != statement && *child != node).collect();
    match ast.kind(node) {
        P::Class => {
            names.extend(ast.child(node, Field::Name).map(|name| ast.text(name)));
            let head = ast.children(node).filter(|child| Some(*child) != body).chain(decorators);
            found.push(Part { names: names.clone(), said: read(head).collect() });
            if let Some(body) = body {
                statements(ast, body, &names, found);
            }
        }
        P::Function => {
            if class.is_empty() {
                names.extend(ast.child(node, Field::Name).map(|name| ast.text(name)));
            }
            decorators.iter().for_each(|decorator| texts(ast, *decorator, &mut names));
            let mut said: Vec<Said> = read(ast.children(node).filter(|child| Some(*child) != body).chain(decorators)).collect();
            if let Some(body) = body {
                let mut inside = Body::new(ast, node, body);
                names.extend(inside.globals());
                said.extend(inside.said());
            }
            found.push(Part { names, said });
        }
        _ => {
            let (blocks, head): (Vec<Id>, Vec<Id>) = ast.children(node).partition(|child| is_block(ast.kind(*child)));
            if ast.has(node, P::WildcardImport) {
                names = vec![STAR];
            } else if class.is_empty() {
                bound(ast, node, &mut names);
            }
            if names.contains(&ALL) {
                texts(ast, node, &mut names);
            }
            let said = read(if blocks.is_empty() { vec![node] } else { head });
            if !names.is_empty() && ast.kind(node) != P::Block {
                found.push(Part { names, said: said.collect() });
            }
            blocks.into_iter().for_each(|block| declaration(ast, block, class, found));
            if ast.kind(node) == P::Block {
                statements(ast, node, class, found);
            }
        }
    }
}

/// The names that a statement and those in it give a value to, but for the insides of functions and classes. @param ast: the tree; @param node: the statement; @param names: where to add them.
fn bound<'a>(ast: &'a Ast, node: Id, names: &mut Vec<&'a str>) {
    let end = ast.after(node);
    let mut id = node;
    while id < end {
        match ast.kind(id) {
            P::Function | P::Class => {
                names.extend(ast.child(id, Field::Name).map(|name| ast.text(name)));
                id = ast.after(id);
                continue;
            }
            P::Import | P::ImportFrom | P::ImportFuture | P::Delete => identifiers(ast, id, names),
            _ => target_of(ast, id).into_iter().for_each(|target| identifiers(ast, target, names)),
        }
        id += 1;
    }
}

/// The node below which are the names that a node gives a value to by itself. @param ast: the tree; @param node: the node.
fn target_of(ast: &Ast, node: Id) -> Option<Id> {
    match ast.kind(node) {
        P::Assignment | P::Augmented | P::TypeAlias | P::For => ast.child(node, Field::Left),
        P::Walrus => ast.child(node, Field::Name),
        P::Except | P::ExceptGroup => ast.child(node, Field::Alias),
        P::AsTarget | P::CasePattern | P::SplatPattern => Some(node),
        _ => None,
    }
}

/// Whether a kind holds statements, in a statement. @param kind: the kind.
fn is_block(kind: P) -> bool {
    matches!(kind, P::Block | P::Elif | P::Else | P::Except | P::ExceptGroup | P::Finally | P::Case)
}

/// The identifiers below a node. @param ast: the tree; @param node: the node; @param names: where to add them.
fn identifiers<'a>(ast: &'a Ast, node: Id, names: &mut Vec<&'a str>) {
    for id in (node..ast.after(node)).filter(|id| ast.kind(*id) == P::Identifier) {
        if !names.contains(&ast.text(id)) {
            names.push(ast.text(id));
        }
    }
}

/// The texts below a node that are a name each. @param ast: the tree; @param node: the node; @param names: where to add them.
fn texts<'a>(ast: &'a Ast, node: Id, names: &mut Vec<&'a str>) {
    for id in (node..ast.after(node)).filter(|id| ast.kind(*id) == P::Str) {
        let text = ast.text(id).trim_matches(['"', '\'']);
        if words(text).next() == Some(text) {
            names.push(text);
        }
    }
}

/// A piece of a function's body that says something about names: a simple statement, or the head of one that holds others.
struct Piece {
    nodes: Vec<Id>,
    /// The names it gives a value to are below these.
    binds: Vec<Id>,
    /// Whether what it tests can tell what a name is.
    tests: bool,
    /// How many statements it stands in.
    depth: u8,
    counts: bool,
}

/// The body of a function, for what its result and the attributes it sets are read from.
struct Body<'a> {
    ast: &'a Ast,
    pieces: Vec<Piece>,
    /// Whether the function says what it returns.
    says_result: bool,
}

impl<'a> Body<'a> {
    /// @param ast: the tree; @param function: the function; @param body: its body.
    fn new(ast: &'a Ast, function: Id, body: Id) -> Body<'a> {
        let mut inside = Body { ast, pieces: Vec::new(), says_result: ast.child(function, Field::ReturnType).is_some() };
        inside.statement(body, 0);
        inside
    }

    /// The names of the module that the function gives a value to.
    fn globals(&self) -> Vec<&'a str> {
        let mut names = Vec::new();
        for node in self.pieces.iter().filter_map(|piece| piece.nodes.first()).filter(|node| self.ast.kind(**node) == P::Global) {
            identifiers(self.ast, *node, &mut names);
        }
        names
    }

    /// The nodes that count, in order, and those by which a block is left, for what comes after one that is left knows what was tested.
    fn said(&mut self) -> Vec<Said> {
        let ast = self.ast;
        let mut wanted: HashSet<&str> = self.globals().into_iter().collect();
        if wanted.is_empty() && !self.pieces.iter().any(|piece| piece.counts) {
            return Vec::new();
        }
        self.pieces.iter().filter(|piece| piece.counts).for_each(|piece| piece.add_names(ast, &mut wanted));
        let mut grows = true;
        while grows {
            grows = false;
            for piece in self.pieces.iter_mut().filter(|piece| !piece.counts) {
                // @param node: a node.
                let names_one = |node: &Id| (*node..ast.after(*node)).any(|id| ast.kind(id) == P::Identifier && wanted.contains(ast.text(id)));
                if piece.binds.iter().any(names_one) || piece.tests && piece.nodes.iter().any(names_one) {
                    piece.counts = true;
                    grows = true;
                    piece.add_names(ast, &mut wanted);
                }
            }
        }
        // @param piece: a part of the function.
        let leaves = |piece: &&Piece| piece.nodes.iter().any(|node| matches!(ast.kind(*node), P::Raise | P::Break | P::Continue));
        let said = self.pieces.iter().filter(|piece| piece.counts || leaves(piece));
        said.flat_map(|piece| piece.nodes.iter().map(|node| Said { node: *node, depth: piece.depth, is_read: piece.counts })).collect()
    }

    /// What a pattern takes apart is a part of what is matched. @param node: a statement or a block; @param depth: how many statements it stands in.
    fn statement(&mut self, node: Id, depth: u8) {
        let ast = self.ast;
        let (blocks, head): (Vec<Id>, Vec<Id>) = ast.children(node).partition(|child| is_block(ast.kind(*child)));
        let mut piece = Piece { nodes: vec![node], binds: Vec::new(), tests: false, depth, counts: false };
        match ast.kind(node) {
            P::Block => return ast.children(node).for_each(|statement| self.statement(statement, depth)),
            P::Function | P::Class | P::Decorated => {
                piece.binds.extend(ast.child(ast.child(node, Field::Definition).unwrap_or(node), Field::Name));
                piece.binds.extend((node..ast.after(node)).filter(|id| ast.kind(*id) == P::Nonlocal));
            }
            P::Import | P::ImportFrom | P::Global | P::Nonlocal | P::Delete => piece.binds.push(node),
            P::Return => piece.counts = !self.says_result,
            _ if !blocks.is_empty() => {
                piece.nodes = head;
                piece.tests = true;
                piece.binds.extend(target_of(ast, node));
                for id in piece.nodes.iter().flat_map(|node| *node..ast.after(*node)) {
                    piece.binds.extend(target_of(ast, id));
                }
                if ast.kind(node) == P::Case {
                    let whole = ast.ancestors(node).find(|outer| ast.kind(*outer) == P::Match);
                    piece.nodes.extend(whole.and_then(|whole| ast.child(whole, Field::Subject)));
                }
            }
            kind => {
                piece.tests = kind == P::Assert;
                piece.binds.extend((node..ast.after(node)).filter_map(|id| target_of(ast, id)));
                let sets_attribute = piece.binds.iter().any(|target| (*target..ast.after(*target)).any(|id| ast.kind(id) == P::Attribute));
                piece.counts = sets_attribute || !self.says_result && (node..ast.after(node)).any(|id| ast.kind(id) == P::Yield);
            }
        }
        self.pieces.push(piece);
        if !matches!(ast.kind(node), P::Function | P::Class) {
            blocks.into_iter().for_each(|block| self.statement(block, depth.saturating_add(1)));
        }
    }
}

impl Piece {
    /// Add the identifiers in it. @param ast: the tree; @param names: where to.
    fn add_names<'a>(&self, ast: &'a Ast, names: &mut HashSet<&'a str>) {
        for node in &self.nodes {
            names.extend((*node..ast.after(*node)).filter(|id| ast.kind(*id) == P::Identifier).map(|id| ast.text(id)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pyast::read as tree;
    use crate::shape::changed;

    const NAMES: [&str; 9] = ["f", "g", "C", "x", "y", "make", "fixture_name", "D", "Q"];

    /// Those of the names that some hashes are of. @param found: the hashes.
    fn named(found: &HashSet<u64>) -> Vec<&'static str> {
        NAMES.into_iter().filter(|name| found.contains(&hash_of(name))).collect()
    }

    #[test]
    fn of_a_body_only_what_the_result_is_read_from_counts() {
        for (before, after, names) in [
            ("def f() -> X:\n    return a()", "def f() -> X:\n    return b()", vec![]),
            ("def f():\n    return a()", "def f():\n    return b()", vec!["f"]),
            ("def f():\n    'text'\n    log(1)\n    return a()", "def f():\n    'other'\n    log(2); q = 1\n    return a()", vec![]),
            ("def f():\n    r = a()\n    return r", "def f():\n    r = b()\n    return r", vec!["f"]),
            ("def f():\n    q = a()\n    r = q.b\n    return r", "def f():\n    q = c()\n    r = q.b\n    return r", vec!["f"]),
            ("def f(r):\n    if isinstance(r, A): return r", "def f(r):\n    if isinstance(r, B): return r", vec!["f"]),
            ("def f(r):\n    if r is None: raise E\n    return r", "def f(r):\n    if r is None: pass\n    return r", vec!["f"]),
            ("def f():\n    for r in a: return r", "def f():\n    for r in b: return r", vec!["f"]),
            ("def f():\n    with a() as r: return r", "def f():\n    with b() as r: return r", vec!["f"]),
            ("def f(q):\n    match q.a:\n        case A(r): return r", "def f(q):\n    match q.b:\n        case A(r): return r", vec!["f"]),
            ("def f():\n    yield a()", "def f():\n    yield b()", vec!["f"]),
            ("def f():\n    def r(): return a()\n    return r", "def f():\n    def r(): return b()\n    return r", vec!["f"]),
            ("def f():\n    a()", "def f():\n    b()", vec![]),
            ("class C:\n    def m(self) -> X: self.x = a()", "class C:\n    def m(self) -> X: self.x = b()", vec!["C"]),
            ("class C:\n    def m(self) -> X: x = a()", "class C:\n    def m(self) -> X: x = b()", vec![]),
            ("def f() -> X:\n    global x\n    x = a()", "def f() -> X:\n    global x\n    x = b()", vec!["f", "x"]),
            ("def f(a: A) -> X: ...", "def f(a: B) -> X: ...", vec!["f"]),
        ] {
            // @param text: the code.
            let rows_of = |text: &str| rows(&tree(text).unwrap());
            assert_eq!(named(&changed(&rows_of(before), &rows_of(after))), names, "{before}\n->\n{after}");
        }
    }

    #[test]
    fn a_file_declares_what_it_gives_a_value_to_wherever_it_does() {
        for (before, after, names) in [
            ("x = a()", "x = b()", vec!["x"]),
            ("x = a()  # note", "x = a()", vec![]),
            ("if a:\n    x = 1\nelse:\n    y = 2", "if a:\n    x = 1\nelse:\n    y = 3", vec!["y"]),
            ("if a:\n    x = 1\nelse:\n    def y(): pass", "if b:\n    x = 1\nelse:\n    def y(): pass", vec!["x", "y"]),
            ("try:\n    from a import x\nexcept E: x = None", "try:\n    from b import x\nexcept E: x = None", vec!["x"]),
            ("from a import b as x, y", "from a import c as x, y", vec!["x", "y"]),
            ("with a() as x: y = x", "with b() as x: y = x", vec!["x", "y"]),
            ("for x in a: pass", "for x in b: pass", vec!["x"]),
            ("class C(D):\n    x = 1", "class C(Q):\n    x = 1", vec!["C"]),
            ("class C:\n    x = 1", "class C:\n    x = 2", vec!["C"]),
            ("class C:\n    class D:\n        x = 1", "class C:\n    class D:\n        x = 2", vec!["C", "D"]),
            ("@fixture(name='fixture_name')\ndef f(): return a", "@fixture(name='fixture_name')\ndef f(): return b", vec!["f", "fixture_name"]),
            ("__all__ = ['x', 'y']", "__all__ = ['x']", vec!["x", "y"]),
            ("type x = A", "type x = B", vec!["x"]),
        ] {
            // @param text: the code.
            let rows_of = |text: &str| rows(&tree(text).unwrap());
            assert_eq!(named(&changed(&rows_of(before), &rows_of(after))), names, "{before}\n->\n{after}");
        }
        // @param text: the code.
        let rows_of = |text: &str| rows(&tree(text).unwrap());
        let star = changed(&rows_of("from a import *"), &rows_of("from b import *"));
        assert!(is_star_among(&star) && star.len() == 1);
        assert!(hands_on(&rows_of("if x:\n    from a import *")) && !hands_on(&rows_of("from a import b\nx = b * 2")));
    }

    #[test]
    fn a_declaration_depends_on_the_names_it_is_read_from() {
        let file = tree("from a import make\nx = make()\ndef f():\n    r = make()\n    return r\ndef g():\n    make()\nclass C(D):\n    def m(self): self.a = x\n").unwrap();
        for (name, expected) in [("make", vec!["f", "x", "make"]), ("x", vec!["C", "x"]), ("D", vec!["C"]), ("a", vec!["C", "make"])] {
            assert_eq!(named(&dependents(&file, &HashSet::from([hash_of(name)]))), NAMES.into_iter().filter(|n| expected.contains(n)).collect::<Vec<_>>(), "{name}");
        }
        assert_eq!(statements_naming(&file, &HashSet::from([hash_of("make")])), [(1, 1), (2, 2), (3, 5), (6, 7)]);
    }
}
