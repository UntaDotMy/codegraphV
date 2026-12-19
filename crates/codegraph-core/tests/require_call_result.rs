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

const SERVER: &str = "class Server {\n  listen () { return 1 }\n}\n";
const DECOY: &str = "class Decoy {\n  listen () { return 2 }\n}\nmodule.exports = Decoy\n";
const USE: &str = "function run () { return srv.listen() }\nmodule.exports = run\n";

#[test]
fn false_typing_cases_abstain() {
    let factory = format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("other.js", DECOY),
        ("nested.js", &format!("{SERVER}function create () {{\n  function inner () {{ return new Server() }}\n  return makeThing()\n}}\nmodule.exports = create\n")),
        ("use-nested.js", &format!("const srv = require('./nested')()\n{USE}")),
        ("conditional.js", &format!("{SERVER}function create (x) {{\n  if (x) {{ return new Server() }}\n  return makeThing()\n}}\nmodule.exports = create\n")),
        ("use-conditional.js", &format!("const srv = require('./conditional')()\n{USE}")),
        ("string.js", &format!("{SERVER}function create () {{\n  const s = '; return new Server()'\n  return makeThing()\n}}\nmodule.exports = create\n")),
        ("use-string.js", &format!("const srv = require('./string')()\n{USE}")),
        ("comment.js", &format!("{SERVER}function create () {{\n  /* return new Server() */\n  return makeThing()\n}}\nmodule.exports = create\n")),
        ("use-comment.js", &format!("const srv = require('./comment')()\n{USE}")),
        ("overwritten.js", &format!("{factory}module.exports = makeThing\n")),
        ("use-overwritten.js", &format!("const srv = require('./overwritten')()\n{USE}")),
        ("use-reassign.js", &format!("let srv = require('./factory')()\nsrv = makeThing()\n{USE}")),
        ("use-asi-template.js", &format!("const srv = require('./factory')()\n`tag`\n{USE}")),
        ("use-whole-or.js", &format!("const srv = require('./factory')() || makeThing()\n{USE}")),
        ("use-conditional-decl.js", &format!("const srv = flag ? require('./factory')() : makeThing()\n{USE}")),
        ("factory-reassigned.js", &format!("{SERVER}function create () {{ return new Server() }}\ncreate = makeThing\nmodule.exports = create\n")),
        ("use-factory-reassigned.js", &format!("const srv = require('./factory-reassigned')()\n{USE}")),
        ("async.js", &format!("{SERVER}async function create () {{ return new Server() }}\nmodule.exports = create\n")),
        ("use-async.js", &format!("const srv = require('./async')()\n{USE}")),
        ("member.js", &format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = {{ create }}\n")),
        ("use-member-optional.js", &format!("const srv = require('./member')?.create?.()\n{USE}")),
        ("use-member-comment.js", &format!("const srv = require('./member') /*c*/ .create /*c*/ ()\n{USE}")),
        ("use-destructured-optional.js", "const { listen } = require('./factory')?.()\nfunction run () { return listen() }\nmodule.exports = run\n"),
        ("package.json", "{\"name\":\"app\",\"dependencies\":{\"debug\":\"^4.0.0\"}}"),
        ("mine.js", "function debug (m) { return m }\nmodule.exports = debug\n"),
        ("use-package-optional.js", "const debug = require('debug')?.('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-package-comment.js", "const debug = require('debug') /*c*/ ('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
    ]);
    for file in [
        "use-nested.js",
        "use-conditional.js",
        "use-string.js",
        "use-comment.js",
        "use-overwritten.js",
        "use-reassign.js",
        "use-asi-template.js",
        "use-whole-or.js",
        "use-conditional-decl.js",
        "use-factory-reassigned.js",
        "use-async.js",
        "use-member-optional.js",
        "use-member-comment.js",
        "use-destructured-optional.js",
        "use-package-optional.js",
        "use-package-comment.js",
    ] {
        assert_eq!(calls_from(&cg, file), Vec::<String>::new(), "{file}");
    }
}

#[test]
fn called_require_variants_type_from_the_factory() {
    let factory = format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("other.js", DECOY),
        ("use-optional.js", &format!("const srv = require('./factory')?.()\n{USE}")),
        ("use-comment-before.js", &format!("const srv = require('./factory') /*c*/ ()\n{USE}")),
        ("use-comment-after.js", &format!("const srv = require('./factory')() /*c*/;\n{USE}")),
        ("use-multiline.js", &format!("const srv = require('./factory')(\n1,\n2,\n3,\n4,\n5,\n6,\n7,\n8,\n9)\n{USE}")),
        ("use-await.js", "async function run () {\n  const srv = await require('./factory')()\n  return srv.listen()\n}\nmodule.exports = run\n"),
        ("reexport.js", "module.exports = require('./factory')\n"),
        ("use-reexport.js", &format!("const srv = require('./reexport')()\n{USE}")),
        ("arrow.js", &format!("{SERVER}module.exports = () => new Server()\n")),
        ("use-arrow.js", &format!("const srv = require('./arrow')()\n{USE}")),
        ("function-export.js", &format!("{SERVER}module.exports = function () {{ return new Server() }}\n")),
        ("use-function-export.js", &format!("const srv = require('./function-export')()\n{USE}")),
        ("helper.js", &format!("{SERVER}function create () {{\n  function inner () {{ return makeThing() }}\n  return new Server()\n}}\nmodule.exports = create\n")),
        ("use-helper.js", &format!("const srv = require('./helper')()\n{USE}")),
        ("factory-ts.ts", &format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n")),
        ("use-satisfies.ts", &format!("const srv = require('./factory-ts')() satisfies object\n{USE}")),
        ("use-plain.js", "const create = require('./factory')\nfunction run () { return create() }\nmodule.exports = run\n"),
    ]);
    for (file, target) in [
        ("use-optional.js", "factory.js:Server::listen"),
        ("use-comment-before.js", "factory.js:Server::listen"),
        ("use-comment-after.js", "factory.js:Server::listen"),
        ("use-multiline.js", "factory.js:Server::listen"),
        ("use-await.js", "factory.js:Server::listen"),
        ("use-reexport.js", "factory.js:Server::listen"),
        ("use-arrow.js", "arrow.js:Server::listen"),
        ("use-function-export.js", "function-export.js:Server::listen"),
        ("use-helper.js", "helper.js:Server::listen"),
        ("use-satisfies.ts", "factory-ts.ts:Server::listen"),
        ("use-plain.js", "factory.js:create"),
    ] {
        assert_eq!(calls_from(&cg, file), [format!("run -> {target}")], "{file}");
    }
}
