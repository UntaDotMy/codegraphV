//! Upstream 3b860721 (their #3386): a JS/TS call written on `this` reads a property of the object,
//! never a lexical binding. The extractor records `this.cast(x)` by the bare name `cast`, and such a
//! call skips the file's imports, so name matching reached the file's own
//! `const cast = require('./cast')`, or another file's `function validate`. A function assigned to a
//! property (`app.set = function set (…)`) is a property, and `this.set()` still reaches it.
//! Ported from `__tests__/js-this-call-binding.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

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

/// `L<line> <kind> <qualified name>@<file>:<start line>` of every `calls` edge out of the file's
/// nodes (the file itself included), sorted.
fn calls_from(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut out: Vec<String> = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .filter(|n| n.file_path == file)
        .flat_map(|n| cg.get_outgoing_edges(&n.id).unwrap())
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("L{} {} {}@{}:{}", e.line.unwrap_or(0), t.kind.as_str(), t.qualified_name, t.file_path, t.start_line)
        })
        .collect();
    out.sort();
    out
}

/// Every file whose calls differ, reported together.
fn check(cg: &CodeGraph, cases: &[(&str, &[&str])]) {
    let misses: Vec<String> = cases
        .iter()
        .filter_map(|(file, want)| {
            let got = calls_from(cg, file);
            (got != *want).then(|| format!("{file}: got {got:?}, want {want:?}"))
        })
        .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn leaves_mongoose_s_this_cast_off_the_file_s_require_binding() {
    let (_dir, cg) = index(&[
        ("lib/cast.js", "module.exports = function cast (obj) { return obj }\n"),
        ("lib/query.js", "'use strict'\nconst cast = require('./cast')\nfunction Query () { this.model = null }\nQuery.prototype.cast = function (model) { return cast(model) }\nQuery.prototype._castConditions = function () { return this.cast(this.model) }\nmodule.exports = Query\n"),
        ("lib/widget.js", "const cast = require('./cast')\nclass Widget {\n  run () { return this.cast(1) }\n  build () { return cast(2) }\n}\nmodule.exports = Widget\n"),
    ]);
    check(
        &cg,
        &[
            ("lib/query.js", &["L4 function cast@lib/cast.js:1", "L5 method Query::cast@lib/query.js:4"]),
            ("lib/widget.js", &["L4 function cast@lib/cast.js:1"]),
        ],
    );
}

#[test]
fn takes_no_declared_function_or_local_binding_for_this_m_in_this_file_or_another() {
    let (_dir, cg) = index(&[
        ("lib/validation.js", "function validate (s) { return !!s }\nmodule.exports = { validate }\n"),
        ("lib/hooks.js", "const { validate } = require('./validation')\nclass Hooks {\n  add (fn) { this.validate(fn); return validate(fn) }\n}\nmodule.exports = Hooks\n"),
        ("src/finder.ts", "const makeFinder = () => (q: string) => [q]\nconst findAll = makeFinder()\nexport const helper = (x: number) => x\nexport class Repo {\n  list () { return this.findAll('x') }\n  twice () { return this.helper(2) }\n  plain () { return findAll('y') }\n}\n"),
    ]);
    check(
        &cg,
        &[
            ("lib/hooks.js", &["L3 function validate@lib/validation.js:1"]),
            ("src/finder.ts", &["L2 function makeFinder@src/finder.ts:1", "L7 constant findAll@src/finder.ts:2"]),
        ],
    );
}

#[test]
fn still_reaches_a_function_assigned_to_a_property_and_a_class_member() {
    let (_dir, cg) = index(&[
        ("lib/app.js", "var set = require('./set')\nvar app = exports = module.exports = {}\napp.set = function set (setting, val) { return this }\napp.enable = function enable (setting) { return this.set(setting, true) }\nclass Settings {\n  get (k) { return k }\n  load () { return this.get('a') }\n}\n"),
        ("lib/set.js", "module.exports = function set (o, k, v) { o[k] = v }\n"),
        ("lib/instance.js", "function build () {\n  const fastify = {}\n  fastify.ready = ready\n  fastify.inject = inject\n  function ready (cb) { return cb }\n  function inject (cb) { return this.ready(cb) }\n  return fastify\n}\nmodule.exports = build\n"),
    ]);
    check(
        &cg,
        &[
            ("lib/app.js", &["L4 function set@lib/app.js:3", "L7 method Settings::get@lib/app.js:6"]),
            ("lib/instance.js", &["L6 function build::ready@lib/instance.js:5"]),
        ],
    );
}
