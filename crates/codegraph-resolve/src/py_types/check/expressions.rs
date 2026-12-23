//! What an expression is, and what a statement gives the names it binds.

use super::calls::Args;
use super::flow::{function_around, outermost_function};
use super::lookup::{Look, Symbol, Use};
use super::members::Hit;
use super::written::{bare_type, bracketed, constant};
use super::{at, is_lib, Ask, Checker, BUILTINS, TYPING};
use crate::py_types::names::{bind_of, is_comprehension, Bind, PyFile};
use crate::py_types::ty::{class_of, instance, instance_of, is_partly_unknown, members, union, Fun, How, Ty};
use crate::source_files::At;
use codegraph_extract::pyast::{contains, Ast, P};
use codegraph_extract::tsast::{Field, Id};
use std::rc::Rc;

/// The method that stands behind an operator. @param operator: the operator.
fn method_of(operator: &str) -> Option<(&'static str, &'static str)> {
    Some(match operator.trim_end_matches('=') {
        "+" => ("__add__", "__radd__"),
        "-" => ("__sub__", "__rsub__"),
        "*" => ("__mul__", "__rmul__"),
        "/" => ("__truediv__", "__rtruediv__"),
        "//" => ("__floordiv__", "__rfloordiv__"),
        "%" => ("__mod__", "__rmod__"),
        "**" => ("__pow__", "__rpow__"),
        "@" => ("__matmul__", "__rmatmul__"),
        "|" => ("__or__", "__ror__"),
        "&" => ("__and__", "__rand__"),
        "^" => ("__xor__", "__rxor__"),
        "<<" => ("__lshift__", "__rlshift__"),
        ">>" => ("__rshift__", "__rrshift__"),
        _ => return None,
    })
}

/// The operator between the two sides of an expression, as written. @param ast: the tree; @param node: the expression.
fn operator_of(ast: &Ast, node: Id) -> &str {
    let (Some(left), Some(right)) = (ast.child(node, Field::Left), ast.child(node, Field::Right)) else { return "" };
    let (from, to) = (ast.range(left).1, ast.range(right).0);
    ast.source.get(from..to).unwrap_or("").trim_matches(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '\\'))
}

impl Checker<'_> {
    /// See `expr`. @param place: the expression.
    pub(super) fn type_of_expr(&self, place: At) -> Ty {
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        // @param node: a node of the same file.
        let sub = |node: Id| self.expr(at(place.file, node));
        // @param field: a field of the expression.
        let part = |field: Field| ast.child(place.node, field).map_or(Ty::Unknown, sub);
        match ast.kind(place.node) {
            P::Identifier => self.type_of_name(place, &data),
            P::Attribute => self.type_of_attribute(place, &data),
            P::Call => self.type_of_call(place),
            P::Paren | P::Type => ast.children(place.node).next().map_or(Ty::Unknown, sub),
            P::Str if ast.has(place.node, P::Interpolation) => self.builtin("str", []),
            P::Str => Ty::Lit(constant(ast.text(place.node))),
            P::Concatenated => self.builtin(if ast.text(place.node).starts_with(['b', 'B']) { "bytes" } else { "str" }, []),
            P::Integer | P::True | P::False => Ty::Lit(ast.text(place.node).into()),
            P::Float => self.builtin("float", []),
            P::NoneValue => Ty::None,
            P::Not | P::Comparison => self.builtin("bool", []),
            P::Tuple | P::ExpressionList => self.tuple_of(place, ast),
            P::List | P::Set => {
                let name = if ast.kind(place.node) == P::List { "list" } else { "set" };
                self.builtin(name, [self.elements(place, ast)])
            }
            P::Dictionary => self.dictionary(place, ast),
            P::ListComprehension | P::SetComprehension => {
                let name = if ast.kind(place.node) == P::ListComprehension { "list" } else { "set" };
                self.builtin(name, [self.widened(&part(Field::Body))])
            }
            P::Generator => self.lib_instance(TYPING, "Generator", [self.widened(&part(Field::Body)), Ty::None, Ty::None]),
            P::DictComprehension => match ast.child(place.node, Field::Body) {
                Some(pair) => self.builtin("dict", [Field::Key, Field::Value].map(|field| ast.child(pair, field).map_or(Ty::Unknown, |n| self.widened(&sub(n))))),
                None => Ty::Unknown,
            },
            P::Lambda => Ty::Fun(Rc::new(Fun { defs: Rc::from([place]), env: Rc::from([]), how: How::Static, bound: None })),
            P::Boolean => {
                let left = part(Field::Left);
                let is_and = ast.has(place.node, P::WordAnd);
                union([self.by_truth(&left, !is_and), part(Field::Right)])
            }
            P::Conditional => match ast.children(place.node).collect::<Vec<_>>()[..] {
                [yes, _, no] => union([sub(yes), sub(no)]),
                _ => Ty::Unknown,
            },
            P::Binary => self.combined(&part(Field::Left), operator_of(ast, place.node), &part(Field::Right)),
            P::Unary => {
                let ty = part(Field::Argument);
                match (&ty, ast.text(place.node).as_bytes().first()) {
                    (Ty::Lit(_), Some(b'-')) if ast.child(place.node, Field::Argument).is_some_and(|a| ast.kind(a) == P::Integer) => Ty::Lit(ast.text(place.node).into()),
                    (Ty::Inst(..), Some(sign)) => {
                        let name = match sign {
                            b'-' => "__neg__",
                            b'+' => "__pos__",
                            _ => "__invert__",
                        };
                        self.called(&self.member(&ty, name), &Args::default())
                    }
                    _ => self.widened(&ty),
                }
            }
            P::Subscript => self.item(place, &data),
            P::Slice => self.builtin("slice", []),
            P::Await => ast.children(place.node).next().map_or(Ty::Unknown, |inner| self.awaited(&sub(inner))),
            P::Walrus | P::KeywordArgument => part(Field::Value),
            P::Assignment => part(Field::Right),
            _ => Ty::Unknown,
        }
    }

    /// What a name is where it is used. What the function that uses it does with a name from around it comes first. @param place: the identifier; @param data: its file.
    fn type_of_name(&self, place: At, data: &PyFile) -> Ty {
        let ast = &data.ast;
        let name = ast.text(place.node);
        let Some(scope) = self.scope_named(data, place.node) else {
            if name == "__class__" {
                return self.class_around(place).map_or(Ty::Unknown, |class| class_of(&Ty::Var(class)));
            }
            return self.type_of_look(&self.unbound(place.file, name, 0));
        };
        let inner = outermost_function(ast, place.node, scope);
        if let Some(function) = inner.and_then(|_| function_around(ast, place.node)).filter(|f| ast.kind(*f) == P::Function) {
            if let Some(key) = self.key(place.file, data, (function, scope), name) {
                let ty = self.state_at(key, place.node);
                if ty != Ty::Never {
                    return ty;
                }
            }
        }
        self.value_of(place.file, data, (scope, name), place.node, inner)
    }

    /// What a name holds where it is read, as the code of its own scope leaves it. A function reads a variable of the code around it when it runs, not where it stands. @param file: the file; @param data: its tree; @param named: the scope that binds the name, and the name; @param reader: where it is read; @param inner: the function in that scope that the reader runs in.
    pub(super) fn value_of(&self, file: u32, data: &PyFile, named: (Id, &str), reader: Id, inner: Option<Id>) -> Ty {
        let ast = &data.ast;
        let (scope, name) = named;
        let from = match inner {
            None => Some(reader),
            Some(function) => {
                let is_settled = super::flow::is_function_scope(ast, scope) && data.bindings(scope, name).all(|id| id < function && !is_in_loop(ast, id, scope));
                is_settled.then_some(function)
            }
        };
        if let Some(from) = from {
            if let Some(key) = self.key(file, data, (scope, scope), name) {
                let ty = self.state_at(key, from);
                if ty != Ty::Never {
                    return ty;
                }
            }
        }
        self.type_of_look(&self.follow(&Symbol { file, scope, name: name.into() }, Use::Later(reader), 0))
    }

    /// What a member is where it is used: what the code before it gave it, or what its object has. @param place: the attribute; @param data: its file.
    fn type_of_attribute(&self, place: At, data: &PyFile) -> Ty {
        let ast = &data.ast;
        let (Some(object), Some(name)) = (ast.child(place.node, Field::Object), ast.child(place.node, Field::Attribute)) else { return Ty::Unknown };
        if let Some(key) = self.key_of(place) {
            let ty = self.state_at(key, place.node);
            if !matches!(ty, Ty::Never | Ty::Unknown) {
                return ty;
            }
        }
        self.member(&self.expr(at(place.file, object)), ast.text(name))
    }

    /// The type of a tuple written out. @param place: the tuple; @param ast: the tree.
    fn tuple_of(&self, place: At, ast: &Ast) -> Ty {
        if ast.has(place.node, P::ListSplat) {
            return self.builtin("tuple", [self.elements(place, ast)]);
        }
        Ty::Tuple(ast.children(place.node).map(|c| self.expr(at(place.file, c))).map(crate::py_types::ty::shallow).collect())
    }

    /// What the elements of a list, a set or a tuple are together. @param place: the display; @param ast: the tree.
    fn elements(&self, place: At, ast: &Ast) -> Ty {
        let all = ast.children(place.node).take(64).map(|c| match ast.kind(c) {
            P::ListSplat | P::ParenSplat => ast.children(c).next().map_or(Ty::Unknown, |inner| self.iterated(&self.expr(at(place.file, inner)), false)),
            _ => self.widened(&self.expr(at(place.file, c))),
        });
        match union(all.collect::<Vec<_>>()) {
            Ty::Never => Ty::Unknown,
            ty => ty,
        }
    }

    /// The type of a dictionary written out. @param place: the display; @param ast: the tree.
    fn dictionary(&self, place: At, ast: &Ast) -> Ty {
        let (mut keys, mut values) = (Vec::new(), Vec::new());
        for part in ast.children(place.node).take(64) {
            if ast.kind(part) == P::Pair {
                // @param field: a side of the pair.
                let side = |field: Field| ast.child(part, field).map_or(Ty::Unknown, |n| self.widened(&self.expr(at(place.file, n))));
                keys.push(side(Field::Key));
                values.push(side(Field::Value));
            } else {
                keys.push(Ty::Unknown);
                values.push(Ty::Unknown);
            }
        }
        // @param types: the types of one side.
        let all = |types: Vec<Ty>| if types.is_empty() { Ty::Unknown } else { union(types) };
        self.builtin("dict", [all(keys), all(values)])
    }

    /// What an operator gives. @param left: its left side; @param operator: the operator; @param right: its right side.
    fn combined(&self, left: &Ty, operator: &str, right: &Ty) -> Ty {
        let Some((name, turned)) = method_of(operator) else { return Ty::Unknown };
        if matches!(left, Ty::Class(..)) && operator == "|" {
            return Ty::Unknown;
        }
        let (left, right) = (self.widened(left), self.widened(right));
        union(members(&left).iter().map(|one| {
            let own = match &self.hits(one, name)[..] {
                [Hit::Own(own)] => Some(self.called(&self.taken(own), &Args::ready([right.clone()]))),
                _ => None,
            };
            let is_plain = matches!(one, Ty::Inst(class, _) if is_lib(class.file));
            let is_plain_right = matches!(&right, Ty::Inst(class, _) if is_lib(class.file));
            match own {
                Some(ty) if !is_plain || is_plain_right => ty,
                own => match &self.hits(&right, turned)[..] {
                    [Hit::Own(other)] => self.called(&self.taken(other), &Args::ready([one.clone()])),
                    _ => own.unwrap_or(if is_plain && is_plain_right || matches!(one, Ty::Outside) { Ty::Outside } else { Ty::Unknown }),
                },
            }
        }).collect::<Vec<_>>())
    }

    /// What `x[…]` is. @param place: the expression; @param data: its file.
    fn item(&self, place: At, data: &PyFile) -> Ty {
        let ast = &data.ast;
        let Some(object) = ast.child(place.node, Field::Value) else { return Ty::Unknown };
        if let Some(ty) = self.key_of(place).map(|key| self.state_at(key, place.node)).filter(|t| !matches!(t, Ty::Never | Ty::Unknown)) {
            return ty;
        }
        let parts = bracketed(ast, place.node);
        let Some(first) = parts.first().copied() else { return Ty::Unknown };
        let is_slice = ast.kind(first) == P::Slice;
        union(members(&self.expr(at(place.file, object))).iter().map(|ty| match self.as_named_tuple(ty).as_ref().unwrap_or(ty) {
            Ty::Class(class, _) if !is_lib(class.file) || !self.variables(*class).is_empty() => {
                if let Hit::Own(own) = self.of_instance_of_meta(*class) {
                    return self.called(&self.taken(&own), &Args::ready([self.expr(at(place.file, first))]));
                }
                if let Some(member) = self.enum_member(ty) {
                    return member;
                }
                class_of(&instance(*class, parts.iter().map(|p| self.written(at(place.file, *p))).collect::<Vec<_>>()))
            }
            Ty::Meta(_) => self.enum_member(ty).unwrap_or(Ty::Unknown),
            Ty::Tuple(types) if !is_slice => match self.expr(at(place.file, first)) {
                Ty::Lit(text) => {
                    let index = text.parse::<i64>().ok().and_then(|i| usize::try_from(if i < 0 { i + types.len() as i64 } else { i }).ok());
                    index.and_then(|i| types.get(i)).cloned().unwrap_or(Ty::Unknown)
                }
                _ => union(types.iter().cloned()),
            },
            Ty::Tuple(types) => self.builtin("tuple", [union(types.iter().cloned())]),
            Ty::Inst(class, _) if is_slice && matches!(self.lib_name(*class).as_deref(), Some("list" | "tuple" | "str" | "bytes" | "Sequence" | "MutableSequence")) => ty.clone(),
            Ty::Lit(_) => self.widened(ty),
            Ty::None => Ty::Never,
            Ty::Outside | Ty::Unknown => ty.clone(),
            ty => {
                if let (Ty::Inst(class, _), Some(name)) = (ty, self.key_text(place.file, ast, first)) {
                    if let Some(value) = self.value_of_key(*class, &name) {
                        return value;
                    }
                }
                self.called(&self.member(ty, "__getitem__"), &Args::ready([self.expr(at(place.file, first))]))
            }
        }).collect::<Vec<_>>())
    }

    /// The type of the members of an enumeration, for its class or a `cls` in it. @param class: a type.
    fn enum_member(&self, class: &Ty) -> Option<Ty> {
        let (Ty::Class(..) | Ty::Meta(_)) = class else { return None };
        let member = instance_of(class);
        let limit = if let Ty::Var(var) = member { self.bound_of(var) } else { member.clone() };
        matches!(limit, Ty::Inst(class, _) if self.is_enum(class)).then_some(member)
    }

    /// The `__getitem__` or `__class_getitem__` that a class gives itself. @param class: the class.
    fn of_instance_of_meta(&self, class: At) -> Hit {
        match self.metaclass(&self.order(class)) {
            Some(Ty::Inst(meta, args)) if !is_lib(meta.file) => self.of_instance(meta, &args, "__getitem__", &Ty::Inst(meta, Rc::clone(&args))),
            _ => Hit::Missing,
        }
    }

    /// The text of a key that is a string. @param file: the file; @param ast: its tree; @param node: the key.
    fn key_text(&self, file: u32, ast: &Ast, node: Id) -> Option<Box<str>> {
        if ast.kind(node) != P::Str {
            return None;
        }
        match self.expr(at(file, node)) {
            Ty::Lit(text) => Some(text.trim_matches('"').into()),
            _ => None,
        }
    }

    /// The type a `TypedDict` declares for a key. @param class: the class; @param key: the key.
    fn value_of_key(&self, class: At, key: &str) -> Option<Ty> {
        let order = self.order(class);
        let is_typed = order.iter().any(|t| matches!(t, Ty::Inst(c, _) if c.file == TYPING && self.name_of(*c).as_deref() == Some("TypedDict")));
        if !is_typed {
            return None;
        }
        self.declared_above(class, key)
    }

    /// What `await` gives. @param ty: what is awaited.
    pub(super) fn awaited(&self, ty: &Ty) -> Ty {
        union(members(ty).iter().map(|ty| {
            if let Ty::Outside | Ty::Unknown | Ty::Never = ty {
                return ty.clone();
            }
            // @param name: a class of `typing`; @param i: which of its arguments.
            let of = |name: &str, i: usize| self.lib(TYPING, name).and_then(|class| self.as_base(ty, class)).and_then(|args| args.get(i).cloned());
            if let Some(result) = of("Coroutine", 2).or_else(|| of("Awaitable", 0)) {
                return result;
            }
            let steps = self.called(&self.member(ty, "__await__"), &Args::default());
            let class = self.lib(TYPING, "Generator");
            class.and_then(|class| self.as_base(&steps, class)).and_then(|args| args.get(2).cloned()).unwrap_or(Ty::Unknown)
        }).collect::<Vec<_>>())
    }

    /// What a loop over a value gives. @param ty: the value's type; @param is_async: whether it is an `async for`.
    pub(super) fn iterated(&self, ty: &Ty, is_async: bool) -> Ty {
        let (class, start, step) = if is_async { ("AsyncIterable", "__aiter__", "__anext__") } else { ("Iterable", "__iter__", "__next__") };
        union(members(ty).iter().map(|ty| match ty {
            Ty::Outside | Ty::Unknown | Ty::Never => ty.clone(),
            Ty::None => Ty::Never,
            Ty::Tuple(types) => union(types.iter().cloned()),
            ty => {
                if let Some(member) = self.enum_member(ty) {
                    return member;
                }
                if let Some(args) = self.lib(TYPING, class).and_then(|class| self.as_base(ty, class)) {
                    return args.first().cloned().unwrap_or(Ty::Unknown);
                }
                let steps = self.called(&self.member(ty, start), &Args::default());
                if let Some(args) = self.lib(TYPING, class).and_then(|class| self.as_base(&steps, class)) {
                    return args.first().cloned().unwrap_or(Ty::Unknown);
                }
                if let Some(Ty::Tuple(types)) = self.as_named_tuple(ty) {
                    return union(types.iter().cloned());
                }
                if let (false, [Hit::Missing | Hit::Outside | Hit::Unknown], [Hit::Own(own)]) = (is_async, &self.hits(ty, start)[..], &self.hits(ty, "__getitem__")[..]) {
                    return self.called(&self.taken(own), &Args::ready([self.builtin("int", [])]));
                }
                let one = self.called(&self.member(&steps, step), &Args::default());
                if is_async { self.awaited(&one) } else { one }
            }
        }).collect::<Vec<_>>())
    }

    /// What `with … as x` gives. A class of the project that has no such method is not known whole. @param ty: the context manager; @param is_async: whether it is an `async with`.
    fn entered(&self, ty: &Ty, is_async: bool) -> Ty {
        let enter = self.member(ty, if is_async { "__aenter__" } else { "__enter__" });
        match self.called(&enter, &Args::default()) {
            Ty::Outside if matches!(ty, Ty::Inst(class, _) if !is_lib(class.file)) && !self.is_cut(ty) => Ty::Unknown,
            given if is_async => self.awaited(&given),
            given => given,
        }
    }

    /// The part of a value that one of the names it is taken apart into gets: `a, (b, *c) = value`. @param ast: the tree; @param target: what the value is given to; @param id: the name; @param ty: the value's type.
    fn taken_apart(&self, ast: &Ast, target: Id, id: Id, ty: &Ty) -> Ty {
        if target == id {
            return ty.clone();
        }
        let kind = ast.kind(target);
        if matches!(kind, P::Paren | P::AsTarget) {
            return ast.children(target).next().map_or(Ty::Unknown, |inner| self.taken_apart(ast, inner, id, ty));
        }
        if !matches!(kind, P::PatternList | P::TuplePattern | P::ListPattern | P::Tuple | P::List | P::ExpressionList) {
            return Ty::Unknown;
        }
        let parts: Vec<Id> = ast.children(target).collect();
        let Some(i) = parts.iter().position(|p| contains(ast, *p, id)) else { return Ty::Unknown };
        let star = parts.iter().position(|p| matches!(ast.kind(*p), P::ListSplatPattern | P::ListSplat));
        let one = union(members(ty).iter().map(|ty| match (self.as_named_tuple(ty).as_ref().unwrap_or(ty), star) {
            (Ty::Tuple(types), None) if types.len() == parts.len() => types[i].clone(),
            (Ty::Tuple(types), Some(star)) if i < star => types.get(i).cloned().unwrap_or(Ty::Unknown),
            (Ty::Tuple(types), Some(star)) if i > star => (types.len() + i).checked_sub(parts.len()).and_then(|i| types.get(i)).cloned().unwrap_or(Ty::Unknown),
            (ty, _) => self.iterated(ty, false),
        }).collect::<Vec<_>>());
        if star == Some(i) {
            return ast.children(parts[i]).next().map_or(Ty::Unknown, |inner| self.taken_apart(ast, inner, id, &self.builtin("list", [one])));
        }
        self.taken_apart(ast, parts[i], id, &one)
    }

    /// What a binding gives the name it binds. @param place: the identifier or the attribute.
    pub(super) fn bound_type(&self, place: At) -> Ty {
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        // @param node: a node of the same file.
        let here = |node: Id| at(place.file, node);
        // @param node: the statement; @param ty: what it hands out.
        let part = |node: Id, ty: &Ty| ast.child(node, Field::Left).map_or(Ty::Unknown, |left| self.taken_apart(ast, left, place.node, ty));
        match bind_of(ast, place.node) {
            Bind::Assignment(node) => {
                let value = ast.child(node, Field::Right).map(|right| self.decorated_anew(place, right).unwrap_or_else(|| part(node, &self.expr(here(right)))));
                self.as_declared(place, &data, value)
            }
            Bind::Augmented(node) => {
                let (Some(left), Some(right)) = (ast.child(node, Field::Left), ast.child(node, Field::Right)) else { return Ty::Unknown };
                let before = self.expr(here(left));
                match self.combined(&before, operator_of(ast, node), &self.expr(here(right))) {
                    Ty::Unknown | Ty::Outside => before,
                    ty => ty,
                }
            }
            Bind::Walrus(node) => ast.child(node, Field::Value).map_or(Ty::Unknown, |value| self.expr(here(value))),
            Bind::Loop(node) => {
                let is_async = ast.has(node, P::WordAsync);
                ast.child(node, Field::Right).map_or(Ty::Unknown, |right| part(node, &self.iterated(&self.expr(here(right)), is_async)))
            }
            Bind::With(item) => {
                let is_async = ast.ancestors(item).find(|a| ast.kind(*a) == P::With).is_some_and(|with| ast.has(with, P::WordAsync));
                let Some(pattern) = ast.child_of(item, P::AsPattern) else { return Ty::Unknown };
                let (Some(value), Some(target)) = (ast.children(pattern).next(), ast.child_of(pattern, P::AsTarget)) else { return Ty::Unknown };
                self.taken_apart(ast, target, place.node, &self.entered(&self.expr(here(value)), is_async))
            }
            Bind::Except(clause) => {
                let caught = ast.child_of(clause, P::AsPattern).and_then(|p| ast.children(p).next());
                caught.map_or(Ty::Unknown, |caught| match self.expr(here(caught)) {
                    Ty::Tuple(types) => union(types.iter().map(instance_of)),
                    ty => instance_of(&ty),
                })
            }
            Bind::Import(_) | Bind::From(_) => self.type_of_look(&self.imported_by(place.file, &data, place.node)),
            Bind::Function(node) | Bind::Class(node) => self.answer(Ask::Decorated(here(node))),
            Bind::Parameter(node) => self.answer(Ask::Parameter(here(node))),
            Bind::Case(clause) => ast.child_of(clause, P::CasePattern).map_or(Ty::Unknown, |pattern| self.captured(place, &data, pattern)),
            Bind::Deleted => Ty::Never,
            Bind::Alias(_) | Bind::TypeParameter(_) | Bind::Other => Ty::Unknown,
        }
    }

    /// What `handler = wrap(handler)` gives the name: the function or the class as a decorator leaves it. None for any other assignment. @param place: the name that is bound; @param right: the value.
    fn decorated_anew(&self, place: At, right: Id) -> Option<Ty> {
        let data = self.file(place.file)?;
        let ast = &data.ast;
        let first = ast.child(right, Field::Arguments).filter(|_| ast.kind(right) == P::Call).and_then(|list| ast.children(list).next())?;
        if ast.kind(place.node) != P::Identifier || ast.kind(first) != P::Identifier || ast.text(first) != ast.text(place.node) {
            return None;
        }
        let ty = self.expr(at(place.file, first));
        let mark = ast.child(right, Field::Function).filter(|_| matches!(ty, Ty::Fun(_) | Ty::Class(..)))?;
        let mark = self.expr(at(place.file, mark));
        Some(self.wrapped(&mark, ty, &self.args_of(at(place.file, right))))
    }

    /// What a variable holds after an assignment: the value, or what the variable is declared to be where that says more. @param place: what is bound; @param data: its file; @param value: the value's type, if one is given.
    fn as_declared(&self, place: At, data: &PyFile, value: Option<Ty>) -> Ty {
        let declared = self.declaration_near(place, data);
        match (declared, value) {
            (None, value) => value.unwrap_or(Ty::Unknown),
            (Some(declared), None) => self.written(declared),
            (Some(declared), Some(value)) => {
                let declared = self.written(declared);
                if declared == Ty::Unknown {
                    return value;
                }
                if members(&value).contains(&Ty::Outside) || is_partly_unknown(&value) || self.fits(&declared, &value) == super::inference::Fit::No {
                    return declared;
                }
                value
            }
        }
    }

    /// The annotation that declares what an assignment gives a value: its own, or one of another binding of the same name. @param place: what is bound; @param data: its file.
    fn declaration_near(&self, place: At, data: &PyFile) -> Option<At> {
        if let Some(own) = self.annotation_of(place) {
            return Some(own);
        }
        let ast = &data.ast;
        if ast.kind(place.node) == P::Attribute {
            let class = super::members::owner_of(data, place.node)?;
            let name = ast.child(place.node, Field::Attribute)?;
            return self.own_places(at(place.file, class), ast.text(name)).into_iter().find_map(|p| self.annotation_of(p));
        }
        let scope = data.scope_binding(place.node)?;
        data.bindings(scope, ast.text(place.node)).find_map(|id| self.annotation_of(at(place.file, id)))
    }

    /// Where the name leads that an import binds. @param file: the file; @param data: its tree; @param node: the identifier.
    fn imported_by(&self, file: u32, data: &PyFile, node: Id) -> Look {
        match bind_of(&data.ast, node) {
            Bind::Import(name) => self.imported(file, data, name),
            Bind::From(name) => self.taken_from(file, data, name, 0),
            _ => Look::Unknown,
        }
    }

    /// An expression's node without parentheses. @param ast: the tree; @param node: the expression.
    pub(super) fn bare(ast: &Ast, node: Id) -> Id {
        bare_type(ast, node)
    }

    /// The part of a type that is true, or that is false. @param ty: the type; @param truth: which.
    pub(super) fn by_truth(&self, ty: &Ty, truth: bool) -> Ty {
        union(members(ty).iter().filter(|ty| {
            let can_be = match ty {
                Ty::None => (false, true),
                Ty::Lit(text) => match &**text {
                    "False" | "0" | "\"\"" | "b\"\"" => (false, true),
                    _ => (true, false),
                },
                Ty::Tuple(types) => (!types.is_empty(), types.is_empty()),
                Ty::Fun(_) | Ty::Class(..) | Ty::Module(_) | Ty::Package(..) | Ty::Calls(..) | Ty::Meta(_) => (true, false),
                Ty::Inst(class, _) if !is_lib(class.file) && !self.is_cut(ty) => {
                    let has = ["__bool__", "__len__"].iter().any(|name| self.hits(ty, name).iter().any(|hit| matches!(hit, Hit::Own(own) if own.class.file != BUILTINS || !is_lib(own.class.file))));
                    (true, has)
                }
                _ => (true, true),
            };
            if truth { can_be.0 } else { can_be.1 }
        }).cloned().collect::<Vec<_>>())
    }
}

/// Whether a node is run again and again before its scope ends. @param ast: the tree; @param id: the node; @param scope: the scope.
fn is_in_loop(ast: &Ast, id: Id, scope: Id) -> bool {
    ast.ancestors(id).take_while(|a| *a != scope).any(|a| matches!(ast.kind(a), P::For | P::While) || is_comprehension(ast.kind(a)))
}
