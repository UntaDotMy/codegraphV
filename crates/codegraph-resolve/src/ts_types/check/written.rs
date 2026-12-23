//! Types that are written in the source, read into [`Ty`].

use super::syntax::member_name;
use super::{is_javascript, Ask, Checker, Fits, Look, Open, Place};
use crate::ts_types::names::{declaration_of, is_class, name_text, At, Decl, Space};
use crate::ts_types::ty::{intersection, is_open, named, no_env, union, value_of, Env, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K};
use std::rc::Rc;

impl Checker<'_> {
    /// The type a type node writes. @param at: the node; @param env: the values of the type parameters around it.
    pub fn eval(&self, at: At, env: &Env) -> Ty {
        if !self.spend() {
            return Ty::Unknown;
        }
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let child = |node: Id| At { file: at.file, node };
        let first = || ast.children(at.node).next().map_or(Ty::Unknown, |node| self.eval(child(node), env));
        match ast.kind(at.node) {
            K::TypeAnnotation | K::ParenType | K::ReadonlyType | K::OptionalType | K::Constraint | K::DefaultType | K::RestType => first(),
            K::PredefinedType => match ast.text(at.node) {
                "string" => Ty::Str,
                "number" => Ty::Num,
                "boolean" => Ty::Bool,
                "bigint" => Ty::BigInt,
                "symbol" | "unique symbol" => Ty::Symbol,
                "void" | "never" | "undefined" | "null" => Ty::Nullish,
                _ => Ty::Unknown,
            },
            K::Undefined | K::Null => Ty::Nullish,
            K::TemplateLiteralType => Ty::Str,
            K::TypePredicate | K::TypePredicateAnnotation => Ty::Bool,
            K::Asserts | K::AssertsAnnotation => Ty::Nullish,
            K::LiteralType => match ast.children(at.node).next().map(|n| (n, ast.kind(n))) {
                Some((node, K::Str)) => Ty::Lit(name_text(ast, node).into()),
                Some((_, K::True | K::False)) => Ty::Bool,
                Some((_, K::Null | K::Undefined)) => Ty::Nullish,
                _ => Ty::Num,
            },
            K::ThisType | K::This => self.this_of(at, env),
            K::TypeIdentifier | K::Identifier => self.reference(at, at, &[], env),
            K::GenericType => {
                let Some(name) = ast.child(at.node, Field::Name) else { return Ty::Unknown };
                let args: Vec<Ty> = self.type_args(at, env);
                self.reference(at, child(name), &args, env)
            }
            K::NestedType | K::Member => self.reference(at, at, &[], env),
            K::Call => match self.entity(at, Space::Type) {
                Look::Found(places) => match self.type_named(at, &places, &[], env) {
                    Ty::Unknown => self.type_of_places(&places),
                    ty => ty,
                },
                Look::Outside => Ty::Outside,
                _ => Ty::Unknown,
            },
            K::UnionType => union(ast.children(at.node).map(|n| self.eval(child(n), env))),
            K::IntersectionType => intersection(ast.children(at.node).map(|n| self.eval(child(n), env))),
            K::ArrayType => self.array(first()),
            K::TupleType => self.tuple(at, env),
            K::RequiredParameter | K::OptionalParameter => ast.child(at.node, Field::Type).map_or(Ty::Unknown, |t| self.eval(child(t), env)),
            K::FunctionType | K::ConstructorType => Ty::Fun(Rc::from([Sig { at, env: Rc::clone(env) }])),
            K::ObjectType => {
                let mapped = ast.children(at.node).any(|m| ast.kind(m) == K::IndexSignature && ast.has(m, K::MappedTypeClause));
                if mapped { Ty::Mapped(at, Rc::clone(env)) } else { Ty::Object(at, Rc::clone(env)) }
            }
            K::TypeQuery => {
                let Some(node) = ast.children(at.node).next() else { return Ty::Unknown };
                let ty = match ast.kind(node) {
                    K::Call | K::Member | K::Identifier => match self.entity(child(node), Space::Value) {
                        Look::Found(places) => self.type_of_places(&places),
                        Look::Outside => Ty::Outside,
                        _ => self.type_of(child(node)),
                    },
                    _ => self.type_of(child(node)),
                };
                self.subst(&ty, env)
            }
            K::LookupType => {
                let mut parts = ast.children(at.node);
                let (Some(object), Some(index)) = (parts.next(), parts.next()) else { return Ty::Unknown };
                let object = self.force(&self.eval(child(object), env));
                let index = self.force(&self.eval(child(index), env));
                if is_open(&object) && !matches!(object, Ty::Named(..)) || matches!(index, Ty::Param(_)) {
                    return Ty::Later(at, Rc::clone(env));
                }
                self.indexed(&object, &index)
            }
            K::IndexTypeQuery => {
                let of = self.force(&first());
                if let Ty::Param(_) = of {
                    return Ty::Later(at, Rc::clone(env));
                }
                match self.names_of(&of) {
                    Some(names) if !names.is_empty() => union(names.into_iter().map(Ty::Lit)),
                    _ => Ty::Str,
                }
            }
            K::ConditionalType => self.conditional(at, env),
            K::InferType => match ast.child_of(at.node, K::TypeIdentifier) {
                Some(name) => value_of(env, child(name)).cloned().unwrap_or(Ty::Param(child(name))),
                None => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// The type arguments written at a node. @param at: the node that has them; @param env: the values around it.
    pub(super) fn type_args(&self, at: At, env: &Env) -> Vec<Ty> {
        let Some(file) = self.file(at.file) else { return Vec::new() };
        let ast = &file.ast;
        let list = ast.child(at.node, Field::TypeArguments).or_else(|| ast.child_of(at.node, K::TypeArguments));
        list.map_or_else(Vec::new, |list| ast.children(list).map(|node| self.eval(At { file: at.file, node }, env)).collect())
    }

    /// The type `this` has where it is written as a type. @param at: the node; @param env: the values around it.
    pub(super) fn this_of(&self, at: At, env: &Env) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let owner = ast.ancestors(at.node).find(|a| is_class(ast.kind(*a)) || matches!(ast.kind(*a), K::InterfaceDeclaration | K::ObjectType));
        match owner {
            Some(node) if ast.kind(node) != K::ObjectType => {
                let key = self.canonical(At { file: at.file, node });
                value_of(env, key).cloned().unwrap_or(Ty::Param(key))
            }
            Some(node) => Ty::Object(At { file: at.file, node }, Rc::clone(env)),
            None => Ty::Unknown,
        }
    }

    /// A tuple type; one with a rest in it is read as an array. @param at: the node; @param env: the values around it.
    fn tuple(&self, at: At, env: &Env) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let mut types = Vec::new();
        let mut rest = false;
        for node in ast.children(at.node) {
            let ty = self.eval(At { file: at.file, node }, env);
            let spreads = ast.kind(node) == K::RestType || (ast.kind(node) == K::RequiredParameter && ast.has(node, K::RestPattern));
            if spreads {
                rest = true;
                match self.force(&ty) {
                    Ty::Tuple(inner) => types.extend(inner.iter().cloned()),
                    Ty::Param(_) => return Ty::Unknown,
                    other => types.push(self.element(&other)),
                }
            } else {
                types.push(ty);
            }
        }
        if rest { self.array(union(types)) } else { Ty::Tuple(types.into()) }
    }

    /// The type a type name stands for. @param at: the whole reference; @param name: the node of its name; @param args: its type arguments; @param env: the values around it.
    fn reference(&self, at: At, name: At, args: &[Ty], env: &Env) -> Ty {
        let Some(file) = self.file(name.file) else { return Ty::Unknown };
        let text = file.ast.text(name.node);
        if let Some(ty) = self.built_in(name, text, args) {
            return ty;
        }
        match self.entity(name, Space::Type) {
            Look::Found(places) => self.type_named(at, &places, args, env),
            Look::Outside => Ty::Outside,
            _ => Ty::Unknown,
        }
    }

    /// The type that declarations of a type name stand for. @param at: the reference; @param places: the declarations; @param args: its type arguments; @param env: the values around it.
    fn type_named(&self, at: At, places: &[Place], args: &[Ty], env: &Env) -> Ty {
        for place in places {
            let Place::Name(ident) = place else {
                match self.class_held(place, args) {
                    Ty::Unknown => continue,
                    ty => return ty,
                }
            };
            let Some(file) = self.file(ident.file) else { continue };
            // @param node: a node of the same file.
            let here = |node: Id| At { file: ident.file, node };
            match declaration_of(&file.ast, ident.node) {
                Decl::Class(node) | Decl::Interface(node) => {
                    let decl = self.canonical(here(node));
                    let values = self.bind(decl, args);
                    return named(decl, values.iter().map(|(_, v)| v.clone()).collect());
                }
                Decl::Alias(node) => {
                    let Some(value) = file.ast.child(node, Field::Value) else { return Ty::Unknown };
                    let ask = Ask::Alias(here(node));
                    let depth = self.state.open.borrow().len();
                    if depth > 120 || self.state.open.borrow().iter().filter(|o| o.ask == ask).count() > 1 {
                        return Ty::Later(at, Rc::clone(env));
                    }
                    let values = self.bind(here(node), args);
                    self.state.open.borrow_mut().push(Open { ask, passing: Vec::new() });
                    let ty = self.eval(here(value), &values);
                    self.close(depth);
                    return ty;
                }
                Decl::Enum(node) => return Ty::Enum(here(node)),
                Decl::TypeParameter(node) => return value_of(env, here(node)).cloned().unwrap_or(Ty::Param(here(node))),
                Decl::Untyped => return value_of(env, *ident).cloned().unwrap_or(Ty::Param(*ident)),
                Decl::Member(node) => return Ty::Enum(here(node)),
                _ => match self.class_held(place, args) {
                    Ty::Unknown => {}
                    ty => return ty,
                },
            }
        }
        if let Some(Place::Member(at, _)) = places.first() {
            return Ty::Enum(*at);
        }
        Ty::Unknown
    }

    /// The instances of the class that a declaration of a JavaScript file holds, or what else it holds: a comment may name either as a type. @param place: the declaration; @param args: the type arguments.
    fn class_held(&self, place: &Place, args: &[Ty]) -> Ty {
        let (Place::Name(At { file, .. }) | Place::Member(At { file, .. }, _) | Place::Expr(At { file, .. }) | Place::Module(file)) = place;
        if !is_javascript(&self.path(*file)) {
            return Ty::Unknown;
        }
        let held = self.force(&self.type_of_places(std::slice::from_ref(place)));
        match self.constructed(&held, args) {
            Ty::Unknown => held,
            ty => ty,
        }
    }

    /// The types TypeScript works out itself: `ReturnType<…>` and the like. @param name: the node of the name; @param text: the name; @param args: the type arguments.
    fn built_in(&self, name: At, text: &str, args: &[Ty]) -> Option<Ty> {
        if !matches!(text, "ReturnType" | "Awaited" | "InstanceType" | "Parameters" | "ConstructorParameters" | "Capitalize" | "Uncapitalize" | "Uppercase" | "Lowercase" | "Exclude" | "Extract" | "ThisParameterType" | "OmitThisParameter") {
            return None;
        }
        if !self.file(name.file)?.lookup(text, name.node, Space::Type).is_empty() {
            return None;
        }
        let first = self.force(args.first()?);
        if is_open(&first) && matches!(first, Ty::Param(_)) {
            return Some(Ty::Later(At { file: name.file, node: self.file(name.file)?.ast.parent(name.node) }, no_env())).filter(|_| false).or(Some(Ty::Unknown));
        }
        Some(match text {
            "ReturnType" => union(self.signatures(&first).iter().map(|s| self.returned(s))),
            "Awaited" => self.awaited(&first),
            "InstanceType" => self.constructed(&first, &[]),
            "Parameters" | "ConstructorParameters" => match self.signatures(&first).first() {
                Some(sig) => Ty::Tuple((0..self.arity(sig).1.min(12)).map(|i| self.param_type(sig, i)).collect()),
                None => Ty::Unknown,
            },
            "Exclude" | "Extract" => {
                let Ty::Union(members) = &first else { return Some(first) };
                let by = args.get(1)?;
                // @param m: a member of the union.
                let keep = |m: &Ty| match self.fits(m, by) {
                    Fits::Yes => text == "Extract",
                    Fits::No => text == "Exclude",
                    Fits::Maybe => true,
                };
                union(members.iter().filter(|m| keep(m)).cloned())
            }
            "OmitThisParameter" => first,
            "ThisParameterType" => Ty::Unknown,
            _ => Ty::Str,
        })
    }

    /// The type of a conditional type. @param at: the node; @param env: the values around it.
    fn conditional(&self, at: At, env: &Env) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param field: which part of the type.
        let child = |field: Field| ast.child(at.node, field).map(|node| At { file: at.file, node });
        let (Some(left), Some(right)) = (child(Field::Left), child(Field::Right)) else { return Ty::Unknown };
        let (Some(yes), Some(no)) = (child(Field::Consequence), child(Field::Alternative)) else { return Ty::Unknown };
        let checked = self.force(&self.eval(left, env));
        if let Ty::Param(_) = checked {
            return Ty::Later(at, Rc::clone(env));
        }
        let bare = match ast.kind(left.node) {
            K::TypeIdentifier => match self.name(left, ast.text(left.node), Space::Type) {
                Look::Found(places) => places.iter().find_map(|p| match p {
                    Place::Name(ident) => match declaration_of(&self.file(ident.file)?.ast, ident.node) {
                        Decl::TypeParameter(node) => Some(At { file: ident.file, node }),
                        _ => None,
                    },
                    _ => None,
                }),
                _ => None,
            },
            _ => None,
        };
        let members: Vec<Ty> = match (&checked, bare) {
            (Ty::Union(members), Some(_)) => members.to_vec(),
            _ => vec![checked],
        };
        let mut out = Vec::new();
        for member in members {
            let mut values: Vec<(At, Ty)> = env.to_vec();
            if let Some(key) = bare {
                values.retain(|(k, _)| *k != key);
                values.push((key, member.clone()));
            }
            let here: Env = values.clone().into();
            let wanted = self.eval(right, &here);
            let mut found = Vec::new();
            self.infer(&wanted, &member, &mut found, 0);
            let settled = self.fits(&member, &wanted);
            if settled != Fits::No {
                let mut with = values.clone();
                for (key, value) in &found {
                    if !with.iter().any(|(k, _)| k == key) {
                        with.push((*key, value.clone()));
                    }
                }
                out.push(self.eval(yes, &with.into()));
            }
            if settled != Fits::Yes {
                out.push(self.eval(no, &here));
            }
        }
        union(out)
    }

    /// The type of `object[index]`. @param object: the object's type; @param index: the index's type.
    pub(super) fn indexed(&self, object: &Ty, index: &Ty) -> Ty {
        match index {
            Ty::Lit(name) => self.member_type(object, name),
            Ty::Num => self.element(object),
            Ty::Union(parts) => union(parts.iter().map(|p| self.indexed(object, p))),
            Ty::Enum(_) | Ty::Str | Ty::Unknown | Ty::Param(_) => self.by_any_key(object),
            _ => Ty::Unknown,
        }
    }

    /// The type an index signature gives. @param object: the object's type.
    pub(super) fn by_any_key(&self, object: &Ty) -> Ty {
        self.opened(object, Ty::Unknown, |object| {
            match object {
                Ty::Named(decl, args) => self.unfold(*decl, Ty::Unknown, || {
                    let env = self.instance_env(*decl, args, None);
                    for part in self.parts(*decl) {
                        if let Some(ty) = self.body_of(part).and_then(|body| self.index_signature(body, &env)) {
                            return ty;
                        }
                    }
                    self.bases(*decl, &env).iter().map(|b| self.by_any_key(b)).find(|t| *t != Ty::Unknown).unwrap_or(Ty::Unknown)
                }),
                Ty::Object(at, env) => self.index_signature(*at, env).unwrap_or(Ty::Unknown),
                Ty::Mapped(at, env) => self.mapped_value(*at, env, None),
                Ty::Union(types) => union(types.iter().map(|t| self.by_any_key(t))),
                Ty::Inter(types) => types.iter().map(|t| self.by_any_key(t)).find(|t| *t != Ty::Unknown).unwrap_or(Ty::Unknown),
                Ty::Tuple(types) => union(types.iter().cloned()),
                Ty::Outside => Ty::Outside,
                _ => Ty::Unknown,
            }
        })
    }

    /// The type of `[key: string]: …` in a body. @param body: the interface's body or the object type; @param env: the values around it.
    fn index_signature(&self, body: At, env: &Env) -> Option<Ty> {
        let file = self.file(body.file)?;
        let ast = &file.ast;
        let node = ast.children(body.node).find(|m| ast.kind(*m) == K::IndexSignature)?;
        Some(self.eval(At { file: body.file, node: ast.child(node, Field::Type)? }, env))
    }

    /// The value type of a mapped type. @param at: the mapped type; @param env: the values around it; @param key: the key asked for, if one is.
    pub(super) fn mapped_value(&self, at: At, env: &Env, key: Option<&str>) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let Some(signature) = ast.children(at.node).find(|m| ast.kind(*m) == K::IndexSignature) else { return Ty::Unknown };
        let (Some(clause), Some(value)) = (ast.child_of(signature, K::MappedTypeClause), ast.child(signature, Field::Type)) else { return Ty::Unknown };
        let Some(name) = ast.child(clause, Field::Name) else { return Ty::Unknown };
        let mut values = env.to_vec();
        if let Some(key) = key {
            values.push((At { file: at.file, node: name }, Ty::Lit(key.into())));
        } else if let Some(keys) = ast.child(clause, Field::Type) {
            values.push((At { file: at.file, node: name }, self.eval(At { file: at.file, node: keys }, env)));
        }
        self.eval(At { file: at.file, node: value }, &values.into())
    }

    /// The type whose keys a mapped type goes over: `T` in `[K in keyof T]`. @param at: the mapped type; @param env: the values around it.
    pub(super) fn mapped_over(&self, at: At, env: &Env) -> Option<Ty> {
        let file = self.file(at.file)?;
        let ast = &file.ast;
        let signature = ast.children(at.node).find(|m| ast.kind(*m) == K::IndexSignature)?;
        let keys = ast.child(ast.child_of(signature, K::MappedTypeClause)?, Field::Type)?;
        if ast.kind(keys) != K::IndexTypeQuery {
            return None;
        }
        Some(self.force(&self.eval(At { file: at.file, node: ast.children(keys).next()? }, env)))
    }

    /// The names a type has members under; none when they cannot all be told. @param ty: the type.
    pub(super) fn names_of(&self, ty: &Ty) -> Option<Vec<Rc<str>>> {
        let mut out: Vec<Rc<str>> = Vec::new();
        match ty {
            Ty::Named(decl, args) => {
                let env = self.instance_env(*decl, args, None);
                for part in self.parts(*decl) {
                    out.extend(self.body_names(self.body_of(part)?)?);
                }
                out.extend(self.unfold(*decl, None, || self.bases(*decl, &env).iter().map(|base| self.names_of(base)).collect::<Option<Vec<_>>>())?.into_iter().flatten());
            }
            Ty::Object(at, env) => {
                out.extend(self.body_names(*at)?);
                for spread in self.spreads(*at, env) {
                    out.extend(self.names_of(&spread)?);
                }
            }
            Ty::Mapped(at, env) => return self.names_of(&self.mapped_over(*at, env)?),
            Ty::Inter(types) => {
                for ty in types.iter() {
                    out.extend(self.opened(ty, None, |ty| self.names_of(ty))?);
                }
            }
            Ty::Module(id) => out.extend(self.file(*id)?.exports.named.keys().map(|k| Rc::from(&**k))),
            _ => return None,
        }
        (out.len() <= 200).then_some(out)
    }

    /// The names written in a body. @param body: a class's or interface's body, or an object.
    pub(super) fn body_names(&self, body: At) -> Option<Vec<Rc<str>>> {
        let file = self.file(body.file)?;
        let ast = &file.ast;
        if ast.children(body.node).any(|m| ast.kind(m) == K::IndexSignature) {
            return None;
        }
        Some(ast.children(body.node).filter_map(|m| member_name(ast, m)).map(Rc::from).collect())
    }
}
