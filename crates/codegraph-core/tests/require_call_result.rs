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
        ("use-receiver-destructure.js", &format!("let srv = require('./factory')()\n;({{srv}} = obj)\n{USE}")),
        ("use-receiver-array-destructure.js", &format!("let srv = require('./factory')()\n[srv] = [makeThing()]\n{USE}")),
        ("use-receiver-forof-destructure.js", &format!("let srv = require('./factory')()\nfor ({{srv}} of items) {{}}\n{USE}")),
        ("factory-destructure.js", &format!("{SERVER}function create () {{ return new Server() }}\n[create] = [makeThing]\nmodule.exports = create\n")),
        ("use-factory-destructure.js", &format!("const srv = require('./factory-destructure')()\n{USE}")),
        ("factory-forof.js", &format!("{SERVER}function create () {{ return new Server() }}\nfor (create of items) {{}}\nmodule.exports = create\n")),
        ("use-factory-forof.js", &format!("const srv = require('./factory-forof')()\n{USE}")),
        ("param-shadow.js", &format!("{SERVER}function create (Server) {{ return new Server() }}\nmodule.exports = create\n")),
        ("use-param-shadow.js", &format!("const srv = require('./param-shadow')()\n{USE}")),
        ("local-shadow.js", &format!("{SERVER}class Other {{\n  listen () {{ return 9 }}\n}}\nfunction create () {{ const Server = Other; return new Server() }}\nmodule.exports = create\n")),
        ("use-local-shadow.js", &format!("const srv = require('./local-shadow')()\n{USE}")),
        ("class-reassigned.js", &format!("{SERVER}class Other {{\n  listen () {{ return 9 }}\n}}\nfunction create () {{ return new Server() }}\nServer = Other\nmodule.exports = create\n")),
        ("use-class-reassigned.js", &format!("const srv = require('./class-reassigned')()\n{USE}")),
        ("unknown.js", "function create () { return makeThing() }\nmodule.exports = create\n"),
        ("use-comment-eq-unknown.js", &format!("const srv = /*c*/ require('./unknown')()\n{USE}")),
        ("use-head-over32-unknown.js", &format!("const srv =\n{}\nrequire('./unknown')()\n{USE}", "\n".repeat(40))),
        ("factory-as.ts", &factory),
        ("use-as.ts", &format!("const srv = require('./factory-as')() as unknown as Decoy\n{USE}")),
        ("package.json", "{\"name\":\"app\",\"dependencies\":{\"debug\":\"^4.0.0\"}}"),
        ("mine.js", "function debug (m) { return m }\nmodule.exports = debug\n"),
        ("use-package-comment-eq.js", "const debug = /*c*/ require('debug')('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-package-optional.js", "const debug = require('debug')?.('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-package-comment.js", "const debug = require('debug') /*c*/ ('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-receiver-rest-object.js", &format!("let srv = require('./factory')()\n;({{...srv}} = obj)\n{USE}")),
        ("use-receiver-rest-array.js", &format!("let srv = require('./factory')()\n[...srv] = items\n{USE}")),
        ("use-receiver-rest-forof.js", &format!("let srv = require('./factory')()\nfor ({{...srv}} of items) {{}}\n{USE}")),
        ("use-receiver-rest-nested.js", &format!("let srv = require('./factory')()\n;({{a: {{...srv}}}} = obj)\n{USE}")),
        ("factory-rest-object.js", &format!("{SERVER}function create () {{ return new Server() }}\n;({{...create}} = obj)\nmodule.exports = create\n")),
        ("use-factory-rest-object.js", &format!("const srv = require('./factory-rest-object')()\n{USE}")),
        ("factory-rest-array.js", &format!("{SERVER}function create () {{ return new Server() }}\n[...create] = items\nmodule.exports = create\n")),
        ("use-factory-rest-array.js", &format!("const srv = require('./factory-rest-array')()\n{USE}")),
        ("factory-rest-forof.js", &format!("{SERVER}function create () {{ return new Server() }}\nfor ({{...create}} of items) {{}}\nmodule.exports = create\n")),
        ("use-factory-rest-forof.js", &format!("const srv = require('./factory-rest-forof')()\n{USE}")),
        ("class-rest-object.js", &format!("{SERVER}function create () {{ return new Server() }}\n;({{...Server}} = obj)\nmodule.exports = create\n")),
        ("use-class-rest-object.js", &format!("const srv = require('./class-rest-object')()\n{USE}")),
        ("class-rest-array.js", &format!("{SERVER}function create () {{ return new Server() }}\n[...Server] = items\nmodule.exports = create\n")),
        ("use-class-rest-array.js", &format!("const srv = require('./class-rest-array')()\n{USE}")),
        ("use-receiver-rest-param.js", &format!("const srv = require('./factory')()\nfunction run (...srv) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("use-receiver-rest-arrow.js", &format!("const srv = require('./factory')()\nconst run = (...srv) => srv.listen()\nmodule.exports = run\n")),
        ("class-rest-param.js", &format!("{SERVER}function create (...Server) {{ return new Server() }}\nmodule.exports = create\n")),
        ("use-class-rest-param.js", &format!("const srv = require('./class-rest-param')()\n{USE}")),
        ("class-rest-arrow.js", &format!("{SERVER}module.exports = (...Server) => new Server()\n")),
        ("use-class-rest-arrow.js", &format!("const srv = require('./class-rest-arrow')()\n{USE}")),
        ("use-comment-name-eq-unknown.js", &format!("const srv /*c*/ = require('./unknown')()\n{USE}")),
        ("use-comment-const-name-unknown.js", &format!("const /*c*/ srv = require('./unknown')()\n{USE}")),
        ("use-comment-let-name-unknown.js", &format!("let /*c*/ srv = require('./unknown')()\n{USE}")),
        ("use-comment-line-eq-unknown.js", &format!("const srv //c\n= require('./unknown')()\n{USE}")),
        ("use-comment-second-unknown.js", &format!("const a = 1, /*c*/ srv = require('./unknown')()\n{USE}")),
        ("use-template-unknown.js", &format!("const srv = require(`./unknown`)()\n{USE}")),
        ("use-template-expression.js", &format!("const srv = require(`./fact${{'ory'}}`)()\n{USE}")),
        ("use-package-template.js", "const debug = require(`debug`)('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-package-template-plain.js", "const debug = require(`debug`)\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-receiver-rest-param-comment.js", &format!("const srv = require('./factory')()\nfunction run (... /*c*/ srv) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("use-receiver-rest-arrow-comment.js", &format!("const srv = require('./factory')()\nconst run = (... /*c*/ srv) => srv.listen()\nmodule.exports = run\n")),
        ("use-receiver-rest-line-comment.js", &format!("const srv = require('./factory')()\nfunction run (... //c\nsrv) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("use-receiver-rest-ts-comment.ts", &format!("const srv = require('./factory')()\nfunction run (... /*c*/ srv: any[]) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("other-ts.ts", DECOY),
        ("use-pow-assign.js", &format!("let srv = require('./factory')()\nsrv **= makeThing()\n{USE}")),
        ("use-pow-assign-closure.js", &format!("let srv = require('./factory')()\nfunction reset () {{ srv **= makeThing() }}\n{USE}")),
        ("use-pow-assign-comment.js", &format!("let srv = require('./factory')()\nsrv /*c*/ **= makeThing()\n{USE}")),
        ("factory-pow.js", &format!("{SERVER}function create () {{ return new Server() }}\ncreate **= makeThing\nmodule.exports = create\n")),
        ("use-factory-pow.js", &format!("const srv = require('./factory-pow')()\n{USE}")),
        ("class-pow.js", &format!("{SERVER}function create () {{ return new Server() }}\nServer **= Other\nmodule.exports = create\n")),
        ("use-class-pow.js", &format!("const srv = require('./class-pow')()\n{USE}")),
        ("use-unsigned-shift-assign.js", &format!("let srv = require('./factory')()\nsrv >>>= makeThing()\n{USE}")),
        ("use-shift-right-assign.js", &format!("let srv = require('./factory')()\nsrv >>= makeThing()\n{USE}")),
        ("use-shift-left-assign.js", &format!("let srv = require('./factory')()\nsrv <<= makeThing()\n{USE}")),
        ("use-logical-and-assign.js", &format!("let srv = require('./factory')()\nsrv &&= makeThing()\n{USE}")),
        ("use-logical-or-assign.js", &format!("let srv = require('./factory')()\nsrv ||= makeThing()\n{USE}")),
        ("use-nullish-assign.js", &format!("let srv = require('./factory')()\nsrv ??= makeThing()\n{USE}")),
        ("use-multiply-assign.js", &format!("let srv = require('./factory')()\nsrv *= makeThing()\n{USE}")),
        ("class-rest-param-comment.js", &format!("{SERVER}function create (... /*c*/ Server) {{ return new Server() }}\nmodule.exports = create\n")),
        ("use-class-rest-param-comment.js", &format!("const srv = require('./class-rest-param-comment')()\n{USE}")),
        ("use-package-concat.js", "const debug = require('deb' + 'ug')('app')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("use-package-concat-plain.js", "const debug = require('deb' + 'ug')\nfunction run () { return debug('x') }\nmodule.exports = run\n"),
        ("unknown-member.js", "function create () { return makeThing() }\nmodule.exports = { create }\n"),
        ("use-concat-unknown.js", &format!("const srv = require('./unk' + 'nown')()\n{USE}")),
        ("use-concat-unknown-optional.js", &format!("const srv = require('./unk' + 'nown')?.()\n{USE}")),
        ("use-concat-unknown-comment.js", &format!("const srv = require('./unk' + 'nown') /*c*/ ()\n{USE}")),
        ("use-concat-unknown-await.js", "async function run () {\n  const srv = await require('./unk' + 'nown')()\n  return srv.listen()\n}\nmodule.exports = run\n"),
        ("use-concat-unknown-template.js", &format!("const srv = require(`./unk` + `nown`)()\n{USE}")),
        ("use-concat-unknown-triple.js", &format!("const srv = require('./un' + 'kno' + 'wn')()\n{USE}")),
        ("use-concat-member-unknown.js", &format!("const srv = require('./unknown-' + 'member').create()\n{USE}")),
        ("use-concat-bracket-unknown.js", &format!("const srv = require('./unknown-' + 'member')['create']()\n{USE}")),
        ("use-computed-unknown.js", &format!("const srv = require('./unk' + name)()\n{USE}")),
        ("use-variable-specifier.js", &format!("const srv = require(name)()\n{USE}")),
        ("use-ternary-specifier.js", &format!("const srv = require(flag ? './unknown' : './factory')()\n{USE}")),
        ("use-concat-empty-first-unknown.js", &format!("const srv = require('' + './unknown')()\n{USE}")),
        ("use-concat-paren-unknown.js", &format!("const srv = require(('./unk') + ('nown'))()\n{USE}")),
        ("use-concat-head-over32-unknown.js", &format!("const srv =\n{}\nrequire('./unk' + 'nown')()\n{USE}", "\n".repeat(40))),
        ("use-chain-bracket.js", "const x = require('./member')['create'].x\nfunction run () { return x() }\nmodule.exports = run\n"),
        ("use-chain-dot.js", "const x = require('./member').create.x\nfunction run () { return x() }\nmodule.exports = run\n"),
        ("use-chain-named-bracket.js", "const create = require('./member')['create'].x\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-chain-named-dot.js", "const create = require('./member').create.x\nfunction run () { return create() }\nmodule.exports = run\n"),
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
        "use-receiver-destructure.js",
        "use-receiver-array-destructure.js",
        "use-receiver-forof-destructure.js",
        "use-factory-destructure.js",
        "use-factory-forof.js",
        "use-param-shadow.js",
        "use-local-shadow.js",
        "use-class-reassigned.js",
        "use-comment-eq-unknown.js",
        "use-head-over32-unknown.js",
        "use-as.ts",
        "use-package-comment-eq.js",
        "use-package-optional.js",
        "use-package-comment.js",
        "use-receiver-rest-object.js",
        "use-receiver-rest-array.js",
        "use-receiver-rest-forof.js",
        "use-receiver-rest-nested.js",
        "use-factory-rest-object.js",
        "use-factory-rest-array.js",
        "use-factory-rest-forof.js",
        "use-class-rest-object.js",
        "use-class-rest-array.js",
        "use-receiver-rest-param.js",
        "use-receiver-rest-arrow.js",
        "use-class-rest-param.js",
        "use-class-rest-arrow.js",
        "use-comment-name-eq-unknown.js",
        "use-comment-const-name-unknown.js",
        "use-comment-let-name-unknown.js",
        "use-comment-line-eq-unknown.js",
        "use-comment-second-unknown.js",
        "use-template-unknown.js",
        "use-template-expression.js",
        "use-package-template.js",
        "use-package-template-plain.js",
        "use-receiver-rest-param-comment.js",
        "use-receiver-rest-arrow-comment.js",
        "use-receiver-rest-line-comment.js",
        "use-receiver-rest-ts-comment.ts",
        "use-pow-assign.js",
        "use-pow-assign-closure.js",
        "use-pow-assign-comment.js",
        "use-factory-pow.js",
        "use-class-pow.js",
        "use-unsigned-shift-assign.js",
        "use-shift-right-assign.js",
        "use-shift-left-assign.js",
        "use-logical-and-assign.js",
        "use-logical-or-assign.js",
        "use-nullish-assign.js",
        "use-multiply-assign.js",
        "use-class-rest-param-comment.js",
        "use-package-concat.js",
        "use-package-concat-plain.js",
        "use-concat-unknown.js",
        "use-concat-unknown-optional.js",
        "use-concat-unknown-comment.js",
        "use-concat-unknown-await.js",
        "use-concat-unknown-template.js",
        "use-concat-unknown-triple.js",
        "use-concat-member-unknown.js",
        "use-concat-bracket-unknown.js",
        "use-computed-unknown.js",
        "use-variable-specifier.js",
        "use-ternary-specifier.js",
        "use-concat-empty-first-unknown.js",
        "use-concat-paren-unknown.js",
        "use-concat-head-over32-unknown.js",
    ] {
        assert_eq!(calls_from(&cg, file), Vec::<String>::new(), "{file}");
    }
    for (file, target) in [
        ("use-chain-bracket.js", "use-chain-bracket.js:x"),
        ("use-chain-dot.js", "use-chain-dot.js:x"),
        ("use-chain-named-bracket.js", "use-chain-named-bracket.js:create"),
        ("use-chain-named-dot.js", "use-chain-named-dot.js:create"),
    ] {
        assert_eq!(calls_from(&cg, file), [format!("run -> {target}")], "{file}");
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
        ("use-comment-eq.js", &format!("const srv = /*c*/ require('./factory')()\n{USE}")),
        ("use-comment-eq-await.js", "async function run () {\n  const srv = /*c*/ await /*c*/ require('./factory')()\n  return srv.listen()\n}\nmodule.exports = run\n"),
        ("use-head-over32.js", &format!("const srv =\n{}\nrequire('./factory')()\n{USE}", "\n".repeat(40))),
        ("use-comment-name-eq.js", &format!("const srv /*c*/ = require('./factory')()\n{USE}")),
        ("use-comment-const-name.js", &format!("const /*c*/ srv = require('./factory')()\n{USE}")),
        ("use-comment-let-name.js", &format!("let /*c*/ srv = require('./factory')()\n{USE}")),
        ("use-comment-line-eq.js", &format!("const srv //c\n= require('./factory')()\n{USE}")),
        ("use-comment-second.js", &format!("const a = 1, /*c*/ srv = require('./factory')()\n{USE}")),
        ("use-comment-annotation.ts", &format!("const srv /*c*/: object /*c*/ = require('./factory')()\n{USE}")),
        ("use-template.js", &format!("const srv = require(`./factory`)()\n{USE}")),
        ("use-template-plain.js", "const create = require(`./factory`)\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-template-destructured.js", "const { create } = require(`./factory`)\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-non-null.ts", &format!("const srv = require('./factory')()!\n{USE}")),
        ("member.js", &format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = {{ create }}\n")),
        ("use-member-bracket.js", "const create = require('./member')['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-template.js", "const create = require(`./member`)['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-comment.js", "const create = require('./member') /*c*/ ['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-template-member.js", "const create = require('./member')[`create`]\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-optional.js", "const create = require('./member')?.['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-plain.js", "const create = require('./fact' + 'ory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-destructured.js", "const { create } = require('./fact' + 'ory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-bracket.js", "const create = require('./mem' + 'ber')['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-template.js", "const create = require(`./fact` + 'ory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-rest-other-comment.js", &format!("const srv = require('./factory')()\nfunction run (... /*c*/ other) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("use-equality.js", &format!("const srv = require('./factory')()\nconst same = srv === srv\n{USE}")),
        ("use-concat-empty-first-plain.js", "const create = require('' + './factory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-empty-first-destructured.js", "const { create } = require('' + './member')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-empty-first-bracket.js", "const create = require('' + './member')['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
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
        ("use-comment-eq.js", "factory.js:Server::listen"),
        ("use-comment-eq-await.js", "factory.js:Server::listen"),
        ("use-head-over32.js", "factory.js:Server::listen"),
        ("use-comment-name-eq.js", "factory.js:Server::listen"),
        ("use-comment-const-name.js", "factory.js:Server::listen"),
        ("use-comment-let-name.js", "factory.js:Server::listen"),
        ("use-comment-line-eq.js", "factory.js:Server::listen"),
        ("use-comment-second.js", "factory.js:Server::listen"),
        ("use-comment-annotation.ts", "factory.js:Server::listen"),
        ("use-template.js", "factory.js:Server::listen"),
        ("use-template-plain.js", "factory.js:create"),
        ("use-template-destructured.js", "factory.js:create"),
        ("use-non-null.ts", "factory.js:Server::listen"),
        ("use-member-bracket.js", "member.js:create"),
        ("use-member-bracket-template.js", "member.js:create"),
        ("use-member-bracket-comment.js", "member.js:create"),
        ("use-member-bracket-template-member.js", "member.js:create"),
        ("use-member-bracket-optional.js", "member.js:create"),
        ("use-concat-plain.js", "factory.js:create"),
        ("use-concat-destructured.js", "factory.js:create"),
        ("use-concat-bracket.js", "member.js:create"),
        ("use-concat-template.js", "factory.js:create"),
        ("use-rest-other-comment.js", "factory.js:Server::listen"),
        ("use-equality.js", "factory.js:Server::listen"),
        ("use-concat-empty-first-plain.js", "factory.js:create"),
        ("use-concat-empty-first-destructured.js", "member.js:create"),
        ("use-concat-empty-first-bracket.js", "member.js:create"),
    ] {
        assert_eq!(calls_from(&cg, file), [format!("run -> {target}")], "{file}");
    }
}

#[test]
fn concatenated_or_computed_call_result_abstains_without_a_decoy() {
    let factory = format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("member.js", &format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = {{ create }}\n")),
        ("use-concat.js", &format!("const srv = require('./fact' + 'ory')()\n{USE}")),
        ("use-concat-optional.js", &format!("const srv = require('./fact' + 'ory')?.()\n{USE}")),
        ("use-concat-comment.js", &format!("const srv = require('./fact' + 'ory') /*c*/ ()\n{USE}")),
        ("use-concat-await.js", "async function run () {\n  const srv = await require('./fact' + 'ory')()\n  return srv.listen()\n}\nmodule.exports = run\n"),
        ("use-concat-template.js", &format!("const srv = require(`./fact` + `ory`)()\n{USE}")),
        ("use-concat-triple.js", &format!("const srv = require('./fa' + 'ct' + 'ory')()\n{USE}")),
        ("use-concat-member.js", &format!("const srv = require('./mem' + 'ber').create()\n{USE}")),
        ("use-concat-bracket.js", &format!("const srv = require('./mem' + 'ber')['create']()\n{USE}")),
        ("use-computed.js", &format!("const srv = require('./fact' + name)()\n{USE}")),
        ("use-concat-empty-first.js", &format!("const srv = require('' + './factory')()\n{USE}")),
        ("use-concat-paren.js", &format!("const srv = require(('./fact') + ('ory'))()\n{USE}")),
        ("use-variable.js", &format!("const srv = require(name)()\n{USE}")),
    ]);
    for file in [
        "use-concat.js",
        "use-concat-optional.js",
        "use-concat-comment.js",
        "use-concat-await.js",
        "use-concat-template.js",
        "use-concat-triple.js",
        "use-concat-member.js",
        "use-concat-bracket.js",
        "use-computed.js",
        "use-concat-empty-first.js",
        "use-concat-paren.js",
        "use-variable.js",
    ] {
        assert_eq!(calls_from(&cg, file), Vec::<String>::new(), "{file}");
    }
}
