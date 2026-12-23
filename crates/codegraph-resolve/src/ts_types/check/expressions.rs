//! The type of an expression.

use super::syntax::contains;
use super::{Ask, Checker, Look, Place, GLOBAL_OBJECTS};
use crate::ts_types::names::{is_function, is_string, name_text, At, Space};
use crate::ts_types::ty::{no_env, union, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K};
use std::rc::Rc;

impl Checker<'_> {
    /// The type of an expression. @param at: the expression.
    pub fn type_of(&self, at: At) -> Ty {
        self.answer(Ask::Expr(at))
    }

    /// See `type_of`. @param at: the expression.
    pub(super) fn type_of_expr(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        let first = || ast.children(at.node).next().map_or(Ty::Unknown, |node| self.type_of(here(node)));
        match ast.kind(at.node) {
            K::Identifier | K::ShorthandProperty => {
                let name = ast.text(at.node);
                let ty = match self.name(at, name, Space::Value) {
                    Look::Found(places) => self.last_assigned(at, &places).unwrap_or_else(|| self.type_of_places(&places)),
                    Look::Outside if name == "arguments" || GLOBAL_OBJECTS.contains(&name) => Ty::Unknown,
                    Look::Outside => Ty::Outside,
                    _ => Ty::Unknown,
                };
                self.narrowed(at, ty)
            }
            K::Undefined | K::Null => Ty::Nullish,
            K::This => self.narrowed(at, self.type_of_this(at)),
            K::Super => {
                let Some(class) = self.class_around(at) else { return Ty::Unknown };
                let member = ast.ancestors(at.node).take_while(|a| *a != class.node).last();
                let fixed = member.and_then(|b| ast.children(b).find(|m| contains(ast, *m, at.node))).is_some_and(|m| ast.has(m, K::WordStatic));
                match self.base_class(class) {
                    Some(base) if fixed => base,
                    Some(_) => {
                        let env = self.instance_env(class, &self.own_params(class).into_iter().map(Ty::Param).collect::<Vec<_>>(), Some(&Ty::Param(class)));
                        self.bases(class, &env).into_iter().next().unwrap_or(Ty::Unknown)
                    }
                    None => Ty::Unknown,
                }
            }
            _ if is_string(ast, at.node) => Ty::Lit(name_text(ast, at.node).into()),
            K::Template => Ty::Str,
            K::Number => if ast.text(at.node).ends_with('n') { Ty::BigInt } else { Ty::Num },
            K::True | K::False => Ty::Bool,
            K::Regex => self.lib_type("RegExp", Vec::new()),
            K::Array => {
                let expected = self.force(&self.expected(at));
                let constant = ast.kind(ast.parent(at.node)) == K::As && ast.text(ast.parent(at.node)).trim_end().ends_with("const");
                let pair = matches!(expected, Ty::Tuple(_)) || constant || matches!(&expected, Ty::Union(types) if types.iter().any(|t| matches!(t, Ty::Tuple(_))));
                let types: Vec<Ty> = ast
                    .children(at.node)
                    .map(|node| match ast.kind(node) {
                        K::Spread => ast.children(node).next().map_or(Ty::Unknown, |v| self.element(&self.type_of(here(v)))),
                        _ => self.type_of(here(node)),
                    })
                    .collect();
                if pair && !ast.has(at.node, K::Spread) {
                    return Ty::Tuple(types.into());
                }
                if types.is_empty() {
                    let element = self.element(&expected);
                    return self.array(if element == Ty::Unknown { self.pushed(at) } else { element });
                }
                self.array(union(types))
            }
            K::Object => Ty::Object(at, no_env()),
            K::ClassExpression => Ty::Statics(at),
            kind if is_function(kind) => Ty::Fun(Rc::from([Sig { at, env: no_env() }])),
            K::Member if file.is_exports(at.node) => self.type_of_places(&[Place::Module(at.file)]),
            K::Member => {
                let (Some(object), Some(property)) = (ast.child(at.node, Field::Object), ast.child(at.node, Field::Property)) else { return Ty::Unknown };
                if let Some(places) = self.on_global(here(object), ast.text(property)) {
                    return self.type_of_places(&places);
                }
                let of = self.force(&self.type_of(here(object)));
                if ast.text(property) == "prototype" && matches!(of, Ty::Statics(_) | Ty::Fun(_)) {
                    return self.constructed(&of, &[]);
                }
                let ty = self.member_type(&of, ast.text(property));
                self.narrowed(at, ty)
            }
            K::Subscript => {
                let (Some(object), Some(index)) = (ast.child(at.node, Field::Object), ast.child(at.node, Field::Index)) else { return Ty::Unknown };
                let object = self.force(&self.type_of(here(object)));
                if let (Ty::Tuple(types), K::Number) = (&object, ast.kind(index)) {
                    return ast.text(index).parse::<usize>().ok().and_then(|i| types.get(i).cloned()).unwrap_or(Ty::Unknown);
                }
                self.indexed(&object, &self.force(&self.type_of(here(index))))
            }
            K::Call => self.type_of_call(at),
            K::New => self.type_of_new(at),
            K::Paren => ast.children(at.node).last().map_or(Ty::Unknown, |node| self.type_of(here(node))),
            K::NonNull | K::Instantiation | K::Satisfies => first(),
            K::As | K::TypeAssertion => match self.written_type(at) {
                Some(node) if ast.text(node.node) == "const" => first(),
                Some(node) => self.eval(node, &no_env()),
                None => first(),
            },
            K::Ternary => {
                // @param field: which of the two.
                let branch = |field: Field| ast.child(at.node, field).map_or(Ty::Unknown, |node| self.type_of(here(node)));
                union([branch(Field::Consequence), branch(Field::Alternative)])
            }
            K::Binary => {
                // @param field: which of the two.
                let side = |field: Field| ast.child(at.node, field).map_or(Ty::Unknown, |node| self.type_of(here(node)));
                match ast.child(at.node, Field::Operator).map_or("", |o| ast.text(o)) {
                    "&&" => side(Field::Right),
                    "||" | "??" => {
                        let (left, right) = (side(Field::Left), side(Field::Right));
                        if let (Ty::Object(empty, _), false) = (&right, left == Ty::Unknown) {
                            if self.body_names(*empty).is_some_and(|n| n.is_empty()) {
                                return left;
                            }
                        }
                        union([left, right])
                    }
                    "+" => match (side(Field::Left), side(Field::Right)) {
                        (Ty::Str | Ty::Lit(_), _) | (_, Ty::Str | Ty::Lit(_)) => Ty::Str,
                        (Ty::Num, Ty::Num) => Ty::Num,
                        _ => Ty::Unknown,
                    },
                    "-" | "*" | "/" | "%" | "**" | "|" | "&" | "^" | "<<" | ">>" | ">>>" => Ty::Num,
                    _ => Ty::Bool,
                }
            }
            K::Unary => match ast.child(at.node, Field::Operator).map_or("", |o| ast.text(o)) {
                "typeof" => Ty::Str,
                "!" | "delete" => Ty::Bool,
                "void" => Ty::Nullish,
                _ => Ty::Num,
            },
            K::Assignment => ast.child(at.node, Field::Right).map_or(Ty::Unknown, |node| self.type_of(here(node))),
            K::AugmentedAssignment => {
                // @param field: which of the two.
                let side = |field: Field| ast.child(at.node, field).map_or(Ty::Unknown, |node| self.type_of(here(node)));
                match ast.child(at.node, Field::Operator).map_or("", |o| ast.text(o)) {
                    "??=" | "||=" => match side(Field::Left) {
                        Ty::Unknown => side(Field::Right),
                        left => left,
                    },
                    _ => side(Field::Left),
                }
            }
            K::Sequence => ast.children(at.node).last().map_or(Ty::Unknown, |node| self.type_of(here(node))),
            K::Yield if ast.has(at.node, K::WordStar) => {
                let value = ast.children(at.node).find(|c| ast.kind(*c) != K::WordStar);
                value.map_or(Ty::Unknown, |v| self.at_the_end(&self.type_of(here(v))))
            }
            K::Await => self.awaited(&ast.children(at.node).last().map_or(Ty::Unknown, |node| self.type_of(here(node)))),
            _ => Ty::Unknown,
        }
    }

    /// What is put into an array that starts empty. @param at: the array literal.
    fn pushed(&self, at: At) -> Ty {
        let Some(name) = self.name_node(at) else { return Ty::Unknown };
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        if ast.kind(ast.parent(at.node)) != K::VariableDeclarator || ast.child(ast.parent(at.node), Field::Type).is_some() {
            return Ty::Unknown;
        }
        let text = ast.text(name.node);
        let scope = ast.ancestors(name.node).find(|a| ast.kind(*a) == K::Program || is_function(ast.kind(*a))).unwrap_or(0);
        let end = ast.range(scope).1;
        let mut found = Vec::new();
        for node in name.node..ast.len() as Id {
            if ast.range(node).0 >= end {
                break;
            }
            if ast.kind(node) != K::Call {
                continue;
            }
            let Some(callee) = ast.child(node, Field::Function).filter(|c| ast.kind(*c) == K::Member) else { continue };
            let adds = ast.child(callee, Field::Property).is_some_and(|p| matches!(ast.text(p), "push" | "unshift"));
            if adds && ast.child(callee, Field::Object).is_some_and(|o| ast.kind(o) == K::Identifier && ast.text(o) == text) {
                found.extend(self.arguments(At { file: at.file, node }).into_iter().filter(|a| self.kind(*a) != K::Spread).map(|a| self.type_of(a)));
            }
        }
        if found.len() > 12 { Ty::Unknown } else { union(found) }
    }

    /// The type of `this`. @param at: where it is written.
    fn type_of_this(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        let mut below = at.node;
        for node in ast.ancestors(at.node) {
            let kind = ast.kind(node);
            if kind == K::ClassBody {
                let class = here(ast.parent(node));
                return if ast.has(below, K::WordStatic) || ast.kind(below) == K::ClassStaticBlock { Ty::Statics(class) } else { Ty::Param(self.canonical(class)) };
            }
            if is_function(kind) && kind != K::ArrowFunction {
                if let Some(written) = self.this_param(&Sig { at: here(node), env: no_env() }) {
                    return written;
                }
                let holder = ast.parent(node);
                match (kind, ast.kind(holder)) {
                    (K::MethodDefinition, K::ClassBody) => {}
                    (K::MethodDefinition, K::Object) => return self.this_in_object(here(holder)),
                    (_, K::Pair) => return self.this_in_object(here(ast.parent(holder))),
                    _ if self.this_by_assignment(here(node)).is_some() => return self.this_by_assignment(here(node)).unwrap_or(Ty::Unknown),
                    _ => return self.signatures(&self.expected(here(node))).iter().find_map(|sig| self.this_param(sig)).unwrap_or(Ty::Unknown),
                }
            }
            below = node;
        }
        Ty::Unknown
    }

    /// `this` inside a method of an object literal: what `ThisType<…>` says, or the object itself. @param object: the literal.
    fn this_in_object(&self, object: At) -> Ty {
        let Some(file) = self.file(object.file) else { return Ty::Unknown };
        if let Some(ty) = self.handed_to(object) {
            return ty;
        }
        let ast = &file.ast;
        // @param ty: the type of one side.
        let said = |ty: &Ty| match ty {
            Ty::Named(_, args) if self.lib_named(ty, &["ThisType"]) => args.first().cloned(),
            _ => None,
        };
        let expected = self.force(&self.expected(object));
        let mut around = object;
        let mut wanted = expected.clone();
        loop {
            let found = match &wanted {
                Ty::Inter(types) => types.iter().find_map(said),
                other => said(other),
            };
            if let Some(ty) = found {
                return ty;
            }
            let pair = ast.parent(around.node);
            if ast.kind(pair) != K::Pair || ast.kind(ast.parent(pair)) != K::Object {
                break;
            }
            around.node = ast.parent(pair);
            wanted = self.force(&self.expected(around));
        }
        match expected {
            Ty::Unknown => Ty::Object(object, no_env()),
            ty => ty,
        }
    }
}
