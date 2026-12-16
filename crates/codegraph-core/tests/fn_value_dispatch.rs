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
        !late.iter().any(|e| e.contains("helper@late.ts") && e.contains("fnRef=true")),
        "inner_late asserted the late-declared shadow identity: {late:?}"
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

#[test]
fn ts_deep_destructured_shadow_and_non_binding_names() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_deep_param({ a: { b: { helper } } }: { a: { b: { helper: () => number } } }) {\n\
               function inner_deep_param() { return apply_fn(helper); }\n\
               return inner_deep_param();\n\
             }\n\
             export function outer_array_param([[helper]]: [[() => number]]) {\n\
               function inner_array_param() { return apply_fn(helper); }\n\
               return inner_array_param();\n\
             }\n\
             export function outer_mixed_param({ a: [helper] }: { a: [() => number] }) {\n\
               function inner_mixed_param() { return apply_fn(helper); }\n\
               return inner_mixed_param();\n\
             }\n\
             export function outer_wrapped_param([{ a: { helper } }]: [{ a: { helper: () => number } }]) {\n\
               function inner_wrapped_param() { return apply_fn(helper); }\n\
               return inner_wrapped_param();\n\
             }\n\
             export function outer_deep_var(source: { a: { b: { helper: () => number } } }) {\n\
               const { a: { b: { helper } } } = source;\n\
               function inner_deep_var() { return apply_fn(helper); }\n\
               return inner_deep_var();\n\
             }\n\
             export function outer_array_var(source: [[() => number]]) {\n\
               const [[helper]] = source;\n\
               function inner_array_var() { return apply_fn(helper); }\n\
               return inner_array_var();\n\
             }\n\
             export function outer_rename_target_var(source: { a: { other: () => number } }) {\n\
               const { a: { other: helper } } = source;\n\
               function inner_rename_target_var() { return apply_fn(helper); }\n\
               return inner_rename_target_var();\n\
             }\n\
             export function outer_rename_source_param({ helper: other }: { helper: () => number }) {\n\
               function inner_rename_source_param() { return apply_fn(helper); }\n\
               return inner_rename_source_param();\n\
             }\n\
             export function outer_rename_source_var(source: { a: { helper: () => number } }) {\n\
               const { a: { helper: other } } = source;\n\
               function inner_rename_source_var() { return apply_fn(helper); }\n\
               return inner_rename_source_var();\n\
             }\n\
             export function outer_default_reference_param({ other = helper }: { other?: () => number }) {\n\
               function inner_default_reference_param() { return apply_fn(helper); }\n\
               return inner_default_reference_param();\n\
             }\n\
             export function outer_default_reference_var(source: { other?: () => number }) {\n\
               const { other = helper } = source;\n\
               function inner_default_reference_var() { return apply_fn(helper); }\n\
               return inner_default_reference_var();\n\
             }\n\
             export function outer_type_only_sibling({ other }: { helper: () => number; other: () => number }) {\n\
               function inner_type_only_sibling() { return apply_fn(helper); }\n\
               return inner_type_only_sibling();\n\
             }\n\
             export function outer_nested_type_only({ a: { other } }: { a: { helper: () => number; other: () => number } }) {\n\
               function inner_nested_type_only() { return apply_fn(helper); }\n\
               return inner_nested_type_only();\n\
             }\n",
        ),
    ]);
    for name in [
        "inner_deep_param",
        "inner_array_param",
        "inner_mixed_param",
        "inner_wrapped_param",
        "inner_deep_var",
        "inner_array_var",
        "inner_rename_target_var",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@a.ts") && e.contains("fnRef=true")),
            "{name} asserted the destructured shadow identity: {edges:?}"
        );
    }
    for name in [
        "inner_rename_source_param",
        "inner_rename_source_var",
        "inner_default_reference_param",
        "inner_default_reference_var",
        "inner_type_only_sibling",
        "inner_nested_type_only",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            edges
                .iter()
                .any(|e| e == "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
            "{name} lost the imported identity to a non-binding name: {edges:?}"
        );
    }
}

#[test]
fn ts_reexport_alias_shadow_abstains_and_unshadowed_alias_keeps_identity() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("barrel.ts", "export { helper as util } from './a';\n"),
        (
            "barrel2.ts",
            "export { util as renamed } from './barrel';\n",
        ),
        (
            "main.ts",
            "import { util } from './barrel';\n\
             import { renamed } from './barrel2';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_reexport(util: () => number) {\n\
               function inner_reexport() { return apply_fn(util); }\n\
               return inner_reexport();\n\
             }\n\
             export function outer_reexport2(renamed: () => number) {\n\
               function inner_reexport2() { return apply_fn(renamed); }\n\
               return inner_reexport2();\n\
             }\n\
             export function run_reexport() { return apply_fn(util); }\n\
             export function run_reexport2() { return apply_fn(renamed); }\n",
        ),
    ]);
    for name in ["inner_reexport", "inner_reexport2"] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@a.ts") && e.contains("fnRef=true")),
            "{name} asserted the shadowed re-export alias identity: {edges:?}"
        );
    }
    for name in ["run_reexport", "run_reexport2"] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            edges
                .iter()
                .any(|e| e == "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
            "{name} lost the unshadowed re-export alias identity: {edges:?}"
        );
    }
}

#[test]
fn ts_late_sibling_and_replacement_bindings() {
    let fx = index(&[(
        "main.ts",
        "export function helper() { return 1; }\n\
         export function other() { return 2; }\n\
         export function apply_fn(cb: () => number) { return cb(); }\n\
         export function outer_sibling_late() {\n\
           { const helper = () => 3; void helper; }\n\
           function inner_sibling_late() { return apply_fn(helper); }\n\
           return inner_sibling_late();\n\
         }\n\
         export function outer_other_function_late() {\n\
           function sibling() { const helper = () => 3; return helper(); }\n\
           function inner_other_function_late() { return apply_fn(helper); }\n\
           return inner_other_function_late() + sibling();\n\
         }\n\
         export function outer_var_replacement() {\n\
           function helper() { return 3; }\n\
           var helper = other;\n\
           function inner_var_replacement() { return apply_fn(helper); }\n\
           return inner_var_replacement();\n\
         }\n\
         export function outer_assignment_replacement() {\n\
           function helper() { return 3; }\n\
           function inner_assignment_replacement() { return apply_fn(helper); }\n\
           helper = other;\n\
           return inner_assignment_replacement();\n\
         }\n\
         export function outer_valid_replacement_free() {\n\
           function helper() { return 3; }\n\
           function inner_valid_replacement_free() { return apply_fn(helper); }\n\
           return inner_valid_replacement_free();\n\
         }\n",
    )]);
    for name in ["inner_sibling_late", "inner_other_function_late"] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            edges.iter().any(|e| e == "references helper@main.ts fnRef=true synthesizedBy= identity=proven"),
            "{name} lost the top-level identity to a sibling binding: {edges:?}"
        );
    }
    for name in ["inner_var_replacement", "inner_assignment_replacement"] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@main.ts") && e.contains("identity=proven")),
            "{name} asserted a replaced nested declaration as proven: {edges:?}"
        );
    }
    let valid = fx.edges("inner_valid_replacement_free", "main.ts");
    assert!(
        valid
            .iter()
            .any(|e| e == "references helper@main.ts fnRef=true synthesizedBy= identity=proven"),
        "replacement-free nested declaration identity missing: {valid:?}"
    );
}

#[test]
fn python_middle_late_binding_and_nonlocal() {
    let fx = index(&[
        ("a.py", "def helper():\n    return 1\n"),
        (
            "main.py",
            "def apply_fn(cb):\n    return cb()\n\n\
             def outer_assign():\n    def helper():\n        return 3\n    def middle():\n        def inner_assign():\n            return apply_fn(helper)\n        helper = lambda: 4\n        return inner_assign\n    return middle\n\n\
             def outer_import():\n    def helper():\n        return 3\n    def middle():\n        def inner_import():\n            return apply_fn(helper)\n        from a import helper\n        return inner_import\n    return middle\n\n\
             def outer_for():\n    def helper():\n        return 3\n    def middle(items):\n        def inner_for():\n            return apply_fn(helper)\n        for helper in items:\n            pass\n        return inner_for\n    return middle\n\n\
             def outer_with():\n    def helper():\n        return 3\n    def middle(manager):\n        def inner_with():\n            return apply_fn(helper)\n        with manager as helper:\n            pass\n        return inner_with\n    return middle\n\n\
             def outer_same_line():\n    def helper():\n        return 3\n    def middle_same_line():\n        helper = lambda: 4; return apply_fn(helper)\n    return middle_same_line\n\n\
             def outer_before_def():\n    helper = lambda: 4\n    def helper():\n        return 3\n    def inner_before_def():\n        return apply_fn(helper)\n    return inner_before_def\n\n\
             def outer_between():\n    def helper():\n        return 3\n    helper = lambda: 4\n    def inner_between():\n        return apply_fn(helper)\n    return inner_between\n\n\
             def outer_nonlocal():\n    def helper():\n        return 3\n    def middle():\n        nonlocal helper\n        def inner_nonlocal():\n            return apply_fn(helper)\n        return inner_nonlocal\n    return middle\n",
        ),
    ]);
    for name in [
        "inner_assign",
        "inner_import",
        "inner_for",
        "inner_with",
        "middle_same_line",
        "inner_between",
    ] {
        let edges = fx.edges(name, "main.py");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@main.py") && e.contains("identity=proven")),
            "{name} asserted a shadowed or replaced nested declaration as proven: {edges:?}"
        );
    }
    for name in ["inner_before_def", "inner_nonlocal"] {
        let edges = fx.edges(name, "main.py");
        assert!(
            edges.iter().any(|e| e == "references helper@main.py fnRef=true synthesizedBy= identity=proven"),
            "{name} lost the nested declaration identity: {edges:?}"
        );
    }
}
