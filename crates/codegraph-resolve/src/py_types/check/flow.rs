//! What a variable, or a member of what it holds, is at one place in the code: followed back from there to what bound it last, along every way the code can take.

use super::{Ask, Checker, Key};
use crate::py_types::names::{bind_of, is_comprehension, is_scope, Bind, PyFile};
use crate::py_types::ty::{union, Ty};
use crate::source_files::{At, FileId};
use codegraph_extract::pyast::{contains, Ast, P};
use codegraph_extract::tsast::{Field, Id, NIL};
use std::rc::Rc;

/// Functions that never return, by the last part of their name.
const ENDS: [&str; 9] = ["exit", "_exit", "abort", "fail", "skip", "xfail", "quit", "assert_never", "skipTest"];
/// Context managers that keep an exception to themselves, by the last part of their name.
const SWALLOWS: [&str; 5] = ["raises", "suppress", "assertRaises", "assertRaisesRegex", "warns"];

/// The variable at the start of `x.y.z`. @param ast: the tree; @param node: the expression.
fn root_of(ast: &Ast, node: Id) -> Option<Id> {
    match ast.kind(node) {
        P::Identifier => Some(node),
        P::Attribute => root_of(ast, ast.child(node, Field::Object)?),
        _ => None,
    }
}

/// `x.y.z` without blanks, or nothing when it is anything else. @param ast: the tree; @param node: the expression.
fn path_of(ast: &Ast, node: Id) -> Option<String> {
    root_of(ast, node).map(|_| ast.text(node).split_whitespace().collect())
}

/// The statement or the block's part a node lies in: the child of `block`. @param ast: the tree; @param block: the block; @param node: a node in it.
fn child_holding(ast: &Ast, block: Id, node: Id) -> Id {
    let mut inner = node;
    for outer in ast.ancestors(node) {
        if outer == block {
            break;
        }
        inner = outer;
    }
    inner
}

/// The function or lambda a node runs in, none for the module's own code. @param ast: the tree; @param node: the node; @param within: a scope around it to stop at.
pub(super) fn outermost_function(ast: &Ast, node: Id, within: Id) -> Option<Id> {
    let mut found = None;
    let mut inner = node;
    for outer in ast.ancestors(node) {
        if outer == within {
            break;
        }
        if matches!(ast.kind(outer), P::Function | P::Lambda) && ast.field_of(inner) == Field::Body {
            found = Some(outer);
        }
        inner = outer;
    }
    found
}

/// The function or lambda whose body a node runs in. @param ast: the tree; @param node: the node.
pub(super) fn function_around(ast: &Ast, node: Id) -> Option<Id> {
    let mut inner = node;
    ast.ancestors(node).find(|outer| {
        let is_body = matches!(ast.kind(*outer), P::Function | P::Lambda) && ast.field_of(inner) == Field::Body;
        inner = *outer;
        is_body
    })
}

/// Whether the code after a statement or a block is never reached from its end. @param ast: the tree; @param node: the statement or the block.
pub(super) fn leaves(ast: &Ast, node: Id) -> bool {
    match ast.kind(node) {
        P::Return | P::Raise | P::Continue | P::Break => true,
        P::Block => ast.children(node).any(|child| leaves(ast, child)),
        P::If => {
            let parts: Vec<Id> = ast.children(node).skip(1).collect();
            parts.iter().any(|p| ast.kind(*p) == P::Else) && parts.iter().all(|p| leaves(ast, *p))
        }
        P::Elif | P::Else | P::Except | P::ExceptGroup | P::Finally | P::Case => ast.children(node).filter(|c| ast.kind(*c) == P::Block).last().is_some_and(|block| leaves(ast, block)),
        P::With => {
            let swallows = ast.child_of(node, P::WithClause).is_some_and(|clause| ast.children(clause).any(|item| ast.children(item).next().is_some_and(|value| SWALLOWS.contains(&called_name(ast, value)))));
            !swallows && ast.child(node, Field::Body).is_some_and(|body| leaves(ast, body))
        }
        P::Try => {
            let parts: Vec<Id> = ast.children(node).collect();
            // @param kind: a kind of clause.
            let has = |kind: P| parts.iter().any(|p| ast.kind(*p) == kind && leaves(ast, *p));
            let ways_out = parts.iter().filter(|p| matches!(ast.kind(**p), P::Except | P::ExceptGroup)).all(|p| leaves(ast, *p));
            has(P::Finally) || ways_out && (has(P::Block) || has(P::Else))
        }
        P::While => is_endless(ast, node) && breaks_of(ast, node, P::Break).is_empty(),
        P::Match => cases_of(ast, node).iter().all(|c| leaves(ast, *c)) && cases_of(ast, node).iter().any(|c| takes_all(ast, *c)),
        P::ExpressionStatement => ast.children(node).next().is_some_and(|call| ast.kind(call) == P::Call && ENDS.contains(&called_name(ast, call))),
        _ => false,
    }
}

/// The last part of the name a call calls. @param ast: the tree; @param call: the call.
fn called_name(ast: &Ast, call: Id) -> &str {
    crate::py_types::names::last_name(ast, call)
}

/// Whether a loop only ends by `break`. @param ast: the tree; @param node: a `while`.
fn is_endless(ast: &Ast, node: Id) -> bool {
    ast.child(node, Field::Condition).is_some_and(|c| matches!(ast.text(c), "True" | "1"))
}

/// The `break`s or `continue`s of a loop itself. @param ast: the tree; @param node: the loop; @param kind: which.
fn breaks_of(ast: &Ast, node: Id, kind: P) -> Vec<Id> {
    let Some(body) = ast.child(node, Field::Body) else { return Vec::new() };
    (body..ast.after(body)).filter(|id| ast.kind(*id) == kind && ast.ancestors(*id).find(|a| matches!(ast.kind(*a), P::For | P::While | P::Function)) == Some(node)).collect()
}

/// The clauses of a `match`. @param ast: the tree; @param node: the statement.
fn cases_of(ast: &Ast, node: Id) -> Vec<Id> {
    ast.child(node, Field::Body).map_or_else(Vec::new, |body| ast.children(body).filter(|c| ast.kind(*c) == P::Case).collect())
}

/// Whether a clause takes whatever comes: `case _:`, `case x:`. @param ast: the tree; @param case: the clause.
fn takes_all(ast: &Ast, case: Id) -> bool {
    ast.child(case, Field::Guard).is_none() && ast.child_of(case, P::CasePattern).is_some_and(|p| ast.text(p).chars().all(|c| c.is_alphanumeric() || c == '_'))
}

impl Checker<'_> {
    /// The key of a variable or of a member of it; none for a member that nothing in the function gives a value or tells apart. What a function gives a member of a name from around it holds in the rest of the function. @param place: the expression.
    pub(super) fn key_of(&self, place: At) -> Option<u32> {
        let data = self.file(place.file)?;
        let ast = &data.ast;
        let root = root_of(ast, place.node)?;
        let scope = data.scope_of(ast.text(root), root)?;
        let code = match outermost_function(ast, place.node, scope).filter(|_| root != place.node) {
            Some(_) => function_around(ast, place.node).filter(|f| ast.kind(*f) == P::Function)?,
            None => scope,
        };
        let path = path_of(ast, place.node)?;
        self.key(place.file, &data, (code, scope), &path)
    }

    /// The key of a path; none for one that nothing around it gives a value or tells apart. @param file: the file; @param data: its tree; @param scopes: the scope whose code is followed, and the one that binds the first name, which may be around it; @param path: the path.
    pub(super) fn key(&self, file: FileId, data: &PyFile, scopes: (Id, Id), path: &str) -> Option<u32> {
        let (scope, owner) = scopes;
        let name = (file, scope, Box::<str>::from(path));
        if let Some(known) = self.state.key_ids.borrow().get(&name) {
            return *known;
        }
        let spots = spots_of(data, scopes, path);
        let is_plain = path.contains('.') && !spots.iter().any(|(_, is_own)| *is_own) || scope != owner && spots.is_empty();
        let id = (!is_plain).then(|| {
            let mut keys = self.state.keys.borrow_mut();
            keys.push(Rc::new(Key { file, scope, owner, path: path.into(), spots: spots.into_iter().map(|(id, _)| id).collect() }));
            keys.len() as u32 - 1
        });
        self.state.key_ids.borrow_mut().insert(name, id);
        id
    }

    /// What a key stands for. @param key: the key.
    fn key_named(&self, key: u32) -> Rc<Key> {
        Rc::clone(&self.state.keys.borrow()[key as usize])
    }

    /// What a key holds where an expression stands. @param key: the key; @param node: the expression, in code that runs in the key's own scope.
    pub(super) fn state_at(&self, key: u32, node: Id) -> Ty {
        let k = self.key_named(key);
        let Some(data) = self.file(k.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let mut tests: Vec<(Id, bool)> = Vec::new();
        let mut base = Ty::Never;
        let mut inner = node;
        for outer in ast.ancestors(node) {
            let kind = ast.kind(outer);
            if is_comprehension(kind) {
                let is_body = ast.field_of(inner) == Field::Body;
                let clauses = ast.children(outer).filter(|c| ast.kind(*c) == P::IfClause && (is_body || *c < inner));
                tests.extend(clauses.filter_map(|c| ast.children(c).next()).map(|test| (test, true)));
            }
            if outer == k.scope && kind != P::Module {
                base = self.start(&k, &data);
                break;
            }
            match kind {
                P::Boolean if ast.field_of(inner) == Field::Right => tests.extend(ast.child(outer, Field::Left).map(|left| (left, ast.has(outer, P::WordAnd)))),
                P::Conditional => {
                    let parts: Vec<Id> = ast.children(outer).collect();
                    if let [yes, test, no] = parts[..] {
                        if inner == yes || inner == no {
                            tests.push((test, inner == yes));
                        }
                    }
                }
                P::Block | P::Module => {
                    base = self.before(key, inner);
                    break;
                }
                P::Elif => {
                    base = self.before_branch(key, &data, ast.parent(outer), Some(outer));
                    break;
                }
                P::While => {
                    base = self.answer(Ask::Loop(key, outer));
                    break;
                }
                P::WithClause => {
                    if let Some(spot) = k.spots.iter().rev().find(|s| **s < inner && contains(ast, outer, **s)) {
                        base = self.given_at(&k, &data, *spot);
                        break;
                    }
                }
                P::Case => {
                    base = self.entry_of_case(key, &k, &data, outer);
                    break;
                }
                _ => {}
            }
            inner = outer;
        }
        tests.into_iter().rev().fold(base, |ty, (test, truth)| self.refined(&k, &data, ty, test, truth))
    }

    /// What a key holds before a statement. @param key: the key; @param statement: the statement.
    fn before(&self, key: u32, statement: Id) -> Ty {
        let k = self.key_named(key);
        let Some(data) = self.file(k.file).filter(|_| self.spend()) else { return Ty::Unknown };
        let ast = &data.ast;
        let block = ast.parent(statement);
        let last = k.spots.partition_point(|s| *s < statement).checked_sub(1).map(|i| k.spots[i]);
        match last.filter(|spot| contains(ast, block, *spot)) {
            Some(spot) => self.answer(Ask::After(key, child_holding(ast, block, spot))),
            None => self.entry(key, block),
        }
    }

    /// What a key holds at the end of a block that is not left before. @param key: the key; @param block: the block.
    fn end_of(&self, key: u32, block: Id) -> Ty {
        let k = self.key_named(key);
        let Some(data) = self.file(k.file).filter(|_| self.spend()) else { return Ty::Unknown };
        let ast = &data.ast;
        let end = ast.after(block);
        let last = k.spots.partition_point(|s| *s < end).checked_sub(1).map(|i| k.spots[i]);
        match last.filter(|spot| contains(ast, block, *spot)) {
            Some(spot) => self.answer(Ask::After(key, child_holding(ast, block, spot))),
            None => self.entry(key, block),
        }
    }

    /// What a key holds where a block starts. @param key: the key; @param block: the block.
    fn entry(&self, key: u32, block: Id) -> Ty {
        let k = self.key_named(key);
        let Some(data) = self.file(k.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let owner = ast.parent(block);
        if owner == NIL || owner == k.scope {
            return self.start(&k, &data);
        }
        // @param inside: a part of the statement whose names are bound before the block runs.
        let header = |inside: Option<Id>| inside.and_then(|part| k.spots.iter().rev().find(|s| contains(ast, part, **s))).map(|spot| self.given_at(&k, &data, *spot));
        match ast.kind(owner) {
            P::If => {
                let before = self.before(key, owner);
                self.after_test(&k, &data, before, owner, true)
            }
            P::Elif => {
                let before = self.before_branch(key, &data, ast.parent(owner), Some(owner));
                self.after_test(&k, &data, before, owner, true)
            }
            P::Else => {
                let around = ast.parent(owner);
                match ast.kind(around) {
                    P::If => self.before_branch(key, &data, around, Some(owner)),
                    P::Try => ast.child(around, Field::Body).map_or(Ty::Unknown, |body| self.end_of(key, body)),
                    _ => self.loop_exit(key, &k, &data, around),
                }
            }
            P::While => self.after_test(&k, &data, self.answer(Ask::Loop(key, owner)), owner, true),
            P::For => header(ast.child(owner, Field::Left)).unwrap_or_else(|| self.answer(Ask::Loop(key, owner))),
            P::With => header(ast.child_of(owner, P::WithClause)).unwrap_or_else(|| self.before(key, owner)),
            P::Try => self.before(key, owner),
            P::Except | P::ExceptGroup => header(ast.children(owner).next().filter(|c| *c != block)).unwrap_or_else(|| self.anywhere_in(key, &k, &data, ast.parent(owner))),
            P::Finally => self.anywhere_in(key, &k, &data, ast.parent(owner)),
            P::Case => self.entry_of_case(key, &k, &data, owner),
            _ => {
                let statement = ast.ancestors(block).find(|a| matches!(ast.kind(ast.parent(*a)), P::Block | P::Module));
                statement.map_or(Ty::Unknown, |statement| self.before(key, statement))
            }
        }
    }

    /// What a key may hold when a `try` is left at any point. @param key: the key; @param k: what it stands for; @param data: its file; @param node: the statement.
    fn anywhere_in(&self, key: u32, k: &Key, data: &PyFile, node: Id) -> Ty {
        let given = k.spots.iter().filter(|s| contains(&data.ast, node, **s) && bind_of(&data.ast, **s) != Bind::Other).map(|s| self.given_at(k, data, *s));
        union(std::iter::once(self.before(key, node)).chain(given.collect::<Vec<_>>()))
    }

    /// What a key holds before a branch of an `if`, where the tests before it have failed. @param key: the key; @param data: its file; @param node: the `if`; @param until: the `elif` or `else`; none for all of them.
    fn before_branch(&self, key: u32, data: &PyFile, node: Id, until: Option<Id>) -> Ty {
        let k = self.key_named(key);
        let ast = &data.ast;
        let mut ty = self.after_test(&k, data, self.before(key, node), node, false);
        for branch in ast.children(node).filter(|c| ast.kind(*c) == P::Elif).take_while(|c| Some(*c) != until) {
            ty = self.after_test(&k, data, ty, branch, false);
        }
        ty
    }

    /// What a key holds after the test of an `if`, an `elif` or a `while`. @param k: the key; @param data: its file; @param before: what it holds before; @param node: the statement; @param truth: how the test came out.
    fn after_test(&self, k: &Key, data: &PyFile, before: Ty, node: Id, truth: bool) -> Ty {
        match data.ast.child(node, Field::Condition) {
            Some(test) => self.refined(k, data, before, test, truth),
            None => before,
        }
    }

    /// What a key holds in a clause of a `match`. @param key: the key; @param k: what it stands for; @param data: its file; @param case: the clause.
    fn entry_of_case(&self, key: u32, k: &Key, data: &PyFile, case: Id) -> Ty {
        let ast = &data.ast;
        let pattern = ast.child_of(case, P::CasePattern);
        if let Some(spot) = pattern.and_then(|p| k.spots.iter().rev().find(|s| contains(ast, p, **s))) {
            return self.given_at(k, data, *spot);
        }
        let Some(node) = ast.ancestors(case).find(|a| ast.kind(*a) == P::Match) else { return Ty::Unknown };
        let before = self.before(key, node);
        let is_subject = ast.child(node, Field::Subject).is_some_and(|s| path_of(ast, s).as_deref() == Some(&*k.path));
        match pattern.filter(|_| is_subject) {
            Some(pattern) => self.matched(k.file, data, before, pattern),
            None => before,
        }
    }

    /// What a key holds where the body of a loop starts: what it held before the loop, or at the end of the body. @param key: the key; @param node: the loop.
    pub(super) fn loop_state(&self, key: u32, node: Id) -> Ty {
        let k = self.key_named(key);
        let Some(data) = self.file(k.file) else { return Ty::Unknown };
        let ast = &data.ast;
        let before = self.before(key, node);
        let Some(body) = ast.child(node, Field::Body).filter(|_| k.spots.iter().any(|s| contains(ast, node, *s))) else { return before };
        let mut ways = vec![before];
        if !leaves(ast, body) {
            ways.push(self.end_of(key, body));
        }
        ways.extend(breaks_of(ast, node, P::Continue).into_iter().map(|c| self.before(key, c)));
        union(ways)
    }

    /// What a key holds when a loop has run to its end. @param key: the key; @param k: what it stands for; @param data: its file; @param node: the loop.
    fn loop_exit(&self, key: u32, k: &Key, data: &PyFile, node: Id) -> Ty {
        let state = self.answer(Ask::Loop(key, node));
        match data.ast.kind(node) {
            P::While if is_endless(&data.ast, node) => Ty::Never,
            P::While => self.after_test(k, data, state, node, false),
            _ => {
                let target = data.ast.child(node, Field::Left).and_then(|left| k.spots.iter().find(|s| contains(&data.ast, left, **s)));
                union(std::iter::once(state).chain(target.map(|spot| self.given_at(k, data, *spot))))
            }
        }
    }

    /// What a key holds after a statement in which it may change. @param key: the key; @param node: the statement.
    pub(super) fn state_after(&self, key: u32, node: Id) -> Ty {
        let k = self.key_named(key);
        let Some(data) = self.file(k.file) else { return Ty::Unknown };
        let ast = &data.ast;
        // @param part: a clause or a block.
        let block = |part: Id| if ast.kind(part) == P::Block { Some(part) } else { ast.children(part).filter(|c| ast.kind(*c) == P::Block).last() };
        // @param part: a clause or a block.
        let end = |part: Id| block(part).filter(|b| !leaves(ast, *b)).map_or(Ty::Never, |b| self.end_of(key, b));
        match ast.kind(node) {
            P::If => {
                let parts: Vec<Id> = ast.children(node).skip(1).collect();
                let mut ways: Vec<Ty> = parts.iter().map(|p| end(*p)).collect();
                if !parts.iter().any(|p| ast.kind(*p) == P::Else) {
                    ways.push(self.before_branch(key, &data, node, None));
                }
                union(ways)
            }
            P::For | P::While => {
                let last = ast.children(node).find(|c| ast.kind(*c) == P::Else);
                let exit = last.map_or_else(|| self.loop_exit(key, &k, &data, node), end);
                union(std::iter::once(exit).chain(breaks_of(ast, node, P::Break).into_iter().map(|b| self.before(key, b))))
            }
            P::With => ast.child(node, Field::Body).map_or(Ty::Unknown, |body| self.end_of(key, body)),
            P::Try => {
                let parts: Vec<Id> = ast.children(node).collect();
                if let Some(last) = parts.iter().find(|p| ast.kind(**p) == P::Finally && k.spots.iter().any(|s| contains(ast, **p, *s))) {
                    return end(*last);
                }
                let has_else = parts.iter().any(|p| ast.kind(*p) == P::Else);
                union(parts.iter().filter(|p| ast.kind(**p) != P::Finally && !(has_else && ast.kind(**p) == P::Block)).map(|p| end(*p)))
            }
            P::Match => {
                let cases = cases_of(ast, node);
                let rest = (!cases.iter().any(|c| takes_all(ast, *c))).then(|| self.before(key, node));
                union(cases.iter().map(|c| end(*c)).chain(rest))
            }
            P::Assert => match ast.children(node).next() {
                Some(test) => self.refined(&k, &data, self.before(key, node), test, true),
                None => self.before(key, node),
            },
            _ => {
                let bound = k.spots.iter().rev().find(|s| contains(ast, node, **s) && !matches!(bind_of(ast, **s), Bind::Other));
                bound.map_or_else(|| self.before(key, node), |spot| self.given_at(&k, &data, *spot))
            }
        }
    }

    /// What a key holds where its scope starts: a parameter's value, or nothing. @param k: the key; @param data: its file.
    fn start(&self, k: &Key, data: &PyFile) -> Ty {
        let ast = &data.ast;
        if k.owner != k.scope {
            let mut names = k.path.split('.');
            let object = self.value_of(k.file, data, (k.owner, names.next().unwrap_or("")), k.scope, outermost_function(ast, k.scope, k.owner).or(Some(k.scope)));
            return names.fold(object, |ty, name| self.member(&ty, name));
        }
        let bound = k.spots.iter().find(|s| match bind_of(ast, **s) {
            Bind::Parameter(_) => true,
            Bind::Loop(clause) => ast.kind(clause) == P::ForIn,
            _ => false,
        });
        bound.map_or(Ty::Never, |spot| self.given_at(k, data, *spot))
    }

    /// What a key holds after one of its bindings. @param k: the key; @param data: its file; @param spot: what is bound: the variable, or a member on the way to the key's.
    fn given_at(&self, k: &Key, data: &PyFile, spot: Id) -> Ty {
        if bind_of(&data.ast, spot) == Bind::Deleted {
            return Ty::Never;
        }
        let ty = self.answer(Ask::Bound(At { file: k.file, node: spot }));
        let bound = path_of(&data.ast, spot).unwrap_or_default();
        let rest = k.path.get(bound.len()..).unwrap_or("");
        rest.split('.').filter(|name| !name.is_empty()).fold(ty, |ty, name| self.member(&ty, name))
    }

    /// What a test tells about a key. Only a test that names the key, or gives it a value, tells anything. @param k: the key; @param data: its file; @param ty: what it is before; @param test: the test; @param truth: how it came out.
    fn refined(&self, k: &Key, data: &PyFile, ty: Ty, test: Id, truth: bool) -> Ty {
        let ast = &data.ast;
        if !k.spots.iter().any(|s| contains(ast, test, *s)) {
            return ty;
        }
        match ast.kind(test) {
            P::Paren => ast.children(test).next().map_or(ty.clone(), |inner| self.refined(k, data, ty, inner, truth)),
            P::Not => ast.children(test).next().map_or(ty.clone(), |inner| self.refined(k, data, ty, inner, !truth)),
            P::Boolean => {
                let (Some(left), Some(right)) = (ast.child(test, Field::Left), ast.child(test, Field::Right)) else { return ty };
                let is_and = ast.has(test, P::WordAnd);
                let both = self.refined(k, data, self.refined(k, data, ty.clone(), left, is_and), right, truth);
                if truth == is_and { both } else { union([self.refined(k, data, ty, left, !is_and), both]) }
            }
            P::Walrus => {
                let is_key = ast.child(test, Field::Name).is_some_and(|n| ast.text(n) == &*k.path);
                match ast.child(test, Field::Value) {
                    Some(value) if is_key => self.expr(At { file: k.file, node: value }),
                    Some(value) => self.refined(k, data, ty, value, truth),
                    None => ty,
                }
            }
            _ => {
                let ty = match k.spots.iter().rev().find(|s| contains(ast, test, **s) && matches!(bind_of(ast, **s), Bind::Walrus(_))) {
                    Some(spot) => self.given_at(k, data, *spot),
                    None => ty,
                };
                self.told_apart(k.file, data, ty, test, truth, &|node| path_of(ast, node).as_deref() == Some(&*k.path) || is_walrus_of(ast, node, &k.path))
            }
        }
    }
}

/// Whether an expression is `(name := …)`. @param ast: the tree; @param node: the expression; @param name: the name.
fn is_walrus_of(ast: &Ast, node: Id, name: &str) -> bool {
    match ast.kind(node) {
        P::Paren => ast.children(node).next().is_some_and(|inner| is_walrus_of(ast, inner, name)),
        P::Walrus => ast.child(node, Field::Name).is_some_and(|n| ast.text(n) == name),
        _ => false,
    }
}

/// Where a path may change in a scope or be told apart, in order, each with whether that is about the path itself or a member on the way to it.
/// What a function binds with `global` is not bound where the function stands. @param data: the file; @param scopes: the scope whose code is followed, and the one that binds the first name; @param path: the path.
fn spots_of(data: &PyFile, scopes: (Id, Id), path: &str) -> Vec<(Id, bool)> {
    let ast = &data.ast;
    let (scope, owner) = scopes;
    // @param node: a node of the file.
    let runs_here = |node: Id| contains(ast, scope, node) && outermost_function(ast, node, scope).is_none();
    let mut names = path.split('.');
    let root = names.next().unwrap_or("");
    let mut out: Vec<(Id, bool)> = data.bindings(owner, root).filter(|id| runs_here(*id)).map(|id| (id, false)).collect();
    // @param node: a use of the first name.
    let is_here = |node: Id| data.scope_of(root, node) == Some(owner) && runs_here(node);
    for name in names {
        let given = data.given(name).iter().filter(|node| {
            let own = path_of(ast, **node);
            own.is_some_and(|own| path.strip_prefix(own.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
        });
        out.extend(given.filter(|node| root_of(ast, **node).is_some_and(is_here)).map(|node| (*node, true)));
    }
    for node in data.tested(root) {
        let mut whole = *node;
        while ast.kind(ast.parent(whole)) == P::Attribute {
            whole = ast.parent(whole);
        }
        if path_of(ast, whole).as_deref() == Some(path) && is_here(*node) {
            out.push((*node, true));
        }
    }
    out.sort_unstable();
    out.dedup_by_key(|(id, _)| *id);
    out
}

/// Whether a node's own scope is a function's. @param ast: the tree; @param scope: the scope.
pub(super) fn is_function_scope(ast: &Ast, scope: Id) -> bool {
    is_scope(ast.kind(scope)) && !matches!(ast.kind(scope), P::Module | P::Class)
}
