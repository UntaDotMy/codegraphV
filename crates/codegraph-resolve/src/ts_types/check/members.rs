//! Members of classes, interfaces, objects and of the constructor functions of JavaScript.

use super::syntax::member_name;
use super::{is_javascript, Ask, Checker, Look, Place, LIB};
use crate::ts_types::names::{declaration_of, is_class, is_function, At, Decl, Made, Space};
use crate::ts_types::ty::{intersection, named, no_env, union, Env, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K, NIL};
use std::rc::Rc;

impl Checker<'_> {
    /// The first of the declarations that make up one class or interface. @param decl: one of them.
    pub fn canonical(&self, decl: At) -> At {
        self.parts(decl).first().copied().unwrap_or(decl)
    }

    /// Every declaration that makes up one class or interface. @param decl: one of them.
    pub(super) fn parts(&self, decl: At) -> Vec<At> {
        let Some(file) = self.file(decl.file) else { return vec![decl] };
        let Some(name) = file.ast.child(decl.node, Field::Name) else { return vec![decl] };
        let mut parts: Vec<At> = file
            .merged_with(name)
            .into_iter()
            .filter_map(|id| match declaration_of(&file.ast, id) {
                Decl::Class(node) | Decl::Interface(node) => Some(At { file: decl.file, node }),
                _ => None,
            })
            .collect();
        if parts.is_empty() {
            parts.push(decl);
        }
        parts
    }

    /// The node that holds a declaration's members. @param decl: the class or interface.
    pub(super) fn body_of(&self, decl: At) -> Option<At> {
        if is_function(self.kind(decl)) {
            return None;
        }
        Some(At { file: decl.file, node: self.file(decl.file)?.ast.child(decl.node, Field::Body)? })
    }

    /// The values inside an instance: its type arguments, and itself as `this`. @param decl: the class or interface; @param args: its type arguments; @param this: the receiver, when it is a more exact type.
    pub(super) fn instance_env(&self, decl: At, args: &[Ty], this: Option<&Ty>) -> Env {
        let mut env: Vec<(At, Ty)> = self.own_params(decl).into_iter().zip(args.iter().cloned()).collect();
        for part in self.parts(decl).into_iter().skip(1) {
            env.extend(self.own_params(part).into_iter().zip(args.iter().cloned()));
        }
        env.push((decl, this.cloned().unwrap_or_else(|| Ty::Named(decl, args.iter().cloned().collect()))));
        env.into()
    }

    /// What a class or an interface extends. @param decl: the declaration; @param env: the values inside it.
    pub(super) fn bases(&self, decl: At, env: &Env) -> Vec<Ty> {
        let mut out = Vec::new();
        for part in self.parts(decl) {
            let Some(file) = self.file(part.file) else { continue };
            let ast = &file.ast;
            // @param node: a node of the same file.
            let here = |node: Id| At { file: part.file, node };
            if is_function(ast.kind(part.node)) {
                let made = self.made(part);
                out.extend(made.behind.iter().map(|value| self.force(&self.type_of(here(*value)))));
                out.extend(made.parents.iter().map(|class| self.constructed(&self.force(&self.type_of(here(*class))), &[])));
                continue;
            }
            if let Some(clause) = ast.child_of(part.node, K::ExtendsTypeClause) {
                out.extend(ast.children(clause).map(|t| self.force(&self.eval(here(t), env))));
            }
            let Some(heritage) = ast.child_of(part.node, K::ClassHeritage) else { continue };
            let clause = ast.child_of(heritage, K::ExtendsClause).unwrap_or(heritage);
            let Some(value) = ast.child(clause, Field::Value).or_else(|| ast.children(clause).find(|c| !matches!(ast.kind(*c), K::ImplementsClause | K::TypeArguments))) else { continue };
            let args = self.type_args(here(clause), env);
            let class = self.answer(Ask::Base(here(value)));
            out.push(self.subst(&self.constructed(&class, &args), env));
        }
        out
    }

    /// The instance type a class value makes. @param class: the value's type; @param args: the type arguments written.
    pub(super) fn constructed(&self, class: &Ty, args: &[Ty]) -> Ty {
        self.opened(class, Ty::Unknown, |class| {
            match class {
                Ty::Statics(decl) => {
                    let values = self.bind(*decl, args);
                    named(*decl, values.iter().map(|(_, v)| v.clone()).collect())
                }
                Ty::Outside => Ty::Outside,
                Ty::Fun(sigs) if sigs.len() == 1 && self.is_constructor(sigs[0].at) => named(sigs[0].at, Vec::new()),
                Ty::Param(key) => self.unfold(*key, Ty::Unknown, || self.constructed(&self.constraint(*key), args)),
                Ty::Inter(types) => intersection(types.iter().map(|t| self.constructed(t, args)).filter(|t| *t != Ty::Unknown)),
                Ty::Union(types) => union(types.iter().map(|t| self.constructed(t, args))),
                other => {
                    let makes: Vec<Sig> = self.constructors(other);
                    match makes.first() {
                        Some(sig) => {
                            let params = self.own_params(sig.at);
                            let env: Env = params.into_iter().zip(args.iter().cloned().chain(std::iter::repeat(Ty::Unknown))).collect();
                            self.subst(&self.returned(sig), &env)
                        }
                        None => Ty::Unknown,
                    }
                }
            }
        })
    }

    /// The signatures `new` can use on a type that is not a class. @param ty: the type.
    pub(super) fn constructors(&self, ty: &Ty) -> Vec<Sig> {
        match ty {
            Ty::Fun(sigs) => sigs.iter().filter(|s| self.kind(s.at) == K::ConstructorType).cloned().collect(),
            Ty::Named(..) | Ty::Object(..) => self.bare_signatures(ty, K::ConstructSignature),
            _ => Vec::new(),
        }
    }

    /// The kind of a node. @param at: the node.
    pub fn kind(&self, at: At) -> K {
        self.file(at.file).map_or(K::Other, |f| f.ast.kind(at.node))
    }

    /// The call or construct signatures an object or an interface writes. @param ty: the type; @param kind: which of the two.
    pub(super) fn bare_signatures(&self, ty: &Ty, kind: K) -> Vec<Sig> {
        // @param body: the class or interface; @param env: what stands for its type parameters.
        let own = |body: At, env: &Env| -> Vec<Sig> {
            let Some(file) = self.file(body.file) else { return Vec::new() };
            file.ast.children(body.node).filter(|m| file.ast.kind(*m) == kind).map(|node| Sig { at: At { file: body.file, node }, env: Rc::clone(env) }).collect()
        };
        match ty {
            Ty::Object(at, env) => own(*at, env),
            Ty::Named(decl, args) => {
                let env = self.instance_env(*decl, args, None);
                let mut out: Vec<Sig> = self.parts(*decl).into_iter().filter_map(|p| self.body_of(p)).flat_map(|b| own(b, &env)).collect();
                if out.is_empty() {
                    out = self.unfold(*decl, Vec::new(), || self.bases(*decl, &env).iter().flat_map(|b| if kind == K::CallSignature { self.signatures(b) } else { self.constructors(b) }).collect());
                }
                out
            }
            _ => Vec::new(),
        }
    }

    /// The types spread into an object literal. @param at: the object; @param env: the values around it.
    pub(super) fn spreads(&self, at: At, env: &Env) -> Vec<Ty> {
        let Some(file) = self.file(at.file) else { return Vec::new() };
        let ast = &file.ast;
        ast.children(at.node)
            .filter(|m| ast.kind(*m) == K::Spread)
            .filter_map(|m| ast.children(m).next())
            .map(|node| self.force(&self.subst(&self.type_of(At { file: at.file, node }), env)))
            .collect()
    }

    /// The members a body writes under a name. @param body: the body; @param name: the name; @param fixed: whether static ones are asked for; none when either will do.
    pub(super) fn written(&self, body: At, name: &str, fixed: Option<bool>) -> Vec<At> {
        let Some(file) = self.file(body.file) else { return Vec::new() };
        let ast = &file.ast;
        ast.children(body.node)
            .filter(|m| member_name(ast, *m).is_some_and(|n| n == name) && fixed.map_or(true, |fixed| ast.has(*m, K::WordStatic) == fixed))
            .map(|node| At { file: body.file, node })
            .collect()
    }

    /// The member a type has under a name. @param ty: the type; @param name: the name.
    pub fn member(&self, ty: &Ty, name: &str) -> Look {
        match self.member_on(ty, name, None, 0) {
            Look::Missing if is_on_every_object(name) => self.lib_member("Object", name, 0),
            Look::Unknown if is_on_every_object(name) && self.is_free(ty) => self.lib_member("Object", name, 0),
            found => found,
        }
    }

    /// Whether a type is a type parameter that says nothing of its values. @param ty: the type.
    fn is_free(&self, ty: &Ty) -> bool {
        matches!(ty, Ty::Param(key) if self.file(key.file).is_some_and(|f| f.ast.child(key.node, Field::Constraint).is_none()))
    }

    /// The member that one of the library's interfaces has under a name. @param type_name: the interface; @param name: the name; @param hops: how many types were passed.
    fn lib_member(&self, type_name: &str, name: &str, hops: usize) -> Look {
        match self.file(LIB).map(|lib| lib.lookup(type_name, 0, Space::Type)) {
            Some(found) if !found.is_empty() => {
                let decl = self.canonical(At { file: LIB, node: self.file(LIB).map_or(NIL, |f| f.ast.parent(found[0])) });
                self.member_on(&Ty::Named(decl, Rc::from([])), name, None, hops + 1)
            }
            _ => Look::Unknown,
        }
    }

    /// One part of an intersection without the members that no value of the other parts can be: `(A | B) & { kind: 'a' }` is `A` where `B` has another `kind`.
    /// @param part: the part; @param all: every part.
    fn beside_others(&self, part: &Ty, all: &[Ty]) -> Ty {
        let Ty::Union(members) = part else { return part.clone() };
        let mut left: Vec<Ty> = members.to_vec();
        for other in all.iter().filter(|other| matches!(other, Ty::Object(..) | Ty::Named(..))) {
            let names = self.names_of(other).unwrap_or_default();
            for name in names.iter().filter(|_| names.len() <= TELLING_NAMES) {
                let wanted = self.member_type(other, name);
                let Some(wanted) = literals(&wanted) else { continue };
                left.retain(|member| {
                    let own = self.member_type(&self.force(member), name);
                    literals(&own).is_none_or(|own| own.iter().any(|value| wanted.contains(value)))
                });
            }
        }
        if left.is_empty() { part.clone() } else { union(left) }
    }

    /// The member a type has under a name. @param ty: the type; @param name: the name; @param this: the receiver, when it is a more exact type; @param hops: how many types were passed.
    fn member_on(&self, ty: &Ty, name: &str, this: Option<&Ty>, hops: usize) -> Look {
        if hops > 24 || !self.spend() {
            return Look::Unknown;
        }
        // @param type_name: one of the library's interfaces.
        let lib = |type_name: &str| self.lib_member(type_name, name, hops);
        match ty {
            Ty::Unknown => Look::Unknown,
            Ty::Outside => Look::Outside,
            Ty::Nullish => Look::Unknown,
            Ty::Str | Ty::Lit(_) => lib("String"),
            Ty::Num => lib("Number"),
            Ty::Bool => lib("Boolean"),
            Ty::BigInt => lib("BigInt"),
            Ty::Symbol => lib("Symbol"),
            Ty::Later(..) => self.opened(ty, Look::Unknown, |ty| self.member_on(ty, name, this, hops + 1)),
            Ty::Param(key) => match self.constraint(*key) {
                Ty::Unknown => Look::Unknown,
                bound => self.member_on(&bound, name, Some(this.unwrap_or(ty)), hops + 1),
            },
            Ty::Named(decl, args) => {
                let env = self.instance_env(*decl, args, Some(this.unwrap_or(ty)));
                let mut out: Vec<Place> = Vec::new();
                for part in self.parts(*decl) {
                    let fixed = is_class(self.kind(part)).then_some(false);
                    if let Some(body) = self.body_of(part) {
                        out.extend(self.written(body, name, fixed).into_iter().map(|at| Place::Member(at, Rc::clone(&env))));
                    }
                    out.extend(self.constructor_field(part, name).map(|at| Place::Member(at, Rc::clone(&env))));
                }
                if !out.is_empty() {
                    return Look::Found(out);
                }
                let mut unsure = None;
                for base in self.bases(*decl, &env) {
                    match self.member_on(&base, name, Some(this.unwrap_or(ty)), hops + 1) {
                        Look::Found(places) => return Look::Found(places),
                        Look::Missing => {}
                        other => unsure = Some(other),
                    }
                }
                unsure.unwrap_or(Look::Missing)
            }
            Ty::Statics(decl) => {
                if let Some(body) = self.body_of(*decl) {
                    let found = self.written(body, name, Some(true));
                    if !found.is_empty() {
                        let env = no_env();
                        return Look::Found(found.into_iter().map(|at| Place::Member(at, Rc::clone(&env))).collect());
                    }
                }
                if let Some(ident) = self.name_node(*decl) {
                    match self.beside(ident, name) {
                        Look::Missing => {}
                        found => return found,
                    }
                }
                if name == "prototype" {
                    return Look::Unknown;
                }
                match self.base_class(*decl) {
                    Some(base) => self.member_on(&base, name, None, hops + 1),
                    None => lib("Function"),
                }
            }
            Ty::Fun(sigs) => {
                if let Some(sig) = sigs.first() {
                    if let Some(ident) = self.name_node(sig.at) {
                        match self.beside(ident, name) {
                            Look::Missing => {}
                            found => return found,
                        }
                    }
                }
                lib("Function")
            }
            Ty::Object(at, env) => {
                let found = self.written(*at, name, None);
                if !found.is_empty() {
                    return Look::Found(found.into_iter().map(|at| Place::Member(at, Rc::clone(env))).collect());
                }
                let mut unsure = None;
                for spread in self.spreads(*at, env).iter().rev() {
                    match self.member_on(spread, name, None, hops + 1) {
                        Look::Found(places) => return Look::Found(places),
                        Look::Missing => {}
                        other => unsure = Some(other),
                    }
                }
                match self.added(*at, name) {
                    Some(place) => Look::Found(vec![place]),
                    None => unsure.unwrap_or(Look::Missing),
                }
            }
            Ty::Mapped(at, env) => match self.mapped_over(*at, env) {
                Some(over) => self.member_on(&over, name, None, hops + 1),
                None => Look::Unknown,
            },
            Ty::Enum(decl) => match self.enum_member(*decl, name) {
                Some(member) => Look::Found(vec![Place::Member(member, no_env())]),
                None => lib("Number"),
            },
            Ty::Space(decl) => self.in_namespace(*decl, name, Space::Value),
            Ty::Module(module) => self.exported(*module, name, Space::Value, 0),
            Ty::Union(types) => {
                let mut out: Vec<Place> = Vec::new();
                let mut other = Look::Missing;
                for ty in types.iter() {
                    match self.member_on(ty, name, None, hops + 1) {
                        Look::Found(places) => out.extend(places.into_iter().filter(|p| !out.contains(p)).collect::<Vec<_>>()),
                        Look::Missing => {}
                        Look::Unknown => other = Look::Unknown,
                        Look::Outside if matches!(other, Look::Missing) => other = Look::Outside,
                        Look::Outside => {}
                    }
                }
                // @param place: where a member is declared.
                let is_own = |place: &Place| !matches!(place, Place::Member(at, _) | Place::Name(at) | Place::Expr(at) if at.file == LIB);
                if types.contains(&Ty::Unknown) && out.iter().any(is_own) {
                    return Look::Unknown;
                }
                if out.is_empty() { other } else { Look::Found(out) }
            }
            Ty::Inter(types) => {
                let mut out: Vec<Place> = Vec::new();
                let mut other = Look::Missing;
                for part in types.iter() {
                    match self.member_on(&self.beside_others(part, types), name, Some(this.unwrap_or(ty)), hops + 1) {
                        Look::Found(places) => out.extend(places),
                        Look::Missing => {}
                        unsure => other = unsure,
                    }
                }
                if out.is_empty() { other } else { Look::Found(out) }
            }
            Ty::Tuple(types) => match name.parse::<usize>() {
                Ok(at) if at < types.len() => Look::Unknown,
                _ => self.member_on(&self.array(union(types.iter().cloned())), name, None, hops + 1),
            },
        }
    }

    /// The identifier that names a declaration: its own, or the variable or property it is the value of. @param decl: the declaration.
    pub fn name_node(&self, decl: At) -> Option<At> {
        let file = self.file(decl.file)?;
        let ast = &file.ast;
        if let Some(name) = ast.child(decl.node, Field::Name) {
            return Some(At { file: decl.file, node: name });
        }
        let mut value = decl.node;
        while matches!(ast.kind(ast.parent(value)), K::Paren | K::As | K::Satisfies) {
            value = ast.parent(value);
        }
        let holder = ast.parent(value);
        let name = match ast.kind(holder) {
            K::VariableDeclarator => ast.child(holder, Field::Name),
            _ => None,
        }?;
        Some(At { file: decl.file, node: name })
    }

    /// A member that is not written in a class or a function but beside it: in a namespace of the same name, or by `name.member = …`.
    /// @param ident: the identifier that declares the class or function; @param name: the member.
    fn beside(&self, ident: At, name: &str) -> Look {
        let Some(file) = self.file(ident.file) else { return Look::Missing };
        for other in file.merged_with(ident.node) {
            if let Decl::Namespace(node) = declaration_of(&file.ast, other) {
                match self.in_namespace(At { file: ident.file, node }, name, Space::Value) {
                    Look::Missing => {}
                    found => return found,
                }
            }
        }
        match self.assigned_member(ident, name) {
            Some(place) => Look::Found(vec![place]),
            None => Look::Missing,
        }
    }

    /// `name.member = value` among the statements of the scope that declares `name`. @param ident: the declaration of `name`; @param member: the member.
    fn assigned_member(&self, ident: At, member: &str) -> Option<Place> {
        let file = self.file(ident.file)?;
        let ast = &file.ast;
        let owner = ast.text(ident.node);
        let scope = ast.ancestors(ident.node).find(|a| matches!(ast.kind(*a), K::Program | K::StatementBlock))?;
        for statement in ast.children(scope).filter(|s| ast.kind(*s) == K::ExpressionStatement) {
            let Some(assignment) = ast.child_of(statement, K::Assignment) else { continue };
            let (Some(left), Some(right)) = (ast.child(assignment, Field::Left), ast.child(assignment, Field::Right)) else { continue };
            if ast.kind(left) != K::Member || ast.child(left, Field::Property).map(|p| ast.text(p)) != Some(member) {
                continue;
            }
            if ast.child(left, Field::Object).is_some_and(|o| ast.text(o) == owner) {
                return Some(Place::Expr(At { file: ident.file, node: right }));
            }
        }
        None
    }

    /// A member added to an object literal after it was made. @param object: the literal; @param name: the member.
    fn added(&self, object: At, name: &str) -> Option<Place> {
        let file = self.file(object.file)?;
        if file.ast.kind(object.node) != K::Object {
            return None;
        }
        self.assigned_member(self.name_node(object)?, name)
    }

    /// A field that a constructor makes: `constructor(private x: X)`, or `this.x = …` in JavaScript. @param decl: the class; @param name: the field.
    fn constructor_field(&self, decl: At, name: &str) -> Option<At> {
        let file = self.file(decl.file)?;
        let ast = &file.ast;
        if is_javascript(&file.path) {
            let made = self.made(decl);
            let assigned = made.members.get(name)?;
            // @param id: an assignment.
            let is_empty = |id: Id| ast.child(id, Field::Right).is_some_and(|v| matches!(ast.text(v), "null" | "undefined" | "void 0"));
            let node = assigned.iter().copied().find(|id| !is_empty(*id)).or_else(|| assigned.first().copied())?;
            return Some(At { file: decl.file, node });
        }
        if !is_class(ast.kind(decl.node)) {
            return None;
        }
        let body = ast.child(decl.node, Field::Body)?;
        let constructor = ast.children(body).find(|m| ast.kind(*m) == K::MethodDefinition && member_name(ast, *m) == Some("constructor") && ast.has(*m, K::StatementBlock))?;
        let params = ast.child(constructor, Field::Parameters)?;
        let property = ast.children(params).find(|p| {
            let marked = ast.has(*p, K::Accessibility) || ast.text(*p).starts_with("readonly ") || ast.text(*p).starts_with("override ");
            marked && ast.child(*p, Field::Pattern).is_some_and(|n| ast.text(n) == name)
        });
        property.map(|node| At { file: decl.file, node })
    }

    /// What assignments give a class or a constructor function of JavaScript. @param decl: the declaration.
    fn made(&self, decl: At) -> Rc<Made> {
        if let Some(made) = self.state.made.borrow().get(&decl) {
            return Rc::clone(made);
        }
        let made = Rc::new(self.file(decl.file).map_or_else(Made::default, |file| file.made(decl.node)));
        self.state.made.borrow_mut().insert(decl, Rc::clone(&made));
        made
    }

    /// Whether a function of JavaScript is one that `new` makes objects with. @param at: the function.
    fn is_constructor(&self, at: At) -> bool {
        let Some(file) = self.file(at.file) else { return false };
        if !is_javascript(&file.path) || !matches!(file.ast.kind(at.node), K::FunctionDeclaration | K::FunctionExpression) {
            return false;
        }
        let made = self.made(at);
        !made.members.is_empty() || !made.behind.is_empty()
    }

    /// `this` in a function that JavaScript assigns to a member or makes objects with. @param at: the function.
    pub(super) fn this_by_assignment(&self, at: At) -> Option<Ty> {
        let file = self.file(at.file)?;
        if !is_javascript(&file.path) {
            return None;
        }
        if let Some(object) = file.assigned_to(at.node).and_then(|left| file.ast.child(left, Field::Object)) {
            let ty = self.type_of(At { file: at.file, node: object });
            return (!matches!(ty, Ty::Unknown | Ty::Outside)).then_some(ty);
        }
        self.is_constructor(at).then(|| named(at, Vec::new()))
    }

    /// The object that an object literal hands its members to: `F.prototype = { … }`, `Object.assign(F.prototype, { … })`. @param object: the literal.
    pub(super) fn handed_to(&self, object: At) -> Option<Ty> {
        let file = self.file(object.file)?;
        let ast = &file.ast;
        let parent = ast.parent(object.node);
        let to = match ast.kind(parent) {
            K::Assignment => ast.child(parent, Field::Left)?,
            K::Arguments if ast.child(ast.parent(parent), Field::Function).is_some_and(|f| ast.text(f) == "Object.assign") => ast.children(parent).next()?,
            _ => return None,
        };
        let is_prototype = ast.kind(to) == K::Member && ast.child(to, Field::Property).is_some_and(|p| ast.text(p) == "prototype");
        is_prototype.then(|| self.type_of(At { file: object.file, node: to })).filter(|ty| *ty != Ty::Unknown)
    }

    /// The type of the class a class extends. @param decl: the class.
    pub(super) fn base_class(&self, decl: At) -> Option<Ty> {
        let file = self.file(decl.file)?;
        let ast = &file.ast;
        let heritage = ast.child_of(decl.node, K::ClassHeritage)?;
        let clause = match ast.child_of(heritage, K::ExtendsClause) {
            Some(clause) => clause,
            None if ast.has(heritage, K::ImplementsClause) => return None,
            None => heritage,
        };
        let value = ast.child(clause, Field::Value).or_else(|| ast.children(clause).next())?;
        Some(self.answer(Ask::Base(At { file: decl.file, node: value })))
    }
}


/// The most names a type may have for its values to be told from another's by them.
const TELLING_NAMES: usize = 12;

/// Whether every value but `null` has a member of this name. @param name: the name.
fn is_on_every_object(name: &str) -> bool {
    matches!(name, "toString" | "toLocaleString" | "valueOf" | "hasOwnProperty" | "isPrototypeOf" | "propertyIsEnumerable")
}

/// The string literals that a type is made of, if it is made of nothing else. @param ty: the type.
fn literals(ty: &Ty) -> Option<Vec<Rc<str>>> {
    match ty {
        Ty::Lit(text) => Some(vec![Rc::clone(text)]),
        Ty::Union(types) => types.iter().map(|t| if let Ty::Lit(text) = t { Some(Rc::clone(text)) } else { None }).collect(),
        _ => None,
    }
}
