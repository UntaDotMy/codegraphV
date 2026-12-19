//! Upstream 19f906a7 (#3378): a local holding a required module's call result is not the module.
//! Ported from `__tests__/require-call-result.test.ts`; member-called and default-export cases added.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

/// Index `files` in a fresh project. @param files: relative paths and contents.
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

/// `caller -> file:qualifiedName` for every calls edge out of `file`. @param cg: graph; @param file: source file.
fn calls_from(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut out: Vec<String> = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .filter(|n| n.file_path == file)
        .flat_map(|n| {
            cg.get_outgoing_edges(&n.id)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == EdgeKind::Calls)
                .map(|e| {
                    let t = cg.get_node(&e.target).unwrap().unwrap();
                    format!("{} -> {}:{}", n.name, t.file_path, t.qualified_name)
                })
                .collect::<Vec<_>>()
        })
        .collect();
    out.sort();
    out
}

#[test]
fn call_result_members_are_no_calls_of_the_factory() {
    let (_dir, cg) = index(&[
        ("app.js", "'use strict'\nfunction app (opts) {\n  const instance = { get () {}, listen () {} }\n  return instance\n}\nmodule.exports = app\n"),
        ("test/a.test.js", "'use strict'\nconst App = require('../app')\nfunction one () { const server = require('../app')(); server.get('/'); server.listen() }\nfunction two () { const server = App(); server.get('/') }\n"),
    ]);
    assert_eq!(calls_from(&cg, "test/a.test.js"), ["two -> app.js:app"]);
}

#[test]
fn call_result_is_typed_by_what_the_module_function_returns() {
    let (_dir, cg) = index(&[
        ("factory.js", "class Server {\n  listen () { return 1 }\n}\nfunction create () { return new Server() }\nmodule.exports = create\n"),
        ("use.js", "const srv = require('./factory')()\nfunction run () { return srv.listen() }\nmodule.exports = run\n"),
        ("other.js", "class Decoy {\n  listen () { return 2 }\n}\nmodule.exports = Decoy\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), ["run -> factory.js:Server::listen"]);
}

#[test]
fn default_export_factory_types_its_call_result() {
    let (_dir, cg) = index(&[
        ("factory.js", "class Server {\n  listen () { return 1 }\n}\nexport default function create () { return new Server() }\n"),
        ("use.js", "const srv = require('./factory')()\nfunction run () { return srv.listen() }\nmodule.exports = run\n"),
        ("other.js", "class Decoy {\n  listen () { return 2 }\n}\nmodule.exports = Decoy\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), ["run -> factory.js:Server::listen"]);
}

#[test]
fn member_call_result_is_not_the_module_member() {
    let (_dir, cg) = index(&[
        ("factory.js", "class Server {\n  listen () { return 1 }\n}\nfunction create () { return new Server() }\nmodule.exports = { create }\n"),
        ("use.js", "const srv = require('./factory').create()\nfunction run () { return srv.listen() }\nmodule.exports = run\n"),
        ("other.js", "class Decoy {\n  listen () { return 2 }\n}\nmodule.exports = Decoy\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new());
}

#[test]
fn package_call_result_stays_bound_to_the_package() {
    let (_dir, cg) = index(&[
        ("package.json", "{\"name\":\"app\",\"dependencies\":{\"debug\":\"^4.0.0\"}}"),
        ("log.js", "const debug = require('debug')('app')\nfunction log () { debug('x') }\nmodule.exports = log\n"),
        ("mine.js", "function debug (m) { return m }\nmodule.exports = debug\n"),
    ]);
    assert_eq!(calls_from(&cg, "log.js"), Vec::<String>::new());
}
