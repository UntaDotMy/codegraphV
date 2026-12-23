//! What a declaration's value is: variables, parameters, functions and what is put in them later.

use super::syntax::{is_given_anew, is_written, place_in};
use super::{is_javascript, Ask, Checker, Look, Place};
use crate::ts_types::names::{declaration_of, is_function, name_text, At, Decl, SourceFile, Space};
use crate::ts_types::ty::{no_env, union, Env, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K};
use std::rc::Rc;

impl Checker<'_> {
    /// The type of the member a type has under a name. @param ty: the type; @param name: the name.
    pub fn member_type(&self, ty: &Ty, name: &str) -> Ty {
        if let Ty::Tuple(types) = ty {
            if let Some(found) = name.parse::<usize>().ok().and_then(|at| types.get(at)) {
                return found.clone();
            }
        }
        if let Ty::Mapped(at, env) = ty {
            return self.mapped_value(*at, env, Some(name));
        }
        if let Ty::Union(types) = ty {
            let known = types.iter().map(|t| self.opened(t, Ty::Unknown, |t| self.member_type(t, name))).filter(|t| *t != Ty::Unknown);
            return union(known.chain(types.iter().find(|t| **t == Ty::Unknown).cloned()));
        }
        match self.member(ty, name) {
            Look::Found(places) => self.type_of_places(&places),
            Look::Outside => Ty::Outside,
            Look::Missing => self.by_any_key(ty),
            Look::Unknown => Ty::Unknown,
        }
    }

    /// The type of what some declarations declare together. @param places: the declarations.
    pub fn type_of_places(&self, places: &[Place]) -> Ty {
        if let [Place::Module(module), rest @ ..] = places {
            if !rest.is_empty() {
                let value = self.type_of_places(rest);
                return if value == Ty::Unknown { Ty::Module(*module) } else { Ty::Inter([value, Ty::Module(*module)].into()) };
            }
        }
        let sigs: Vec<Sig> = places.iter().filter_map(|p| self.method_signature(p)).collect();
        if !sigs.is_empty() {
            let overloads: Vec<Sig> = sigs.iter().filter(|s| !self.has_body(s.at)).cloned().collect();
            return Ty::Fun(if overloads.is_empty() { sigs.into() } else { overloads.into() });
        }
        for place in places {
            let ty = match place {
                Place::Member(at, env) => self.subst(&self.type_of_member(*at, env), env),
                Place::Name(at) => self.type_of_decl(*at),
                Place::Expr(at) => self.type_of(*at),
                Place::Module(id) => match self.whole(*id, Space::Value, 0) {
                    Look::Found(places) if places[..] != [Place::Module(*id)] => self.type_of_places(&places),
                    _ => Ty::Module(*id),
                },
            };
            if ty != Ty::Unknown {
                return ty;
            }
        }
        Ty::Unknown
    }

    /// Whether a function has a body. @param at: the function.
    pub(super) fn has_body(&self, at: At) -> bool {
        self.file(at.file).is_some_and(|f| f.ast.child(at.node, Field::Body).is_some())
    }

    /// The signature a declaration writes, when it is a function or a method and not an accessor. @param place: the declaration.
    fn method_signature(&self, place: &Place) -> Option<Sig> {
        let (at, env) = match place {
            Place::Member(at, env) => (*at, Rc::clone(env)),
            Place::Name(at) => match declaration_of(&self.file(at.file)?.ast, at.node) {
                Decl::Function(node) => (At { file: at.file, node }, no_env()),
                _ => return None,
            },
            _ => return None,
        };
        let file = self.file(at.file)?;
        let kind = file.ast.kind(at.node);
        let accessor = file.ast.has(at.node, K::WordGet) || file.ast.has(at.node, K::WordSet);
        (is_function(kind) && !accessor).then_some(Sig { at, env })
    }

    /// The type of a member's value, its own type parameters open. @param at: the member; @param env: the values around it.
    fn type_of_member(&self, at: At, env: &Env) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        match ast.kind(at.node) {
            K::Field | K::JsField | K::PropertySignature => {
                if let Some(annotation) = ast.child(at.node, Field::Type) {
                    return self.eval(here(annotation), env);
                }
                ast.child(at.node, Field::Value).map_or(Ty::Unknown, |value| self.type_of(here(value)))
            }
            K::MethodDefinition | K::MethodSignature | K::AbstractMethod if ast.has(at.node, K::WordGet) => self.returned(&Sig { at, env: Rc::clone(env) }),
            K::MethodDefinition | K::MethodSignature | K::AbstractMethod if ast.has(at.node, K::WordSet) => self.param_type(&Sig { at, env: Rc::clone(env) }, 0),
            K::Pair => ast.child(at.node, Field::Value).map_or(Ty::Unknown, |value| self.type_of(here(value))),
            K::ShorthandProperty => self.type_of(at),
            K::RequiredParameter | K::OptionalParameter => match ast.child(at.node, Field::Pattern) {
                Some(name) => self.type_of_decl(here(name)),
                None => Ty::Unknown,
            },
            K::Assignment => ast.child(at.node, Field::Right).map_or(Ty::Unknown, |value| self.type_of(here(value))),
            K::EnumAssignment | K::PropertyIdentifier => ast.ancestors(at.node).find(|a| ast.kind(*a) == K::EnumDeclaration).map_or(Ty::Unknown, |e| Ty::Enum(here(e))),
            _ => Ty::Unknown,
        }
    }

    /// The type of what an identifier declares. @param ident: the identifier where it is declared.
    pub fn type_of_decl(&self, ident: At) -> Ty {
        self.answer(Ask::Decl(ident))
    }

    /// See `type_of_decl`. @param ident: the identifier where it is declared.
    pub(super) fn type_declared(&self, ident: At) -> Ty {
        let Some(file) = self.file(ident.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: ident.file, node };
        match declaration_of(ast, ident.node) {
            Decl::Variable(node) => {
                if let Some(annotation) = ast.child(node, Field::Type) {
                    return self.eval(here(annotation), &no_env());
                }
                match ast.child(node, Field::Value) {
                    Some(value) if !matches!(ast.kind(value), K::Null | K::Undefined) => self.type_of(here(value)),
                    _ => self.assigned(ident),
                }
            }
            Decl::Loop(node) => {
                let Some(right) = ast.child(node, Field::Right) else { return Ty::Unknown };
                match ast.child(node, Field::Operator).map(|o| ast.text(o)) {
                    Some("of") => self.looped(node, here(right)),
                    _ => Ty::Str,
                }
            }
            Decl::Function(_) => {
                let places: Vec<Place> = file.merged_with(ident.node).into_iter().map(|id| Place::Name(here(id))).collect();
                let sigs: Vec<Sig> = places.iter().filter_map(|p| self.method_signature(p)).collect();
                let overloads: Vec<Sig> = sigs.iter().filter(|s| !self.has_body(s.at)).cloned().collect();
                Ty::Fun(if overloads.is_empty() { sigs.into() } else { overloads.into() })
            }
            Decl::Class(node) => Ty::Statics(here(node)),
            Decl::Enum(node) => Ty::Enum(here(node)),
            Decl::Namespace(node) => Ty::Space(here(node)),
            Decl::Parameter(node) => self.type_of_parameter(here(node)),
            Decl::Pattern(node) => self.type_in_pattern(here(node)),
            Decl::Import(_) => match self.through(ident.file, &file, vec![ident.node], Space::Value, 0) {
                Look::Found(places) => self.type_of_places(&places),
                Look::Outside => Ty::Outside,
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// The type each round of a loop gives. @param node: the loop; @param right: what it goes over.
    fn looped(&self, node: Id, right: At) -> Ty {
        let element = self.element(&self.type_of(right));
        let waits = self.file(right.file).is_some_and(|f| f.ast.has(node, K::WordAwait));
        if waits { self.awaited(&element) } else { element }
    }

    /// The types a variable without one is given. @param ident: its declaration.
    fn assigned(&self, ident: At) -> Ty {
        let Some(file) = self.file(ident.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let name = ast.text(ident.node);
        let scope = ast.ancestors(ident.node).find(|a| ast.kind(*a) == K::Program || is_function(ast.kind(*a))).unwrap_or(0);
        let mut found = Vec::new();
        let end = ast.range(scope).1;
        for node in ident.node..ast.len() as Id {
            if ast.range(node).0 >= end {
                break;
            }
            if ast.kind(node) != K::Assignment {
                continue;
            }
            let (Some(left), Some(right)) = (ast.child(node, Field::Left), ast.child(node, Field::Right)) else { continue };
            if ast.kind(left) == K::Identifier && ast.text(left) == name && file.lookup(name, left, Space::Value).contains(&ident.node) {
                let ty = self.type_of(At { file: ident.file, node: right });
                if !found.contains(&ty) {
                    found.push(ty);
                }
            }
        }
        if found.len() > 12 || found.contains(&Ty::Unknown) { Ty::Unknown } else { union(found) }
    }

    /// The type of what was put last in a variable declared without a type and a value, when that is certain where it is read. @param at: where it is read; @param places: its declarations.
    pub(super) fn last_assigned(&self, at: At, places: &[Place]) -> Option<Ty> {
        let [Place::Name(ident)] = places else { return None };
        let file = self.file(at.file).filter(|_| ident.file == at.file)?;
        let ast = &file.ast;
        let Decl::Variable(declarator) = declaration_of(ast, ident.node) else { return None };
        if ast.child(declarator, Field::Type).is_some() || ast.child(declarator, Field::Value).is_some() {
            return None;
        }
        // @param node: a node of the same file.
        let function = |node: Id| ast.ancestors(node).find(|a| is_function(ast.kind(*a)));
        let around = function(at.node);
        let writes = self.writes(*ident, &file);
        // @param within: a loop.
        let is_touched = |within: Id| {
            let (from, to) = ast.range(within);
            writes.iter().any(|w| (from..to).contains(&ast.range(*w).0) && function(*w) == around)
        };
        let mut below = at.node;
        for node in ast.ancestors(at.node) {
            match ast.kind(node) {
                K::StatementBlock | K::Program | K::SwitchBody => {
                    let last = ast.children(node).take_while(|s| *s != below).filter(|s| is_touched(*s)).last();
                    if let Some(statement) = last {
                        let put = ast.children(statement).next().filter(|a| ast.kind(statement) == K::ExpressionStatement && ast.kind(*a) == K::Assignment)?;
                        ast.child(put, Field::Left).filter(|l| writes.contains(l))?;
                        return ast.child(put, Field::Right).map(|right| self.type_of(At { file: at.file, node: right }));
                    }
                }
                K::ForStatement | K::ForInStatement | K::WhileStatement | K::DoStatement if is_touched(node) => return None,
                kind if is_function(kind) => return None,
                _ => {}
            }
            below = node;
        }
        None
    }

    /// The places that put something in a variable. @param ident: its declaration; @param file: the file.
    fn writes(&self, ident: At, file: &SourceFile) -> Rc<[Id]> {
        if let Some(known) = self.state.writes.borrow().get(&ident) {
            return Rc::clone(known);
        }
        let ast = &file.ast;
        let name = ast.text(ident.node);
        let scope = ast.ancestors(ident.node).find(|a| ast.kind(*a) == K::Program || is_function(ast.kind(*a))).unwrap_or(0);
        let end = ast.range(scope).1;
        let nodes = (ident.node + 1..ast.len() as Id).take_while(|n| ast.range(*n).0 < end);
        // @param n: a node.
        let is_put = |n: &Id| matches!(ast.kind(*n), K::Identifier | K::ShorthandPattern) && ast.text(*n) == name && is_written(ast, *n) && ast.kind(ast.parent(*n)) != K::Member && file.lookup(name, *n, Space::Value).contains(&ident.node);
        let found: Rc<[Id]> = nodes.filter(is_put).collect();
        self.state.writes.borrow_mut().insert(ident, Rc::clone(&found));
        found
    }

    /// The type of a parameter: written, or given by where its function is passed. @param at: the parameter.
    pub(super) fn type_of_parameter(&self, at: At) -> Ty {
        self.answer(Ask::Parameter(at))
    }

    /// See `type_of_parameter`. @param at: the parameter.
    pub(super) fn parameter_here(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        if let Some(annotation) = ast.child(at.node, Field::Type) {
            return self.eval(here(annotation), &no_env());
        }
        let list = ast.parent(at.node);
        let (function, index) = match ast.kind(list) {
            K::FormalParameters => (ast.parent(list), ast.children(list).filter(|p| ast.child(*p, Field::Pattern).map_or(true, |n| ast.kind(n) != K::This)).position(|p| p == at.node).unwrap_or(0)),
            _ => (list, 0),
        };
        let rest = ast.kind(at.node) == K::RestPattern || ast.child(at.node, Field::Pattern).is_some_and(|p| ast.kind(p) == K::RestPattern);
        if let Some(sig) = self.expected_signature(here(function)) {
            let given = if rest { self.rest_type(&sig, index) } else { self.param_type(&sig, index) };
            if given != Ty::Unknown {
                return given;
            }
        }
        let default = ast.child(at.node, Field::Value).or_else(|| ast.child(at.node, Field::Right));
        default.map_or(Ty::Unknown, |value| self.type_by_default(ast.child(at.node, Field::Left).unwrap_or(at.node), here(value)))
    }

    /// The type a default gives the name it stands behind. In JavaScript that says nothing any more once the name, or a member of it, is given something else.
    /// @param name: the name's node; @param value: the default.
    fn type_by_default(&self, name: Id, value: At) -> Ty {
        match self.file(value.file) {
            Some(file) if is_javascript(&file.path) && is_given_anew(&file, name) => Ty::Unknown,
            _ => self.type_of(value),
        }
    }

    /// The type of a name taken out of a value by a pattern. @param at: the identifier, or a pattern inside a pattern.
    fn type_in_pattern(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        let holder = ast.parent(at.node);
        match ast.kind(holder) {
            K::ObjectPattern => {
                let whole = self.force(&self.type_of_pattern(here(holder)));
                match ast.kind(at.node) {
                    K::ShorthandPattern => self.member_type(&whole, ast.text(at.node)),
                    _ => whole,
                }
            }
            K::PairPattern => {
                let whole = self.force(&self.type_of_pattern(here(ast.parent(holder))));
                ast.child(holder, Field::Key).map_or(Ty::Unknown, |key| self.member_type(&whole, name_text(ast, key)))
            }
            K::ObjectAssignmentPattern | K::AssignmentPattern => {
                let outer = ast.parent(holder);
                let given = match ast.kind(outer) {
                    K::ObjectPattern => self.member_type(&self.force(&self.type_of_pattern(here(outer))), ast.text(at.node)),
                    K::FormalParameters => self.type_of_parameter(here(holder)),
                    _ => self.type_in_pattern(here(holder)),
                };
                if given != Ty::Unknown {
                    return given;
                }
                ast.child(holder, Field::Right).map_or(Ty::Unknown, |value| self.type_by_default(at.node, here(value)))
            }
            K::ArrayPattern => {
                let whole = self.force(&self.type_of_pattern(here(holder)));
                let index = place_in(ast, holder, at.node);
                if ast.kind(at.node) == K::RestPattern {
                    return self.array(self.element(&whole));
                }
                match &whole {
                    Ty::Tuple(types) => types.get(index).cloned().unwrap_or(Ty::Unknown),
                    other => self.element(other),
                }
            }
            K::RestPattern => match ast.kind(ast.parent(holder)) {
                K::ObjectPattern => self.type_of_pattern(here(ast.parent(holder))),
                K::ArrayPattern => self.type_in_pattern(here(holder)),
                K::FormalParameters => self.type_of_parameter(here(holder)),
                _ => self.type_of_parameter(here(ast.parent(holder))),
            },
            _ => Ty::Unknown,
        }
    }

    /// The member that a constant takes out of a value: `const { run } = tools`. @param ident: the constant.
    pub fn taken_out(&self, ident: At) -> Option<Look> {
        let file = self.file(ident.file)?;
        let ast = &file.ast;
        let holder = ast.parent(ident.node);
        let (pattern, key) = match ast.kind(holder) {
            K::ObjectPattern if ast.kind(ident.node) == K::ShorthandPattern => (holder, ident.node),
            K::PairPattern => (ast.parent(holder), ast.child(holder, Field::Key)?),
            _ => return None,
        };
        let declarator = ast.ancestors(pattern).find(|a| ast.kind(*a) == K::VariableDeclarator || is_function(ast.kind(*a)))?;
        if !ast.text(ast.parent(declarator)).starts_with("const") {
            return None;
        }
        let whole = self.force(&self.type_of_pattern(At { file: ident.file, node: pattern }));
        Some(self.member(&whole, name_text(ast, key)))
    }

    /// The type of the value a whole pattern takes apart. @param at: the pattern.
    fn type_of_pattern(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        let holder = ast.parent(at.node);
        match ast.kind(holder) {
            K::VariableDeclarator => match (ast.child(holder, Field::Type), ast.child(holder, Field::Value)) {
                (Some(annotation), _) => self.eval(here(annotation), &no_env()),
                (None, Some(value)) => self.type_of(here(value)),
                _ => Ty::Unknown,
            },
            K::RequiredParameter | K::OptionalParameter => self.type_of_parameter(here(holder)),
            K::FormalParameters => self.type_of_parameter(at),
            K::ForInStatement => ast.child(holder, Field::Right).map_or(Ty::Unknown, |right| self.looped(holder, here(right))),
            K::Assignment => ast.child(holder, Field::Right).map_or(Ty::Unknown, |value| self.type_of(here(value))),
            K::CatchClause => Ty::Unknown,
            _ => self.type_in_pattern(at),
        }
    }
}
