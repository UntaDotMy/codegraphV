//! What each name in a TypeScript or JavaScript file declares, where it is visible, and what the
//! file exports.

use codegraph_extract::tsast::{self, Ast, Field, Id, K, NIL};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// A file, by its place in the reader's table.
pub type FileId = u32;

/// A node of a file.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct At {
    pub file: FileId,
    pub node: Id,
}

/// What a file (or a namespace) gives out under a name.
#[derive(Clone, Debug)]
pub enum Export {
    /// A name of the same scope.
    Local(Box<str>),
    /// The declaration itself.
    Decl(Id),
    /// An expression: `export default x`, `module.exports = x`.
    Expr(Id),
    /// A name of another module.
    From(Box<str>, Box<str>),
    /// Another module as a whole: `export * as ns from`.
    All(Box<str>),
}

/// The names a file gives out.
#[derive(Default)]
pub struct Exports {
    pub named: HashMap<Box<str>, Vec<Export>>,
    /// The modules of `export * from`.
    pub stars: Vec<Box<str>>,
}

/// How a name was declared.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decl {
    /// `const x = …`: the declarator.
    Variable(Id),
    /// `for (const x of …)`: the loop.
    Loop(Id),
    /// A function, a method or a signature with a name.
    Function(Id),
    Class(Id),
    Interface(Id),
    Alias(Id),
    Enum(Id),
    Namespace(Id),
    TypeParameter(Id),
    /// A parameter, and its place in the list.
    Parameter(Id),
    /// A name taken out of a value by a pattern: the pattern node that holds it.
    Pattern(Id),
    /// An import: the specifier, the clause or the statement.
    Import(Id),
    /// A member of a class, an interface or an object.
    Member(Id),
    /// `catch (e)`, a mapped type's key, an inferred type.
    Untyped,
}

/// The side of the language a name is read on: `Foo` may be a type and a value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Space {
    Value,
    Type,
    /// What stands before the dot of a type: a namespace, an enum or an import, whatever else has the name nearer by.
    Holder,
}

/// A file that was read: its tree, its names, its exports.
pub struct SourceFile {
    pub path: String,
    pub ast: Ast,
    pub exports: Exports,
    /// Each name's declarations: the node it is visible in, and its identifier.
    names: HashMap<Box<str>, Vec<(Id, Id)>>,
}

/// The members and the bases that assignments give a class or a constructor function.
#[derive(Default)]
pub struct Made {
    /// The assignments under each name.
    pub members: HashMap<Box<str>, Vec<Id>>,
    /// The objects whose members it has: `F.prototype = x`, `Object.assign(F.prototype, x)`.
    pub behind: Vec<Id>,
    /// The classes it extends: `inherits(F, B)`.
    pub parents: Vec<Id>,
}

/// The files read in a run, so that each is parsed once however many threads ask for it. Whoever asked keeps the file; this only knows where it is.
#[derive(Default)]
pub struct Parsed {
    files: Mutex<HashMap<String, Arc<Mutex<Weak<SourceFile>>>>>,
    /// The tables extraction made, each until its file is first asked for.
    handed_on: Mutex<HashMap<String, Ast>>,
}

impl Parsed {
    /// Take the tables that extraction made. @param tables: the tables by file.
    pub fn hand_on(&self, tables: HashMap<String, Ast>) {
        *self.handed_on.lock().unwrap_or_else(PoisonError::into_inner) = tables;
    }

    /// A file that a thread still holds, or that is read now. @param path: the file; @param read: reads it.
    pub fn get(&self, path: &str, read: impl FnOnce() -> Option<SourceFile>) -> Option<Arc<SourceFile>> {
        let slot = Arc::clone(self.files.lock().unwrap_or_else(PoisonError::into_inner).entry(path.to_string()).or_default());
        let mut place = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = place.upgrade() {
            return Some(file);
        }
        let handed_on = self.handed_on.lock().unwrap_or_else(PoisonError::into_inner).remove(path);
        let file = Arc::new(match handed_on {
            Some(ast) => SourceFile::of(path, ast),
            None => read()?,
        });
        *place = Arc::downgrade(&file);
        Some(file)
    }
}

/// Whether a node is a function of any form that has a body or a signature. @param kind: the node's kind.
pub fn is_function(kind: K) -> bool {
    matches!(
        kind,
        K::FunctionDeclaration
            | K::GeneratorDeclaration
            | K::FunctionSignature
            | K::FunctionExpression
            | K::GeneratorExpression
            | K::ArrowFunction
            | K::MethodDefinition
            | K::MethodSignature
            | K::AbstractMethod
            | K::CallSignature
            | K::ConstructSignature
            | K::FunctionType
            | K::ConstructorType
    )
}

/// Whether a node is a class of any form. @param kind: the node's kind.
pub fn is_class(kind: K) -> bool {
    matches!(kind, K::ClassDeclaration | K::AbstractClass | K::ClassExpression)
}

/// Whether a node is a string written out: in quotes, or a template that takes nothing in. @param ast: the tree; @param id: the node.
pub fn is_string(ast: &Ast, id: Id) -> bool {
    match ast.kind(id) {
        K::Str => true,
        K::Template => !ast.text(id).contains("${"),
        _ => false,
    }
}

/// The text of a string literal, or of any other name as written. @param ast: the tree; @param id: the node.
pub fn name_text(ast: &Ast, id: Id) -> &str {
    let text = ast.text(id);
    match ast.kind(id) {
        _ if is_string(ast, id) => text.get(1..text.len().saturating_sub(1)).unwrap_or(""),
        K::ComputedName => match ast.children(id).next() {
            Some(inner) if ast.kind(inner) == K::Str => name_text(ast, inner),
            _ => text,
        },
        _ => text,
    }
}

/// The names a pattern binds. @param ast: the tree; @param id: the pattern; @param out: where the identifiers go.
fn pattern_names(ast: &Ast, id: Id, out: &mut Vec<Id>) {
    match ast.kind(id) {
        K::Identifier | K::ShorthandPattern => out.push(id),
        K::ObjectPattern | K::ArrayPattern | K::RestPattern => {
            for child in ast.children(id) {
                pattern_names(ast, child, out);
            }
        }
        K::PairPattern => {
            if let Some(value) = ast.child(id, Field::Value) {
                pattern_names(ast, value, out);
            }
        }
        K::AssignmentPattern | K::ObjectAssignmentPattern => {
            if let Some(left) = ast.child(id, Field::Left) {
                pattern_names(ast, left, out);
            }
        }
        _ => {}
    }
}

/// Whether a node takes a value apart, or is a part of one that does. @param kind: the node's kind.
fn is_pattern(kind: K) -> bool {
    matches!(kind, K::ObjectPattern | K::ArrayPattern | K::RestPattern | K::PairPattern | K::AssignmentPattern | K::ObjectAssignmentPattern)
}

/// How the identifier `id` was declared. @param ast: the tree; @param id: the identifier.
pub fn declaration_of(ast: &Ast, id: Id) -> Decl {
    let parent = ast.parent(id);
    match ast.kind(parent) {
        K::VariableDeclarator => Decl::Variable(parent),
        K::ForInStatement => Decl::Loop(parent),
        K::FunctionDeclaration | K::GeneratorDeclaration | K::FunctionSignature | K::FunctionExpression | K::GeneratorExpression => Decl::Function(parent),
        K::ArrowFunction | K::FormalParameters => Decl::Parameter(id),
        K::RequiredParameter | K::OptionalParameter => Decl::Parameter(parent),
        kind if is_class(kind) => Decl::Class(parent),
        K::InterfaceDeclaration => Decl::Interface(parent),
        K::TypeAlias => Decl::Alias(parent),
        K::EnumDeclaration => Decl::Enum(parent),
        K::InternalModule | K::Module | K::NestedIdentifier => {
            let module = ast.ancestors(id).find(|a| matches!(ast.kind(*a), K::InternalModule | K::Module));
            module.map_or(Decl::Untyped, Decl::Namespace)
        }
        K::TypeParameter => Decl::TypeParameter(parent),
        K::ImportSpecifier | K::ImportClause | K::NamespaceImport | K::ImportRequire | K::ImportAlias => Decl::Import(parent),
        kind if is_pattern(kind) => Decl::Pattern(id),
        _ => Decl::Untyped,
    }
}

/// Whether a declaration gives its name on a side of the language. @param decl: the declaration; @param space: the side.
pub fn declares_in(decl: Decl, space: Space) -> bool {
    match decl {
        Decl::Enum(_) | Decl::Import(_) | Decl::Namespace(_) => true,
        Decl::Class(_) => space != Space::Holder,
        Decl::Interface(_) | Decl::Alias(_) | Decl::TypeParameter(_) => space == Space::Type,
        Decl::Untyped => space != Space::Holder,
        _ => space == Space::Value,
    }
}

impl SourceFile {
    /// Read a file's names. @param path: its path in the project; @param language: its grammar; @param source: its text.
    pub fn read(path: &str, language: &str, source: &str) -> Option<SourceFile> {
        Some(Self::of(path, tsast::read_script(language, source)?))
    }

    /// The names of a file that is parsed. @param path: its path in the project; @param ast: its table.
    pub fn of(path: &str, ast: Ast) -> SourceFile {
        let mut names: HashMap<Box<str>, Vec<(Id, Id)>> = HashMap::new();
        for id in 0..ast.len() as Id {
            let mut bound = Vec::new();
            let scope = match ast.kind(id) {
                K::VariableDeclarator => {
                    if let Some(name) = ast.child(id, Field::Name) {
                        pattern_names(&ast, name, &mut bound);
                    }
                    Self::scope_of(&ast, ast.parent(id), ast.kind(ast.parent(id)) == K::VariableDeclaration)
                }
                K::ForInStatement => {
                    if ast.child(id, Field::Kind).is_some() {
                        if let Some(left) = ast.child(id, Field::Left) {
                            pattern_names(&ast, left, &mut bound);
                        }
                    }
                    id
                }
                K::FunctionDeclaration | K::GeneratorDeclaration | K::FunctionSignature | K::ClassDeclaration | K::AbstractClass | K::InterfaceDeclaration | K::TypeAlias | K::EnumDeclaration => {
                    bound.extend(ast.child(id, Field::Name));
                    Self::scope_of(&ast, id, false)
                }
                K::InternalModule | K::Module => {
                    if let Some(mut name) = ast.child(id, Field::Name).filter(|n| ast.kind(*n) != K::Str) {
                        while ast.kind(name) == K::NestedIdentifier {
                            name = ast.children(name).next().unwrap_or(NIL);
                        }
                        bound.push(name);
                    }
                    Self::scope_of(&ast, id, false)
                }
                K::FunctionExpression | K::GeneratorExpression | K::ClassExpression => {
                    bound.extend(ast.child(id, Field::Name));
                    id
                }
                K::ArrowFunction => {
                    bound.extend(ast.child(id, Field::Parameter));
                    id
                }
                K::FormalParameters => {
                    for param in ast.children(id) {
                        let pattern = match ast.kind(param) {
                            K::RequiredParameter | K::OptionalParameter => ast.child(param, Field::Pattern).unwrap_or(NIL),
                            _ => param,
                        };
                        pattern_names(&ast, pattern, &mut bound);
                    }
                    ast.parent(id)
                }
                K::TypeParameter => {
                    bound.extend(ast.child(id, Field::Name));
                    ast.parent(ast.parent(id))
                }
                K::InferType => {
                    bound.extend(ast.child_of(id, K::TypeIdentifier));
                    ast.ancestors(id).find(|a| ast.kind(*a) == K::ConditionalType).unwrap_or(0)
                }
                K::MappedTypeClause => {
                    bound.extend(ast.child(id, Field::Name));
                    ast.parent(id)
                }
                K::CatchClause => {
                    if let Some(param) = ast.child(id, Field::Parameter) {
                        pattern_names(&ast, param, &mut bound);
                    }
                    id
                }
                K::ImportSpecifier => {
                    bound.extend(ast.child(id, Field::Alias).or_else(|| ast.child(id, Field::Name)));
                    Self::scope_of(&ast, id, false)
                }
                K::ImportClause | K::NamespaceImport | K::ImportRequire | K::ImportAlias => {
                    bound.extend(ast.child_of(id, K::Identifier));
                    Self::scope_of(&ast, id, false)
                }
                _ => continue,
            };
            for ident in bound {
                let text = ast.text(ident);
                if !text.is_empty() {
                    names.entry(text.into()).or_default().push((scope, ident));
                }
            }
        }
        let exports = Self::exports_of(&ast, 0);
        let mut file = SourceFile { path: path.to_string(), ast, exports, names };
        for id in 0..file.ast.len() as Id {
            if let Some((name, value)) = file.commonjs_export(id) {
                let name: Box<str> = name.into();
                if &*name == "export=" && file.ast.ancestors(id).find(|a| file.ast.kind(*a) != K::Assignment).is_some_and(|s| file.ast.kind(s) == K::ExpressionStatement && file.ast.parent(s) == 0) {
                    file.exports.named.remove(&name);
                }
                file.exports.named.entry(name).or_default().push(Export::Expr(value));
            }
        }
        file
    }

    /// The node a declaration at `id` is visible in. @param ast: the tree; @param id: the declaration; @param hoisted: `var`, visible in the whole function.
    fn scope_of(ast: &Ast, id: Id, hoisted: bool) -> Id {
        ast.ancestors(id)
            .find(|a| match ast.kind(*a) {
                K::Program => true,
                kind if is_function(kind) => true,
                K::StatementBlock => !hoisted || matches!(ast.kind(ast.parent(*a)), K::InternalModule | K::Module),
                K::ClassStaticBlock | K::SwitchBody | K::ForStatement | K::ForInStatement => !hoisted,
                _ => false,
            })
            .unwrap_or(0)
    }

    /// The declarations a name has where `from` is written, the nearest scope's only.
    /// @param name: the name; @param from: the node that reads it; @param space: the side it is read on.
    pub fn lookup(&self, name: &str, from: Id, space: Space) -> Vec<Id> {
        let Some(bound) = self.names.get(name) else { return Vec::new() };
        // @param scope: a scope.
        let found = |scope: Id| -> Vec<Id> {
            bound.iter().filter(|(s, id)| *s == scope && declares_in(declaration_of(&self.ast, *id), space)).map(|(_, id)| *id).collect()
        };
        for scope in std::iter::once(from).chain(self.ast.ancestors(from)) {
            if bound.iter().any(|(s, _)| *s == scope) {
                let here = found(scope);
                if !here.is_empty() {
                    return here;
                }
            }
        }
        Vec::new()
    }

    /// Whether a name is one of the file's own values wherever it is declared: a variable, a parameter, a function, a class, but no import and nothing that holds a module.
    /// @param name: the name; @param is_module: whether a value, as written, is a module.
    pub fn declares(&self, name: &str, is_module: fn(&str) -> bool) -> bool {
        self.names.get(name).is_some_and(|bound| bound.iter().any(|(_, id)| self.is_own(*id, is_module)))
    }

    /// Whether a name means something declared around the place it is read, below the top of the file, and so nothing the file has imported.
    /// @param name: the name; @param at: the line and the column it is read at; @param target: a line whose declaration does not count; @param is_module: as for `declares`.
    pub fn hides(&self, name: &str, at: (u32, u32), target: Option<u32>, is_module: fn(&str) -> bool) -> bool {
        let Some(bound) = self.names.get(name) else { return false };
        let Some(byte) = self.ast.byte_at(at.0, at.1) else { return false };
        let node = self.ast.innermost(byte);
        let space = if self.ast.kind(node) == K::TypeIdentifier { Space::Type } else { Space::Value };
        self.lookup(name, node, space).into_iter().any(|id| {
            let is_inner = bound.iter().any(|(scope, own)| *own == id && *scope != 0);
            let is_type = matches!(declaration_of(&self.ast, id), Decl::Interface(_) | Decl::Alias(_) | Decl::TypeParameter(_) | Decl::Enum(_));
            is_inner && target != Some(self.ast.line_of(self.ast.range(id).0)) && (is_type || self.is_own(id, is_module))
        })
    }

    /// Whether a declaration is of a value made in the file. @param id: the declaration's identifier; @param is_module: as for `declares`.
    fn is_own(&self, id: Id, is_module: fn(&str) -> bool) -> bool {
        let declarator = match declaration_of(&self.ast, id) {
            Decl::Variable(declarator) => Some(declarator),
            Decl::Pattern(_) => self.ast.ancestors(id).find(|a| !is_pattern(self.ast.kind(*a))).filter(|a| self.ast.kind(*a) == K::VariableDeclarator),
            Decl::Loop(_) | Decl::Function(_) | Decl::Class(_) | Decl::Parameter(_) => None,
            Decl::Untyped if self.ast.kind(self.ast.parent(id)) == K::CatchClause => None,
            _ => return false,
        };
        !declarator.and_then(|d| self.ast.child(d, Field::Value)).is_some_and(|value| is_module(self.ast.text(value)))
    }

    /// The declarations a scope itself makes under a name. @param name: the name; @param scope: the scope's node.
    pub fn declared_in(&self, name: &str, scope: Id) -> Vec<Id> {
        self.names.get(name).map_or_else(Vec::new, |bound| bound.iter().filter(|(s, _)| *s == scope).map(|(_, id)| *id).collect())
    }

    /// Every declaration that shares the name and the scope of `ident`. @param ident: a declaration's identifier.
    pub fn merged_with(&self, ident: Id) -> Vec<Id> {
        let Some(bound) = self.names.get(self.ast.text(ident)) else { return vec![ident] };
        let Some((scope, _)) = bound.iter().find(|(_, id)| *id == ident) else { return vec![ident] };
        bound.iter().filter(|(s, _)| s == scope).map(|(_, id)| *id).collect()
    }

    /// What the statements of `scope` give out. @param ast: the tree; @param scope: the program or a namespace's block.
    pub fn exports_of(ast: &Ast, scope: Id) -> Exports {
        let mut out = Exports::default();
        for statement in ast.children(scope) {
            match ast.kind(statement) {
                K::ExportStatement => Self::export_statement(ast, statement, &mut out),
                _ if scope != 0 => Self::export_declaration(ast, statement, false, &mut out),
                _ => {}
            }
        }
        out
    }

    /// @param ast: the tree; @param statement: an `export …`; @param out: the exports so far.
    fn export_statement(ast: &Ast, statement: Id, out: &mut Exports) {
        let source = ast.child(statement, Field::Source).map(|s| Box::<str>::from(name_text(ast, s)));
        let default = ast.has(statement, K::WordDefault);
        if let Some(clause) = ast.child_of(statement, K::ExportClause) {
            for item in ast.children(clause).filter(|c| ast.kind(*c) == K::ExportSpecifier) {
                let Some(name) = ast.child(item, Field::Name) else { continue };
                let name = name_text(ast, name);
                let alias = ast.child(item, Field::Alias).map_or(name, |a| name_text(ast, a));
                let export = match &source {
                    Some(source) => Export::From(source.clone(), name.into()),
                    None => Export::Local(name.into()),
                };
                out.named.entry(alias.into()).or_default().push(export);
            }
        } else if let Some(all) = ast.child_of(statement, K::NamespaceExport) {
            if let (Some(source), Some(name)) = (source, ast.children(all).find(|c| ast.kind(*c) != K::WordStar)) {
                out.named.entry(name_text(ast, name).into()).or_default().push(Export::All(source));
            }
        } else if let Some(source) = source {
            out.stars.push(source);
        } else if let Some(value) = ast.child(statement, Field::Value) {
            out.named.entry("default".into()).or_default().push(Export::Expr(value));
        } else if let Some(declaration) = ast.child(statement, Field::Declaration) {
            Self::export_declaration(ast, declaration, default, out);
        } else if let Some(value) = ast.children(statement).find(|c| !matches!(ast.kind(*c), K::Decorator | K::WordType)) {
            out.named.entry("export=".into()).or_default().push(Export::Expr(value));
        }
    }

    /// @param ast: the tree; @param declaration: what is declared; @param default: `export default`; @param out: the exports so far.
    fn export_declaration(ast: &Ast, declaration: Id, default: bool, out: &mut Exports) {
        match ast.kind(declaration) {
            K::AmbientDeclaration => {
                for inner in ast.children(declaration) {
                    Self::export_declaration(ast, inner, default, out);
                }
            }
            K::LexicalDeclaration | K::UsingDeclaration | K::VariableDeclaration => {
                let mut bound = Vec::new();
                for declarator in ast.children(declaration).filter(|c| ast.kind(*c) == K::VariableDeclarator) {
                    if let Some(name) = ast.child(declarator, Field::Name) {
                        pattern_names(ast, name, &mut bound);
                    }
                }
                for id in bound {
                    out.named.entry(ast.text(id).into()).or_default().push(Export::Decl(id));
                }
            }
            K::ImportAlias => {
                if let Some(name) = ast.child_of(declaration, K::Identifier) {
                    out.named.entry(ast.text(name).into()).or_default().push(Export::Decl(name));
                }
            }
            K::InternalModule | K::Module => {
                if let Some(mut name) = ast.child(declaration, Field::Name).filter(|n| ast.kind(*n) != K::Str) {
                    while ast.kind(name) == K::NestedIdentifier {
                        name = ast.children(name).next().unwrap_or(NIL);
                    }
                    out.named.entry(ast.text(name).into()).or_default().push(Export::Decl(name));
                }
            }
            _ => match ast.child(declaration, Field::Name) {
                Some(name) => {
                    let given = if default { "default" } else { ast.text(name) };
                    out.named.entry(given.into()).or_default().push(Export::Decl(name));
                }
                None if default => out.named.entry("default".into()).or_default().push(Export::Expr(declaration)),
                None => {}
            },
        }
    }

    /// The name and the value that `module.exports = x` or `exports.name = x` gives out, wherever in the file it stands. @param id: any node.
    fn commonjs_export(&self, id: Id) -> Option<(&str, Id)> {
        let ast = &self.ast;
        if ast.kind(id) != K::Assignment {
            return None;
        }
        let left = ast.child(id, Field::Left).filter(|l| ast.kind(*l) == K::Member)?;
        let (object, property) = (ast.child(left, Field::Object)?, ast.child(left, Field::Property)?);
        // @param node: an expression.
        let is_exports = |node: Id| match ast.kind(node) {
            K::Identifier => ast.text(node) == "exports" && self.lookup("exports", node, Space::Value).is_empty(),
            K::Member => ast.text(node) == "module.exports" && self.lookup("module", node, Space::Value).is_empty(),
            _ => false,
        };
        let name = match is_exports(object) {
            true => ast.text(property),
            false if is_exports(left) => "export=",
            false => return None,
        };
        let mut value = ast.child(id, Field::Right)?;
        while ast.kind(value) == K::Assignment {
            value = ast.child(value, Field::Right)?;
        }
        (!matches!(ast.text(value), "void 0" | "undefined" | "null")).then_some((name, value))
    }

    /// The module that a variable is `require`d from, and the names that lead to it there: none in `x = require('m')`, `y` in `x = require('m').y`, `x` in `{ x } = require('m')`. @param ident: the declaration's identifier.
    pub fn required(&self, ident: Id) -> Option<(&str, Vec<&str>)> {
        let ast = &self.ast;
        let (declarator, key) = match declaration_of(ast, ident) {
            Decl::Variable(node) => (node, None),
            Decl::Pattern(_) => {
                let parent = ast.parent(ident);
                let (pattern, key) = match ast.kind(parent) {
                    K::ObjectPattern => (parent, ident),
                    K::PairPattern => (ast.parent(parent), ast.child(parent, Field::Key)?),
                    _ => return None,
                };
                (ast.parent(pattern), Some(name_text(ast, key)))
            }
            _ => return None,
        };
        if ast.kind(declarator) != K::VariableDeclarator {
            return None;
        }
        let mut names: Vec<&str> = key.into_iter().collect();
        let mut call = ast.child(declarator, Field::Value)?;
        while ast.kind(call) == K::Member {
            names.insert(0, ast.text(ast.child(call, Field::Property)?));
            call = ast.child(call, Field::Object)?;
        }
        let callee = ast.child(call, Field::Function).filter(|c| ast.kind(call) == K::Call && ast.text(*c) == "require")?;
        // @param ident: the name of a variable.
        let is_made = |ident: Id| match declaration_of(ast, ident) {
            Decl::Variable(node) => ast.child(node, Field::Value).and_then(|v| ast.child(v, Field::Function)).is_some_and(|f| ast.text(f).ends_with("createRequire")),
            _ => false,
        };
        if !self.lookup("require", callee, Space::Value).into_iter().all(is_made) {
            return None;
        }
        Some((name_text(ast, ast.child(call, Field::Arguments).and_then(|a| ast.children(a).next()).filter(|s| is_string(ast, *s))?), names))
    }

    /// Whether `node` is `exports` or `module.exports`, what a CommonJS module gives out. @param node: any node.
    pub fn is_exports(&self, node: Id) -> bool {
        let ast = &self.ast;
        // @param name: a name.
        let own = |name: &str| !self.exports.named.is_empty() && self.lookup(name, node, Space::Value).is_empty();
        match ast.kind(node) {
            K::Identifier => ast.text(node) == "exports" && own("exports"),
            K::Member => ast.text(node) == "module.exports" && own("module"),
            _ => false,
        }
    }

    /// The `object.name = ` that a function is assigned to. @param function: the function.
    pub fn assigned_to(&self, function: Id) -> Option<Id> {
        let ast = &self.ast;
        let mut value = function;
        while ast.kind(ast.parent(value)) == K::Paren {
            value = ast.parent(value);
        }
        let assignment = ast.parent(value);
        let left = ast.child(assignment, Field::Left).filter(|_| ast.kind(assignment) == K::Assignment)?;
        (ast.field_of(value) == Field::Right && ast.kind(left) == K::Member && !self.is_exports(left)).then_some(left)
    }

    /// What JavaScript makes a class of: the members that `this.x = …` and `F.prototype.x = …` give, and what stands behind them. @param decl: a class or a function.
    pub fn made(&self, decl: Id) -> Made {
        let ast = &self.ast;
        let is_whole = !is_class(ast.kind(decl));
        let name = ast.child(decl, Field::Name).or_else(|| ast.child(ast.parent(decl), Field::Name).filter(|_| ast.kind(ast.parent(decl)) == K::VariableDeclarator));
        let name = name.map_or("", |n| ast.text(n));
        // @param node: an expression.
        let is_prototype = |node: Id| {
            ast.kind(node) == K::Member
                && ast.child(node, Field::Property).is_some_and(|p| ast.text(p) == "prototype")
                && ast.child(node, Field::Object).is_some_and(|o| ast.kind(o) == K::Identifier && ast.text(o) == name)
        };
        // @param this: a `this`.
        let is_own = |this: Id| {
            let function = ast.ancestors(this).find(|a| is_function(ast.kind(*a)) && ast.kind(*a) != K::ArrowFunction);
            function.is_some_and(|f| match is_whole {
                true => f == decl || self.assigned_to(f).and_then(|l| ast.child(l, Field::Object)).is_some_and(is_prototype),
                false => ast.parent(ast.parent(f)) == decl && !ast.has(f, K::WordStatic),
            })
        };
        let mut made = Made::default();
        let range = if is_whole { 0..ast.len() as Id } else { decl..ast.after(decl) };
        for id in range {
            match ast.kind(id) {
                K::Assignment => {
                    let (Some(left), Some(right)) = (ast.child(id, Field::Left), ast.child(id, Field::Right)) else { continue };
                    let (Some(object), Some(property)) = (ast.child(left, Field::Object), ast.child(left, Field::Property)) else { continue };
                    if is_prototype(left) || is_prototype(object) && ast.text(property) == "__proto__" {
                        made.behind.push(right);
                    } else if is_prototype(object) || ast.kind(object) == K::This && is_own(object) {
                        made.members.entry(ast.text(property).into()).or_default().push(id);
                    }
                }
                K::Call if is_whole => {
                    let Some(callee) = ast.child(id, Field::Function) else { continue };
                    let mut args = ast.child(id, Field::Arguments).into_iter().flat_map(|a| ast.children(a));
                    let (Some(first), Some(second)) = (args.next(), args.next()) else { continue };
                    match ast.text(callee) {
                        "inherits" | "util.inherits" if ast.text(first) == name => made.parents.push(second),
                        "Object.setPrototypeOf" | "Object.assign" if is_prototype(first) => made.behind.extend(std::iter::once(second).chain(args)),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        made
    }

    /// Whether a CommonJS module puts names beside the one value it is: `module.exports = f; module.exports.g = g`.
    pub fn is_value_with_names(&self) -> bool {
        let named = &self.exports.named;
        named.contains_key("export=") && named.iter().any(|(name, given)| &**name != "export=" && given.iter().any(|g| matches!(g, Export::Expr(_))))
    }
}
