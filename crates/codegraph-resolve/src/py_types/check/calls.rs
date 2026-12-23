//! What calls give: functions with their overloads, classes, decorators, and what a function without annotations returns.

use super::flow::leaves;
use super::inference::Fit;
use super::members::Hit;
use super::{at, is_lib, Ask, Checker, TYPING};
use crate::py_types::names::{class_of_method, decorators, last_name, parameter_name, parameters, stars_of, PyFile};
use crate::py_types::ty::{class_of, instance, instance_of, is_partly_unknown, members, no_args, substitute, union, value_of, Env, Fun, How, Ty};
use crate::source_files::At;
use codegraph_extract::pyast::{Ast, P};
use codegraph_extract::tsast::{Field, Id};
use std::rc::Rc;

/// What a call gives a parameter: an expression, or a type.
#[derive(Clone, Debug)]
pub enum Arg {
    Expr(At),
    Ready(Ty),
}

/// The arguments of a call.
#[derive(Clone, Default, Debug)]
pub struct Args {
    pub positional: Vec<Arg>,
    pub named: Vec<(Box<str>, Arg)>,
    /// `*x` or `**x` may add more.
    pub is_open: bool,
}

impl Args {
    /// Arguments whose types are known. @param types: them in order.
    pub fn ready(types: impl IntoIterator<Item = Ty>) -> Args {
        Args { positional: types.into_iter().map(Arg::Ready).collect(), ..Args::default() }
    }
}

/// The nodes of a kind in a function's own body, not in those of functions inside it. @param ast: the tree; @param function: the function; @param kind: the kind.
pub(super) fn own_nodes(ast: &Ast, function: Id, kind: P) -> Vec<Id> {
    let Some(body) = ast.child(function, Field::Body) else { return Vec::new() };
    let (mut id, end) = (body, ast.after(body));
    let mut out = Vec::new();
    while id < end {
        let inner = ast.kind(id);
        if inner == kind {
            out.push(id);
        }
        id = if matches!(inner, P::Function | P::Lambda | P::Class) { ast.after(id) } else { id + 1 };
    }
    out
}

/// What a method is given before its arguments. @param ast: the tree; @param function: its definition.
pub(super) fn how_taken(ast: &Ast, function: Id) -> How {
    if class_of_method(ast, function).is_none() {
        return How::Static;
    }
    let name = ast.child(function, Field::Name).map_or("", |n| ast.text(n));
    let marks = decorators(ast, function);
    // @param mark: a decorator's name.
    let has = |mark: &str| marks.iter().any(|d| ast.kind(*d) != P::Call && last_name(ast, *d) == mark);
    match name {
        _ if has("staticmethod") => How::Static,
        _ if has("classmethod") => How::Class,
        "__new__" => How::Static,
        "__init_subclass__" | "__class_getitem__" => How::Class,
        _ => How::Method,
    }
}

/// Whether a function takes whatever it is given, and says nothing of its types: `def wrapper(*args, **kwargs)`. @param ast: the tree; @param function: the function.
fn hands_all_on(ast: &Ast, function: Id) -> bool {
    let all: Vec<Id> = parameters(ast, function).collect();
    ast.child(function, Field::ReturnType).is_none() && !all.is_empty() && all.iter().all(|p| stars_of(ast, *p) > 0 && ast.child(*p, Field::Type).is_none())
}

/// Whether a function's body is only a place to fill in: `...`, `pass`, a text, or `raise NotImplementedError`. @param ast: the tree; @param function: the function.
fn is_blank(ast: &Ast, function: Id) -> bool {
    let Some(body) = ast.child(function, Field::Body) else { return true };
    ast.children(body).all(|line| match ast.kind(line) {
        P::Pass => true,
        P::ExpressionStatement => ast.children(line).next().is_some_and(|e| matches!(ast.kind(e), P::Ellipsis | P::Str | P::Concatenated)),
        P::Raise => ast.children(line).next().is_some_and(|e| last_name(ast, e) == "NotImplementedError"),
        _ => false,
    })
}

impl Checker<'_> {
    /// The arguments a call is written with. @param call: the call.
    pub(super) fn args_of(&self, call: At) -> Args {
        let mut out = Args::default();
        let Some(data) = self.file(call.file) else { return out };
        let ast = &data.ast;
        let Some(list) = ast.child(call.node, Field::Arguments) else { return out };
        if ast.kind(list) != P::Arguments {
            out.positional.push(Arg::Expr(at(call.file, list)));
            return out;
        }
        for arg in ast.children(list) {
            match ast.kind(arg) {
                P::ListSplat | P::DictSplat | P::ParenSplat => out.is_open = true,
                P::KeywordArgument => {
                    if let (Some(name), Some(value)) = (ast.child(arg, Field::Name), ast.child(arg, Field::Value)) {
                        out.named.push((ast.text(name).into(), Arg::Expr(at(call.file, value))));
                    }
                }
                _ => out.positional.push(Arg::Expr(at(call.file, arg))),
            }
        }
        out
    }

    /// The type of an argument. @param arg: the argument.
    pub(super) fn arg(&self, arg: &Arg) -> Ty {
        match arg {
            Arg::Expr(place) => self.expr(*place),
            Arg::Ready(ty) => ty.clone(),
        }
    }

    /// What a call gives. @param call: the call.
    pub(super) fn type_of_call(&self, call: At) -> Ty {
        let Some(data) = self.file(call.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let Some(callee) = ast.child(call.node, Field::Function) else { return Ty::Unknown };
        let ty = self.expr(at(call.file, callee));
        let args = self.args_of(call);
        self.special(&ty, call, &args).unwrap_or_else(|| self.called(&ty, &args))
    }

    /// What a call of a function gives that no annotation can say. @param callee: what is called; @param call: the call; @param args: its arguments.
    fn special(&self, callee: &Ty, call: At, args: &Args) -> Option<Ty> {
        let place = match callee {
            Ty::Class(class, _) => *class,
            Ty::Fun(fun) if fun.bound.is_none() => *fun.defs.first()?,
            _ => return None,
        };
        let name = self.lib_name(place)?;
        let first = args.positional.first();
        match &*name {
            "super" => Some(self.type_of_super(call, args)),
            "type" if args.positional.len() == 1 => first.map(|arg| class_of(&self.widened(&self.arg(arg)))),
            "type" => Some(self.made_by_type(args)),
            "cast" => match first? {
                Arg::Expr(place) => Some(self.written(*place)),
                Arg::Ready(_) => None,
            },
            "getattr" => {
                let (Ty::Lit(text), object) = (self.arg(args.positional.get(1)?), self.arg(first?)) else { return Some(Ty::Unknown) };
                let ty = self.member(&object, text.trim_matches('"'));
                Some(union(std::iter::once(ty).chain(args.positional.get(2).map(|other| self.arg(other)))))
            }
            _ => None,
        }
    }

    /// The class that `type(name, (Base,), {…})` makes, read as its base; not known with more bases than one. @param args: the arguments.
    fn made_by_type(&self, args: &Args) -> Ty {
        match args.positional.get(1).map(|bases| self.arg(bases)) {
            Some(Ty::Tuple(bases)) => match &bases[..] {
                [base @ Ty::Class(..)] => base.clone(),
                _ => Ty::Unknown,
            },
            _ => Ty::Unknown,
        }
    }

    /// What `super()` is. @param call: the call; @param args: its arguments.
    fn type_of_super(&self, call: At, args: &Args) -> Ty {
        if let [class, object] = &args.positional[..] {
            return match self.arg(class) {
                Ty::Class(class, _) => Ty::Super(class, Rc::new(self.arg(object))),
                other => other,
            };
        }
        let Some(data) = self.file(call.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let method = ast.ancestors(call.node).find_map(|a| (ast.kind(a) == P::Function).then(|| class_of_method(ast, a).map(|class| (a, class))).flatten());
        let Some((method, class)) = method else { return Ty::Unknown };
        let class = at(call.file, class);
        let is_class = how_taken(ast, method) == How::Class || ast.child(method, Field::Name).is_some_and(|n| ast.text(n) == "__new__");
        Ty::Super(class, Rc::new(if is_class { Ty::Meta(Rc::new(Ty::Var(class))) } else { Ty::Var(class) }))
    }

    /// What calling a value gives. What the project hands to a function of another package may come back from it. @param callee: what is called; @param args: the arguments.
    pub(super) fn called(&self, callee: &Ty, args: &Args) -> Ty {
        if !self.spend() {
            return Ty::Unknown;
        }
        match callee {
            Ty::Fun(fun) => self.call_function(fun, args),
            Ty::Class(class, given) => self.constructed(*class, given, args),
            Ty::Calls(given, ty) => {
                let mut found = Env::new();
                for (want, arg) in given.iter().flat_map(|types| types.iter()).zip(&args.positional) {
                    self.infer(want, &self.arg(arg), &mut found);
                }
                substitute(ty, &found)
            }
            Ty::Meta(ty) => Ty::clone(ty),
            Ty::Union(types) => union(types.iter().filter(|t| **t != Ty::None).map(|t| self.called(t, args)).collect::<Vec<_>>()),
            Ty::Inst(..) | Ty::Var(_) => match &self.hits(callee, "__call__")[..] {
                [Hit::Own(own)] => self.called(&self.taken(own), args),
                [Hit::Outside] => Ty::Outside,
                _ => Ty::Unknown,
            },
            Ty::Outside if args.positional.iter().chain(args.named.iter().map(|(_, a)| a)).any(|a| self.is_ours(&self.arg(a))) => Ty::Unknown,
            Ty::Outside => Ty::Outside,
            Ty::Never => Ty::Never,
            _ => Ty::Unknown,
        }
    }

    /// Whether a value may lead back to the project. @param ty: its type.
    fn is_ours(&self, ty: &Ty) -> bool {
        match ty {
            Ty::Inst(class, args) | Ty::Class(class, args) => !is_lib(class.file) || args.iter().any(|t| self.is_ours(t)),
            Ty::Tuple(types) | Ty::Union(types) => types.iter().any(|t| self.is_ours(t)),
            Ty::Outside | Ty::None | Ty::Never | Ty::Unknown | Ty::Lit(_) | Ty::Package(..) => false,
            Ty::Module(file) => !is_lib(*file),
            Ty::Fun(fun) => fun.defs.iter().any(|d| !is_lib(d.file)),
            _ => true,
        }
    }

    /// What a function gives for some arguments: that of the first of its forms that takes them. @param fun: the function; @param args: the arguments.
    fn call_function(&self, fun: &Fun, args: &Args) -> Ty {
        let has_forms = fun.defs.len() > 1;
        let mut out: Vec<Ty> = Vec::new();
        for def in fun.defs.iter() {
            let mut found = Env::new();
            let fit = self.fit_form(fun, *def, args, has_forms, &mut found);
            if fit == Fit::No && has_forms {
                continue;
            }
            out.push(self.result_of(fun, *def, found));
            if fit == Fit::Yes {
                break;
            }
        }
        if out.is_empty() { Ty::Unknown } else { union(out) }
    }

    /// What a form of a function gives. @param fun: the function; @param def: the form; @param found: what the arguments make of its type variables.
    fn result_of(&self, fun: &Fun, def: At, found: Env) -> Ty {
        let ty = self.answer(Ask::Returned(def));
        let mut env: Env = found;
        env.extend(fun.env.iter().filter(|(key, _)| value_of(&env, *key).is_none()).cloned().collect::<Vec<_>>());
        for var in self.variables_in(&ty) {
            if value_of(&env, var).is_none() {
                env.push((var, Ty::Unknown));
            }
        }
        if let (Some(object), Some(class)) = (&fun.bound, self.file(def.file).and_then(|f| class_of_method(&f.ast, def.node))) {
            let class = at(def.file, class);
            if value_of(&env, class).is_none() {
                env.push((class, if fun.how == How::Class { instance_of(object) } else { object.clone() }));
            }
        }
        substitute(&ty, &env)
    }

    /// Whether a form of a function takes some arguments, and what they make of its type variables.
    /// @param fun: the function; @param def: the form; @param args: the arguments; @param is_checked: whether the arguments' types count, and not only their number; @param found: the values of the type variables.
    pub(super) fn fit_form(&self, fun: &Fun, def: At, args: &Args, is_checked: bool, found: &mut Env) -> Fit {
        let Some(data) = self.file(def.file) else { return Fit::Maybe };
        let ast = &data.ast;
        let first = parameters(ast, def.node).next().filter(|p| fun.bound.is_some() && stars_of(ast, *p) == 0);
        if let (Some(object), Some(annotation)) = (&fun.bound, first.and_then(|p| ast.child(p, Field::Type))) {
            self.infer(&self.written(at(def.file, annotation)), object, found);
        }
        let Some(pairs) = given_to(ast, def.node, args, usize::from(first.is_some())) else { return Fit::No };
        let mut fit = if args.is_open { Fit::Maybe } else { Fit::Yes };
        for (parameter, arg) in pairs {
            let Some(annotation) = ast.child(parameter, Field::Type) else { continue };
            let want = substitute(&self.written(at(def.file, annotation)), &fun.env);
            let ty = self.arg(&arg);
            self.infer(&want, &ty, found);
            if is_checked {
                fit = fit.min(self.fits(&want, &ty));
            }
        }
        fit
    }

    /// An instance of a class that is called. @param class: the class; @param given: its type arguments, where they are written; @param args: the arguments.
    fn constructed(&self, class: At, given: &Rc<[Ty]>, args: &Args) -> Ty {
        let vars = self.variables(class);
        if !given.is_empty() || vars.is_empty() {
            return Ty::Inst(class, Rc::clone(given));
        }
        let own = Ty::Inst(class, Rc::clone(&vars));
        for name in ["__init__", "__new__"] {
            let Hit::Own(maker) = self.of_instance(class, &vars, name, &own) else { continue };
            if self.lib_name(maker.class).as_deref() == Some("object") {
                continue;
            }
            for ty in members(&self.taken(&maker)) {
                let Ty::Fun(fun) = ty else { continue };
                let bound = Fun { bound: Some(own.clone()), ..Fun::clone(fun) };
                for def in fun.defs.iter() {
                    let mut found = Env::new();
                    if self.fit_form(&bound, *def, args, fun.defs.len() > 1, &mut found) == Fit::No && fun.defs.len() > 1 {
                        continue;
                    }
                    let types = vars.iter().map(|v| if let Ty::Var(key) = v { value_of(&found, *key).cloned().unwrap_or(Ty::Unknown) } else { Ty::Unknown });
                    return instance(class, types.collect::<Vec<_>>());
                }
            }
        }
        instance(class, vars.iter().map(|_| Ty::Unknown).collect::<Vec<_>>())
    }

    /// What a function's calls give, in terms of its type variables. @param place: the function or the lambda.
    pub(super) fn returned_by(&self, place: At) -> Ty {
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        if ast.kind(place.node) == P::Lambda {
            return ast.child(place.node, Field::Body).map_or(Ty::Unknown, |body| self.expr(at(place.file, body)));
        }
        let is_async = ast.has(place.node, P::WordAsync);
        let yields = own_nodes(ast, place.node, P::Yield);
        // @param ty: what the body gives.
        let later = |ty: Ty| self.lib_instance(TYPING, "Coroutine", [Ty::Unknown, Ty::Unknown, ty]);
        if let Some(annotation) = ast.child(place.node, Field::ReturnType) {
            let ty = self.written(at(place.file, annotation));
            return if is_async && yields.is_empty() { later(ty) } else { ty };
        }
        if is_lib(place.file) || is_blank(ast, place.node) {
            return Ty::Unknown;
        }
        let value = self.returns_of(&data, place);
        if yields.is_empty() {
            return if is_async { later(value) } else { value };
        }
        let given = union(yields.iter().map(|y| self.yielded(place.file, ast, *y)).collect::<Vec<_>>());
        if is_async { self.lib_instance(TYPING, "AsyncGenerator", [given, Ty::Unknown]) } else { self.lib_instance(TYPING, "Generator", [given, Ty::Unknown, value]) }
    }

    /// What the `return`s of a function give together. @param data: its file; @param place: the function.
    fn returns_of(&self, data: &PyFile, place: At) -> Ty {
        let ast = &data.ast;
        let mut ways: Vec<Ty> = Vec::new();
        for node in own_nodes(ast, place.node, P::Return) {
            ways.push(ast.children(node).next().map_or(Ty::None, |value| self.widened(&self.expr(at(place.file, value)))));
        }
        let runs_out = ast.child(place.node, Field::Body).is_some_and(|body| !leaves(ast, body));
        if runs_out {
            ways.push(Ty::None);
        }
        union(ways)
    }

    /// What a `yield` hands out. @param file: the file; @param ast: its tree; @param node: the expression.
    fn yielded(&self, file: u32, ast: &Ast, node: Id) -> Ty {
        let Some(value) = ast.children(node).find(|c| ast.kind(*c) != P::WordFrom) else { return Ty::None };
        let ty = self.expr(at(file, value));
        if ast.has(node, P::WordFrom) { self.iterated(&ty, false) } else { self.widened(&ty) }
    }

    /// A function or a class with its decorators around it. What a property gives may name the variables of its class, which only the object knows. @param place: the definition.
    pub(super) fn decorated(&self, place: At) -> Ty {
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        if ast.kind(place.node) == P::Class {
            return Ty::Class(place, no_args());
        }
        let mut ty = Ty::Fun(Rc::new(Fun { defs: self.forms_of(place), env: Rc::from([]), how: how_taken(ast, place.node), bound: None }));
        for mark in decorators(ast, place.node) {
            if matches!(last_name(ast, mark), "staticmethod" | "classmethod" | "overload" | "override" | "final" | "abstractmethod") {
                continue;
            }
            let mark = self.expr(at(place.file, mark));
            if let (Ty::Class(class, _), Ty::Fun(_)) = (&mark, &ty) {
                if matches!(self.lib_name(*class).as_deref(), Some("property" | "cached_property")) {
                    ty = instance(*class, [self.answer(Ask::Returned(place))]);
                    continue;
                }
            }
            let args = Args::ready([ty.clone()]);
            ty = self.wrapped(&mark, ty, &args);
        }
        ty
    }

    /// What a decorator makes of a function; the function itself where the decorator only adds to it, or says nothing about what it gives. @param mark: the decorator; @param ty: the function; @param args: what the decorator is called with.
    pub(super) fn wrapped(&self, mark: &Ty, ty: Ty, args: &Args) -> Ty {
        if let (Ty::Class(class, _), Ty::Fun(fun)) = (mark, &ty) {
            let how = match self.lib_name(*class).as_deref() {
                Some("classmethod") => Some(How::Class),
                Some("staticmethod") => Some(How::Static),
                _ => None,
            };
            if let Some(how) = how {
                return Ty::Fun(Rc::new(Fun { how, ..Fun::clone(fun) }));
            }
        }
        // @param given: what the function that takes the other's place gives.
        let is_not_told = |given: &Ty| is_partly_unknown(given) && !matches!(given, Ty::Inst(..)) || matches!(given, Ty::Outside);
        let around = self.called(mark, args);
        let is_same = members(&around).iter().any(|one| match one {
            Ty::Unknown | Ty::Outside | Ty::Never | Ty::None => true,
            Ty::Calls(_, given) => is_not_told(given),
            Ty::Fun(fun) => fun.defs.iter().any(|d| self.file(d.file).is_some_and(|f| hands_all_on(&f.ast, d.node)) || is_not_told(&self.answer(Ask::Returned(*d)))),
            Ty::Inst(class, _) if !is_lib(class.file) => self.hits(one, "__get__").iter().any(|hit| match hit {
                Hit::Own(own) => matches!(self.called(&self.taken(own), &Args::ready([Ty::Unknown, Ty::Unknown])), Ty::Unknown | Ty::Outside | Ty::Never),
                _ => false,
            }),
            _ => false,
        });
        if is_same { ty } else { around }
    }
}

/// Which argument each parameter of a function gets; none when it does not take them. @param ast: the tree; @param function: the function; @param args: the arguments; @param skipped: how many parameters are given already.
pub(super) fn given_to(ast: &Ast, function: Id, args: &Args, skipped: usize) -> Option<Vec<(Id, Arg)>> {
    let mut out: Vec<(Id, Arg)> = Vec::new();
    let mut positional = args.positional.iter();
    let mut named: Vec<&(Box<str>, Arg)> = args.named.iter().collect();
    let mut is_named_only = false;
    for parameter in parameters(ast, function).skip(skipped) {
        match (ast.kind(parameter), stars_of(ast, parameter)) {
            (P::PositionalSeparator, _) => {}
            (P::KeywordSeparator, _) => is_named_only = true,
            (_, 1) => {
                out.extend(positional.by_ref().map(|arg| (parameter, arg.clone())));
                is_named_only = true;
            }
            (_, 2) => out.extend(named.drain(..).map(|(_, arg)| (parameter, arg.clone()))),
            (kind, _) => {
                let next = if is_named_only { None } else { positional.next() };
                let name = parameter_name(ast, parameter).map_or("", |n| ast.text(n));
                let by_name = named.iter().position(|(n, _)| **n == *name);
                match (next, by_name) {
                    (Some(arg), _) => out.push((parameter, arg.clone())),
                    (None, Some(i)) => out.push((parameter, named.remove(i).1.clone())),
                    (None, None) if args.is_open || matches!(kind, P::DefaultParameter | P::TypedDefaultParameter) => {}
                    (None, None) => return None,
                }
            }
        }
    }
    (args.is_open || positional.next().is_none() && named.is_empty()).then_some(out)
}
