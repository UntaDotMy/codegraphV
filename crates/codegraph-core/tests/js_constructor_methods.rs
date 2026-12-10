//! Upstream bb0f254e (their #2966, #3380): the classic JavaScript ways to give a constructor its
//! methods, `Hooks.prototype.validate = function () {…}`, `Hooks.create = function () {…}` and
//! `module.exports = { inspect () {…} }`, had no node: the calls inside were credited to the file,
//! and a `this.validate()` between them linked by bare name to whatever else in the project is called
//! `validate`. A function assigned to `Ctor.prototype.m` or `Ctor.m`, `Ctor` a function or class the
//! same scope declares, is method `m` of `Ctor` (static for `Ctor.m`), and the members of
//! `module.exports = {…}` are the module's exported functions (`module.exports::m`). `this.m()` in
//! any of them means the owner's own `m`, and `Ctor.m()` / `require('./x').m()` from another file
//! reach them. Ported from `__tests__/js-prototype-methods.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, Node, NodeKind};
use std::fs;

/// The issue's files, as written there.
const ISSUE: &[(&str, &str)] = &[
    ("lib/hooks.js", "'use strict'\nfunction Hooks () { this.list = [] }\nHooks.prototype.validate = function (hook, fn) { return typeof fn === 'function' }\nHooks.prototype.add = function (hook, fn) {\n  this.validate(hook, fn)                       // line 5\n  this.list.push(fn)\n}\nmodule.exports = Hooks\n"),
    ("lib/validation.js", "function validate (schema, data) { return true }\nmodule.exports = { validate }\n"),
    ("lib/reply.js", "function Reply () {}\nReply.prototype.getHeader = function (k) { return k }\nReply.prototype.send = function () { return this.getHeader('content-type') }   // line 3\nmodule.exports = Reply\n"),
    ("lib/types.d.ts", "export interface FastifyReply { getHeader(key: string): string | undefined; }\n"),
    ("lib/model.js", "function Model () {}\nModel.insertMany = async function insertMany (arr) { return arr }\nModel.init = function init () { return Model.insertMany([]) }\nmodule.exports = Model\n"),
    ("lib/other.js", "class Cast { init () { return 1 } insertMany () { return 2 } }\n"),
    ("test/model.test.js", "const Model = require('../lib/model')\nasync function t () { await Model.init(); await Model.insertMany([1]) }\n"),
    ("lib/context.js", "module.exports = {\n  inspect () { return this.toJSON() },\n  toJSON () { return {} }\n}\n"),
    ("lib/application.js", "class Application { toJSON () { return { app: 1 } } }\nmodule.exports = Application\n"),
];

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

fn named(cg: &CodeGraph, f: impl Fn(&Node) -> bool) -> Vec<Node> {
    cg.get_all_nodes().unwrap().into_iter().filter(|n| f(n)).collect()
}

/// The one node with this qualified name.
fn node(cg: &CodeGraph, qn: &str) -> Node {
    let found = named(cg, |n| n.qualified_name == qn);
    assert_eq!(found.len(), 1, "{qn}: {:?}", found.iter().map(|n| (&n.kind, &n.file_path)).collect::<Vec<_>>());
    found.into_iter().next().unwrap()
}

/// `qualifiedName@file` at the other end of a node's `calls` edges, sorted.
fn callees(cg: &CodeGraph, qn: &str) -> Vec<String> {
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&node(cg, qn).id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("{}@{}", t.qualified_name, t.file_path)
        })
        .collect();
    out.sort();
    out
}

/// Every caller whose callees differ, reported together.
fn check(cg: &CodeGraph, cases: &[(&str, &[&str])]) -> Vec<String> {
    cases
        .iter()
        .filter_map(|(qn, want)| {
            let got = if named(cg, |n| n.qualified_name == *qn).len() == 1 { callees(cg, qn) } else { vec![format!("<{} nodes>", named(cg, |n| n.qualified_name == *qn).len())] };
            (got != *want).then(|| format!("{qn}: got {got:?}, want {want:?}"))
        })
        .collect()
}

#[test]
fn indexes_the_issue_s_methods_on_their_constructors_and_links_the_calls_between_them_there() {
    let (_dir, cg) = index(ISSUE);
    let mut misses: Vec<String> = Vec::new();
    for (qn, is_static) in [
        ("Hooks::validate", false),
        ("Hooks::add", false),
        ("Reply::getHeader", false),
        ("Reply::send", false),
        ("Model::insertMany", true),
        ("Model::init", true),
    ] {
        let found = named(&cg, |n| n.qualified_name == qn);
        let [method] = found.as_slice() else {
            misses.push(format!("{qn}: {} nodes", found.len()));
            continue;
        };
        if method.kind != NodeKind::Method || method.is_static.unwrap_or(false) != is_static {
            misses.push(format!("{qn}: kind {:?}, static {:?}", method.kind, method.is_static));
        }
        // Contained by the constructor, as a class contains its methods.
        let owner: Vec<String> = cg
            .get_incoming_edges(&method.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Contains)
            .map(|e| cg.get_node(&e.source).unwrap().unwrap().qualified_name)
            .collect();
        if owner != [qn.split("::").next().unwrap()] {
            misses.push(format!("{qn}: contained by {owner:?}"));
        }
    }
    if named(&cg, |n| n.qualified_name == "Model::insertMany").first().and_then(|n| n.is_async) != Some(true) {
        misses.push("Model::insertMany is not async".into());
    }
    misses.extend(check(
        &cg,
        &[
            ("Hooks::add", &["Hooks::validate@lib/hooks.js"]),
            ("Reply::send", &["Reply::getHeader@lib/reply.js"]),
            ("Model::init", &["Model::insertMany@lib/model.js"]),
            ("t", &["Model::init@lib/model.js", "Model::insertMany@lib/model.js"]),
            ("module.exports::inspect", &["module.exports::toJSON@lib/context.js"]),
        ],
    ));
    // The module's object owns its members, and `this.toJSON()` is its own.
    for qn in ["module.exports::inspect", "module.exports::toJSON"] {
        let found = named(&cg, |n| n.qualified_name == qn);
        if found.len() != 1 || found[0].kind != NodeKind::Function || found[0].is_exported != Some(true) {
            misses.push(format!("{qn}: {:?}", found.iter().map(|n| (n.kind, n.is_exported)).collect::<Vec<_>>()));
        }
    }
    // Nothing is credited to the files any more.
    for file in ["lib/hooks.js", "lib/reply.js", "lib/context.js"] {
        let calls: Vec<String> = named(&cg, |n| n.kind == NodeKind::File && n.file_path == file)
            .iter()
            .flat_map(|f| cg.get_outgoing_edges(&f.id).unwrap())
            .filter(|e| e.kind == EdgeKind::Calls)
            .map(|e| cg.get_node(&e.target).unwrap().unwrap().qualified_name)
            .collect();
        if !calls.is_empty() {
            misses.push(format!("{file} calls {calls:?}"));
        }
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn takes_every_function_shape_and_a_constructor_in_a_wrapper_or_factory_scope() {
    let (_dir, cg) = index(&[
        ("lib/queue.js", "(function (root) {\n  function Queue () { this.items = []; this.reset() }\n  Queue.prototype.reset = function () { this.items = [] }\n  Queue.prototype.push = async function (x) { this.items.push(x); return this.size() }\n  Queue.prototype.size = () => 0\n  Queue.prototype.drain = function* () { yield 1 }\n  Queue.from = function build (list) { return new Queue() }\n  root.Queue = Queue\n})(this)\n"),
        ("lib/factory.js", "function makeStack () {\n  function Stack () {}\n  Stack.prototype.peek = function () { return this.top() }\n  Stack.prototype.top = function () { return 1 }\n  return Stack\n}\nclass Widget {}\nWidget.prototype.render = function () { return 1 }\nWidget.create = function () { return new Widget() }\nmodule.exports = { makeStack, Widget }\n"),
    ]);
    let mut misses: Vec<String> = Vec::new();
    for qn in [
        "Queue::reset",
        "Queue::push",
        "Queue::size",
        "Queue::drain",
        "Queue::from",
        "makeStack::Stack::peek",
        "makeStack::Stack::top",
        "Widget::render",
        "Widget::create",
    ] {
        let found = named(&cg, |n| n.qualified_name == qn);
        if found.len() != 1 || found[0].kind != NodeKind::Method {
            misses.push(format!("{qn}: {:?}", found.iter().map(|n| n.kind).collect::<Vec<_>>()));
        }
    }
    // The static is named by the property callers use, not the expression's own name.
    if !named(&cg, |n| n.name == "build").is_empty() {
        misses.push("a node named build".into());
    }
    misses.extend(check(
        &cg,
        &[
            ("Queue::push", &["Queue::size@lib/queue.js"]),
            // The constructor's own `this.reset()` is its method.
            ("Queue", &["Queue::reset@lib/queue.js"]),
            ("makeStack::Stack::peek", &["makeStack::Stack::top@lib/factory.js"]),
        ],
    ));
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn leaves_other_assignment_targets_as_they_were() {
    let (_dir, cg) = index(&[
        ("lib/app.js", "const EventEmitter = require('events')\nvar app = exports = module.exports = {}\napp.use = function use (fn) { return fn }\nexports.handle = function (req) { return req }\nEventEmitter.prototype.patched = function () { return 1 }\nLater.prototype.early = function () { return 1 }\nfunction Later () {}\nLater.prototype['computed'] = function () { return 1 }\nLater.prototype = { literal () { return 1 } }\n"),
    ]);
    let mut misses: Vec<String> = Vec::new();
    // An object's member, a CommonJS export and an imported constructor keep the shape they had: a
    // function named by its expression or export.
    for qn in ["use", "handle"] {
        let found = named(&cg, |n| n.qualified_name == qn);
        if found.len() != 1 || found[0].kind != NodeKind::Function {
            misses.push(format!("{qn}: {:?}", found.iter().map(|n| n.kind).collect::<Vec<_>>()));
        }
    }
    for name in ["patched", "early", "computed", "literal"] {
        let found = named(&cg, |n| n.name == name);
        if !found.is_empty() {
            misses.push(format!("{name}: {:?}", found.iter().map(|n| (n.kind, &n.qualified_name)).collect::<Vec<_>>()));
        }
    }
    let later: Vec<NodeKind> = named(&cg, |n| n.name == "Later").iter().map(|n| n.kind).collect();
    if later != [NodeKind::Function] {
        misses.push(format!("Later: {later:?}"));
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn reaches_a_constructor_s_statics_and_the_module_object_s_members_from_another_file() {
    let (_dir, cg) = index(&[
        ("lib/hooks.js", "function Hooks () {}\nHooks.create = function () { return new Hooks() }\nHooks.prototype.add = function () { return 1 }\nmodule.exports = Hooks\n"),
        ("lib/context.js", "const proto = module.exports = {\n  inspect () { return 1 },\n  toJSON () { return {} }\n}\n"),
        ("lib/app.js", "const Hooks = require('./hooks')\nconst context = require('./context')\nconst { inspect } = require('./context')\nfunction run () {\n  Hooks.create()\n  context.toJSON()\n  return inspect()\n}\nmodule.exports = { run }\n"),
    ]);
    let mut misses = check(
        &cg,
        &[("run", &["Hooks::create@lib/hooks.js", "module.exports::inspect@lib/context.js", "module.exports::toJSON@lib/context.js"])],
    );
    // `const proto = module.exports = {…}`: the members exist and are exported, or the miss above
    // is extraction's, not resolution's.
    for qn in ["module.exports::inspect", "module.exports::toJSON"] {
        let found = named(&cg, |n| n.qualified_name == qn && n.file_path == "lib/context.js");
        if found.len() != 1 || found[0].is_exported != Some(true) {
            misses.push(format!("{qn}: {:?}", found.iter().map(|n| (n.kind, n.is_exported)).collect::<Vec<_>>()));
        }
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn keeps_this_m_on_the_constructor_s_own_m_where_the_file_also_imports_an_m() {
    let (_dir, cg) = index(&[
        ("lib/validation.js", "function validate (s) { return !!s }\nmodule.exports = { validate }\n"),
        ("lib/schemas.js", "const { validate } = require('./validation')\nfunction Schemas () {}\nSchemas.prototype.validate = function (s) { return validate(s) }\nSchemas.prototype.add = function (s) { return this.validate(s) }\nmodule.exports = Schemas\n"),
    ]);
    let misses = check(
        &cg,
        &[
            ("Schemas::add", &["Schemas::validate@lib/schemas.js"]),
            // A bare call is still the import's.
            ("Schemas::validate", &["validate@lib/validation.js"]),
        ],
    );
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}
