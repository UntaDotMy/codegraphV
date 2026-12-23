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
fn call_result_members_are_calls_of_what_the_factory_returns() {
    let (_dir, cg) = index(&[
        ("app.js", "'use strict'\nfunction app (opts) {\n  const instance = { get () {}, listen () {} }\n  return instance\n}\nmodule.exports = app\n"),
        ("test/a.test.js", "'use strict'\nconst App = require('../app')\nfunction one () { const server = require('../app')(); server.get('/'); server.listen() }\nfunction two () { const server = App(); server.get('/') }\n"),
    ]);
    assert_eq!(calls_from(&cg, "test/a.test.js"), [
        "one -> app.js:app::instance::get",
        "one -> app.js:app::instance::listen",
        "two -> app.js:app",
        "two -> app.js:app::instance::get",
    ]);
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
fn member_call_result_is_typed_by_the_member() {
    let (_dir, cg) = index(&[
        ("factory.js", "class Server {\n  listen () { return 1 }\n}\nfunction create () { return new Server() }\nmodule.exports = { create }\n"),
        ("use.js", "const srv = require('./factory').create()\nfunction run () { return srv.listen() }\nmodule.exports = run\n"),
        ("other.js", "class Decoy {\n  listen () { return 2 }\n}\nmodule.exports = Decoy\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), ["run -> factory.js:Server::listen", "srv -> factory.js:create"]);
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

/// Checks the calls of many files and names every file that differs. @param cg: graph; @param silent: files without a call that can be known; @param known: files and their calls.
fn answers(cg: &CodeGraph, silent: &[&str], known: &[(&str, &[&str])]) {
    let all = silent.iter().map(|file| (*file, &[][..])).chain(known.iter().copied());
    let wrong: Vec<String> = all.map(|(file, want)| (file, calls_from(cg, file), want)).filter(|(_, got, want)| got != want).map(|(file, got, want)| format!("{file}: {got:?}, not {want:?}")).collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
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
        ("use-receiver-rest-param.js", "const srv = require('./factory')()\nfunction run (...srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-receiver-rest-arrow.js", "const srv = require('./factory')()\nconst run = (...srv) => srv.listen()\nmodule.exports = run\n"),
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
        ("use-receiver-rest-param-comment.js", "const srv = require('./factory')()\nfunction run (... /*c*/ srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-receiver-rest-arrow-comment.js", "const srv = require('./factory')()\nconst run = (... /*c*/ srv) => srv.listen()\nmodule.exports = run\n"),
        ("use-receiver-rest-line-comment.js", "const srv = require('./factory')()\nfunction run (... //c\nsrv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-receiver-rest-ts-comment.ts", "const srv = require('./factory')()\nfunction run (... /*c*/ srv: any[]) { return srv.listen() }\nmodule.exports = run\n"),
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
    answers(&cg, &[
        "use-nested.js",
        "use-string.js",
        "use-comment.js",
        "use-overwritten.js",
        "use-asi-template.js",
        "use-async.js",
        "use-receiver-array-destructure.js",
        "use-param-shadow.js",
        "use-comment-eq-unknown.js",
        "use-head-over32-unknown.js",
        "use-as.ts",
        "use-package-comment-eq.js",
        "use-package-optional.js",
        "use-package-comment.js",
        "use-receiver-rest-array.js",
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
    ], &[
        ("use-conditional.js", &["run -> conditional.js:Server::listen"]),
        ("use-reassign.js", &["run -> factory.js:Server::listen"]),
        ("use-whole-or.js", &["run -> factory.js:Server::listen"]),
        ("use-conditional-decl.js", &["run -> factory.js:Server::listen"]),
        ("use-factory-reassigned.js", &["run -> factory-reassigned.js:Server::listen"]),
        ("use-member-optional.js", &["run -> member.js:Server::listen", "srv -> member.js:create"]),
        ("use-member-comment.js", &["run -> member.js:Server::listen", "srv -> member.js:create"]),
        ("use-destructured-optional.js", &["run -> factory.js:Server::listen"]),
        ("use-receiver-destructure.js", &["run -> factory.js:Server::listen"]),
        ("use-receiver-forof-destructure.js", &["run -> factory.js:Server::listen"]),
        ("use-factory-destructure.js", &["run -> factory-destructure.js:Server::listen"]),
        ("use-factory-forof.js", &["run -> factory-forof.js:Server::listen"]),
        ("use-local-shadow.js", &["run -> local-shadow.js:Other::listen"]),
        ("use-class-reassigned.js", &["run -> class-reassigned.js:Server::listen"]),
        ("use-receiver-rest-object.js", &["run -> factory.js:Server::listen"]),
        ("use-receiver-rest-forof.js", &["run -> factory.js:Server::listen"]),
        ("use-receiver-rest-nested.js", &["run -> factory.js:Server::listen"]),
        ("use-factory-rest-object.js", &["run -> factory-rest-object.js:Server::listen"]),
        ("use-factory-rest-array.js", &["run -> factory-rest-array.js:Server::listen"]),
        ("use-factory-rest-forof.js", &["run -> factory-rest-forof.js:Server::listen"]),
        ("use-class-rest-object.js", &["run -> class-rest-object.js:Server::listen"]),
        ("use-class-rest-array.js", &["run -> class-rest-array.js:Server::listen"]),
        ("use-pow-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-pow-assign-closure.js", &["run -> factory.js:Server::listen"]),
        ("use-pow-assign-comment.js", &["run -> factory.js:Server::listen"]),
        ("use-factory-pow.js", &["run -> factory-pow.js:Server::listen"]),
        ("use-class-pow.js", &["run -> class-pow.js:Server::listen"]),
        ("use-unsigned-shift-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-shift-right-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-shift-left-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-logical-and-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-logical-or-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-nullish-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-multiply-assign.js", &["run -> factory.js:Server::listen"]),
    ]);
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
        ("use-template-destructured.js", "const { create } = require(`./member`)\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-non-null.ts", &format!("const srv = require('./factory')()!\n{USE}")),
        ("member.js", &format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = {{ create }}\n")),
        ("use-member-bracket.js", "const create = require('./member')['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-template.js", "const create = require(`./member`)['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-comment.js", "const create = require('./member') /*c*/ ['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-template-member.js", "const create = require('./member')[`create`]\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-member-bracket-optional.js", "const create = require('./member')?.['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-plain.js", "const create = require('./fact' + 'ory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-destructured.js", "const { create } = require('./mem' + 'ber')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-bracket.js", "const create = require('./mem' + 'ber')['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-template.js", "const create = require(`./fact` + 'ory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-rest-other-comment.js", "const srv = require('./factory')()\nfunction run (... /*c*/ other) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-equality.js", &format!("const srv = require('./factory')()\nconst same = srv === srv\n{USE}")),
        ("use-concat-empty-first-plain.js", "const create = require('' + './factory')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-empty-first-destructured.js", "const { create } = require('' + './member')\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-concat-empty-first-bracket.js", "const create = require('' + './member')['create']\nfunction run () { return create() }\nmodule.exports = run\n"),
        ("use-paren-whole.js", &format!("const srv = (require('./factory'))()\n{USE}")),
        ("use-paren-double-whole.js", &format!("const srv = ((require('./factory')))()\n{USE}")),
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
        ("use-template-destructured.js", "member.js:create"),
        ("use-non-null.ts", "factory.js:Server::listen"),
        ("use-member-bracket.js", "member.js:create"),
        ("use-member-bracket-template.js", "member.js:create"),
        ("use-member-bracket-comment.js", "member.js:create"),
        ("use-member-bracket-template-member.js", "member.js:create"),
        ("use-member-bracket-optional.js", "member.js:create"),
        ("use-concat-plain.js", "factory.js:create"),
        ("use-concat-destructured.js", "member.js:create"),
        ("use-concat-bracket.js", "member.js:create"),
        ("use-concat-template.js", "factory.js:create"),
        ("use-rest-other-comment.js", "factory.js:Server::listen"),
        ("use-equality.js", "factory.js:Server::listen"),
        ("use-concat-empty-first-plain.js", "factory.js:create"),
        ("use-concat-empty-first-destructured.js", "member.js:create"),
        ("use-concat-empty-first-bracket.js", "member.js:create"),
        ("use-paren-whole.js", "factory.js:Server::listen"),
        ("use-paren-double-whole.js", "factory.js:Server::listen"),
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
    answers(&cg, &[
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
    ], &[]);
}

#[test]
fn non_whole_shadow_and_assignment_abstain_with_a_unique_decoy() {
    let unknown = "function create () { return makeThing() }\nmodule.exports = create\n";
    let member = "function create () { return makeThing() }\nmodule.exports = { create }\n";
    let (_dir, cg) = index(&[
        ("factory.js", unknown),
        ("member.js", member),
        ("other.js", DECOY),
        ("use-ternary.js", &format!("const srv = flag ? require('./factory')() : null\n{USE}")),
        ("use-ternary-concat.js", &format!("const srv = flag ? require('./fact' + 'ory')() : null\n{USE}")),
        ("use-ternary-else-concat.js", &format!("const srv = flag ? null : require('./fact' + 'ory')()\n{USE}")),
        ("use-and.js", &format!("const srv = flag && require('./factory')()\n{USE}")),
        ("use-and-concat.js", &format!("const srv = flag && require('./fact' + 'ory')()\n{USE}")),
        ("use-or-prefix.js", &format!("const srv = flag || require('./fact' + 'ory')()\n{USE}")),
        ("use-nullish-prefix.js", &format!("const srv = flag ?? require('./factory')()\n{USE}")),
        ("use-comma.js", &format!("const srv = (0, require('./factory')())\n{USE}")),
        ("use-comma-concat.js", &format!("const srv = (0, require('./fact' + 'ory')())\n{USE}")),
        ("use-void.js", &format!("const srv = void require('./factory')()\n{USE}")),
        ("use-void-concat.js", &format!("const srv = void require('./fact' + 'ory')()\n{USE}")),
        ("use-paren-ternary.js", &format!("const srv = (flag ? require('./fact' + 'ory')() : null)\n{USE}")),
        ("use-paren-and.js", &format!("const srv = (flag && require('./factory')())\n{USE}")),
        ("use-assign-expr.js", &format!("let other\nconst srv = (other = require('./factory')())\n{USE}")),
        ("use-assign-chain.js", &format!("let other\nconst srv = other = require('./fact' + 'ory')()\n{USE}")),
        ("use-not.js", &format!("const srv = !require('./factory')()\n{USE}")),
        ("use-typeof.js", &format!("const srv = typeof require('./fact' + 'ory')()\n{USE}")),
        ("use-await-ternary.js", "async function run () {\n  const srv = flag ? await require('./fact' + 'ory')() : null\n  return srv.listen()\n}\nmodule.exports = run\n"),
        ("use-member-ternary.js", &format!("const srv = flag ? require('./member').create() : null\n{USE}")),
        ("use-tagged-ternary.js", &format!("const srv = flag ? require('./factory')`tag` : null\n{USE}")),
        ("use-new-ternary.js", &format!("const srv = flag ? new require('./factory')() : null\n{USE}")),
        ("use-second-ternary.js", &format!("const a = 1, srv = flag ? require('./fact' + 'ory')() : null\n{USE}")),
        ("use-annotation-ternary.ts", &format!("const srv: object = flag ? require('./fact' + 'ory')() : null\n{USE}")),
        ("use-nested-decl.js", "function run () {\n  const srv = flag ? require('./fact' + 'ory')() : null\n  function inner () { return srv.listen() }\n  return inner()\n}\nmodule.exports = run\n"),
        ("use-shadow-param.js", "const srv = require('./factory')()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-param-concat.js", "const srv = require('./fact' + 'ory')()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-local.js", "const srv = require('./factory')()\nfunction run () { const srv = makeThing(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-local-concat.js", "const srv = require('./fact' + 'ory')()\nfunction run () { const srv = makeThing(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-arrow.js", "const srv = require('./fact' + 'ory')()\nconst run = (srv) => srv.listen()\nmodule.exports = run\n"),
        ("use-shadow-rest.js", "const srv = require('./factory')()\nfunction run (...srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-catch.js", "const srv = require('./fact' + 'ory')()\nfunction run () { try { makeThing() } catch (srv) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-shadow-forof.js", "const srv = require('./factory')()\nfunction run () { for (const srv of items) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-shadow-block.js", "const srv = require('./fact' + 'ory')()\nfunction run () { { const srv = makeThing(); return srv.listen() } }\nmodule.exports = run\n"),
        ("use-shadow-nested.js", "const srv = require('./factory')()\nfunction outer (srv) { function run () { return srv.listen() } return run() }\nmodule.exports = outer\n"),
        ("use-shadow-destructured-param.js", "const srv = require('./fact' + 'ory')()\nfunction run ({ srv }) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-param-default.js", "function run (srv = require('./fact' + 'ory')()) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-assign.js", &format!("let srv\nsrv = require('./factory')()\n{USE}")),
        ("use-assign-concat.js", &format!("let srv\nsrv = require('./fact' + 'ory')()\n{USE}")),
        ("use-assign-computed.js", &format!("let srv\nsrv = require('./fact' + name)()\n{USE}")),
        ("use-assign-function.js", "function run () { let srv; srv = require('./fact' + 'ory')(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-assign-direct-function.js", "function run () { let srv; srv = require('./factory')(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-assign-ternary.js", &format!("let srv\nsrv = flag ? require('./fact' + 'ory')() : null\n{USE}")),
        ("use-assign-logical.js", &format!("let srv\nsrv ||= require('./factory')()\n{USE}")),
        ("use-assign-destructured.js", &format!("let srv\n;[srv] = [require('./fact' + 'ory')()]\n{USE}")),
        ("use-decl-destructured.js", &format!("const {{ srv }} = require('./factory')()\n{USE}")),
        ("use-assign-object-destructured.js", &format!("let srv\n;({{ srv }} = {{ srv: require('./fact' + 'ory')() }})\n{USE}")),
        ("use-object-no-method.js", &format!("const srv = {{ x: require('./fact' + 'ory')() }}\n{USE}")),
        ("use-template-decl.js", &format!("const srv = `${{require('./factory')()}}`\n{USE}")),
        ("use-template-decl-concat.js", &format!("const srv = `x${{require('./fact' + 'ory')()}}y`\n{USE}")),
        ("use-template-decl-computed.js", &format!("const srv = `${{require(spec)()}}`\n{USE}")),
        ("use-template-assign.js", &format!("let srv\nsrv = `${{require('./factory')()}}`\n{USE}")),
        ("use-template-shadow.js", "const srv = `${require('./factory')()}`\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-template-tagged-arg.js", &format!("const srv = tag`${{require('./factory')()}}`\n{USE}")),
        ("use-template-ternary.js", &format!("const srv = `x${{flag ? require('./factory')() : null}}y`\n{USE}")),
        ("use-template-second.js", &format!("const a = 1, srv = `${{require('./fact' + 'ory')()}}`\n{USE}")),
        ("use-paren-ternary.js", &format!("const srv = flag ? (require('./factory'))() : null\n{USE}")),
        ("use-paren-double-ternary.js", &format!("const srv = flag ? ((require('./factory')))() : null\n{USE}")),
        ("use-paren-assign-concat.js", &format!("let srv\nsrv = (require('./fact' + 'ory'))()\n{USE}")),
        ("use-paren-shadow.js", "const srv = (require('./factory'))()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-paren-member-ternary.js", &format!("const srv = flag ? (require('./member').create)() : null\n{USE}")),
        ("use-new-paren-ternary.js", &format!("const srv = flag ? new (require('./factory'))() : null\n{USE}")),
        ("use-new-paren-assign.js", &format!("let srv\nsrv = new (require('./factory'))()\n{USE}")),
        ("use-new-paren-shadow.js", "const srv = new (require('./factory'))()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-new-paren-concat-ternary.js", &format!("const srv = flag ? new (require('./fact' + 'ory'))() : null\n{USE}")),
        ("use-global.js", &format!("srv = require('./factory')()\n{USE}")),
        ("use-global-concat.js", &format!("srv = require('./fact' + 'ory')()\n{USE}")),
        ("use-global-computed.js", &format!("srv = require(spec)()\n{USE}")),
        ("use-global-function.js", "function run () { srv = require('./factory')(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-global-ternary.js", &format!("srv = flag ? require('./factory')() : null\n{USE}")),
        ("use-global-destructured.js", &format!(";({{ srv }} = {{ srv: require('./factory')() }})\n{USE}")),
        ("use-global-array.js", &format!(";[srv] = [require('./factory')()]\n{USE}")),
        ("use-global-nested.js", &format!("function setup () {{ srv = require('./fact' + 'ory')() }}\n{USE}")),
        ("use-global-shadow.js", "srv = require('./factory')()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-global-forof.js", "function run () { for (srv of [require('./factory')()]) {} return srv.listen() }\nmodule.exports = run\n"),
        ("use-global-forof-destructured.js", "function run () { for ({ srv } of [{ srv: require('./factory')() }]) {} return srv.listen() }\nmodule.exports = run\n"),
        ("use-forof-decl.js", "function run () { for (const srv of [require('./factory')()]) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-forof-decl-concat.js", "function run () { for (const srv of [require('./fact' + 'ory')()]) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-forof-decl-destructured.js", "function run () { for (const { srv } of [{ srv: require('./factory')() }]) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-forawait-decl.js", "async function run () { for await (const srv of [require('./factory')()]) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-forof-assign.js", "let srv\nfunction run () { for (srv of [require('./factory')()]) {} return srv.listen() }\nmodule.exports = run\n"),
        ("use-forof-assign-concat.js", "let srv\nfunction run () { for (srv of [require('./fact' + 'ory')()]) {} return srv.listen() }\nmodule.exports = run\n"),
        ("use-forof-assign-destructured.js", "let srv\nfunction run () { for ({ srv } of [{ srv: require('./factory')() }]) {} return srv.listen() }\nmodule.exports = run\n"),
        ("use-forin-decl.js", "function run () { for (const srv in require('./factory')()) { return srv.listen() } }\nmodule.exports = run\n"),
    ]);
    answers(&cg, &[
        "use-ternary.js",
        "use-ternary-concat.js",
        "use-ternary-else-concat.js",
        "use-and.js",
        "use-and-concat.js",
        "use-or-prefix.js",
        "use-nullish-prefix.js",
        "use-comma.js",
        "use-comma-concat.js",
        "use-void.js",
        "use-void-concat.js",
        "use-paren-ternary.js",
        "use-paren-and.js",
        "use-assign-expr.js",
        "use-assign-chain.js",
        "use-not.js",
        "use-typeof.js",
        "use-await-ternary.js",
        "use-tagged-ternary.js",
        "use-new-ternary.js",
        "use-second-ternary.js",
        "use-annotation-ternary.ts",
        "use-shadow-param.js",
        "use-shadow-param-concat.js",
        "use-shadow-local.js",
        "use-shadow-local-concat.js",
        "use-shadow-arrow.js",
        "use-shadow-rest.js",
        "use-shadow-catch.js",
        "use-shadow-forof.js",
        "use-shadow-block.js",
        "use-shadow-destructured-param.js",
        "use-param-default.js",
        "use-assign.js",
        "use-assign-concat.js",
        "use-assign-computed.js",
        "use-assign-function.js",
        "use-assign-direct-function.js",
        "use-assign-ternary.js",
        "use-assign-logical.js",
        "use-assign-destructured.js",
        "use-decl-destructured.js",
        "use-assign-object-destructured.js",
        "use-object-no-method.js",
        "use-template-decl.js",
        "use-template-decl-concat.js",
        "use-template-decl-computed.js",
        "use-template-assign.js",
        "use-template-shadow.js",
        "use-template-tagged-arg.js",
        "use-template-ternary.js",
        "use-template-second.js",
        "use-paren-ternary.js",
        "use-paren-double-ternary.js",
        "use-paren-assign-concat.js",
        "use-paren-shadow.js",
        "use-paren-member-ternary.js",
        "use-new-paren-ternary.js",
        "use-new-paren-assign.js",
        "use-new-paren-shadow.js",
        "use-new-paren-concat-ternary.js",
        "use-global.js",
        "use-global-concat.js",
        "use-global-computed.js",
        "use-global-function.js",
        "use-global-ternary.js",
        "use-global-destructured.js",
        "use-global-array.js",
        "use-global-nested.js",
        "use-global-shadow.js",
        "use-global-forof.js",
        "use-global-forof-destructured.js",
        "use-forof-decl.js",
        "use-forof-decl-concat.js",
        "use-forof-decl-destructured.js",
        "use-forawait-decl.js",
        "use-forof-assign.js",
        "use-forof-assign-concat.js",
        "use-forof-assign-destructured.js",
        "use-forin-decl.js",
    ], &[
        ("use-member-ternary.js", &["srv -> member.js:create"]),
    ]);
    assert_eq!(calls_from(&cg, "use-nested-decl.js"), ["run -> use-nested-decl.js:run::inner"]);
    assert_eq!(calls_from(&cg, "use-shadow-nested.js"), ["outer -> use-shadow-nested.js:outer::run"]);
}

#[test]
fn non_whole_shadow_and_assignment_abstain_without_a_decoy() {
    let factory = format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("use-ternary.js", &format!("const srv = flag ? require('./factory')() : null\n{USE}")),
        ("use-ternary-concat.js", &format!("const srv = flag ? require('./fact' + 'ory')() : null\n{USE}")),
        ("use-and.js", &format!("const srv = flag && require('./fact' + 'ory')()\n{USE}")),
        ("use-or-prefix.js", &format!("const srv = flag || require('./factory')()\n{USE}")),
        ("use-comma.js", &format!("const srv = (0, require('./fact' + 'ory')())\n{USE}")),
        ("use-void.js", &format!("const srv = void require('./factory')()\n{USE}")),
        ("use-paren-ternary.js", &format!("const srv = (flag ? require('./fact' + 'ory')() : null)\n{USE}")),
        ("use-assign-expr.js", &format!("let other\nconst srv = (other = require('./factory')())\n{USE}")),
        ("use-shadow-param.js", "const srv = require('./factory')()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-param-concat.js", "const srv = require('./fact' + 'ory')()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-local.js", "const srv = require('./fact' + 'ory')()\nfunction run () { const srv = makeThing(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-shadow-nested.js", "const srv = require('./factory')()\nfunction outer (srv) { function run () { return srv.listen() } return run() }\nmodule.exports = outer\n"),
        ("use-param-default.js", "function run (srv = require('./factory')()) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-assign.js", &format!("let srv\nsrv = require('./factory')()\n{USE}")),
        ("use-assign-concat.js", &format!("let srv\nsrv = require('./fact' + 'ory')()\n{USE}")),
        ("use-assign-function.js", "function run () { let srv; srv = require('./fact' + 'ory')(); return srv.listen() }\nmodule.exports = run\n"),
        ("use-typed-shadow.ts", &format!("{SERVER}const srv = require('./factory')()\nfunction run (srv: Server) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("use-new-shadow.js", &format!("{SERVER}const srv = require('./fact' + 'ory')()\nfunction run () {{ const srv = new Server(); return srv.listen() }}\nmodule.exports = run\n")),
        ("use-template-decl.js", &format!("const srv = `${{require('./factory')()}}`\n{USE}")),
        ("use-template-assign.js", &format!("let srv\nsrv = `${{require('./fact' + 'ory')()}}`\n{USE}")),
        ("use-template-shadow.js", "const srv = `${require('./factory')()}`\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-template-tagged-arg.js", &format!("const srv = tag`${{require('./factory')()}}`\n{USE}")),
        ("use-paren-ternary.js", &format!("const srv = flag ? (require('./factory'))() : null\n{USE}")),
        ("use-paren-assign.js", &format!("let srv\nsrv = (require('./fact' + 'ory'))()\n{USE}")),
        ("use-paren-shadow.js", "const srv = (require('./factory'))()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-new-paren-ternary.js", &format!("const srv = flag ? new (require('./factory'))() : null\n{USE}")),
        ("use-new-paren-assign.js", &format!("let srv\nsrv = new (require('./factory'))()\n{USE}")),
        ("use-new-paren-shadow.js", "const srv = new (require('./factory'))()\nfunction run (srv) { return srv.listen() }\nmodule.exports = run\n"),
        ("use-global.js", &format!("srv = require('./factory')()\n{USE}")),
        ("use-global-concat.js", &format!("srv = require('./fact' + 'ory')()\n{USE}")),
        ("use-global-destructured.js", &format!(";({{ srv }} = {{ srv: require('./factory')() }})\n{USE}")),
        ("use-forof-decl.js", "function run () { for (const srv of [require('./factory')()]) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-forawait-decl.js", "async function run () { for await (const srv of [require('./factory')()]) { return srv.listen() } }\nmodule.exports = run\n"),
        ("use-forof-assign.js", "let srv\nfunction run () { for (srv of [require('./factory')()]) {} return srv.listen() }\nmodule.exports = run\n"),
        ("use-typed-template-shadow.ts", &format!("{SERVER}const srv = `${{require('./factory')()}}`\nfunction run (srv: Server) {{ return srv.listen() }}\nmodule.exports = run\n")),
        ("use-object-global-shadow.js", "srv = require('./factory')()\nfunction run () { const srv = { listen () { return 1 } }; return srv.listen() }\nmodule.exports = run\n"),
    ]);
    answers(&cg, &[
        "use-ternary-concat.js",
        "use-and.js",
        "use-comma.js",
        "use-void.js",
        "use-shadow-param.js",
        "use-shadow-param-concat.js",
        "use-shadow-local.js",
        "use-assign-concat.js",
        "use-assign-function.js",
        "use-template-decl.js",
        "use-template-assign.js",
        "use-template-shadow.js",
        "use-template-tagged-arg.js",
        "use-paren-assign.js",
        "use-paren-shadow.js",
        "use-new-paren-ternary.js",
        "use-new-paren-assign.js",
        "use-new-paren-shadow.js",
        "use-global.js",
        "use-global-concat.js",
        "use-global-destructured.js",
        "use-forof-assign.js",
    ], &[
        ("use-ternary.js", &["run -> factory.js:Server::listen"]),
        ("use-or-prefix.js", &["run -> factory.js:Server::listen"]),
        ("use-paren-ternary.js", &["run -> factory.js:Server::listen"]),
        ("use-assign-expr.js", &["run -> factory.js:Server::listen"]),
        ("use-param-default.js", &["run -> factory.js:Server::listen"]),
        ("use-assign.js", &["run -> factory.js:Server::listen"]),
        ("use-forof-decl.js", &["run -> factory.js:Server::listen"]),
        ("use-forawait-decl.js", &["run -> factory.js:Server::listen"]),
    ]);
    assert_eq!(calls_from(&cg, "use-shadow-nested.js"), ["outer -> use-shadow-nested.js:outer::run"]);
    for file in ["use-typed-shadow.ts", "use-new-shadow.js", "use-typed-template-shadow.ts"] {
        assert_eq!(calls_from(&cg, file), [format!("run -> {file}:Server::listen")], "{file}");
    }
    assert_eq!(calls_from(&cg, "use-object-global-shadow.js"), ["run -> use-object-global-shadow.js:run::srv::listen"]);
}

#[test]
fn faked_backtick_inside_template_still_abstains_and_own_for_of_object_links() {
    let factory = format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n");
    let unknown = "function create () { return makeThing() }\nmodule.exports = create\n";
    for (label, module, use_src) in [
        ("decl-unknown", unknown, "const srv = `${\"`\"} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("decl-concat", unknown, "const srv = `${\"`\"} ${require('./fact' + 'ory')()}`\nfunction run () { return srv.listen() }\n"),
        ("decl-known", &factory, "const srv = `${\"`\"} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("assign", unknown, "let srv\nsrv = `${\"`\"} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("global", unknown, "srv = `${\"`\"} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("shadow", unknown, "const srv = `${\"`\"} ${require('./factory')()}`\nfunction run (srv) { return srv.listen() }\n"),
        ("forof", unknown, "function run () { for (const srv of [`${\"`\"} ${require('./factory')()}`]) { return srv.listen() } }\n"),
        ("tagged", unknown, "const srv = tag`${\"`\"} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("single", unknown, "const srv = `${'`'} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("comment", unknown, "const srv = `${/* ` */ 1} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
        ("regex", unknown, "const srv = `${/`/.source} ${require('./factory')()}`\nfunction run () { return srv.listen() }\n"),
    ] {
        let (_dir, cg) = index(&[("factory.js", module), ("other.js", DECOY), ("use.js", use_src)]);
        assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new(), "{label}");
    }
    for (label, module, use_src) in [
        ("plain", factory.as_str(), "function run () { for (const srv of [{ listen () { return 1 } }]) { return srv.listen() } }\n"),
        ("assign-form", factory.as_str(), "function run () { let srv; for (srv of [{ listen () { return 1 } }]) { return srv.listen() } }\n"),
        ("unrelated-called", factory.as_str(), "function run () { for (const srv of [{ listen () { return 1 } }]) { return srv.listen() } }\nconst x = require('./factory')()\n"),
        ("same-name-outer", factory.as_str(), "const srv = require('./factory')()\nfunction run () { for (const srv of [{ listen () { return 1 } }]) { return srv.listen() } }\n"),
        ("unknown-decoy", unknown, "function run () { for (const srv of [{ listen () { return 1 } }]) { return srv.listen() } }\nconst x = require('./factory')()\n"),
    ] {
        let (_dir, cg) = index(&[("factory.js", module), ("other.js", DECOY), ("use.js", use_src)]);
        assert_eq!(calls_from(&cg, "use.js"), ["run -> use.js:run::srv::listen"], "{label}");
    }
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("use.js", "const srv = `${require('./factory')()}`\nfunction run () { class srv { listen () { return 1 } } return srv.listen() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new(), "class-instance-shadow");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("use.js", "const srv = `${require('./factory')()}`\nfunction run () { class srv { static listen () { return 1 } } return srv.listen() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), ["run -> use.js:run::srv::listen"], "class-static-shadow");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("use.js", "function run () { for (const srv of [{ listen () { return 1 } }, { listen () { return 2 } }]) { return srv.listen() } }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), ["run -> use.js:run::srv::listen"; 2], "own-object-forof-multi");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("use.js", "const srv = class { listen () { return 1 } }\nfunction run () { return srv.listen() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new(), "class-expression-instance");
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("use.js", "function run () { class srv {} srv.prototype.listen = function () { return 1 }; return srv.listen() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new(), "class-prototype");
}


#[test]
fn own_object_and_class_expression_binding_sites_link_only_their_own_members() {
    let factory = format!("{SERVER}function create () {{ return new Server() }}\nmodule.exports = create\n");
    let x = "const x = require('./factory')()\n";
    let own = "{ listen () { return 1 } }";
    let other = "{ other () { return 1 } }";
    for (label, use_src, target) in [
        ("use-class-module.js", format!("{x}const srv = class {{ static listen () {{ return 1 }} }}\n{USE}"), "srv::listen"),
        ("use-class-export.js", format!("{x}export const srv = class {{ static listen () {{ return 1 }} }}\n{USE}"), "srv::listen"),
        ("use-class-local.js", format!("{x}function run () {{ const srv = class {{ static listen () {{ return 1 }} }}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-class-assign.js", format!("{x}function run () {{ let srv; srv = class {{ static listen () {{ return 1 }} }}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-class-param.js", format!("{x}function run (srv = class {{ static listen () {{ return 1 }} }}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-class-array.js", format!("{x}const [srv] = [class {{ static listen () {{ return 1 }} }}]\n{USE}"), "srv::listen"),
        ("use-object-assign.js", format!("{x}function run () {{ let srv; srv = {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-object-assign-module.js", format!("{x}srv = {own}\n{USE}"), "srv::listen"),
        ("use-object-assign-shadow.js", format!("const srv = require('./factory')()\nfunction run () {{ let srv; srv = {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-param-default.js", format!("{x}function run (srv = {own}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-param-default-second.js", format!("{x}function run (flag, srv = {own}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-param-default-shadow.js", format!("const srv = require('./factory')()\nfunction run (srv = {own}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-array-module.js", format!("{x}const [srv] = [{own}]\n{USE}"), "srv::listen"),
        ("use-array-export.js", format!("{x}export const [srv] = [{own}]\n{USE}"), "srv::listen"),
        ("use-array-local.js", format!("{x}function run () {{ const [srv] = [{own}]; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-array-second.js", format!("{x}const [flag, srv] = [0, {own}]\n{USE}"), "srv::listen"),
        ("use-array-nested.js", format!("{x}const [[srv]] = [[{own}]]\n{USE}"), "srv::listen"),
        ("use-array-assign.js", format!("{x}function run () {{ let srv; [srv] = [{own}]; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-array-default.js", format!("{x}const [srv = {own}] = []\n{USE}"), "srv::listen"),
        ("use-array-default-undefined.js", format!("{x}const [srv = {own}] = [undefined]\n{USE}"), "srv::listen"),
        ("use-call-arg-assign.js", format!("{x}let srv\nfunction run () {{ foo(srv = {own}); return srv.listen() }}\n"), "run::srv::listen"),
        ("use-object-assign-comment.js", format!("{x}function run () {{ let srv; srv /*c*/ = {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-object-assign-comment-after.js", format!("{x}function run () {{ let srv; srv = /*c*/ {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-class-assign-comment.js", format!("{x}function run () {{ let srv; srv /*c*/ = class {{ static listen () {{ return 1 }} }}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-array-assign-comment.js", format!("{x}function run () {{ let srv; [srv] /*c*/ = [{own}]; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-param-default-comment.js", format!("{x}function run (srv /*c*/ = {own}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-class-param-comment.js", format!("{x}function run (srv = /*c*/ class {{ static listen () {{ return 1 }} }}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-object-assign-line-cr.js", format!("{x}function run () {{ let srv; srv //c\r= {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-object-assign-line-ls.js", format!("{x}function run () {{ let srv; srv //c\u{2028}= {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-object-assign-line-ps.js", format!("{x}function run () {{ let srv; srv //c\u{2029}= {own}; return srv.listen() }}\n"), "run::srv::listen"),
        ("use-paren-object.js", format!("{x}const srv = ({own})\n{USE}"), "srv::listen"),
        ("use-paren-class.js", format!("{x}const srv = (class {{ static listen () {{ return 1 }} }})\n{USE}"), "srv::listen"),
        ("use-destructured-default.js", format!("{x}function run ({{ srv = {own} }}) {{ return srv.listen() }}\n"), "run::srv::listen"),
        ("use-array-param-default.js", format!("{x}function run ([srv = {own}]) {{ return srv.listen() }}\n"), "run::srv::listen"),
    ] {
        let (_dir, cg) = index(&[("factory.js", &factory), ("other.js", DECOY), ("use.js", &use_src)]);
        assert_eq!(calls_from(&cg, "use.js"), [format!("run -> use.js:{target}")], "{label}");
    }
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("other.js", DECOY),
        ("use-class-reassigned.js", &format!("{x}let srv = class {{ static listen () {{ return 1 }} }}\nsrv = makeThing()\n{USE}")),
        ("use-object-reassigned.js", &format!("{x}function run () {{ let srv; srv = {own}; srv = makeThing(); return srv.listen() }}\n")),
        ("use-param-reassigned.js", &format!("{x}function run (srv = {own}) {{ srv = makeThing(); return srv.listen() }}\n")),
        ("use-array-reassigned.js", &format!("{x}let [srv] = [{own}]\nsrv = makeThing()\n{USE}")),
        ("use-object-missing.js", &format!("{x}function run () {{ let srv; srv = {other}; return srv.listen() }}\n")),
        ("use-param-missing.js", &format!("{x}function run (srv = {other}) {{ return srv.listen() }}\n")),
        ("use-array-missing.js", &format!("{x}const [srv] = [{other}]\n{USE}")),
        ("use-decl-missing.js", &format!("{x}const srv = {other}\n{USE}")),
        ("use-forof-missing.js", &format!("{x}function run () {{ for (const srv of [{other}]) {{ return srv.listen() }} }}\n")),
        ("use-spread.js", &format!("{x}const srv = {{ ...base, other () {{ return 1 }} }}\n{USE}")),
        ("use-computed.js", &format!("{x}const srv = {{ [key] () {{ return 1 }}, other () {{ return 1 }} }}\n{USE}")),
        ("use-quoted.js", &format!("{x}const srv = {{ 'listen' () {{ return 1 }}, other () {{ return 1 }} }}\n{USE}")),
        ("use-hole-leading.js", &format!("{x}const [, srv] = [0, {own}]\n{USE}")),
        ("use-hole-middle.js", &format!("{x}const [srv, , flag] = [{own}, 0, 1]\n{USE}")),
        ("use-array-default-unused.js", &format!("{x}const [srv = {own}] = [{other}]\n{USE}")),
        ("use-non-whole.js", &format!("{x}let srv\nsrv = flag ? {own} : null\n{USE}")),
        ("use-shadow-param.js", &format!("{x}let srv\nsrv = {own}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-class-param.js", &format!("{x}let srv\nsrv = class {{ static listen () {{ return 1 }} }}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-object-decl.js", &format!("{x}const srv = {own}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-param-no-require.js", &format!("let srv\nsrv = {own}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-object-destructured.js", &format!("{x}const {{ srv }} = {{ srv: {own} }}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-object-default.js", &format!("{x}const {{ srv = {own} }} = {{}}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-class-decl.js", &format!("{x}class srv {{ static listen () {{ return 1 }} }}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-arrow.js", &format!("{x}let srv\nsrv = {own}\nconst run = srv => srv.listen()\n")),
        ("use-shadow-destructured-param.js", &format!("{x}let srv\nsrv = {own}\nfunction run ({{ srv }}) {{ return srv.listen() }}\n")),
        ("use-shadow-catch.js", &format!("{x}let srv\nsrv = {own}\nfunction run () {{ try {{ makeThing() }} catch (srv) {{ return srv.listen() }} }}\n")),
        ("use-compound-comment.js", &format!("{x}function run () {{ let srv = {{}}; srv /*c*/ += {own}; return srv.listen() }}\n")),
        ("use-compound-comment-after.js", &format!("{x}function run () {{ let srv = {{}}; srv += /*c*/ {own}; return srv.listen() }}\n")),
        ("use-class-instance.js", &format!("{x}function run () {{ const srv = class {{ listen () {{ return 1 }} }}; return srv.listen() }}\n")),
        ("use-compound-assign.js", &format!("{x}function run () {{ let srv = {{}}; srv += {own}; return srv.listen() }}\n")),
        ("use-shadow-paren.js", &format!("{x}const srv = ({own})\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-paren-class.js", &format!("{x}const srv = (class {{ static listen () {{ return 1 }} }})\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-commented-outer.js", &format!("{x}const /*c*/ srv /*c*/ = /*c*/ {own}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-duplicate-whole.js", &format!("{x}const {{ srv }} = {{ srv: makeThing(), srv: {own} }}\nfunction run (srv) {{ return srv.listen() }}\n")),
        ("use-shadow-return-asi-class.js", &format!("{x}function outer () {{ return\nclass srv {{ static listen () {{ return 1 }} }}\nfunction run (srv) {{ return srv.listen() }}\n}}\n")),
        ("use-shadow-asi-object.js", &format!("{x}const srv = {own}\nfoo()\nfunction run (srv) {{ return srv.listen() }}\n")),
    ]);
    answers(&cg, &[
        "use-object-reassigned.js",
        "use-param-reassigned.js",
        "use-object-missing.js",
        "use-param-missing.js",
        "use-array-missing.js",
        "use-decl-missing.js",
        "use-forof-missing.js",
        "use-spread.js",
        "use-computed.js",
        "use-hole-leading.js",
        "use-hole-middle.js",
        "use-array-default-unused.js",
        "use-non-whole.js",
        "use-shadow-param.js",
        "use-shadow-class-param.js",
        "use-shadow-object-decl.js",
        "use-shadow-param-no-require.js",
        "use-shadow-object-destructured.js",
        "use-shadow-object-default.js",
        "use-shadow-class-decl.js",
        "use-shadow-arrow.js",
        "use-shadow-destructured-param.js",
        "use-shadow-catch.js",
        "use-compound-comment.js",
        "use-compound-comment-after.js",
        "use-class-instance.js",
        "use-compound-assign.js",
        "use-shadow-paren.js",
        "use-shadow-paren-class.js",
        "use-shadow-commented-outer.js",
        "use-shadow-duplicate-whole.js",
        "use-shadow-return-asi-class.js",
        "use-shadow-asi-object.js",
    ], &[
        ("use-class-reassigned.js", &["run -> use-class-reassigned.js:srv::listen"]),
        ("use-array-reassigned.js", &["run -> use-array-reassigned.js:srv::listen"]),
        ("use-quoted.js", &["run -> use-quoted.js:srv::listen"]),
    ]);
    for (label, use_src) in [
        ("named-class", "const x = require('./factory')()\nconst srv = class Inner { static listen () { return 1 } }\nfunction run () { return srv.listen() }\n"),
        ("object-destructure", "const x = require('./factory')()\nconst { srv } = { srv: { listen () { return 1 } } }\nfunction run () { return srv.listen() }\n"),
    ] {
        let (_dir, cg) = index(&[("factory.js", &factory), ("other.js", DECOY), ("use.js", use_src)]);
        let calls = calls_from(&cg, "use.js");
        assert!(!calls.iter().any(|c| c.contains("factory.js") || c.contains("other.js")), "{label}: {calls:?}");
    }
    let (_dir, cg) = index(&[
        ("factory.js", &factory),
        ("other.js", DECOY),
        ("use.js", "function run () { let srv; srv = { listen () { return 1 } }; srv = makeThing(); return srv.listen() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new(), "what is assigned last");
    for (label, use_src) in [
        ("lone-param", "const x = require('./factory')()\nfunction run (srv) { return srv.listen() }\n"),
        ("sibling-local", "const x = require('./factory')()\nfunction make () { let srv; srv = { listen () { return 1 } }; return srv }\nfunction run (srv) { return srv.listen() }\n"),
        ("compound-outer", "const x = require('./factory')()\nlet srv = {}\nsrv += { listen () { return 1 } }\nfunction run (srv) { return srv.listen() }\n"),
        ("reassigned-outer", "const x = require('./factory')()\nlet srv = { listen () { return 1 } }\nsrv = makeThing()\nfunction run (srv) { return srv.listen() }\n"),
        ("class-field", "const x = require('./factory')()\nclass Holder { srv = { listen () { return 1 } } }\nfunction run (srv) { return srv.listen() }\n"),
        ("destructured-forof-outer", "const x = require('./factory')()\nfor (const { srv } of [{ srv: { listen () { return 1 } } }]) { makeThing(srv) }\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-outer", "const x = require('./factory')()\nconst srv = { listen () { return 1 } } || fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-and", "const x = require('./factory')()\nconst srv = { listen () { return 1 } } && fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-nullish", "const x = require('./factory')()\nconst srv = { listen () { return 1 } } ?? fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-member", "const x = require('./factory')()\nconst srv = { listen () { return 1 } }.listen\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-class-tail", "const x = require('./factory')()\nconst srv = class { static listen () { return 1 } } || fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-pattern-rhs", "const x = require('./factory')()\nconst { srv } = { srv: { listen () { return 1 } } } || fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-property", "const x = require('./factory')()\nconst { srv } = { srv: { listen () { return 1 } } || fallback }\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-array-rhs", "const x = require('./factory')()\nconst [srv] = [{ listen () { return 1 } }] || fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("non-whole-paren-tail", "const x = require('./factory')()\nconst srv = ({ listen () { return 1 } }) || fallback\nfunction run (srv) { return srv.listen() }\n"),
        ("pattern-duplicate-nonwhole", "const x = require('./factory')()\nconst { srv } = { srv: { listen () { return 1 } }, srv: makeThing() }\nfunction run (srv) { return srv.listen() }\n"),
        ("pattern-getter", "const x = require('./factory')()\nconst { srv } = { get srv () { return makeThing() } }\nfunction run (srv) { return srv.listen() }\n"),
        ("pattern-method", "const x = require('./factory')()\nconst { srv } = { srv () { return 1 } }\nfunction run (srv) { return srv.listen() }\n"),
        ("pattern-rest", "const x = require('./factory')()\nconst { other, ...srv } = { other: 1, listen () { return 1 } }\nfunction run (srv) { return srv.listen() }\n"),
        ("pattern-spread-override", "const x = require('./factory')()\nconst { srv } = { srv: { listen () { return 1 } }, ...base }\nfunction run (srv) { return srv.listen() }\n"),
        ("class-typeof-expression", "const x = require('./factory')()\nconst y = typeof class srv { static listen () { return 1 } }\nfunction run (srv) { return srv.listen() }\n"),
        ("class-return-expression", "const x = require('./factory')()\nfunction outer () { return class srv { static listen () { return 1 } }\nfunction run (srv) { return srv.listen() } }\n"),
        ("class-decl-reassigned", "const x = require('./factory')()\nclass srv { static listen () { return 1 } }\nsrv = makeThing()\nfunction run (srv) { return srv.listen() }\n"),
        ("global-reassigned", "const x = require('./factory')()\nsrv = { listen () { return 1 } }\nsrv = makeThing()\nfunction run (srv) { return srv.listen() }\n"),
        ("compound-commented-outer", "const x = require('./factory')()\nlet srv = {}\nsrv /*c*/ += { listen () { return 1 } }\nfunction run (srv) { return srv.listen() }\n"),
    ] {
        let (_dir, cg) = index(&[("factory.js", "function create () { return makeThing() }\nmodule.exports = create\n"), ("other.js", DECOY), ("use.js", use_src)]);
        assert_eq!(calls_from(&cg, "use.js"), ["run -> other.js:Decoy::listen"], "{label}");
    }
    let (_dir, cg) = index(&[
        ("factory.js", "function create () { return makeThing() }\nmodule.exports = create\n"),
        ("other.js", DECOY),
        ("use.js", "const x = require('./factory')()\nconst App = {}\nApp.utils /*c*/ = { listen () { return 1 } }\nfunction run () { return App.utils.listen() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "use.js"), ["run -> use.js:App.utils::listen"], "member-path-comment");
    for (label, use_src) in [
        ("typed-destructured-param", "const x = require('./factory')()\nconst srv = { listen () { return 1 } }\nclass Server { listen () { return 1 } }\nfunction run ({ srv }: { srv: Server }) { return srv.listen() }\n"),
        ("typed-array-param", "const x = require('./factory')()\nconst srv = { listen () { return 1 } }\nclass Server { listen () { return 1 } }\nfunction run ([srv]: Server[]) { return srv.listen() }\n"),
    ] {
        let (_dir, cg) = index(&[("factory.js", "function create () { return makeThing() }\nmodule.exports = create\n"), ("other.js", DECOY), ("use.js", use_src)]);
        assert_eq!(calls_from(&cg, "use.js"), ["run -> use.js:Server::listen"], "{label}");
    }
    let plain_factory = "module.exports = { listen () { return 1 } }\n";
    let (_dir, cg) = index(&[("factory.js", plain_factory), ("other.js", DECOY), ("use.js", "const srv = require('./factory')\nfunction run (srv) { return srv.listen() }\n")]);
    let shadowed = calls_from(&cg, "use.js");
    let (_dir, cg) = index(&[("factory.js", plain_factory), ("other.js", DECOY), ("use.js", "function run (srv) { return srv.listen() }\n")]);
    assert_eq!(shadowed, calls_from(&cg, "use.js"), "plain-require-factory-listen-general");
}

/// Same spelling in sibling parameter patterns is not the same source binding.
#[test]
fn object_parameter_defaults_do_not_cross_function_boundaries() {
    let use_src = r#"
function first({
    srv = { listen() { return 1 } }
}) { return srv.listen() }
function second({
    srv = { listen() { return 2 } }
}) { return srv.listen() }
"#;
    let (_dir, cg) = index(&[("use.js", use_src), ("decoy.js", "class Decoy { listen() {} }")]);
    assert_eq!(calls_from(&cg, "use.js"), [
        "first -> use.js:first::srv::listen",
        "second -> use.js:second::srv::listen",
    ]);
}


/// A default object is a possible receiver only while this parameter still holds it.
#[test]
fn destructured_default_stops_at_a_write_to_the_same_binding() {
    let cases = [
        ("before", "srv = replacement; return srv.listen()", false),
        ("captured", "function inner(){ return srv.listen() } srv = replacement; return inner()", false),
        ("hoisted", "change(); return srv.listen(); function change(){srv = replacement}", false),
        ("unchanged-captured", "function inner(){return srv.listen()} return inner()", true),
        ("dot", "srv.listen = replacement.listen; return srv.listen()", false),
        ("bracket", "srv['listen'] = replacement.listen; return srv.listen()", false),
        ("delete", "delete srv.listen; return srv.listen()", false),
        ("loop", "let i=0,result; while(i++<2) i===2 ? result=srv.listen() : srv=replacement; return result", false),
        ("dynamic", "const key='listen'; srv[key] = replacement.listen; return srv.listen()", false),
        ("other", "srv.other = replacement.listen; return srv.listen()", true),
        ("other-bracket", "srv['other'] = replacement.listen; return srv.listen()", true),
        ("member-after", "const result = srv.listen(); srv.listen = replacement.listen; return result", true),
        ("after", "const answer = srv.listen(); srv = replacement; return answer", true),
        ("shadow", "{ let srv; srv = replacement; } return srv.listen()", true),
    ];
    for (label, body, want_default) in cases {
        let src = format!("function run({{ srv = {{ listen() {{ return 1 }} }} }}, replacement) {{ {body} }}");
        let (_dir, cg) = index(&[("use.js", &src), ("decoy.js", "class Decoy{ listen(){return 99} }")]);
        let calls = calls_from(&cg, "use.js");
        assert!(!calls.iter().any(|edge| edge.contains("decoy.js:")), "{label}: {calls:?}");
        let got_default = calls.iter().any(|edge| edge.ends_with(" -> use.js:run::srv::listen"));
        assert_eq!(got_default, want_default, "{label}: {calls:?}");
    }
}

/// Default expressions may contain local declarations that are not formal parameters.
#[test]
fn local_in_a_default_method_is_not_visible_to_the_enclosing_function() {
    let source = "const outside={listen(){return 2}}; const foo=outside; function run({srv={inner(){const foo={listen(){return 1}}}}}){return foo.listen()}";
    let (_dir, cg) = index(&[("use.js", source)]);
    let calls = calls_from(&cg, "use.js");
    assert!(!calls.iter().any(|edge| edge.contains("::inner::foo::listen")), "{calls:?}");
}


#[test]
fn unknown_outer_default_does_not_supply_a_shadowing_formal() {
    let use_src = "const x = require('./factory')()\nconst { srv = { listen () { return 1 } } } = unknown\nfunction run (srv) { return srv.listen() }\n";
    let factory = "function create () { return makeThing() }\nmodule.exports = create\n";
    for decoy in ["", DECOY] {
        let (_dir, cg) = index(&[("factory.js", factory), ("other.js", decoy), ("use.js", use_src)]);
        assert_eq!(calls_from(&cg, "use.js"), Vec::<String>::new());
    }
    let typed_src = use_src.replace("function run (srv)", "class Actual { listen() { return 42 } }\nfunction run (srv: Actual)");
    let (_dir, cg) = index(&[("factory.js", factory), ("other.js", DECOY), ("use.ts", &typed_src)]);
    assert_eq!(calls_from(&cg, "use.ts"), ["run -> use.ts:Actual::listen"]);
}

#[test]
fn a_comment_before_a_declared_value_does_not_change_how_its_calls_resolve() {
    let (_dir, cg) = index(&[
        ("use.js", "function makeIt (kind) { return kind }\nfunction plain () { const u = makeIt(); u.only() }\nfunction block () { const u = /* why */ makeIt(); u.only() }\nfunction line () {\n  const u = // why\n    makeIt()\n  u.only()\n}\nmodule.exports = { plain, block, line }\n"),
        ("only.js", "class Only {\n  only () { return 1 }\n}\nmodule.exports = Only\n"),
    ]);
    assert_eq!(
        calls_from(&cg, "use.js"),
        [
            "block -> only.js:Only::only",
            "block -> use.js:makeIt",
            "line -> only.js:Only::only",
            "line -> use.js:makeIt",
            "plain -> only.js:Only::only",
            "plain -> use.js:makeIt",
        ]
    );
}

/// A value that falls back to a new instance is typed by it, whichever way the fallback is written.
#[test]
fn a_binding_that_falls_back_to_a_new_instance_takes_its_type() {
    let (_dir, cg) = index(&[
        ("koa.js", "class Koa {\n  ctx () { return 1 }\n}\nmodule.exports = Koa\n"),
        ("other.js", "class Other {\n  ctx () { return 2 }\n}\nmodule.exports = Other\n"),
        (
            "use.js",
            "const Koa = require('./koa')\nfunction or (app) { app = app || new Koa(); return app.ctx() }\nfunction nullish (app) { app = app ?? new Koa(); return app.ctx() }\nfunction logical (app) { app ||= new Koa(); return app.ctx() }\nfunction member (o) { const app = o.app || new Koa(); return app.ctx() }\nfunction unknown (app) { app = app || make(); return app.ctx() }\nmodule.exports = { or, nullish, logical, member, unknown }\n",
        ),
    ]);
    assert_eq!(
        calls_from(&cg, "use.js").into_iter().filter(|edge| edge.ends_with("::ctx")).collect::<Vec<_>>(),
        ["logical -> koa.js:Koa::ctx", "member -> koa.js:Koa::ctx", "nullish -> koa.js:Koa::ctx", "or -> koa.js:Koa::ctx"]
    );
}
