//! The members of a value: where a class, its bases or its methods give them, and what they are once taken from there.

use super::calls::Args;
use super::lookup::{is_overload, reaching, Look, Place, Use};
use super::{at, is_lib, is_python, Ask, Checker, BUILTINS, TYPING};
use crate::py_types::names::{bind_of, class_of_method, parameter_name, parameters, Bind, PyFile};
use crate::py_types::ty::{class_of, instance_of, members, no_args, substitute, union, Env, Fun, How, Ty};
use crate::source_files::At;
use codegraph_extract::pyast::P;
use codegraph_extract::tsast::{Field, Id};
use codegraph_types::NodeKind;
use std::collections::BTreeSet;
use std::rc::Rc;

/// A member of a class: what binds it, the class that has it with the values of that class's type variables, and what it is taken from.
#[derive(Clone, Debug)]
pub struct Own {
    pub places: Vec<At>,
    pub class: At,
    pub env: Env,
    /// The object.
    pub receiver: Ty,
    /// It is taken from the object, not from its class.
    pub is_object: bool,
}

/// Where a member of one kind of value leads.
#[derive(Clone, Debug)]
pub enum Hit {
    Own(Own),
    /// It is a name of a module.
    Look(Look),
    Missing,
    Outside,
    Unknown,
}

/// How many classes deep a member is looked for behind a type variable or a wrapper.
const DEEP: usize = 6;

/// In how many files the methods of one name are looked at for classes below another.
const OVERRIDES_LIMIT: usize = 64;

impl Checker<'_> {
    /// The classes a class takes its members from, itself first, in the order in which Python looks: instances of them, `Outside` or `Unknown` for one that is not to be read. @param class: the class.
    pub(super) fn order_of(&self, class: At) -> Ty {
        let own = Ty::Inst(class, self.variables(class));
        let mut lists: Vec<Vec<Ty>> = Vec::new();
        let mut direct: Vec<Ty> = Vec::new();
        for base in self.bases(class) {
            let ty = self.base(base);
            lists.push(match &ty {
                Ty::Inst(base, args) => {
                    let env = self.env_of(*base, args);
                    self.order(*base).iter().map(|t| substitute(t, &env)).collect()
                }
                other => vec![other.clone()],
            });
            direct.push(ty);
        }
        if lists.is_empty() {
            let object = self.lib(BUILTINS, "object").filter(|object| *object != class);
            return Ty::Tuple(std::iter::once(own).chain(object.map(|object| Ty::Inst(object, no_args()))).collect());
        }
        lists.push(direct);
        let mut out = vec![own];
        while lists.iter().any(|l| !l.is_empty()) {
            // @param ty: a class at the start of a list.
            let is_free = |ty: &Ty| !lists.iter().any(|l| l.iter().skip(1).any(|t| is_same_class(t, ty)));
            let heads = lists.iter().filter_map(|l| l.first());
            let Some(next) = heads.clone().find(|t| is_free(t)).or_else(|| heads.clone().next()).cloned() else { break };
            for list in &mut lists {
                list.retain(|t| !is_same_class(t, &next));
            }
            out.push(next);
        }
        Ty::Tuple(out.into())
    }

    /// What a class names as a base: an instance of it, `Outside` or `Unknown`. As an annotation `type` says that the value is some class, as a base it is the class of all of them. @param place: the expression.
    fn base(&self, place: At) -> Ty {
        let is_call = self.kind(place) == P::Call;
        let ty = if is_call { self.expr(place) } else { self.written(place) };
        match ty {
            Ty::Inst(..) if !is_call => ty,
            Ty::Class(..) if is_call => instance_of(&ty),
            Ty::Tuple(types) => self.builtin("tuple", [union(types.iter().cloned())]),
            Ty::Outside => Ty::Outside,
            _ if !is_call => match self.expr(place) {
                Ty::Class(class, _) if self.lib_name(class).as_deref() == Some("type") => Ty::Inst(class, no_args()),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// See `order_of`. @param class: the class.
    pub(super) fn order(&self, class: At) -> Rc<[Ty]> {
        match self.answer(Ask::Order(class)) {
            Ty::Tuple(order) => order,
            _ => Rc::from([Ty::Unknown]),
        }
    }

    /// The type variables of a class. @param class: the class.
    pub(super) fn variables(&self, class: At) -> Rc<[Ty]> {
        match self.answer(Ask::Variables(class)) {
            Ty::Tuple(own) => own,
            _ => no_args(),
        }
    }

    /// The values of a class's type variables; one that is not given is not known. @param class: the class; @param args: the values in order.
    pub(super) fn env_of(&self, class: At, args: &[Ty]) -> Env {
        let vars = self.variables(class);
        let keys = vars.iter().filter_map(|v| if let Ty::Var(key) = v { Some(*key) } else { None });
        keys.enumerate().map(|(i, key)| (key, args.get(i).cloned().unwrap_or(Ty::Unknown))).collect()
    }

    /// What binds a member in a class itself: in its body, or on `self` in its methods. @param class: the class; @param name: the member.
    pub(super) fn own_places(&self, class: At, name: &str) -> Vec<At> {
        let Some(data) = self.file(class.file) else { return Vec::new() };
        let ast = &data.ast;
        let in_body = reaching(&data, class.node, name, Use::Elsewhere);
        let is_code = in_body.iter().any(|id| matches!(bind_of(ast, *id), Bind::Function(_) | Bind::Class(_)));
        let mut out: Vec<Id> = in_body.into_iter().filter(|id| !matches!(bind_of(ast, *id), Bind::TypeParameter(_))).collect();
        if !is_code {
            out.extend(data.given(name).iter().copied().filter(|node| owner_of(&data, *node) == Some(class.node)));
        }
        out.into_iter().map(|id| at(class.file, id)).collect()
    }

    /// Looks for a member in the classes of an order. The library's classes are written down in part, so a member they lack may be there. @param order: the classes; @param env: the values of the first one's variables; @param name: the member; @param receiver: the object; @param is_object: whether it is taken from the object, not from its class.
    fn in_order(&self, order: &[Ty], env: &Env, name: &str, receiver: &Ty, is_object: bool) -> Hit {
        let mut rest = Hit::Missing;
        for entry in order {
            if !self.spend() {
                return Hit::Unknown;
            }
            match entry {
                Ty::Inst(class, args) => {
                    let places = self.own_places(*class, name);
                    if !places.is_empty() {
                        let args: Vec<Ty> = args.iter().map(|t| substitute(t, env)).collect();
                        let mut env = self.env_of(*class, &args);
                        env.push((*class, receiver.clone()));
                        return Hit::Own(Own { places, class: *class, env, receiver: receiver.clone(), is_object });
                    }
                    let is_partial = is_lib(class.file) && !matches!(self.name_of(*class).as_deref(), Some("object" | "Generic" | "Protocol" | "ABC"));
                    if is_partial && matches!(rest, Hit::Missing) {
                        rest = Hit::Outside;
                    }
                }
                Ty::Outside if matches!(rest, Hit::Missing) => rest = Hit::Outside,
                Ty::Outside => {}
                _ => rest = Hit::Unknown,
            }
        }
        rest
    }

    /// Looks for a member of an instance. @param class: its class; @param args: the class's type arguments; @param name: the member; @param receiver: the object.
    pub(super) fn of_instance(&self, class: At, args: &[Ty], name: &str, receiver: &Ty) -> Hit {
        match self.in_order(&self.order(class), &self.env_of(class, args), name, receiver, true) {
            Hit::Missing if name.starts_with("__") => Hit::Outside,
            hit => hit,
        }
    }

    /// Looks for a member of a class as a value. A base from outside may have it, but a metaclass of the project that does comes first. @param class: the class; @param args: its type arguments; @param name: the member; @param receiver: what an instance is.
    fn of_class_value(&self, class: At, args: &[Ty], name: &str, receiver: &Ty) -> Hit {
        let order = self.order(class);
        let own = self.in_order(&order, &self.env_of(class, args), name, receiver, false);
        if !matches!(own, Hit::Missing | Hit::Outside) {
            return own;
        }
        let meta = self.metaclass(&order);
        if let Hit::Outside = own {
            return match meta {
                Some(Ty::Inst(meta, args)) if !is_lib(meta.file) => match self.in_order(&self.order(meta), &self.env_of(meta, &args), name, &Ty::Inst(meta, Rc::clone(&args)), true) {
                    Hit::Own(own) if !is_lib(own.class.file) => Hit::Own(own),
                    _ => Hit::Outside,
                },
                _ => Hit::Outside,
            };
        }
        match meta {
            Some(Ty::Inst(meta, args)) => match self.of_instance(meta, &args, name, &Ty::Inst(meta, Rc::clone(&args))) {
                Hit::Missing => Hit::Missing,
                hit => hit,
            },
            Some(Ty::Outside) => Hit::Outside,
            Some(_) => Hit::Unknown,
            None if name.starts_with("__") || name == "mro" => Hit::Outside,
            None => Hit::Missing,
        }
    }

    /// The metaclass that a class or one of its bases names, as an instance. @param order: the class's order.
    pub(super) fn metaclass(&self, order: &[Ty]) -> Option<Ty> {
        order.iter().find_map(|entry| {
            let Ty::Inst(class, _) = entry else { return None };
            let data = self.file(class.file)?;
            let ast = &data.ast;
            let list = ast.child(class.node, Field::Superclasses)?;
            let named = ast.children(list).find(|c| ast.kind(*c) == P::KeywordArgument && ast.child(*c, Field::Name).is_some_and(|n| ast.text(n) == "metaclass"))?;
            Some(self.written(at(class.file, ast.child(named, Field::Value)?)))
        })
    }

    /// Where a member leads, for each kind of value a type may be; `None` has none. @param ty: the type; @param name: the member.
    pub fn hits(&self, ty: &Ty, name: &str) -> Vec<Hit> {
        members(ty).iter().filter(|t| !matches!(t, Ty::None | Ty::Never)).map(|t| self.hit(t, name, 0)).collect()
    }

    /// Where a member of one kind of value leads. Of a value that is not known `__dict__` is a mapping all the same. @param ty: its type; @param name: the member; @param hops: how many types were passed.
    fn hit(&self, ty: &Ty, name: &str, hops: usize) -> Hit {
        if hops > DEEP {
            return Hit::Unknown;
        }
        match ty {
            Ty::Outside => Hit::Outside,
            Ty::Inst(class, args) => self.of_instance(*class, args, name, ty),
            Ty::Class(class, args) => self.of_class_value(*class, args, name, &Ty::Inst(*class, Rc::clone(args))),
            Ty::Lit(_) => self.hit(&self.widened(ty), name, hops + 1),
            Ty::Tuple(types) => self.hit(&self.builtin("tuple", [union(types.iter().cloned())]), name, hops + 1),
            Ty::Module(file) => Hit::Look(self.module_member(*file, name)),
            Ty::Package(package, from) => Hit::Look(self.package_member(package, *from, name)),
            Ty::Fun(_) | Ty::Calls(..) => Hit::Outside,
            Ty::Super(class, object) => self.above(*class, object, name),
            Ty::Var(key) => match self.bound_of(*key) {
                Ty::Inst(class, args) => self.of_instance(class, &args, name, ty),
                Ty::Unknown => Hit::Unknown,
                limit => self.first_hit(&limit, name, hops),
            },
            Ty::Meta(inner) => match &**inner {
                Ty::Var(key) => match self.bound_of(*key) {
                    Ty::Inst(class, args) => self.of_class_value(class, &args, name, inner),
                    limit => self.first_hit(&class_of(&limit), name, hops),
                },
                _ => Hit::Unknown,
            },
            Ty::Union(_) => self.first_hit(ty, name, hops),
            Ty::Unknown if name == "__dict__" => self.hit(&self.builtin("object", []), name, hops + 1),
            Ty::Unknown | Ty::None | Ty::Never => Hit::Unknown,
        }
    }

    /// Where a member leads in the first kind of value that has it. @param ty: the type; @param name: the member; @param hops: how many types were passed.
    fn first_hit(&self, ty: &Ty, name: &str, hops: usize) -> Hit {
        let mut rest = Hit::Unknown;
        for member in members(ty).iter().filter(|t| !matches!(t, Ty::Meta(_) | Ty::Unknown)) {
            match self.hit(member, name, hops + 1) {
                Hit::Own(own) => return Hit::Own(own),
                hit => rest = hit,
            }
        }
        rest
    }

    /// Where a member of `super()` leads. @param class: the class it stands in; @param object: the object, or its class; @param name: the member.
    fn above(&self, class: At, object: &Ty, name: &str) -> Hit {
        let (is_object, own) = match object {
            Ty::Class(..) | Ty::Meta(_) => (false, instance_of(object)),
            object => (true, object.clone()),
        };
        let from = match &own {
            Ty::Var(key) => self.bound_of(*key),
            ty => ty.clone(),
        };
        let (start, args) = match from {
            Ty::Inst(start, args) => (start, args),
            _ => (class, self.variables(class)),
        };
        let order = self.order(start);
        let rest = order.iter().position(|t| matches!(t, Ty::Inst(c, _) if *c == class)).map(|i| &order[i + 1..]);
        match self.in_order(rest.unwrap_or(&order), &self.env_of(start, &args), name, &own, is_object) {
            Hit::Missing if name.starts_with("__") => Hit::Outside,
            hit => hit,
        }
    }

    /// What a method of a value is bound by. @param ty: the value's type; @param name: the method.
    pub fn own_methods(&self, ty: &Ty, name: &str) -> Vec<At> {
        self.hits(ty, name).into_iter().flat_map(|hit| if let Hit::Own(own) = hit { own.places } else { Vec::new() }).filter(|p| !is_lib(p.file)).collect()
    }

    /// Where a name or a member that is called leads. @param callee: the identifier or the attribute.
    pub fn looks(&self, callee: At) -> Vec<Look> {
        let Some(data) = self.file(callee.file) else { return vec![Look::Unknown] };
        let ast = &data.ast;
        if ast.kind(callee.node) == P::Identifier {
            return vec![self.named(callee)];
        }
        let (Some(object), Some(name)) = (ast.child(callee.node, Field::Object), ast.child(callee.node, Field::Attribute)) else { return vec![Look::Unknown] };
        let hits = self.hits(&self.expr(at(callee.file, object)), ast.text(name));
        let looks = hits.into_iter().map(|hit| match hit {
            Hit::Own(own) => Look::Found(own.places.into_iter().map(Place::Bound).collect()),
            Hit::Look(look) => look,
            Hit::Missing => Look::Missing,
            Hit::Outside => Look::Outside,
            Hit::Unknown => Look::Unknown,
        });
        let out: Vec<Look> = looks.collect();
        if out.is_empty() { vec![Look::Unknown] } else { out }
    }

    /// The code of a function: the last definition of its name, where this is one of the forms that `@overload` lists, or the first form where there is no code. @param name: the name of a definition.
    pub fn written_out(&self, name: At) -> At {
        let Some(data) = self.file(name.file) else { return name };
        let ast = &data.ast;
        // @param id: a binding of the name.
        let is_form = |id: Id| matches!(bind_of(ast, id), Bind::Function(node) if is_overload(ast, node));
        if !is_form(name.node) {
            return name;
        }
        let scope = data.scope_binding(name.node).unwrap_or(0);
        let all: Vec<Id> = data.bindings(scope, ast.text(name.node)).filter(|id| matches!(bind_of(ast, *id), Bind::Function(_))).collect();
        let code = all.iter().rfind(|id| !is_form(**id)).or(all.first());
        code.map_or(name, |id| at(name.file, *id))
    }

    /// The methods that classes below give a member to which the class itself only gives a value: `self.x = …` there, `def x` here. @param callee: `self.x`.
    pub fn overrides(&self, callee: At) -> Vec<At> {
        let Some(data) = self.file(callee.file) else { return Vec::new() };
        let ast = &data.ast;
        let (Some(object), Some(name)) = (ast.child(callee.node, Field::Object), ast.child(callee.node, Field::Attribute)) else { return Vec::new() };
        let Ty::Var(class) = self.expr(at(callee.file, object)) else { return Vec::new() };
        let name = ast.text(name);
        let files: BTreeSet<String> = self.ctx.get_nodes_by_name(name).iter().filter(|n| n.kind == NodeKind::Method && is_python(&n.file_path)).map(|n| n.file_path.to_string()).collect();
        if files.len() > OVERRIDES_LIMIT {
            return Vec::new();
        }
        let mut out = Vec::new();
        for path in files {
            let file = self.file_id(&path);
            let Some(data) = self.file(file) else { continue };
            for (scope, id) in data.all_bindings(name) {
                let is_method = data.ast.kind(*scope) == P::Class && matches!(bind_of(&data.ast, *id), Bind::Function(_));
                if is_method && self.order(at(file, *scope)).iter().skip(1).any(|t| matches!(t, Ty::Inst(above, _) if *above == class)) {
                    out.push(at(file, *id));
                }
            }
        }
        out
    }

    /// What a member of a value is. @param ty: the value's type; @param name: the member.
    pub fn member(&self, ty: &Ty, name: &str) -> Ty {
        if matches!(ty, Ty::None) {
            return Ty::Unknown;
        }
        union(self.hits(ty, name).into_iter().map(|hit| match hit {
            Hit::Own(own) => match self.taken(&own) {
                Ty::Never => self.taken_above(&own, name),
                ty => ty,
            },
            Hit::Look(look) => self.type_of_look(&look),
            Hit::Missing => self.guessed(ty, name),
            Hit::Outside => Ty::Outside,
            Hit::Unknown => Ty::Unknown,
        }).collect::<Vec<_>>())
    }

    /// What a member is in the classes above, for one that its own class gives nothing but what it held before: `self.x = self.x.copy()`. @param own: the member; @param name: its name.
    fn taken_above(&self, own: &Own, name: &str) -> Ty {
        let is_given = own.places.iter().all(|place| self.kind(*place) == P::Attribute);
        match self.above(own.class, &own.receiver, name) {
            Hit::Own(above) if is_given && above.class != own.class => self.taken(&above),
            _ => Ty::Never,
        }
    }

    /// What a member is that no class has: what `__getattr__` gives, if there is one. @param ty: the value's type; @param name: the member.
    fn guessed(&self, ty: &Ty, name: &str) -> Ty {
        if name.starts_with("__") || !matches!(ty, Ty::Inst(..) | Ty::Var(_)) {
            return Ty::Unknown;
        }
        match self.hit(ty, "__getattr__", 0) {
            Hit::Own(own) => self.called(&self.taken(&own), &Args::ready([Ty::Unknown])),
            _ => Ty::Unknown,
        }
    }

    /// What a name or a member is that was found. @param look: where it leads.
    pub(super) fn type_of_look(&self, look: &Look) -> Ty {
        match look {
            Look::Outside => Ty::Outside,
            Look::Unknown | Look::Missing => Ty::Unknown,
            Look::Found(places) => {
                let bound: Vec<At> = places.iter().filter_map(|p| if let Place::Bound(at) = p { Some(*at) } else { None }).collect();
                let others = places.iter().filter_map(|p| match p {
                    Place::Module(file) => Some(Ty::Module(*file)),
                    Place::Package(name, from) => Some(Ty::Package(Rc::clone(name), *from)),
                    Place::Bound(_) => None,
                });
                union(others.collect::<Vec<_>>().into_iter().chain([self.together(&bound)]))
            }
        }
    }

    /// What several bindings of one name make it for those who take it from elsewhere: what is declared, or all that it is given. `x = None` in the class with a value that is not known elsewhere is not `None`. @param places: the bindings.
    pub(super) fn together(&self, places: &[At]) -> Ty {
        if let Some(declared) = places.iter().find(|p| self.annotation_of(**p).is_some()) {
            return self.answer(Ask::Symbol(*declared));
        }
        let all = union(places.iter().map(|p| self.answer(Ask::Symbol(*p))).collect::<Vec<_>>());
        if all == Ty::None { Ty::Unknown } else { all }
    }

    /// The annotation of a variable or a member that is written with one of its bindings. @param place: the binding.
    pub(super) fn annotation_of(&self, place: At) -> Option<At> {
        let data = self.file(place.file)?;
        let Bind::Assignment(node) = bind_of(&data.ast, place.node) else { return None };
        data.ast.child(node, Field::Type).map(|ty| at(place.file, ty))
    }

    /// What a binding makes a name for those who take it from elsewhere. A class above may say what it is. @param place: the identifier or the attribute.
    pub(super) fn symbol_type(&self, place: At) -> Ty {
        if let Some(annotation) = self.annotation_of(place) {
            return self.written(annotation);
        }
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let bind = bind_of(ast, place.node);
        if matches!(bind, Bind::Function(_) | Bind::Class(_)) {
            return self.answer(Ask::Bound(place));
        }
        let class = match ast.kind(place.node) {
            P::Attribute => owner_of(&data, place.node),
            _ => Some(crate::py_types::names::scope_around(ast, place.node, false)).filter(|s| ast.kind(*s) == P::Class),
        };
        let ty = self.widened(&self.answer(Ask::Bound(place)));
        let Some(class) = class.filter(|_| matches!(bind, Bind::Assignment(_) | Bind::With(_) | Bind::Loop(_))) else { return ty };
        let name = if ast.kind(place.node) == P::Attribute { ast.child(place.node, Field::Attribute).map_or("", |a| ast.text(a)) } else { ast.text(place.node) };
        self.declared_above(at(place.file, class), name).unwrap_or(ty)
    }

    /// The type that the classes above one declare for a member. @param class: the class; @param name: the member.
    pub(super) fn declared_above(&self, class: At, name: &str) -> Option<Ty> {
        let order = self.order(class);
        order.iter().find_map(|entry| {
            let Ty::Inst(base, args) = entry else { return None };
            let declared = self.own_places(*base, name).into_iter().find_map(|p| self.annotation_of(p))?;
            let ty = self.written(declared);
            Some(substitute(&ty, &self.env_of(*base, args))).filter(|t| !matches!(t, Ty::Unknown))
        })
    }

    /// What a member is once it is taken from its object or class: methods get their object, and descriptors are asked. @param own: the member.
    pub(super) fn taken(&self, own: &Own) -> Ty {
        let Some(first) = own.places.first() else { return Ty::Unknown };
        let raw = substitute(&self.together(&own.places), &own.env);
        let is_in_body = self.kind(*first) == P::Identifier;
        if !is_in_body {
            return raw;
        }
        if self.is_enum(own.class) && self.is_enum_member(*first) {
            return Ty::Inst(own.class, no_args());
        }
        union(members(&raw).iter().map(|ty| self.bound_to(ty, own)).collect::<Vec<_>>())
    }

    /// What a value of a class's body is once it is taken from an object or the class. @param ty: the value; @param own: the member.
    fn bound_to(&self, ty: &Ty, own: &Own) -> Ty {
        match ty {
            Ty::Fun(fun) if fun.bound.is_none() => {
                let object = match fun.how {
                    How::Method if own.is_object => own.receiver.clone(),
                    How::Class => class_of(&own.receiver),
                    How::Method | How::Static => return ty.clone(),
                };
                Ty::Fun(Rc::new(Fun { bound: Some(object), ..Fun::clone(fun) }))
            }
            Ty::Inst(class, args) => {
                let is_plain = is_lib(class.file) && !matches!(self.name_of(*class).as_deref(), Some("property" | "cached_property" | "partialmethod" | "singledispatchmethod"));
                if is_plain || is_lib(class.file) && !own.is_object {
                    return ty.clone();
                }
                let Hit::Own(get) = self.of_instance(*class, args, "__get__", ty) else { return ty.clone() };
                let object = if own.is_object { own.receiver.clone() } else { Ty::None };
                self.called(&self.taken(&get), &Args::ready([object, class_of(&own.receiver)]))
            }
            ty => ty.clone(),
        }
    }

    /// The fields of an instance of a class made with `NamedTuple`, as a tuple. @param ty: the instance's type.
    pub(super) fn as_named_tuple(&self, ty: &Ty) -> Option<Ty> {
        let Ty::Inst(class, _) = ty else { return None };
        if is_lib(class.file) {
            return None;
        }
        let order = self.order(*class);
        let at_base = order.iter().position(|t| matches!(t, Ty::Inst(c, _) if c.file == super::TYPING && self.name_of(*c).as_deref() == Some("NamedTuple")))?;
        let Ty::Inst(own, _) = order.get(at_base.checked_sub(1)?)? else { return None };
        let data = self.file(own.file)?;
        let ast = &data.ast;
        let lines = ast.children(ast.child(own.node, Field::Body)?).filter_map(|line| ast.children(line).next().filter(|n| ast.kind(*n) == P::Assignment));
        Some(Ty::Tuple(lines.filter_map(|line| ast.child(line, Field::Type)).map(|ty| self.written(at(own.file, ty))).collect()))
    }

    /// Whether a class is an enumeration. @param class: the class.
    pub(super) fn is_enum(&self, class: At) -> bool {
        !is_lib(class.file) && self.order(class).iter().any(|t| matches!(t, Ty::Inst(c, _) if self.lib_name(*c).as_deref() == Some("Enum")))
    }

    /// Whether a name of an enumeration's body is one of its members. @param place: its binding.
    fn is_enum_member(&self, place: At) -> bool {
        let Some(data) = self.file(place.file) else { return false };
        matches!(bind_of(&data.ast, place.node), Bind::Assignment(node) if data.ast.child(node, Field::Type).is_none()) && !data.ast.text(place.node).starts_with('_')
    }

    /// The type of a literal without its value. @param ty: a type.
    pub(super) fn widened(&self, ty: &Ty) -> Ty {
        match ty {
            Ty::Lit(text) => {
                let name = match text.as_bytes() {
                    [b'"', ..] => "str",
                    [b'b', b'"', ..] => "bytes",
                    b"True" | b"False" => "bool",
                    _ => "int",
                };
                self.builtin(name, [])
            }
            Ty::Union(types) => union(types.iter().map(|t| self.widened(t)).collect::<Vec<_>>()),
            ty => ty.clone(),
        }
    }

    /// Whether a class is a protocol, which others match by their members. @param class: the class.
    pub(super) fn is_protocol(&self, class: At) -> bool {
        if class.file == TYPING {
            return !matches!(self.name_of(class).as_deref(), Some("Generic" | "Protocol" | "NamedTuple" | "TypedDict"));
        }
        self.bases(class).into_iter().any(|base| matches!(self.written(base), Ty::Inst(c, _) if c.file == TYPING && self.name_of(c).as_deref() == Some("Protocol")))
    }

    /// The type arguments of a value's class or of one above it. @param ty: the value's type; @param class: the class asked for.
    pub(super) fn as_base(&self, ty: &Ty, class: At) -> Option<Rc<[Ty]>> {
        match ty {
            Ty::Inst(own, args) if *own == class => Some(Rc::clone(args)),
            Ty::Inst(own, args) => {
                let env = self.env_of(*own, args);
                self.order(*own).iter().find_map(|t| match t {
                    Ty::Inst(base, args) if *base == class => Some(args.iter().map(|t| substitute(t, &env)).collect()),
                    _ => None,
                })
            }
            Ty::Lit(_) => self.as_base(&self.widened(ty), class),
            Ty::Tuple(types) => self.as_base(&self.builtin("tuple", [union(types.iter().cloned())]), class),
            Ty::Var(key) => match self.bound_of(*key) {
                limit @ Ty::Inst(..) => self.as_base(&limit, class),
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether some class above a value's could not be read. @param ty: the value's type.
    pub(super) fn is_cut(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Inst(class, _) | Ty::Class(class, _) => self.order(*class).iter().any(|t| !matches!(t, Ty::Inst(..))),
            Ty::Var(_) | Ty::Unknown | Ty::Outside | Ty::Super(..) => true,
            _ => false,
        }
    }

    /// The function of a class or a module with all its forms: those that `@overload` lists, or the one that is written. @param place: the definition.
    pub(super) fn forms_of(&self, place: At) -> Rc<[At]> {
        let Some(data) = self.file(place.file) else { return Rc::from([place]) };
        let ast = &data.ast;
        let Some(name) = ast.child(place.node, Field::Name) else { return Rc::from([place]) };
        let scope = crate::py_types::names::scope_around(ast, place.node, false);
        let forms: Vec<At> = data
            .bindings(scope, ast.text(name))
            .filter_map(|id| if let Bind::Function(node) = bind_of(ast, id) { Some(node) } else { None })
            .filter(|node| is_overload(ast, *node))
            .map(|node| at(place.file, node))
            .collect();
        if forms.is_empty() { Rc::from([place]) } else { forms.into() }
    }
}

/// Whether two entries of an order are the same class. @param a: one; @param b: the other.
fn is_same_class(a: &Ty, b: &Ty) -> bool {
    match (a, b) {
        (Ty::Inst(a, _), Ty::Inst(b, _)) => a == b,
        (a, b) => a == b,
    }
}

/// The class whose method gives a member of its object a value, `self.x = …`. @param data: the file; @param node: the attribute.
pub(super) fn owner_of(data: &PyFile, node: Id) -> Option<Id> {
    let ast = &data.ast;
    let object = ast.child(node, Field::Object).filter(|o| ast.kind(*o) == P::Identifier)?;
    let method = data.scope_of(ast.text(object), object).filter(|s| ast.kind(*s) == P::Function)?;
    let first = parameters(ast, method).next().and_then(|p| parameter_name(ast, p))?;
    if ast.text(first) != ast.text(object) {
        return None;
    }
    class_of_method(ast, method)
}
