//! Upstream 46450bc3 (their #3293, #3340, #3352): a local declared after a comma, or beside a
//! destructuring default, shadows an outer variable of its name. The scope reader found a name's
//! bindings only right after `const`/`let`/`var` or inside a destructuring with no `=` in it, so it
//! missed a later declarator (`let n = 0, ob = make()`) and a destructured name beside a default
//! (`const { ob = make() } = o`); the call then took the outer variable's type, and a library
//! type (react-dom's Root) dropped a call to the project's method. Ported from the 3 cases the
//! commit adds to `__tests__/js-receiver-binding-scope.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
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

/// `caller -> Owner::method` for every `calls` edge out of `file` that lands on a method, sorted.
fn method_calls(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut out = Vec::new();
    for node in cg.get_all_nodes().unwrap().into_iter().filter(|n| n.file_path == file) {
        for e in cg.get_outgoing_edges(&node.id).unwrap() {
            if e.kind != EdgeKind::Calls {
                continue;
            }
            let target = cg.get_node(&e.target).unwrap().unwrap();
            if target.kind == NodeKind::Method {
                out.push(format!("{} -> {}", node.name, target.qualified_name));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn sees_a_nearer_binding_in_a_later_declarator_or_beside_a_destructuring_default() {
    let (_dir, cg) = index(&[
        ("package.json", "{\"name\":\"app\",\"dependencies\":{\"react-dom\":\"^19.0.0\"}}"),
        ("src/Other.ts", "export class Other { paint() { return 2; } }\nexport function makeOther() { return new Other(); }\n"),
        ("src/shadow.ts", "import type { Root } from \"react-dom/client\";\nimport { makeOther, Other } from \"./Other\";\ndeclare function make(): any;\ndeclare function log(...a: any[]): void;\nlet ob: Root | null = null;\nexport function firstDeclarator() { const ob = makeOther(); ob.paint(); }\nexport function laterDeclarator() { let n = 0, ob = makeOther(); ob.paint(); }\nexport function declaratorBelow() {\n  const a = 1,\n    ob = makeOther();\n  ob.paint();\n}\nexport function destructured(o: any) { const { ob } = { ob: makeOther() }; ob.paint(); }\nexport function destructDefault(o: any) { const { ob = makeOther() } = o; ob.paint(); }\n"),
        ("src/shapes.ts", "import type { Root } from \"react-dom/client\";\nimport { makeOther, Other } from \"./Other\";\ndeclare function make(): any;\ndeclare function log(...a: any[]): void;\nlet ob: Root | null = null;\nexport function typedLater() { let n = 0, ob: Other = make(); ob.paint(); }\nexport function newLater() { const n = 1, ob = new Other(); ob.paint(); }\nexport function commaFirst() {\n  var n = 0\n    , ob = makeOther()\n  ob.paint()\n}\nexport function afterFunction() { const f = () => { return 1; }, ob = makeOther(); ob.paint(); }\nexport function afterTypeArgs() { const m = new Map<string, number>(), ob = makeOther(); ob.paint(); }\nexport function defaultFirst(o: any) {\n  const {\n    x = 1,\n    ob,\n  } = o;\n  ob.paint();\n}\nexport function nestedDefault(o: any) { const { a: [ob = makeOther()] } = o; ob.paint(); }\nexport function forHead(list: Other[]) { for (let i = 0, ob = list[0]; i < 1; i++) ob.paint(); }\n"),
        ("src/outer.tsx", "import type { Root } from \"react-dom/client\";\nimport { makeOther, Other } from \"./Other\";\ndeclare function make(): any;\ndeclare function log(...a: any[]): void;\nlet ob: Root | null = null;\nexport function commaExpr() {\n  const n = 1\n  log(n), ob!.paint()\n}\nexport function jsxText() { const el = <p>Hi, ob, there</p>; log(el); ob!.paint(); }\nexport function objectType() { const o: { a: number, ob: string } = make(); log(o); ob!.paint(); }\nexport function typeArgs() { const m = new Map<string, typeof ob>(); log(m); ob!.paint(); }\nexport function inString() { const s = \"a, ob = 1\"; log(s); ob!.paint(); }\nexport function defaultUse(o: any) { const { a = ob } = o; log(a); ob!.paint(); }\nexport function renamedKey(o: any) { const { ob: other = 1 } = o; log(other); ob!.paint(); }\nexport function innerOnly() { function inner() { let a = 0, ob = makeOther(); return ob; } log(inner); ob!.paint(); }\n"),
    ]);
    let misses: Vec<String> = [
        ("src/shadow.ts", vec!["declaratorBelow -> Other::paint", "destructDefault -> Other::paint", "destructured -> Other::paint", "firstDeclarator -> Other::paint", "laterDeclarator -> Other::paint"]),
        (
            "src/shapes.ts",
            vec![
                "afterFunction -> Other::paint",
                "afterTypeArgs -> Other::paint",
                "commaFirst -> Other::paint",
                "defaultFirst -> Other::paint",
                "forHead -> Other::paint",
                "nestedDefault -> Other::paint",
                "newLater -> Other::paint",
                "typedLater -> Other::paint",
            ],
        ),
        ("src/outer.tsx", vec![]),
    ]
    .into_iter()
    .filter_map(|(file, want)| {
        let got = method_calls(&cg, file);
        (got != want).then(|| format!("{file}: got {got:?}, want {want:?}"))
    })
    .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn keeps_a_later_declarator_s_var_in_scope_through_its_function_for_a_bare_call() {
    let (_dir, cg) = index(&[
        ("globals.d.ts", "declare function describe(name: string, fn: () => void): void;\ndeclare function it(name: string, fn: () => void): void;\ndeclare const ready: boolean;\n"),
        ("a.test.ts", "describe('first', () => {\n  if (ready) {\n    var n = 0, setup = (): number => n;\n  }\n  it('uses first', () => { setup(); });\n});\ndescribe('second', () => {\n  const setup = (): number => 2;\n  it('uses second', () => { setup(); });\n});\n"),
    ]);
    // Two `setup`s in callbacks, which are no nodes: the call on line 5 is in the scope of the
    // first, a `var`, which holds through its function, not only the `if` block it is written in.
    let mut calls = Vec::new();
    for node in cg.get_all_nodes().unwrap().into_iter().filter(|n| n.file_path == "a.test.ts") {
        for e in cg.get_outgoing_edges(&node.id).unwrap() {
            let target = cg.get_node(&e.target).unwrap().unwrap();
            if e.kind == EdgeKind::Calls && e.line == Some(5) && target.name == "setup" {
                calls.push(format!("setup@{}", target.start_line));
            }
        }
    }
    assert_eq!(calls, ["setup@3"]);
}

#[test]
fn reads_long_and_malformed_declarations_in_bounded_time() {
    let many = (0..3000).map(|i| format!("a{i} = {i}")).collect::<Vec<_>>().join(", ");
    let deep = format!("{}{}", "[".repeat(200), "]".repeat(200));
    let mut long = String::from("import type { Root } from \"react-dom/client\";\nimport { makeOther } from \"./Other\";\nlet ob: Root | null = null;\n");
    long.push_str(&format!("export function many() {{ let {many}, ob = makeOther(); ob.paint(); }}\n"));
    long.push_str(&format!("export function deep() {{ const d = {deep}, ob = makeOther(); ob.paint(); }}\n"));
    // Many declarations of one statement each, and one never closed.
    for i in 0..2000 {
        long.push_str(&format!("const c{i} = [{i}, {{ k: {i} }}, (x: number) => x + {i}];\n"));
    }
    long.push_str("export function unclosed() { const u = [1, 2, (3, ob = 4; ob!.paint(); }\n");
    let (_dir, cg) = index(&[
        ("package.json", "{\"name\":\"app\",\"dependencies\":{\"react-dom\":\"^19.0.0\"}}"),
        ("src/Other.ts", "export class Other { paint() { return 2; } }\nexport function makeOther() { return new Other(); }\n"),
        ("src/long.ts", long.as_str()),
    ]);
    assert_eq!(method_calls(&cg, "src/long.ts"), ["deep -> Other::paint", "many -> Other::paint"]);
}
