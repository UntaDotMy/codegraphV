//! What a parameter is: its annotation, the object of a method, what a class above declares, a fixture of pytest, or its default.

use super::calls::{given_to, how_taken, Arg, Args};
use super::members::Hit;
use super::{at, Ask, Checker, TYPING};
use crate::py_types::names::{class_of_method, decorators, last_name, parameter_name, parameters, stars_of, Bind, PyFile};
use crate::py_types::ty::{is_open, substitute, union, Env, Fun, How, Ty};
use crate::source_files::At;
use codegraph_extract::pyast::{Ast, P};
use codegraph_extract::tsast::{Field, Id};
use std::rc::Rc;

/// The fixtures that pytest brings.
const OWN_FIXTURES: [&str; 19] = [
    "cache", "capfd", "capfdbinary", "caplog", "capsys", "capsysbinary", "doctest_namespace", "monkeypatch", "pytestconfig", "pytester", "record_property", "record_testsuite_property", "record_xml_attribute", "recwarn", "request",
    "testdir", "tmp_path", "tmp_path_factory", "tmpdir",
];

impl Checker<'_> {
    /// What a parameter holds when its function starts. @param place: the parameter.
    pub(super) fn parameter_type(&self, place: At) -> Ty {
        let Some(data) = self.file(place.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let stars = stars_of(ast, place.node);
        // @param ty: what one argument is.
        let packed = |ty: Ty| match stars {
            1 => self.builtin("tuple", [ty]),
            2 => self.builtin("dict", [self.builtin("str", []), ty]),
            _ => ty,
        };
        let default = ast.child(place.node, Field::Value);
        if let Some(annotation) = ast.child(place.node, Field::Type) {
            let ty = self.written(at(place.file, annotation));
            let is_none = default.is_some_and(|d| ast.kind(d) == P::NoneValue);
            return packed(if is_none && ty != Ty::Unknown { union([ty, Ty::None]) } else { ty });
        }
        let Some(function) = ast.ancestors(place.node).find(|a| matches!(ast.kind(*a), P::Function | P::Lambda)) else { return Ty::Unknown };
        if ast.kind(function) == P::Lambda {
            return self.lambda_parameter(place, &data, function).filter(|_| stars == 0).unwrap_or_else(|| packed(Ty::Unknown));
        }
        let is_first = parameters(ast, function).next() == Some(place.node);
        if let Some(class) = class_of_method(ast, function) {
            let class = at(place.file, class);
            let is_new = ast.child(function, Field::Name).is_some_and(|n| ast.text(n) == "__new__");
            match how_taken(ast, function) {
                How::Method if is_first && stars == 0 => return Ty::Var(class),
                How::Class if is_first => return Ty::Meta(Rc::new(Ty::Var(class))),
                How::Static if is_first && is_new => return Ty::Meta(Rc::new(Ty::Var(class))),
                _ => {}
            }
            if let Some(ty) = self.inherited_parameter(class, &data, function, place.node).filter(|_| stars == 0) {
                return ty;
            }
        }
        if stars > 0 {
            return packed(Ty::Unknown);
        }
        if let Some(ty) = self.parameter_for_decorator(place, &data, function) {
            return ty;
        }
        if let Some(ty) = parameter_name(ast, place.node).and_then(|name| self.fixture(place, &data, function, ast.text(name))) {
            return ty;
        }
        match default.map(|d| self.widened(&self.expr(at(place.file, d)))) {
            None | Some(Ty::None) => Ty::Unknown,
            Some(ty) => union([ty, Ty::Unknown]),
        }
    }

    /// What a method above declares for a parameter that a method says nothing of. @param class: the class; @param data: its file; @param function: the method; @param parameter: the parameter.
    fn inherited_parameter(&self, class: At, data: &PyFile, function: Id, parameter: Id) -> Option<Ty> {
        let ast = &data.ast;
        let method = ast.text(ast.child(function, Field::Name)?);
        if matches!(method, "__init__" | "__new__") {
            return None;
        }
        let name = ast.text(parameter_name(ast, parameter)?);
        let order = self.order(class);
        order.iter().skip(1).find_map(|entry| {
            let Ty::Inst(base, args) = entry else { return None };
            let above = self.file(base.file)?;
            let node = self.own_places(*base, method).into_iter().find_map(|p| match crate::py_types::names::bind_of(&above.ast, p.node) {
                Bind::Function(node) => Some(node),
                _ => None,
            })?;
            let own = parameters(&above.ast, node).find(|p| parameter_name(&above.ast, *p).is_some_and(|n| above.ast.text(n) == name))?;
            let annotation = above.ast.child(own, Field::Type)?;
            let ty = substitute(&self.written(at(base.file, annotation)), &self.env_of(*base, args));
            Some(ty).filter(|t| *t != Ty::Unknown)
        })
    }

    /// What pytest gives a parameter of a test or a fixture that is called like a fixture. It is looked for in the class, the module and the `conftest.py` of each folder upwards; one that asks for its own name means the one further out. @param place: the parameter; @param data: its file; @param function: the function; @param name: the parameter's name.
    fn fixture(&self, place: At, data: &PyFile, function: Id, name: &str) -> Option<Ty> {
        let ast = &data.ast;
        let path = self.path(place.file);
        let (folder, file) = path.rsplit_once('/').unwrap_or(("", &path));
        let is_test_file = file.starts_with("test_") || file.ends_with("_test.py") || file == "conftest.py";
        let is_asked = is_fixture(ast, function).is_some() || ast.child(function, Field::Name).is_some_and(|n| ast.text(n).starts_with("test"));
        if !is_test_file && is_fixture(ast, function).is_none() || !is_asked {
            return None;
        }
        let in_class = class_of_method(ast, function).and_then(|class| fixture_named(data, class, name));
        let here = in_class.or_else(|| fixture_named(data, 0, name)).filter(|f| *f != function).map(|f| at(place.file, f));
        let found = here.or_else(|| {
            let mut folder = folder;
            loop {
                let conftest = if folder.is_empty() { "conftest.py".to_string() } else { format!("{folder}/conftest.py") };
                if conftest != path && self.ctx.file_exists(&conftest) {
                    let id = self.file_id(&conftest);
                    if let Some(f) = self.file(id).and_then(|data| fixture_named(&data, 0, name)) {
                        return Some(at(id, f));
                    }
                }
                if folder.is_empty() {
                    return None;
                }
                folder = folder.rsplit_once('/').map_or("", |(above, _)| above);
            }
        });
        let Some(found) = found else { return OWN_FIXTURES.contains(&name).then_some(Ty::Outside) };
        let ty = self.answer(Ask::Returned(found));
        let ty = match self.lib(TYPING, "Coroutine").and_then(|class| self.as_base(&ty, class)) {
            Some(args) => args.get(2).cloned().unwrap_or(Ty::Unknown),
            None => ty,
        };
        let data = self.file(found.file)?;
        let gives_later = !super::calls::own_nodes(&data.ast, found.node, P::Yield).is_empty();
        let is_async = data.ast.has(found.node, P::WordAsync);
        Some(if gives_later { self.iterated(&ty, is_async) } else { ty })
    }

    /// What the function that takes a lambda gives its parameter. @param place: the parameter; @param data: its file; @param lambda: the lambda.
    fn lambda_parameter(&self, place: At, data: &PyFile, lambda: Id) -> Option<Ty> {
        let ast = &data.ast;
        let index = parameters(ast, lambda).position(|p| p == place.node)?;
        let around = ast.parent(lambda);
        let list = if ast.kind(around) == P::KeywordArgument { ast.parent(around) } else { around };
        let call = Some(ast.parent(list)).filter(|c| ast.kind(list) == P::Arguments && ast.kind(*c) == P::Call)?;
        let callee = self.expr(at(place.file, ast.child(call, Field::Function)?));
        self.parameter_for(&callee, &self.args_of(at(place.file, call)), at(place.file, lambda), index)
    }

    /// What the decorators of a function give its parameter, from the innermost outwards. A decorator further out is given what the ones below make of the function. @param place: the parameter; @param data: its file; @param function: the function.
    fn parameter_for_decorator(&self, place: At, data: &PyFile, function: Id) -> Option<Ty> {
        let ast = &data.ast;
        let index = parameters(ast, function).position(|p| p == place.node)?;
        let own = at(place.file, function);
        let args = Args { positional: vec![Arg::Expr(own)], ..Args::default() };
        for mark in decorators(ast, function) {
            if matches!(last_name(ast, mark), "staticmethod" | "classmethod" | "overload" | "override" | "final" | "abstractmethod") {
                continue;
            }
            let mark = self.expr(at(place.file, mark));
            if let Some(ty) = self.parameter_for(&mark, &args, own, index) {
                return Some(ty);
            }
            let itself = Ty::Fun(Rc::new(Fun { defs: Rc::from([own]), env: Rc::from([]), how: How::Static, bound: None }));
            if self.called(&mark, &Args::ready([itself.clone()])) != itself {
                return None;
            }
        }
        None
    }

    /// What a function that is given another one gives that one's parameter. @param callee: the function; @param args: its arguments; @param given: the one that it is given, among them; @param index: which of its parameters.
    fn parameter_for(&self, callee: &Ty, args: &Args, given: At, index: usize) -> Option<Ty> {
        let fun = match callee {
            Ty::Fun(fun) => Rc::clone(fun),
            Ty::Class(class, _) => {
                let own = Ty::Inst(*class, self.variables(*class));
                let Hit::Own(maker) = self.of_instance(*class, &self.variables(*class), "__init__", &own) else { return None };
                let Ty::Fun(fun) = self.taken(&maker) else { return None };
                fun
            }
            Ty::Calls(Some(types), _) => {
                let at = args.positional.iter().position(|arg| matches!(arg, Arg::Expr(e) if *e == given))?;
                let Ty::Calls(Some(types), _) = first_called(types.get(at)?) else { return None };
                return types.get(index).filter(|ty| !is_open(ty) && **ty != Ty::Unknown).cloned();
            }
            _ => return None,
        };
        let mut out = Vec::new();
        for def in fun.defs.iter() {
            let form = self.file(def.file)?;
            let skipped = usize::from(fun.bound.is_some());
            let Some(pairs) = given_to(&form.ast, def.node, args, skipped) else { continue };
            // @param arg: an argument.
            let is_it = |arg: &Arg| matches!(arg, Arg::Expr(e) if *e == given);
            let Some((parameter, _)) = pairs.iter().find(|(_, arg)| is_it(arg)) else { continue };
            let Some(annotation) = form.ast.child(*parameter, Field::Type) else { continue };
            let Ty::Calls(Some(types), _) = first_called(&self.written(at(def.file, annotation))) else { continue };
            let Some(ty) = types.get(index) else { continue };
            let mut found = Env::new();
            for (other, arg) in pairs.iter().filter(|(_, arg)| !is_it(arg)) {
                let is_lambda = matches!(arg, Arg::Expr(e) if self.kind(*e) == P::Lambda);
                if let Some(annotation) = form.ast.child(*other, Field::Type).filter(|_| !is_lambda) {
                    self.infer(&substitute(&self.written(at(def.file, annotation)), &fun.env), &self.arg(arg), &mut found);
                }
            }
            found.extend(fun.env.iter().cloned());
            let ty = substitute(ty, &found);
            if !is_open(&ty) || matches!(ty, Ty::Var(key) if self.kind(key) == P::Class) {
                out.push(ty);
            }
        }
        match union(out) {
            Ty::Never | Ty::Unknown => None,
            ty => Some(ty),
        }
    }

}

/// The part of a type that is called. @param ty: the type.
fn first_called(ty: &Ty) -> Ty {
    crate::py_types::ty::members(ty).iter().find(|t| matches!(t, Ty::Calls(..))).cloned().unwrap_or(Ty::Unknown)
}

/// The decorator that makes a function a fixture of pytest. @param ast: the tree; @param function: the function.
fn is_fixture(ast: &Ast, function: Id) -> Option<Id> {
    decorators(ast, function).into_iter().find(|d| last_name(ast, *d) == "fixture")
}

/// The fixture of a name in a scope of a file. `@pytest.fixture(name="…")` gives it another name than its function has. @param data: the file; @param scope: the module or a class; @param name: the name.
fn fixture_named(data: &PyFile, scope: Id, name: &str) -> Option<Id> {
    let ast = &data.ast;
    let own = data.bindings(scope, name).filter_map(|id| if let Bind::Function(node) = crate::py_types::names::bind_of(ast, id) { Some(node) } else { None }).filter(|node| is_fixture(ast, *node).is_some()).last();
    own.or_else(|| {
        data.renamed_fixtures(name).iter().copied().find(|node| crate::py_types::names::scope_around(ast, *node, false) == scope)
    })
}
