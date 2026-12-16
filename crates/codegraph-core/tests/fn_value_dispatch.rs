//! Function-value dispatch, narrowed (0.0.17 accuracy): the graph is
//! NOT changed — no synthesized `calls` edge is created for a function
//! handed on as a value. The resolver's existing `references` edge with
//! `fnRef` metadata is the only record; exact traversal follows it
//! (see the CLI exact fnRef tests). A returned bare name (`return
//! util;`) records no reference, so nothing is invented for it here.
use codegraph_core::CodeGraph;
use std::fs;

struct Fixture {
    cg: CodeGraph,
    _root: tempfile::TempDir,
}

fn index(files: &[(&str, &str)]) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in files {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    Fixture { cg, _root: root }
}

impl Fixture {
    /// `kind name@file fnRef=<bool>` outgoing edges of `name` in `file`.
    fn edges(&self, name: &str, file: &str) -> Vec<String> {
        let nodes = self.cg.store().get_all_nodes().unwrap();
        let node = nodes
            .iter()
            .find(|n| n.name == name && n.file_path == file)
            .unwrap_or_else(|| panic!("no node {name} in {file}"));
        let mut out: Vec<String> = self
            .cg
            .get_outgoing_edges(&node.id)
            .unwrap()
            .into_iter()
            .filter_map(|e| {
                let target = self.cg.get_node(&e.target).unwrap()?;
                let fn_ref = e
                    .metadata
                    .as_ref()
                    .and_then(|m| m.get("fnRef"))
                    .and_then(|v| v.as_bool())
                    == Some(true);
                let synthesized = e
                    .metadata
                    .as_ref()
                    .and_then(|m| m.get("synthesizedBy"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let identity = e
                    .metadata
                    .as_ref()
                    .and_then(|m| m.get("fnRefIdentity"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                Some(format!(
                    "{} {}@{} fnRef={} synthesizedBy={} identity={}",
                    e.kind, target.name, target.file_path, fn_ref, synthesized, identity
                ))
            })
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

#[test]
fn ts_fn_value_graph_unchanged() {
    let fx = index(&[
        (
            "a.ts",
            "export function helper() { return 1; }\n\
             export function other() { return 2; }\n",
        ),
        ("b.ts", "export function helper() { return 9; }\n"),
        (
            "main.ts",
            "import { helper as util, other } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function run_it() { return apply_fn(util); }\n\
             export function pick() { return util; }\n\
             export function table() { const fns = [util, other]; return fns[0](); }\n\
             export function mention() { return util.name; }\n\
             export function compare() { return util === other; }\n",
        ),
    ]);
    // The hand-on sites keep exactly the resolver's fnRef references
    // edge, pinned to the imported identity, and gain no calls edge.
    let run_it = fx.edges("run_it", "main.ts");
    assert!(
        run_it.iter().any(|e| e == "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
        "run_it fnRef reference missing: {run_it:?}"
    );
    assert!(
        !run_it.iter().any(|e| e.starts_with("calls helper@")),
        "graph changed: synthesized calls edge for run_it: {run_it:?}"
    );
    assert!(
        !run_it.iter().any(|e| e.contains("helper@b.ts")),
        "duplicate identity leaked: {run_it:?}"
    );
    let table = fx.edges("table", "main.ts");
    assert!(
        table.iter().any(|e| e == "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
        "table fnRef reference missing: {table:?}"
    );
    assert!(
        !table.iter().any(|e| e.starts_with("calls helper@") || e.starts_with("calls other@")),
        "graph changed: synthesized calls edge for table: {table:?}"
    );
    // A returned bare name records no reference; nothing is invented.
    let pick = fx.edges("pick", "main.ts");
    assert!(
        !pick.iter().any(|e| e.contains("helper@")),
        "returned name invented an edge: {pick:?}"
    );
    // Mentions and comparisons record no fnRef edge at all.
    for name in ["mention", "compare"] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges.iter().any(|e| e.contains("fnRef=true")),
            "{name} gained an fnRef edge: {edges:?}"
        );
    }
    // No fn-value synthesis anywhere in the graph.
    let nodes = fx.cg.store().get_all_nodes().unwrap();
    for node in &nodes {
        for edge in fx.cg.get_outgoing_edges(&node.id).unwrap() {
            assert_ne!(
                edge.metadata
                    .as_ref()
                    .and_then(|m| m.get("synthesizedBy"))
                    .and_then(|v| v.as_str()),
                Some("fn-value"),
                "synthesized fn-value edge {} -> {}",
                node.name,
                edge.target
            );
        }
    }
}

#[test]
fn ts_outer_shadow_abstains_and_nested_declaration_keeps_identity() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_param(helper: () => number) {\n\
               function inner_param() { return apply_fn(helper); }\n\
               return inner_param();\n\
             }\n\
             export function outer_var() {\n\
               const helper = () => 3;\n\
               function inner_var() { return apply_fn(helper); }\n\
               return inner_var();\n\
             }\n\
             export function outer_destructured({ helper }: { helper: () => number }) {\n\
               function inner_destructured() { return apply_fn(helper); }\n\
               return inner_destructured();\n\
             }\n\
             export function outer_catch() {\n\
               try { throw 1; } catch (helper) {\n\
                 function inner_catch() { return apply_fn(helper); }\n\
                 return inner_catch();\n\
               }\n\
             }\n\
             export function outer_block() {\n\
               { const helper = () => 3;\n\
                 function inner_block() { return apply_fn(helper); }\n\
                 return inner_block(); }\n\
             }\n\
             export function outer_destructured_var(source: { helper: () => number }) {\n\
               const { helper } = source;\n\
               function inner_destructured_var() { return apply_fn(helper); }\n\
               return inner_destructured_var();\n\
             }\n\
             export function outer_nested_destructured({ a: { helper } }: { a: { helper: () => number } }) {\n\
               function inner_nested_destructured() { return apply_fn(helper); }\n\
               return inner_nested_destructured();\n\
             }\n\
             export function outer_nested_destructured_var(source: { a: { helper: () => number } }) {\n\
               const { a: { helper } } = source;\n\
               function inner_nested_destructured_var() { return apply_fn(helper); }\n\
               return inner_nested_destructured_var();\n\
             }\n\
             export function outer_default_destructured_var(source: { helper?: () => number }) {\n\
               const { helper = () => 3 } = source;\n\
               function inner_default_destructured_var() { return apply_fn(helper); }\n\
               return inner_default_destructured_var();\n\
             }\n\
             export function outer_valid() {\n\
               function helper() { return 3; }\n\
               function inner_valid() { return apply_fn(helper); }\n\
               return inner_valid();\n\
             }\n",
        ),
    ]);
    for name in [
        "inner_param",
        "inner_var",
        "inner_destructured",
        "inner_catch",
        "inner_block",
        "inner_destructured_var",
        "inner_nested_destructured",
        "inner_nested_destructured_var",
        "inner_default_destructured_var",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges.iter().any(|e| e.contains("helper@a.ts") && e.contains("fnRef=true")),
            "{name} asserted the shadowed import identity: {edges:?}"
        );
    }
    let valid = fx.edges("inner_valid", "main.ts");
    assert!(
        valid.iter().any(|e| e == "references helper@main.ts fnRef=true synthesizedBy= identity=proven"),
        "nested declaration identity missing: {valid:?}"
    );
    assert!(
        !valid.iter().any(|e| e.contains("helper@a.ts")),
        "nested declaration leaked to the import identity: {valid:?}"
    );
}

#[test]
fn python_outer_shadow_abstains_and_nested_declaration_keeps_identity() {
    let fx = index(&[
        ("a.py", "def helper():\n    return 1\n"),
        (
            "main.py",
            "from a import helper\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def outer_param(helper):\n    def inner_param():\n        return apply_fn(helper)\n    return inner_param\n\n\
             def outer_local():\n    helper = lambda: 3\n    def inner_local():\n        return apply_fn(helper)\n    return inner_local\n\n\
             def outer_valid():\n    def helper():\n        return 3\n    def inner_valid():\n        return apply_fn(helper)\n    return inner_valid\n",
        ),
    ]);
    for name in ["inner_param", "inner_local"] {
        let edges = fx.edges(name, "main.py");
        assert!(
            !edges.iter().any(|e| e.contains("helper@a.py") && e.contains("fnRef=true")),
            "{name} asserted the shadowed import identity: {edges:?}"
        );
    }
    let valid = fx.edges("inner_valid", "main.py");
    assert!(
        valid.iter().any(|e| e == "references helper@main.py fnRef=true synthesizedBy= identity=proven"),
        "nested declaration identity missing: {valid:?}"
    );
    assert!(
        !valid.iter().any(|e| e.contains("helper@a.py")),
        "nested declaration leaked to the import identity: {valid:?}"
    );
}

#[test]
fn python_module_level_shadow_abstains_without_import() {
    let fx = index(&[(
        "main.py",
        "def helper():\n    return 1\n\n\
         def apply_fn(cb):\n    return cb()\n\n\
         def outer_param(helper):\n    def inner_param():\n        return apply_fn(helper)\n    return inner_param\n",
    )]);
    let edges = fx.edges("inner_param", "main.py");
    assert!(
        !edges.iter().any(|e| e.contains("helper@main.py") && e.contains("fnRef=true")),
        "inner_param asserted the shadowed module-level identity: {edges:?}"
    );
}

#[test]
fn ts_alias_and_late_declaration_shadow_abstain() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper as util } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_alias(util: () => number) {\n\
               function inner_alias() { return apply_fn(util); }\n\
               return inner_alias();\n\
             }\n",
        ),
        (
            "late.ts",
            "export function helper() { return 1; }\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_late() {\n\
               function inner_late() { return apply_fn(helper); }\n\
               const helper = () => 3;\n\
               return inner_late();\n\
             }\n",
        ),
    ]);
    let alias = fx.edges("inner_alias", "main.ts");
    assert!(
        !alias.iter().any(|e| e.contains("helper@a.ts") && e.contains("fnRef=true")),
        "inner_alias asserted the shadowed import alias identity: {alias:?}"
    );
    let late = fx.edges("inner_late", "late.ts");
    assert!(
        !late.iter().any(|e| e.contains("helper@late.ts") && e.contains("identity=proven")),
        "inner_late asserted the late-declared shadow identity as proven: {late:?}"
    );
}

#[test]
fn python_middle_shadow_over_nested_declaration_abstains() {
    let fx = index(&[(
        "main.py",
        "def apply_fn(cb):\n    return cb()\n\n\
         def outer():\n    def helper():\n        return 3\n    def middle(helper):\n        def inner():\n            return apply_fn(helper)\n        return inner\n    return middle\n",
    )]);
    let edges = fx.edges("inner", "main.py");
    assert!(
        !edges.iter().any(|e| e.contains("helper@main.py") && e.contains("fnRef=true")),
        "inner asserted the nested declaration shadowed by middle parameter: {edges:?}"
    );
}
