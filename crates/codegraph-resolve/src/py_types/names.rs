//! What each name in a Python file is bound to, and in which scope.

use crate::source_files::{At, Source};
use codegraph_extract::pyast::{self, contains, Ast, P};
use codegraph_extract::tsast::{Field, Id, NIL};
use std::collections::{HashMap, HashSet};

/// How a name, or the member of an object, gets a value: the node that gives it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bind {
    /// `x = …`, `x: T`.
    Assignment(Id),
    /// `x += …`
    Augmented(Id),
    /// `(x := …)`
    Walrus(Id),
    /// `for x in …`: the statement, or the clause of a comprehension.
    Loop(Id),
    /// `with … as x`: the item.
    With(Id),
    /// `except … as x`: the clause.
    Except(Id),
    /// `import a.b`, `import a as x`: the dotted name or the aliased one.
    Import(Id),
    /// `from m import x`: the dotted name or the aliased one.
    From(Id),
    Function(Id),
    Class(Id),
    /// The parameter as a whole.
    Parameter(Id),
    /// `[T]` of a function, a class or a `type` statement.
    TypeParameter(Id),
    /// `type X = …`
    Alias(Id),
    /// A name that a `case` takes out: the clause.
    Case(Id),
    /// `del x`
    Deleted,
    Other,
}

/// A Python file that was read: its tree and what binds its names.
pub struct PyFile {
    pub path: String,
    pub ast: Ast,
    /// Each name's bindings: the scope it is seen in and its identifier, in source order.
    names: HashMap<Box<str>, Vec<(Id, Id)>>,
    /// The names that a function takes from the module or from the function around it.
    elsewhere: HashMap<(Id, Box<str>), bool>,
    /// The members that are given a value, `self.x = …`: each name's attribute nodes.
    fields: HashMap<Box<str>, Vec<Id>>,
    /// The identifiers in what may tell a type: `isinstance(x, …)`, `type(x) is …`, a `case` of `match x`.
    tests: HashMap<Box<str>, Vec<Id>>,
    /// The fixtures of pytest that go by another name than their function: `@pytest.fixture(name="…")`.
    fixtures: HashMap<Box<str>, Vec<Id>>,
    /// The `from m import *` at the top of the file.
    pub stars: Vec<Id>,
}

impl Source for PyFile {
    type Tree = Ast;

    /// See `PyFile::of`. @param path: the path; @param tree: its tree.
    fn of(path: &str, tree: Ast) -> PyFile {
        PyFile::of(path, tree)
    }

    fn weight(&self) -> usize {
        self.ast.weight()
    }
}

/// Whether a node is a comprehension or a generator expression. @param kind: its kind.
pub fn is_comprehension(kind: P) -> bool {
    matches!(kind, P::ListComprehension | P::SetComprehension | P::DictComprehension | P::Generator)
}

/// Whether a node has a scope of its own. @param kind: its kind.
pub fn is_scope(kind: P) -> bool {
    matches!(kind, P::Module | P::Function | P::Lambda | P::Class) || is_comprehension(kind)
}

/// Whether names bound in a node are seen in the scope around it. @param kind: its kind.
fn is_part_of_target(kind: P) -> bool {
    matches!(kind, P::PatternList | P::TuplePattern | P::ListPattern | P::ListSplatPattern | P::ListSplat | P::Tuple | P::List | P::Paren | P::ExpressionList | P::AsTarget)
}

/// The names and members a target gives a value to. @param ast: the tree; @param target: the target; @param out: where the nodes go.
fn targets(ast: &Ast, target: Id, out: &mut Vec<Id>) {
    match ast.kind(target) {
        P::Identifier | P::Attribute => out.push(target),
        kind if is_part_of_target(kind) => ast.children(target).for_each(|child| targets(ast, child, out)),
        _ => {}
    }
}

/// The scope a node's own names are bound in. @param ast: the tree; @param id: a node; @param skips_comprehensions: whether a comprehension around it does not count, as for `:=`.
pub(super) fn scope_around(ast: &Ast, id: Id, skips_comprehensions: bool) -> Id {
    ast.ancestors(id).find(|a| is_scope(ast.kind(*a)) && !(skips_comprehensions && is_comprehension(ast.kind(*a)))).unwrap_or(0)
}

/// How the identifier or the attribute `id` gets a value. @param ast: the tree; @param id: the node.
pub fn bind_of(ast: &Ast, id: Id) -> Bind {
    let mut inner = id;
    for outer in ast.ancestors(id) {
        match ast.kind(outer) {
            kind if is_part_of_target(kind) => {}
            P::Assignment => return Bind::Assignment(outer),
            P::Augmented => return Bind::Augmented(outer),
            P::Walrus => return Bind::Walrus(outer),
            P::For | P::ForIn => return Bind::Loop(outer),
            P::AsPattern if ast.kind(ast.parent(outer)) == P::WithItem => return Bind::With(ast.parent(outer)),
            P::AsPattern if matches!(ast.kind(ast.parent(outer)), P::Except | P::ExceptGroup) => return Bind::Except(ast.parent(outer)),
            P::AliasedImport | P::DottedName => {
                let statement = ast.parent(outer);
                return match ast.kind(statement) {
                    P::Import => Bind::Import(outer),
                    P::ImportFrom | P::ImportFuture => Bind::From(outer),
                    _ => ast.ancestors(outer).find(|a| ast.kind(*a) == P::Case).map_or(Bind::Other, Bind::Case),
                };
            }
            P::Function => return Bind::Function(outer),
            P::Class => return Bind::Class(outer),
            P::Parameters | P::LambdaParameters => return Bind::Parameter(inner),
            P::TypedParameter | P::DefaultParameter | P::TypedDefaultParameter | P::DictSplatPattern => {}
            P::Type | P::TypeParameters | P::ConstrainedType | P::SplatType => {
                if let Some(owner) = ast.ancestors(outer).find(|a| matches!(ast.kind(*a), P::TypeParameters | P::TypeAlias)) {
                    if ast.kind(owner) == P::TypeAlias {
                        return Bind::Alias(owner);
                    }
                }
                return Bind::TypeParameter(id);
            }
            P::Delete => return Bind::Deleted,
            P::CasePattern | P::SplatPattern | P::AsPattern => return ast.ancestors(outer).find(|a| ast.kind(*a) == P::Case).map_or(Bind::Other, Bind::Case),
            _ => return Bind::Other,
        }
        inner = outer;
    }
    Bind::Other
}

/// The parameters of a function or a lambda. @param ast: the tree; @param function: the function.
pub fn parameters(ast: &Ast, function: Id) -> impl Iterator<Item = Id> + '_ {
    let list = ast.children(function).find(|c| matches!(ast.kind(*c), P::Parameters | P::LambdaParameters));
    list.into_iter().flat_map(|list| ast.children(list))
}

/// The identifier a parameter is called by; none for `*` and `/`. @param ast: the tree; @param parameter: the parameter.
pub fn parameter_name(ast: &Ast, parameter: Id) -> Option<Id> {
    match ast.kind(parameter) {
        P::Identifier => Some(parameter),
        P::DefaultParameter | P::TypedDefaultParameter => ast.child(parameter, Field::Name),
        P::TypedParameter | P::ListSplatPattern | P::DictSplatPattern => ast.children(parameter).next().and_then(|inner| parameter_name(ast, inner)),
        _ => None,
    }
}

/// How many stars stand before a parameter's name. @param ast: the tree; @param parameter: the parameter.
pub fn stars_of(ast: &Ast, parameter: Id) -> usize {
    match ast.kind(parameter) {
        P::ListSplatPattern => 1,
        P::DictSplatPattern => 2,
        P::TypedParameter => ast.children(parameter).next().map_or(0, |inner| stars_of(ast, inner)),
        _ => 0,
    }
}

/// The function a decorated definition holds, or the definition itself. @param ast: the tree; @param node: a statement.
pub fn undecorated(ast: &Ast, node: Id) -> Id {
    if ast.kind(node) == P::Decorated { ast.child(node, Field::Definition).unwrap_or(node) } else { node }
}

/// A function's or a class's decorators, the nearest first: their expressions. @param ast: the tree; @param definition: the function or class.
pub fn decorators(ast: &Ast, definition: Id) -> Vec<Id> {
    let around = ast.parent(definition);
    if around == NIL || ast.kind(around) != P::Decorated {
        return Vec::new();
    }
    let mut found: Vec<Id> = ast.children(around).filter(|c| ast.kind(*c) == P::Decorator).filter_map(|d| ast.children(d).next()).collect();
    found.reverse();
    found
}

/// The name that a decorator gives a fixture of pytest: `@pytest.fixture(name="…")`. @param ast: the tree; @param function: the function.
fn fixture_name(ast: &Ast, function: Id) -> Option<Box<str>> {
    let mark = decorators(ast, function).into_iter().find(|d| last_name(ast, *d) == "fixture")?;
    let arguments = ast.child(mark, Field::Arguments)?;
    let named = ast.children(arguments).find(|a| ast.kind(*a) == P::KeywordArgument && ast.child(*a, Field::Name).is_some_and(|n| ast.text(n) == "name"))?;
    let value = ast.child(named, Field::Value).filter(|v| ast.kind(*v) == P::Str)?;
    Some(ast.text(value).trim_matches(['"', '\'']).into())
}

/// The last name of `a.b.c`, or the name itself. @param ast: the tree; @param node: the expression.
pub fn last_name(ast: &Ast, node: Id) -> &str {
    match ast.kind(node) {
        P::Attribute => ast.child(node, Field::Attribute).map_or("", |a| ast.text(a)),
        P::Identifier => ast.text(node),
        P::Call => ast.child(node, Field::Function).map_or("", |f| last_name(ast, f)),
        _ => "",
    }
}

/// Whether a function is one of a class's own. `if TYPE_CHECKING:` and `try:` in a class's body do not make a scope of their own. @param ast: the tree; @param function: the function.
pub fn class_of_method(ast: &Ast, function: Id) -> Option<Id> {
    let block = ast.ancestors(function).find(|a| ast.kind(*a) != P::Decorated)?;
    let mut around = block;
    while matches!(ast.kind(around), P::Block | P::If | P::Else | P::Elif | P::Try | P::Except | P::Decorated) {
        around = ast.parent(around);
    }
    (ast.kind(around) == P::Class).then_some(around)
}

impl PyFile {
    /// Read a file's names. @param path: its path in the project; @param source: its text.
    pub fn read(path: &str, source: &str) -> Option<PyFile> {
        Some(Self::of(path, pyast::read(source)?))
    }

    /// The names of a file that is parsed. @param path: its path in the project; @param ast: its table.
    pub fn of(path: &str, ast: Ast) -> PyFile {
        let mut file = PyFile { path: path.to_string(), ast, names: HashMap::new(), elsewhere: HashMap::new(), fields: HashMap::new(), tests: HashMap::new(), fixtures: HashMap::new(), stars: Vec::new() };
        file.find_elsewhere();
        for id in 0..file.ast.len() as Id {
            file.bind(id);
        }
        file
    }

    /// Notes what `global` and `nonlocal` say.
    fn find_elsewhere(&mut self) {
        let ast = &self.ast;
        for id in (0..ast.len() as Id).filter(|id| matches!(ast.kind(*id), P::Global | P::Nonlocal)) {
            let scope = scope_around(ast, id, true);
            for name in ast.children(id) {
                self.elsewhere.insert((scope, ast.text(name).into()), ast.kind(id) == P::Global);
            }
        }
    }

    /// Notes what a node binds. @param id: the node.
    fn bind(&mut self, id: Id) {
        let ast = &self.ast;
        let mut bound = Vec::new();
        let mut scope = None;
        match ast.kind(id) {
            P::Assignment | P::Augmented | P::For | P::ForIn => {
                if let Some(left) = ast.child(id, Field::Left) {
                    targets(ast, left, &mut bound);
                }
            }
            P::Walrus => {
                bound.extend(ast.child(id, Field::Name));
                scope = Some(scope_around(ast, id, true));
            }
            P::AsTarget => ast.children(id).for_each(|child| targets(ast, child, &mut bound)),
            P::Delete => ast.children(id).for_each(|child| targets(ast, child, &mut bound)),
            P::Import | P::ImportFrom | P::ImportFuture => {
                for name in ast.children(id).filter(|c| ast.field_of(*c) == Field::Name) {
                    match ast.kind(name) {
                        P::AliasedImport => bound.extend(ast.child(name, Field::Alias)),
                        _ => bound.extend(ast.children(name).next()),
                    }
                }
                if ast.has(id, P::WildcardImport) && scope_around(ast, id, true) == 0 {
                    self.stars.push(id);
                }
            }
            P::Function | P::Class => {
                bound.extend(ast.child(id, Field::Name));
                if let Some(name) = fixture_name(ast, id) {
                    self.fixtures.entry(name).or_default().push(id);
                }
                scope = Some(scope_around(ast, id, false));
            }
            P::Parameters | P::LambdaParameters => {
                bound.extend(ast.children(id).filter_map(|p| parameter_name(ast, p)));
                scope = Some(ast.parent(id));
            }
            P::TypeParameters if ast.field_of(id) == Field::TypeParameters => {
                scope = Some(ast.parent(id));
                for ty in ast.children(id) {
                    let mut name = ty;
                    while !matches!(ast.kind(name), P::Identifier) {
                        let Some(inner) = ast.children(name).next() else { break };
                        name = inner;
                    }
                    bound.push(name);
                }
            }
            P::TypeAlias => {
                let mut name = ast.child(id, Field::Left);
                while let Some(node) = name.filter(|n| ast.kind(*n) != P::Identifier) {
                    name = ast.children(node).next();
                }
                bound.extend(name);
            }
            P::CasePattern => {
                let captured = ast.children(id).next().filter(|c| ast.kind(*c) == P::DottedName && ast.children(*c).count() == 1 && ast.text(*c) != "_");
                bound.extend(captured.and_then(|c| ast.children(c).next()));
            }
            P::SplatPattern => bound.extend(ast.child_of(id, P::Identifier)),
            P::AsPattern if ast.ancestors(id).any(|a| ast.kind(a) == P::Case) => bound.extend(ast.children(id).filter(|c| ast.kind(*c) == P::Identifier).last()),
            P::Call if matches!(ast.child(id, Field::Function).map(|f| ast.text(f)), Some("isinstance" | "issubclass" | "callable" | "type")) => {
                let tested = ast.child(id, Field::Arguments).and_then(|a| ast.children(a).next());
                let mut root = tested;
                while let Some(node) = root.filter(|n| ast.kind(*n) == P::Attribute) {
                    root = ast.child(node, Field::Object);
                }
                if let Some(root) = root.filter(|r| ast.kind(*r) == P::Identifier) {
                    let name = ast.text(root).into();
                    self.tests.entry(name).or_default().push(root);
                }
            }
            P::Match => {
                if let Some(subject) = ast.child(id, Field::Subject).filter(|s| ast.kind(*s) == P::Identifier) {
                    let name = ast.text(subject).into();
                    self.tests.entry(name).or_default().push(subject);
                }
            }
            _ => return,
        }
        let ast = &self.ast;
        let scope = scope.unwrap_or_else(|| if ast.kind(id) == P::ForIn { ast.parent(id) } else { scope_around(ast, id, false) });
        for node in bound {
            if ast.kind(node) == P::Attribute {
                if let Some(name) = ast.child(node, Field::Attribute) {
                    self.fields.entry(ast.text(name).into()).or_default().push(node);
                }
                continue;
            }
            let text = ast.text(node);
            let scope = self.real_scope(scope, text);
            self.names.entry(text.into()).or_default().push((scope, node));
        }
    }

    /// The scope a name bound in `scope` belongs to, after `global` and `nonlocal`. @param scope: where it is bound; @param name: the name.
    fn real_scope(&self, scope: Id, name: &str) -> Id {
        let mut scope = scope;
        while let Some(is_global) = self.elsewhere.get(&(scope, Box::<str>::from(name))) {
            if *is_global {
                return 0;
            }
            scope = self.ast.ancestors(scope).find(|a| matches!(self.ast.kind(*a), P::Function | P::Lambda)).unwrap_or(0);
            if scope == 0 {
                break;
            }
        }
        scope
    }

    /// The identifiers that bind a name in a scope, in source order. @param scope: the scope; @param name: the name.
    pub fn bindings(&self, scope: Id, name: &str) -> impl Iterator<Item = Id> + '_ {
        self.names.get(name).into_iter().flatten().filter(move |(s, _)| *s == scope).map(|(_, id)| *id)
    }

    /// The scopes and the identifiers a name is bound by anywhere in the file. @param name: the name.
    pub fn all_bindings(&self, name: &str) -> &[(Id, Id)] {
        self.names.get(name).map_or(&[], Vec::as_slice)
    }

    /// The scope that a binding is seen in. @param id: the identifier.
    pub fn scope_binding(&self, id: Id) -> Option<Id> {
        self.all_bindings(self.ast.text(id)).iter().find(|(_, bound)| *bound == id).map(|(scope, _)| *scope)
    }

    /// The functions that are fixtures of pytest under another name than their own. @param name: the fixture's name.
    pub fn renamed_fixtures(&self, name: &str) -> &[Id] {
        self.fixtures.get(name).map_or(&[], Vec::as_slice)
    }

    /// The names bound in a scope. @param scope: the scope.
    pub fn names_in(&self, scope: Id) -> HashSet<&str> {
        self.names.iter().filter(|(_, places)| places.iter().any(|(s, _)| *s == scope)).map(|(name, _)| &**name).collect()
    }

    /// Where a member of that name is given a value, on whatever object: the attribute nodes. @param name: the name.
    pub fn given(&self, name: &str) -> &[Id] {
        self.fields.get(name).map_or(&[], Vec::as_slice)
    }

    /// Where the type of a name, or of a member of it, is asked for. @param name: the name.
    pub fn tested(&self, name: &str) -> &[Id] {
        self.tests.get(name).map_or(&[], Vec::as_slice)
    }

    /// The scope whose name a use means; none when no scope of the file binds it. @param name: the name; @param from: where it is used.
    pub fn scope_of(&self, name: &str, from: Id) -> Option<Id> {
        let places = self.names.get(name)?;
        let ast = &self.ast;
        let mut inner = from;
        let mut is_innermost = true;
        for outer in ast.ancestors(from) {
            let kind = ast.kind(outer);
            let is_seen = match kind {
                P::Function | P::Class | P::TypeAlias => {
                    let in_body = ast.field_of(inner) == Field::Body && (kind == P::Function || is_innermost);
                    let is_type_parameter = places.iter().any(|(s, id)| *s == outer && ast.ancestors(*id).take_while(|a| *a != outer).any(|a| ast.field_of(a) == Field::TypeParameters));
                    is_innermost &= ast.field_of(inner) != Field::Body;
                    if in_body && self.elsewhere.contains_key(&(outer, Box::<str>::from(name))) {
                        let scope = self.real_scope(outer, name);
                        return places.iter().any(|(s, _)| *s == scope).then_some(scope);
                    }
                    in_body || is_type_parameter && ast.field_of(inner) != Field::Name
                }
                P::Lambda => {
                    is_innermost = false;
                    ast.field_of(inner) == Field::Body
                }
                P::Module => true,
                _ if is_comprehension(kind) => {
                    let first = ast.child_of(outer, P::ForIn);
                    let is_source = first == Some(inner) && ast.child(inner, Field::Right).is_some_and(|right| contains(ast, right, from));
                    is_innermost &= is_source;
                    !is_source
                }
                _ => false,
            };
            if is_seen && places.iter().any(|(s, _)| *s == outer) {
                return Some(outer);
            }
            inner = outer;
        }
        None
    }
}

/// A declaration's place in a file. @param file: the file; @param node: the node.
pub fn at(file: u32, node: Id) -> At {
    At { file, node }
}
