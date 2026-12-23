//! Calls: which signature is meant, and what it gives.

use super::syntax::{member_name, own_nodes};
use super::{is_javascript, Ask, Checker, Fits, Look, Place};
use crate::ts_types::names::{declaration_of, is_class, is_function, At, Decl, Space};
use crate::ts_types::ty::{named, no_env, union, value_of, Env, Sig, Ty};
use codegraph_extract::tsast::{Field, Id, K};

impl Checker<'_> {
    /// The signatures a value can be called with. @param ty: the value's type.
    pub fn signatures(&self, ty: &Ty) -> Vec<Sig> {
        self.opened(ty, Vec::new(), |ty| {
            match ty {
                Ty::Fun(sigs) => sigs.to_vec(),
                Ty::Named(..) | Ty::Object(..) => self.bare_signatures(ty, K::CallSignature),
                Ty::Union(types) | Ty::Inter(types) => types.iter().flat_map(|t| self.signatures(t)).collect(),
                Ty::Param(key) => self.unfold(*key, Vec::new(), || self.signatures(&self.constraint(*key))),
                _ => Vec::new(),
            }
        })
    }

    /// The parameters of a signature, `this` left out. @param sig: the signature.
    pub(super) fn params(&self, sig: &Sig) -> Vec<At> {
        let Some(file) = self.file(sig.at.file) else { return Vec::new() };
        let ast = &file.ast;
        if let Some(only) = ast.child(sig.at.node, Field::Parameter) {
            return vec![At { file: sig.at.file, node: only }];
        }
        let list = ast.child(sig.at.node, Field::Parameters).or_else(|| ast.child_of(sig.at.node, K::FormalParameters));
        list.map_or_else(Vec::new, |list| {
            ast.children(list).filter(|p| ast.child(*p, Field::Pattern).map_or(true, |n| ast.kind(n) != K::This)).map(|node| At { file: sig.at.file, node }).collect()
        })
    }

    /// The type a signature writes for `this`: `(this: T, …)`. @param sig: the signature.
    pub(super) fn this_param(&self, sig: &Sig) -> Option<Ty> {
        let file = self.file(sig.at.file)?;
        let ast = &file.ast;
        let list = ast.child(sig.at.node, Field::Parameters).or_else(|| ast.child_of(sig.at.node, K::FormalParameters))?;
        let param = ast.children(list).find(|p| ast.child(*p, Field::Pattern).is_some_and(|n| ast.kind(n) == K::This))?;
        Some(self.eval(At { file: sig.at.file, node: ast.child(param, Field::Type)? }, &sig.env))
    }

    /// Whether a parameter takes the rest of the arguments. @param at: the parameter.
    fn is_rest(&self, at: At) -> bool {
        self.file(at.file).is_some_and(|f| f.ast.kind(at.node) == K::RestPattern || f.ast.child(at.node, Field::Pattern).is_some_and(|p| f.ast.kind(p) == K::RestPattern))
    }

    /// The fewest and the most arguments a signature takes. @param sig: the signature.
    pub(super) fn arity(&self, sig: &Sig) -> (usize, usize) {
        let params = self.params(sig);
        let Some(file) = self.file(sig.at.file) else { return (0, usize::MAX) };
        let ast = &file.ast;
        let script = is_javascript(&file.path);
        // @param p: a parameter.
        let needed = |p: &At| !script && !matches!(ast.kind(p.node), K::OptionalParameter | K::RestPattern | K::AssignmentPattern) && ast.child(p.node, Field::Value).is_none() && !self.is_rest(*p);
        let demanded = params.last().filter(|p| self.is_rest(**p)).map_or(0, |p| match ast.child(p.node, Field::Type) {
            Some(written) => self.least_elements(At { file: p.file, node: written }, &sig.env, 0),
            None => 0,
        });
        let least = match demanded {
            0 => params.iter().rposition(needed).map_or(0, |i| i + 1),
            more => params.len() - 1 + more,
        };
        let most = if params.iter().any(|p| self.is_rest(*p)) { usize::MAX } else { params.len() };
        (least, most)
    }

    /// How many elements a list must have at least, by the way its type is written: `[A, ...A[]]` needs one. @param at: the type; @param env: the values around it; @param hops: how many names were followed.
    fn least_elements(&self, at: At, env: &Env, hops: usize) -> usize {
        let Some(file) = self.file(at.file).filter(|_| hops < 12) else { return 0 };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let next = |node: Id| self.least_elements(At { file: at.file, node }, env, hops + 1);
        match ast.kind(at.node) {
            K::TupleType => {
                // @param n: an element of a tuple.
                let optional = |n: Id| match ast.kind(n) {
                    K::OptionalType | K::OptionalParameter | K::RestType => true,
                    K::RequiredParameter => ast.has(n, K::RestPattern),
                    _ => false,
                };
                ast.children(at.node).take_while(|n| !optional(*n)).count()
            }
            K::TypeAnnotation | K::ReadonlyType | K::ParenType => ast.children(at.node).next().map_or(0, next),
            K::GenericType => ast.child(at.node, Field::Name).or_else(|| ast.children(at.node).next()).map_or(0, next),
            K::TypeIdentifier | K::NestedType => {
                let Look::Found(places) = self.entity(at, Space::Type) else { return 0 };
                let Some(Place::Name(ident)) = places.first() else { return 0 };
                let Some(file) = self.file(ident.file) else { return 0 };
                // @param node: a node of the same file.
                let here = |node: Id| At { file: ident.file, node };
                match declaration_of(&file.ast, ident.node) {
                    Decl::Alias(node) => file.ast.child(node, Field::Value).map_or(0, |v| self.least_elements(here(v), env, hops + 1)),
                    Decl::TypeParameter(node) => match value_of(env, here(node)) {
                        Some(Ty::Tuple(types)) => types.len(),
                        Some(_) => 0,
                        None => file.ast.child_of(node, K::Constraint).and_then(|c| file.ast.children(c).next()).map_or(0, |c| self.least_elements(here(c), env, hops + 1)),
                    },
                    _ => 0,
                }
            }
            _ => 0,
        }
    }

    /// The type of a signature's parameter, none written means `Unknown`. @param sig: the signature; @param index: which one.
    pub fn param_type(&self, sig: &Sig, index: usize) -> Ty {
        let params = self.params(sig);
        let Some(at) = params.get(index).or_else(|| params.last().filter(|p| self.is_rest(**p))).copied() else { return Ty::Unknown };
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let written = match file.ast.child(at.node, Field::Type) {
            Some(annotation) => self.eval(At { file: at.file, node: annotation }, &sig.env),
            None => self.subst(&self.type_of_parameter(at), &sig.env),
        };
        if !self.is_rest(at) {
            return written;
        }
        match self.force(&written) {
            Ty::Tuple(types) => types.get(index + 1 - params.len()).cloned().unwrap_or(Ty::Unknown),
            other => self.element(&other),
        }
    }

    /// The type of all parameters from one on, for `(...rest) =>`. @param sig: the signature that gives them; @param index: the first of them.
    pub(super) fn rest_type(&self, sig: &Sig, index: usize) -> Ty {
        let params = self.params(sig);
        if params.get(index).is_some_and(|p| self.is_rest(*p)) {
            let at = params[index];
            if let Some(file) = self.file(at.file) {
                if let Some(annotation) = file.ast.child(at.node, Field::Type) {
                    return self.eval(At { file: at.file, node: annotation }, &sig.env);
                }
            }
        }
        if params.iter().any(|p| self.is_rest(*p)) {
            return self.array(union((index..params.len()).map(|i| self.param_type(sig, i))));
        }
        Ty::Tuple((index..params.len()).map(|i| self.param_type(sig, i)).collect())
    }

    /// What a signature returns. @param sig: the signature.
    pub fn returned(&self, sig: &Sig) -> Ty {
        let Some(file) = self.file(sig.at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        // @param node: a node of the same file.
        let here = |node: Id| At { file: sig.at.file, node };
        let written = ast.child(sig.at.node, Field::ReturnType).or_else(|| {
            matches!(ast.kind(sig.at.node), K::ConstructSignature | K::ConstructorType).then(|| ast.child(sig.at.node, Field::Type)).flatten()
        });
        if let Some(written) = written {
            return self.eval(here(written), &sig.env);
        }
        let inferred = self.answer(Ask::Return(sig.at));
        self.subst(&inferred, &sig.env)
    }

    /// What a function's body returns. @param at: the function.
    pub(super) fn inferred_return(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let Some(body) = ast.child(at.node, Field::Body) else { return Ty::Unknown };
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        let waits = ast.has(at.node, K::WordAsync);
        let gives = ast.has(at.node, K::WordStar) || matches!(ast.kind(at.node), K::GeneratorDeclaration | K::GeneratorExpression);
        let ty = if ast.kind(body) != K::StatementBlock {
            self.type_of(here(body))
        } else {
            let mut types = Vec::new();
            for node in own_nodes(ast, body) {
                let kind = ast.kind(node);
                if gives && kind == K::Yield {
                    let value = ast.children(node).find(|c| ast.kind(*c) != K::WordStar).map_or(Ty::Nullish, |v| self.type_of(here(v)));
                    types.push(if ast.has(node, K::WordStar) { self.element(&value) } else { value });
                } else if !gives && kind == K::ReturnStatement {
                    types.push(ast.children(node).next().map_or(Ty::Nullish, |v| self.type_of(here(v))));
                }
            }
            if types.is_empty() { Ty::Nullish } else { union(types) }
        };
        match (gives, waits) {
            (true, true) => self.lib_type("AsyncGenerator", vec![ty, Ty::Unknown, Ty::Unknown]),
            (true, false) => self.lib_type("Generator", vec![ty, Ty::Unknown, Ty::Unknown]),
            (false, true) => self.lib_type("Promise", vec![self.awaited(&ty)]),
            _ => ty,
        }
    }

    /// The arguments of a call. @param at: the call or `new`.
    pub(super) fn arguments(&self, at: At) -> Vec<At> {
        let Some(file) = self.file(at.file) else { return Vec::new() };
        let ast = &file.ast;
        match ast.child(at.node, Field::Arguments) {
            Some(list) if ast.kind(list) == K::Arguments => ast.children(list).map(|node| At { file: at.file, node }).collect(),
            Some(template) => vec![At { file: at.file, node: template }],
            None => Vec::new(),
        }
    }

    /// The signature a call uses, its type parameters given values. @param at: the call; @param sigs: the signatures there are; @param upto: only the arguments before this one are read, for the type that one is expected to have.
    pub(super) fn chosen(&self, at: At, sigs: &[Sig], upto: Option<usize>) -> Option<Sig> {
        let args = self.arguments(at);
        let spread = args.iter().position(|a| self.kind(*a) == K::Spread);
        let is_list = spread.is_some_and(|i| sigs.len() > 1 && self.lib_named(&self.force(&self.spread_type(args[i])), &["Array", "ReadonlyArray"]));
        let written = self.type_args(at, &no_env());
        let fitting: Vec<&Sig> = sigs
            .iter()
            .filter(|s| {
                let (least, most) = self.arity(s);
                let is_enough = match spread {
                    Some(i) => !is_list || (i >= least && i < most),
                    None => args.len() >= least && args.len() <= most,
                };
                is_enough && (written.is_empty() || written.len() <= self.own_params(s.at).len())
            })
            .collect();
        let several = fitting.len() > 1;
        let mut last = None;
        for sig in fitting {
            let bound = self.applied(at, sig, &args, &written, upto);
            if !several {
                return Some(bound);
            }
            let refused = args.iter().enumerate().any(|(i, arg)| {
                if self.kind(*arg) == K::Spread {
                    return false;
                }
                if self.waits_for_context(*arg) {
                    let wanted = self.force(&self.param_type(&bound, i));
                    let takes = self.signatures(&wanted);
                    return !matches!(wanted, Ty::Unknown | Ty::Outside | Ty::Param(_)) && is_function(self.kind(*arg)) && takes.is_empty();
                }
                self.fits(&self.type_of(*arg), &self.param_type(&bound, i)) == Fits::No
            });
            if !refused && !self.breaks_a_bound(&bound) {
                return Some(bound);
            }
            last = last.or(Some(bound));
        }
        last.or_else(|| sigs.first().map(|s| self.applied(at, s, &args, &written, upto)))
    }

    /// The type of what a call spreads into its arguments. @param spread: the argument.
    fn spread_type(&self, spread: At) -> Ty {
        let inner = self.file(spread.file).and_then(|f| f.ast.children(spread.node).next());
        inner.map_or(Ty::Unknown, |node| self.type_of(At { file: spread.file, node }))
    }

    /// Whether a type argument of a signature is none that its type parameter allows. @param sig: the signature, with its type arguments.
    fn breaks_a_bound(&self, sig: &Sig) -> bool {
        self.own_params(sig.at).into_iter().any(|key| {
            value_of(&sig.env, key).is_some_and(|value| match self.constraint(key) {
                Ty::Unknown => false,
                bound => self.fits(value, &self.subst(&bound, &sig.env)) == Fits::No,
            })
        })
    }

    /// A signature with the type arguments a call gives it. @param at: the call; @param sig: the signature; @param args: its arguments; @param written: the type arguments written; @param upto: where to stop reading arguments.
    pub(super) fn applied(&self, at: At, sig: &Sig, args: &[At], written: &[Ty], upto: Option<usize>) -> Sig {
        let mut keys = self.own_params(sig.at);
        if member_name_of(self, sig.at).as_deref() == Some("constructor") {
            if let Some(class) = self.class_around(sig.at) {
                keys.splice(0..0, self.own_params(class));
            }
        }
        keys.retain(|k| value_of(&sig.env, *k).is_none());
        if keys.is_empty() {
            return sig.clone();
        }
        let mut found: Vec<(At, Ty)> = Vec::new();
        if !written.is_empty() {
            found.extend(keys.iter().copied().zip(written.iter().cloned()));
        } else {
            for late in [false, true] {
                for (i, arg) in args.iter().enumerate() {
                    let waits = self.waits_for_context(*arg);
                    if waits != late || upto == Some(i) || (upto.is_some_and(|u| i > u) && waits) || self.kind(*arg) == K::Spread {
                        continue;
                    }
                    let wanted = self.param_type(sig, i);
                    let given = self.type_of(*arg);
                    self.infer(&wanted, &given, &mut found, 0);
                }
            }
            if keys.iter().any(|k| !found.iter().any(|(f, _)| f == k)) {
                let expected = self.expected(at);
                if expected != Ty::Unknown {
                    let mut later = Vec::new();
                    self.infer(&self.returned(sig), &expected, &mut later, 0);
                    later.retain(|(_, value)| !matches!(value, Ty::Param(key) if !self.owns(*key, at)));
                    for (key, value) in later {
                        if !found.iter().any(|(f, _)| *f == key) {
                            found.push((key, value));
                        }
                    }
                }
            }
        }
        let mut env = sig.env.to_vec();
        for key in keys {
            let mut values: Vec<Ty> = found.iter().filter(|(k, _)| *k == key).map(|(_, v)| v.clone()).collect();
            if values.iter().any(|v| *v != Ty::Nullish && *v != Ty::Unknown) {
                values.retain(|v| *v != Ty::Nullish && *v != Ty::Unknown);
            }
            let value = match values.len() {
                0 if upto.is_some() => continue,
                0 => match self.default_of(key) {
                    Some(default) => self.eval(default, &env.clone().into()),
                    None => match self.constraint(key) {
                        Ty::Unknown => Ty::Unknown,
                        bound => self.subst(&bound, &env.clone().into()),
                    },
                },
                _ => union(values),
            };
            env.push((key, value));
        }
        Sig { at: sig.at, env: env.into() }
    }

    /// The class around a member. @param at: the member.
    pub(super) fn class_around(&self, at: At) -> Option<At> {
        let file = self.file(at.file)?;
        let node = file.ast.ancestors(at.node).find(|a| is_class(file.ast.kind(*a)))?;
        Some(At { file: at.file, node })
    }

    /// Whether an argument's type depends on what the call expects: a callback with a parameter that has no type. @param at: the argument.
    fn waits_for_context(&self, at: At) -> bool {
        let Some(file) = self.file(at.file) else { return false };
        let ast = &file.ast;
        match ast.kind(at.node) {
            K::ArrowFunction | K::FunctionExpression | K::GeneratorExpression | K::MethodDefinition => {
                if ast.child(at.node, Field::Parameter).is_some() {
                    return true;
                }
                let list = ast.child(at.node, Field::Parameters);
                list.is_some_and(|list| ast.children(list).any(|p| ast.child(p, Field::Type).is_none()))
            }
            K::Object => ast.children(at.node).any(|m| match ast.kind(m) {
                K::Pair => ast.child(m, Field::Value).is_some_and(|v| self.waits_for_context(At { file: at.file, node: v })),
                K::MethodDefinition => self.waits_for_context(At { file: at.file, node: m }),
                _ => false,
            }),
            K::Paren | K::Ternary | K::Array => ast.children(at.node).any(|c| self.waits_for_context(At { file: at.file, node: c })),
            _ => false,
        }
    }

    /// What a call gives. @param at: the call.
    pub(super) fn type_of_call(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let Some(callee) = ast.child(at.node, Field::Function) else { return Ty::Unknown };
        // @param node: a node of the same file.
        let here = |node: Id| At { file: at.file, node };
        match ast.kind(callee) {
            K::Import => {
                return match self.entity(at, Space::Value) {
                    Look::Found(places) => self.lib_type("Promise", vec![self.type_of_places(&places)]),
                    Look::Outside => self.lib_type("Promise", vec![Ty::Outside]),
                    _ => Ty::Unknown,
                };
            }
            K::Super => return Ty::Nullish,
            K::Identifier if ast.text(callee) == "require" && file.lookup("require", callee, Space::Value).is_empty() => {
                return match self.entity(at, Space::Value) {
                    Look::Found(places) => self.type_of_places(&places),
                    Look::Outside => Ty::Outside,
                    _ => Ty::Unknown,
                };
            }
            K::Identifier if ast.text(callee) == "Symbol" => return Ty::Symbol,
            K::Member => {
                let name = ast.child(callee, Field::Property).map_or("", |p| ast.text(p));
                if ast.text(callee) == "Object.create" && file.lookup("Object", callee, Space::Value).is_empty() {
                    let from = ast.child(at.node, Field::Arguments).and_then(|a| ast.children(a).next());
                    return from.map_or(Ty::Unknown, |from| match self.type_of(here(from)) {
                        Ty::Nullish => Ty::Unknown,
                        ty => ty,
                    });
                }
                if let (true, Some(object)) = (matches!(name, "bind" | "call" | "apply"), ast.child(callee, Field::Object)) {
                    let of = self.force(&self.type_of(here(object)));
                    if let Ty::Fun(sigs) = &of {
                        return if name == "bind" { of } else { union(sigs.iter().map(|s| self.returned(s))) };
                    }
                }
            }
            _ => {}
        }
        let of = self.force(&self.type_of(here(callee)));
        if of == Ty::Outside {
            return self.handed_back(at);
        }
        let sigs = self.signatures(&of);
        match self.chosen(at, &sigs, None) {
            Some(sig) if matches!(&of, Ty::Union(types) if types.contains(&Ty::Unknown)) => union([self.returned(&sig), Ty::Unknown]),
            Some(sig) => self.returned(&sig),
            None => Ty::Unknown,
        }
    }

    /// What a function from outside the project gives: something of its own, or an instance of the class it is asked for, as in `container.get(Service)` and `get<Service>(token)`. @param at: the call.
    fn handed_back(&self, at: At) -> Ty {
        let asked = match &self.type_args(at, &no_env())[..] {
            [ty @ Ty::Named(..)] => Some(ty.clone()),
            [] => match self.arguments(at).first().map(|a| self.type_of(*a)) {
                Some(Ty::Statics(class)) => Some(named(class, Vec::new())),
                _ => None,
            },
            _ => None,
        };
        asked.map_or(Ty::Outside, |ty| union([ty, Ty::Outside]))
    }

    /// What `new` gives. @param at: the `new` expression.
    pub(super) fn type_of_new(&self, at: At) -> Ty {
        let Some(file) = self.file(at.file) else { return Ty::Unknown };
        let ast = &file.ast;
        let Some(callee) = ast.child(at.node, Field::Constructor) else { return Ty::Unknown };
        let of = self.force(&self.type_of(At { file: at.file, node: callee }));
        match &of {
            Ty::Statics(decl) => {
                let keys = self.own_params(*decl);
                let written = self.type_args(at, &no_env());
                if keys.is_empty() || !written.is_empty() {
                    return self.constructed(&of, &written);
                }
                if let Some(sig) = self.chosen(at, &self.class_constructors(*decl, 0), None) {
                    let args: Vec<Ty> = keys.iter().map(|k| value_of(&sig.env, *k).cloned().unwrap_or(Ty::Unknown)).collect();
                    if args.iter().any(|a| *a != Ty::Unknown) {
                        return named(*decl, args);
                    }
                }
                let mut expected = Vec::new();
                let open = Ty::Named(*decl, keys.iter().map(|k| Ty::Param(*k)).collect());
                self.infer(&open, &self.expected(at), &mut expected, 0);
                let bound = self.bind(*decl, &[]);
                named(*decl, keys.iter().map(|k| expected.iter().find(|(e, _)| e == k).map(|(_, v)| v.clone()).or_else(|| value_of(&bound, *k).cloned()).unwrap_or(Ty::Unknown)).collect())
            }
            Ty::Outside => Ty::Outside,
            _ => match self.chosen(at, &self.constructors(&of), None) {
                Some(sig) => self.returned(&sig),
                None => self.constructed(&of, &[]),
            },
        }
    }

    /// The constructors of a class, its base's when it has none. @param decl: the class; @param hops: how many bases were passed.
    pub fn class_constructors(&self, decl: At, hops: usize) -> Vec<Sig> {
        let Some(body) = self.body_of(decl) else { return Vec::new() };
        let own = self.written(body, "constructor", None);
        if !own.is_empty() {
            let overloads: Vec<At> = own.iter().filter(|at| !self.has_body(**at)).copied().collect();
            return if overloads.is_empty() { own } else { overloads }.into_iter().map(|at| Sig { at, env: no_env() }).collect();
        }
        match self.base_class(decl) {
            Some(Ty::Statics(base)) if hops < 16 => self.class_constructors(base, hops + 1),
            _ => Vec::new(),
        }
    }
}


/// The name of a member as text of its own. @param checker: the checker; @param at: the member.
fn member_name_of(checker: &Checker, at: At) -> Option<String> {
    let file = checker.file(at.file)?;
    member_name(&file.ast, at.node).map(str::to_string)
}
