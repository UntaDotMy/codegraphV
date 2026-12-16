//! Function-value dispatch: no synthesized `calls` edge is created, and
//! only proven identity is asserted as dispatch.
use codegraph_core::CodeGraph;
use std::fs;

struct Fixture {
    cg: CodeGraph,
    _root: tempfile::TempDir,
}

/// @param files: fixture files.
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
    /// @param name: local name; @param file: source file path.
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
    let pick = fx.edges("pick", "main.ts");
    assert!(
        !pick.iter().any(|e| e.contains("helper@")),
        "returned name invented an edge: {pick:?}"
    );
    for name in ["mention", "compare"] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges.iter().any(|e| e.contains("fnRef=true")),
            "{name} gained an fnRef edge: {edges:?}"
        );
    }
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

#[test]
fn ts_binding_shape_matrix_fails_closed_and_retains_valid_identity() {
    let deep_pattern = format!(
        "const {}helper{} = source;",
        "{ a: ".repeat(70),
        " }".repeat(70)
    );
    let main = format!(
        "import {{ helper }} from './a';\n\
         import * as ns from './a';\n\
         declare function Inject(): any;\n\
         declare function dec(target: any): any;\n\
         export function apply_fn(cb: () => number) {{ return cb(); }}\n\
         export function outer_numeric_var(source: any) {{ const {{ 0: helper }} = source; function inner_numeric_var() {{ return apply_fn(helper); }} return inner_numeric_var(); }}\n\
         export function outer_numeric_param({{ 0: helper }}: any) {{ function inner_numeric_param() {{ return apply_fn(helper); }} return inner_numeric_param(); }}\n\
         export function outer_deep_return({{ a: {{ b: {{ helper }} }} }}: any): {{ ok: boolean }} {{ function inner_deep_return() {{ return apply_fn(helper); }} void inner_deep_return(); return {{ ok: true }}; }}\n\
         export async function outer_promise_return({{ a: {{ helper }} }}: any): Promise<{{ ok: boolean }}> {{ function inner_promise_return() {{ return apply_fn(helper); }} void inner_promise_return(); return {{ ok: true }}; }}\n\
         export class Service {{ constructor(@Inject() helper: () => number) {{ function inner_decorated_param() {{ return apply_fn(helper); }} void inner_decorated_param(); }} }}\n\
         export function outer_generator() {{ function* helper() {{ yield 3; }} function inner_generator() {{ return apply_fn(helper); }} return inner_generator(); }}\n\
         export function outer_deep_unknown(source: any) {{ {deep_pattern} function inner_deep_unknown() {{ return apply_fn(helper); }} return inner_deep_unknown(); }}\n\
         export const C = class helper {{ method() {{ function inner_class_expression() {{ return apply_fn(helper); }} return inner_class_expression(); }} }};\n\
         export async function load_valid() {{ return import('./a').then(({{ helper }}) => apply_fn(helper)); }}\n\
         export async function load_nested() {{ return import('./a').then(({{ a: {{ helper }} }}: any) => apply_fn(helper)); }}\n\
         export async function load_namespace() {{ return import('./a').then((helper: any) => apply_fn(helper)); }}\n\
         export function run_namespace() {{ return apply_fn(ns.helper); }}\n\
         export function outer_namespace_shadow(ns: any) {{ function inner_namespace_shadow() {{ return apply_fn(ns.helper); }} return inner_namespace_shadow(); }}\n\
         export const box = {{ helper }};\n\
         export function run_box() {{ return apply_fn(box.helper); }}\n\
         export class ThisService {{ helper() {{ return 1; }} run_this() {{ return apply_fn(this.helper); }} @dec decorated() {{ return 2; }} run_decorated() {{ return apply_fn(this.decorated); }} }}\n\
         export function outer_array_default_param([{{ other = helper }}]: any[]) {{ function inner_array_default_param() {{ return apply_fn(helper); }} return inner_array_default_param(); }}\n\
         export function outer_array_default_var(source: any[]) {{ const [{{ other = helper }}] = source; function inner_array_default_var() {{ return apply_fn(helper); }} return inner_array_default_var(); }}\n\
         export function outer_computed_var(source: any) {{ const {{ [helper]: renamed }} = source; void renamed; function inner_computed_var() {{ return apply_fn(helper); }} return inner_computed_var(); }}\n\
         export async function outer_await_import() {{ const {{ helper }} = await import('./a'); function inner_await_import() {{ return apply_fn(helper); }} return inner_await_import(); }}\n"
    );
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("main.ts", &main),
    ]);
    for name in [
        "inner_numeric_var",
        "inner_numeric_param",
        "inner_deep_return",
        "inner_promise_return",
        "inner_decorated_param",
        "inner_generator",
        "inner_deep_unknown",
        "inner_class_expression",
        "load_nested",
        "load_namespace",
        "load_valid",
        "inner_await_import",
        "inner_namespace_shadow",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@a.ts") && e.contains("identity=proven")),
            "{name} asserted a shadowed or unknown identity as proven: {edges:?}"
        );
    }
    for name in [
        "inner_array_default_param",
        "inner_array_default_var",
        "inner_computed_var",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            edges
                .iter()
                .any(|e| e == "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
            "{name} lost a valid imported identity: {edges:?}"
        );
    }
    let box_edges = fx.edges("run_box", "main.ts");
    assert!(
        !box_edges.iter().any(|e| e.contains("identity=proven")),
        "object-literal member identity was proven without property proof: {box_edges:?}"
    );
    let this_valid = fx.edges("run_this", "main.ts");
    assert!(
        this_valid
            .iter()
            .any(|e| e == "references helper@main.ts fnRef=true synthesizedBy= identity=proven"),
        "this.member identity missing: {this_valid:?}"
    );
    let decorated = fx.edges("run_decorated", "main.ts");
    assert!(
        !decorated.iter().any(|e| e.contains("identity=proven")),
        "decorated this.member identity was proven: {decorated:?}"
    );
}

#[test]
fn ts_replacement_matrix_defeats_nested_identity_proof() {
    let fx = index(&[(
        "main.ts",
        "export function helper() { return 1; }\n\
         export function other() { return 2; }\n\
         export function apply_fn(cb: () => number) { return cb(); }\n\
         export function outer_second_generator() {\n\
           function helper() { return 3; }\n\
           function* helper() { yield 4; }\n\
           function inner_second_generator() { return apply_fn(helper); }\n\
           return inner_second_generator();\n\
         }\n\
         export function outer_nested_mutator() {\n\
           function helper() { return 3; }\n\
           function mutator() { helper = other; }\n\
           function inner_nested_mutator() { return apply_fn(helper); }\n\
           mutator();\n\
           return inner_nested_mutator();\n\
         }\n\
         export function outer_for_of(items: any[]) {\n\
           function helper() { return 3; }\n\
           for ({ helper } of items) { void helper; }\n\
           function inner_for_of() { return apply_fn(helper); }\n\
           return inner_for_of();\n\
         }\n\
         export function outer_destructuring_assignment(source: any) {\n\
           function helper() { return 3; }\n\
           ({ helper } = source);\n\
           function inner_destructuring_assignment() { return apply_fn(helper); }\n\
           return inner_destructuring_assignment();\n\
         }\n",
    )]);
    for name in [
        "inner_second_generator",
        "inner_nested_mutator",
        "inner_for_of",
        "inner_destructuring_assignment",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@main.ts") && e.contains("identity=proven")),
            "{name} asserted a replaced nested declaration as proven: {edges:?}"
        );
    }
}

#[test]
fn python_binding_shape_matrix_fails_closed_and_demotes_decorated() {
    let fx = index(&[
        (
            "a.py",
            "def helper():\n    return 1\n\nclass Helper:\n    pass\n",
        ),
        (
            "conftest.py",
            "import pytest\n\n@pytest.fixture\ndef helper():\n    return lambda: 1\n",
        ),
        (
            "main.py",
            "from a import helper, Helper\nfrom conftest import helper as fixture_helper\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def dec(fn):\n    return fn\n\n\
             def outer_class():\n    def middle(Helper):\n        def inner_class():\n            return apply_fn(Helper)\n        return inner_class\n    return middle\n\n\
             def outer_fixture(fixture_helper):\n    def inner_fixture():\n        return apply_fn(fixture_helper)\n    return inner_fixture\n\n\
             def outer_global():\n    def helper():\n        return 3\n    def middle():\n        global helper\n        def inner_global():\n            return apply_fn(helper)\n        return inner_global\n    return middle\n\n\
             def outer_import_only():\n    def helper():\n        return 3\n    def middle():\n        from a import helper\n        def inner_import_only():\n            return apply_fn(helper)\n        return inner_import_only\n    return middle\n\n\
             def outer_decorated():\n    @dec\n    def helper():\n        return 3\n    def inner_decorated():\n        return apply_fn(helper)\n    return inner_decorated\n\n\
             def outer_lambda():\n    return (lambda helper: apply_fn(helper))(lambda: 3)\n\n\
             def outer_comprehension(items):\n    return [apply_fn(helper) for helper in items]\n\n\
             def outer_walrus():\n    if (helper := lambda: 3):\n        def inner_walrus():\n            return apply_fn(helper)\n        return inner_walrus\n\n\
             def outer_except():\n    try:\n        raise ValueError()\n    except ValueError as helper:\n        def inner_except():\n            return apply_fn(helper)\n        return inner_except\n\n\
             def outer_case(value):\n    match value:\n        case helper:\n            def inner_case():\n                return apply_fn(helper)\n            return inner_case\n\n\
             def outer_annotated():\n    helper: object = lambda: 3\n    def inner_annotated():\n        return apply_fn(helper)\n    return inner_annotated\n",
        ),
    ]);
    for name in ["inner_global", "inner_import_only"] {
        let edges = fx.edges(name, "main.py");
        assert!(
            !edges
                .iter()
                .any(|e| e.contains("helper@main.py") && e.contains("identity=proven")),
            "{name} asserted the nested declaration over a middle global/import binding: {edges:?}"
        );
    }
    for name in [
        "inner_class",
        "inner_fixture",
        "inner_decorated",
        "outer_lambda",
        "outer_comprehension",
        "inner_walrus",
        "inner_except",
        "inner_case",
        "inner_annotated",
    ] {
        let edges = fx.edges(name, "main.py");
        assert!(
            !edges.iter().any(|e| e.contains("identity=proven")),
            "{name} asserted a shadowed, replaced or decorated identity as proven: {edges:?}"
        );
    }
}

#[test]
fn oversized_js_scope_abstains_from_proven_identity() {
    let padding = "x".repeat(300_000);
    let main = format!(
        "import {{ helper }} from './a';\nexport function apply_fn(cb) {{ return cb(); }}\nexport function run_it() {{ const pad = '{padding}'; return apply_fn(helper); }}\n"
    );
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("main.ts", &main),
    ]);
    let edges = fx.edges("run_it", "main.ts");
    assert!(
        !edges.iter().any(|e| e.contains("identity=proven")),
        "oversized scope asserted proven identity: {edges:?}"
    );
}

/// @param edges: edge summaries.
fn has_proven(edges: &[String]) -> bool {
    for edge in edges {
        if edge.contains("identity=proven") {
            return true;
        }
    }
    false
}

/// @param edges: edge summaries; @param target: target summary prefix.
fn has_proven_target(edges: &[String], target: &str) -> bool {
    for edge in edges {
        if edge.contains(target) && edge.contains("identity=proven") {
            return true;
        }
    }
    false
}

/// @param edges: edge summaries; @param exact: expected edge summary.
fn has_exact(edges: &[String], exact: &str) -> bool {
    for edge in edges {
        if edge == exact {
            return true;
        }
    }
    false
}

#[test]
fn ts_dynamic_import_and_require_bindings_abstain_from_proven_identity() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("other.ts", "export function helper() { return 2; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function run_plain() { return apply_fn(helper); }\n\
             export async function load_other() { return import('./other').then(({ helper }) => apply_fn(helper)); }\n\
             export async function load_chained() { return import('./other').then((m) => m).then(({ helper }) => apply_fn(helper)); }\n\
             export async function load_rename() { return import('./other').then(({ helper: renamed }) => apply_fn(renamed)); }\n\
             export async function outer_await_other() { const { helper } = await import('./other'); function inner_await_other() { return apply_fn(helper); } return inner_await_other(); }\n\
             export function outer_require_other() { const { helper } = require('./other'); function inner_require_other() { return apply_fn(helper); } return inner_require_other(); }\n\
             export function outer_require_same() { const { helper } = require('./a'); function inner_require_same() { return apply_fn(helper); } return inner_require_same(); }\n",
        ),
    ]);
    let plain = fx.edges("run_plain", "main.ts");
    assert!(
        has_exact(&plain, "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
        "static import identity lost: {plain:?}"
    );
    for name in [
        "load_other",
        "load_chained",
        "load_rename",
        "inner_await_other",
        "inner_require_other",
        "inner_require_same",
    ] {
        let edges = fx.edges(name, "main.ts");
        assert!(
            !has_proven(&edges),
            "{name} asserted a dynamic-import or require binding as proven: {edges:?}"
        );
    }
}

#[test]
fn python_class_body_and_semicolon_suite_bindings_abstain() {
    let fx = index(&[(
        "main.py",
        "def apply_fn(cb):\n    return cb()\n\n\
         def outer_class_body():\n    def helper():\n        return 3\n    class C:\n        helper = lambda: 4\n        value = apply_fn(helper)\n    return C\n\n\
         def outer_class_method():\n    def helper():\n        return 3\n    class C:\n        helper = lambda: 4\n        def inner_class_method(self):\n            return apply_fn(helper)\n    return C\n\n\
         def outer_semicolon_global():\n    def helper():\n        return 3\n    def middle():\n        marker = 1; global helper\n        def inner_semicolon_global():\n            return apply_fn(helper)\n        return inner_semicolon_global\n    return middle\n\n\
         def outer_semicolon_nonlocal():\n    def helper():\n        return 3\n    def middle():\n        nonlocal helper; marker = 1\n        def inner_semicolon_nonlocal():\n            return apply_fn(helper)\n        return inner_semicolon_nonlocal\n    return middle\n\n\
         def outer_semicolon_nonlocal_assign():\n    def helper():\n        return 3\n    def middle():\n        nonlocal helper; helper = lambda: 4\n        def inner_semicolon_nonlocal_assign():\n            return apply_fn(helper)\n        return inner_semicolon_nonlocal_assign\n    return middle\n",
    )]);
    for name in ["outer_class_body", "inner_semicolon_global", "inner_semicolon_nonlocal_assign"] {
        let edges = fx.edges(name, "main.py");
        assert!(
            !has_proven_target(&edges, "helper@main.py"),
            "{name} asserted a class-body or semicolon-suite shadow as proven: {edges:?}"
        );
    }
    for name in ["inner_class_method", "inner_semicolon_nonlocal"] {
        let edges = fx.edges(name, "main.py");
        assert!(
            has_exact(&edges, "references helper@main.py fnRef=true synthesizedBy= identity=proven"),
            "{name} lost the enclosing identity: {edges:?}"
        );
    }
}

#[test]
fn long_decorator_and_rebound_target_demote_proven_identity() {
    let mut decorator_args = String::new();
    for i in 0..12 {
        decorator_args.push_str(&format!("        option_{i}=True,\n"));
    }
    let a = format!(
        "def dec(fn):\n    return fn\n\n@dec(\n{decorator_args}    )\ndef helper():\n    return 1\n"
    );
    let fx = index(&[
        ("a.py", &a),
        (
            "b.py",
            "def helper():\n    return 1\n\nhelper = lambda: 2\n",
        ),
        (
            "main.py",
            "from a import helper as decorated_helper\nfrom b import helper as rebound_helper\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_decorated():\n    return apply_fn(decorated_helper)\n\n\
             def run_rebound():\n    return apply_fn(rebound_helper)\n",
        ),
    ]);
    for name in ["run_decorated", "run_rebound"] {
        let edges = fx.edges(name, "main.py");
        assert!(
            !has_proven(&edges),
            "{name} asserted a decorated or rebound target as proven: {edges:?}"
        );
    }
}

#[test]
fn hoisted_var_and_top_level_replacement_demote_proven_identity() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_var_block(source: any) { { var { helper } = source; } function inner_var_block() { return apply_fn(helper); } return inner_var_block(); }\n\
             export function outer_var_for(items: any[]) { for (var { helper } of items) {} function inner_var_for() { return apply_fn(helper); } return inner_var_for(); }\n\
             export function outer_let_block(source: any) { { let { helper } = source; } function inner_let_block() { return apply_fn(helper); } return inner_let_block(); }\n",
        ),
        (
            "own.ts",
            "export function helper() { return 1; }\n\
             export function other() { return 2; }\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_replace() { helper = other; function inner_replace() { return apply_fn(helper); } return inner_replace(); }\n",
        ),
    ]);
    for name in ["inner_var_block", "inner_var_for"] {
        let edges = fx.edges(name, "main.ts");
        assert!(!has_proven(&edges), "{name} asserted hoisted var shadow as proven: {edges:?}");
    }
    let kept = fx.edges("inner_let_block", "main.ts");
    assert!(has_proven(&kept), "sibling let lost imported identity: {kept:?}");
    let replaced = fx.edges("inner_replace", "own.ts");
    assert!(!has_proven(&replaced), "top-level replacement kept proven identity: {replaced:?}");
}

#[test]
fn python_class_value_and_module_replacement_demote_proven_identity() {
    let fx = index(&[
        ("a.py", "def helper():\n    return 1\n"),
        (
            "main.py",
            "from a import helper\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             class Helper:\n    pass\n\n\
             def outer_class(Helper):\n    def inner_class():\n        return apply_fn(Helper)\n    return inner_class\n\n\
             def run_plain():\n    return apply_fn(Helper)\n",
        ),
        (
            "replaced.py",
            "from a import helper\n\n\
             helper = lambda: 3\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_replaced():\n    return apply_fn(helper)\n",
        ),
    ]);
    let shadowed = fx.edges("inner_class", "main.py");
    assert!(!has_proven(&shadowed), "same-file class shadow kept proven identity: {shadowed:?}");
    let kept = fx.edges("run_plain", "main.py");
    assert!(!has_proven(&kept), "class-as-value asserted as proven dispatch: {kept:?}");
    let replaced = fx.edges("run_replaced", "replaced.py");
    assert!(!has_proven(&replaced), "module replacement kept imported identity: {replaced:?}");
}

#[test]
fn ts_module_and_block_dynamic_bindings_abstain_from_proven_identity() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("other.ts", "export function helper() { return 2; }\n"),
        (
            "module.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             const { helper: module_helper } = await import('./other');\n\
             export function run_module() { return apply_fn(module_helper); }\n\
             const loaded = await import('./other');\n\
             export function run_namespace() { return apply_fn(loaded.helper); }\n",
        ),
        (
            "block.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export async function run_block() { { const { helper } = await import('./other'); return apply_fn(helper); } }\n\
             export async function run_for(items: any[]) { for (const { helper } of items) { return apply_fn(helper); } return 0; }\n\
             export class Box { static { const { helper } = require('./other'); apply_fn(helper); } }\n\
             export function run_plain() { return apply_fn(helper); }\n",
        ),
    ]);
    for (name, file) in [
        ("run_module", "module.ts"),
        ("run_block", "block.ts"),
        ("run_for", "block.ts"),
    ] {
        let edges = fx.edges(name, file);
        assert!(
            !has_proven(&edges),
            "{name} asserted a module or block dynamic binding as proven: {edges:?}"
        );
    }
    let plain = fx.edges("run_plain", "block.ts");
    assert!(has_proven(&plain), "unshadowed static import lost identity: {plain:?}");
}

#[test]
fn ts_sibling_var_and_named_expression_do_not_shadow_import() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer() { function sibling() { var helper = () => 2; return helper(); } const named = function helper() { return 3; }; const klass = class helper {}; return apply_fn(helper) + sibling() + named(); }\n",
        ),
    ]);
    let edges = fx.edges("outer", "main.ts");
    assert!(
        has_exact(&edges, "references helper@a.ts fnRef=true synthesizedBy= identity=proven"),
        "sibling var or named expression shadowed the import: {edges:?}"
    );
}

#[test]
fn python_class_header_and_module_rebound_forms_abstain() {
    let fx = index(&[
        ("a.py", "def helper():\n    return 1\n"),
        (
            "main.py",
            "from a import helper\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def outer_same_line():\n    def helper():\n        return 3\n    class C:\n        helper = lambda: 4; value = apply_fn(helper)\n    return C\n\n\
             def outer_method_default():\n    def helper():\n        return 3\n    class C:\n        helper = lambda: 4\n        def method(self, cb=helper):\n            return apply_fn(cb)\n    return C\n\n\
             def outer_nested_base():\n    def helper():\n        return 3\n    class C:\n        helper = lambda: 4\n        class Inner(helper):\n            pass\n    return C\n",
        ),
        (
            "tuple_rebound.py",
            "from a import helper\n\n\
             helper, other = (lambda: 2, lambda: 3)\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_tuple():\n    return apply_fn(helper)\n",
        ),
        (
            "conditional_rebound.py",
            "from a import helper\n\n\
             if True:\n    helper = lambda: 2\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_conditional():\n    return apply_fn(helper)\n",
        ),
        (
            "global_rebound.py",
            "from a import helper\n\n\
             def replace():\n    global helper\n    helper = lambda: 2\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_global():\n    return apply_fn(helper)\n",
        ),
    ]);
    for (name, file) in [
        ("outer_same_line", "main.py"),
        ("method", "main.py"),
        ("run_tuple", "tuple_rebound.py"),
        ("run_conditional", "conditional_rebound.py"),
        ("run_global", "global_rebound.py"),
    ] {
        let edges = fx.edges(name, file);
        assert!(
            !has_proven_target(&edges, "helper@a.py"),
            "{name} asserted a rebound or class-shadowed identity as proven: {edges:?}"
        );
    }
}

#[test]
fn python_decorator_beyond_sixty_four_lines_demotes_proven_identity() {
    let mut decorator_args = String::new();
    for i in 0..80 {
        decorator_args.push_str(&format!("        option_{i}=True,\n"));
    }
    let a = format!(
        "def dec(fn):\n    return fn\n\n@dec(\n{decorator_args}    )\ndef helper():\n    return 1\n"
    );
    let fx = index(&[
        ("a.py", &a),
        (
            "main.py",
            "from a import helper\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_decorated():\n    return apply_fn(helper)\n",
        ),
    ]);
    let edges = fx.edges("run_decorated", "main.py");
    assert!(
        !has_proven(&edges),
        "long decorator kept proven identity: {edges:?}"
    );
}

#[test]
fn event_emitter_synthesis_propagates_fnref_identity() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("other.ts", "export function helper() { return 2; }\n"),
        (
            "decorated.ts",
            "function dec(fn: any) { return fn; }\n@dec\nexport function helper() { return 2; }\n",
        ),
        (
            "proven.ts",
            "import { helper } from './a';\n\
             export class Bus {\n\
               register() { (this as any).on('ready', helper); }\n\
               fire() { (this as any).emit('ready'); }\n\
             }\n",
        ),
        (
            "unproven.ts",
            "import { helper } from './decorated';\n\
             export class Bus {\n\
               register() { (this as any).on('ready', helper); }\n\
               fire() { (this as any).emit('ready'); }\n\
             }\n",
        ),
    ]);
    let proven = fx.edges("fire", "proven.ts");
    assert!(
        proven.iter().any(|e| e.contains("synthesizedBy=event-emitter identity=proven")),
        "proven handler lost identity through event synthesis: {proven:?}"
    );
    let unproven = fx.edges("fire", "unproven.ts");
    assert!(
        unproven.iter().any(|e| e.contains("synthesizedBy=event-emitter identity=unproven")),
        "unproven handler was laundered by event synthesis: {unproven:?}"
    );
}

#[test]
fn undecorated_conftest_function_is_not_a_fixture() {
    let fx = index(&[
        ("conftest.py", "def helper():\n    return lambda: 1\n"),
        (
            "test_main.py",
            "def apply_fn(cb):\n    return cb()\n\ndef test_case(helper):\n    return apply_fn(helper)\n",
        ),
    ]);
    let edges = fx.edges("test_case", "test_main.py");
    assert!(
        !edges.iter().any(|e| e.contains("helper@conftest.py") && e.contains("identity=proven")),
        "undecorated conftest helper asserted as fixture identity: {edges:?}"
    );
}

#[test]
fn synthesis_fallback_and_mutator_do_not_launder_identity() {
    let fx = index(&[
        (
            "decorated.ts",
            "function dec(fn: any) { return fn; }\n@dec\nexport function helper() { return 2; }\n",
        ),
        (
            "event.ts",
            "import { helper } from './decorated';\nexport function apply_fn(cb: () => number) { return cb(); }\n\
             export class Bus {\n register() { apply_fn(helper); (this as any).on('ready', helper); }\n fire() { (this as any).emit('ready'); }\n}\n",
        ),
        (
            "a.ts",
            "export function helper() { return 1; }\nexport function other() { return 2; }\nexport function swap() { helper = other; }\n",
        ),
        (
            "main.ts",
            "import { helper } from './a';\nexport function apply_fn(cb: () => number) { return cb(); }\nexport function run_it() { return apply_fn(helper); }\n",
        ),
        (
            "a.py",
            "def helper():\n    return 1\n",
        ),
        (
            "main.py",
            "from a import helper\n\ndef apply_fn(cb):\n    return cb()\n\ndef outer():\n    class C:\n        helper = lambda: 4\n        f = lambda: apply_fn(helper)\n    return C\n",
        ),
    ]);
    let fire = fx.edges("fire", "event.ts");
    assert!(
        fire.iter().any(|e| e.contains("synthesizedBy=event-emitter identity=unproven")),
        "event fallback laundered decorated identity: {fire:?}"
    );
    let run_it = fx.edges("run_it", "main.ts");
    assert!(
        !run_it.iter().any(|e| e.contains("helper@a.ts") && e.contains("identity=proven")),
        "mutator rebound kept proven identity: {run_it:?}"
    );
    let class_lambda = fx.edges("C", "main.py");
    assert!(
        class_lambda.iter().any(|e| e.contains("helper@a.py") && e.contains("identity=proven")),
        "class-body binding shadowed lambda body: {class_lambda:?}"
    );
}

#[test]
fn oversized_js_ordinary_call_survives_without_proven_identity() {
    let padding = "x".repeat(300_000);
    let main = format!(
        "import {{ helper }} from './a';\nexport function apply_fn(cb) {{ return cb(); }}\nexport function run_it() {{ const pad = '{padding}'; helper(); return apply_fn(helper); }}\n"
    );
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        ("main.ts", &main),
    ]);
    let edges = fx.edges("run_it", "main.ts");
    assert!(
        edges.iter().any(|e| e.starts_with("calls helper@a.ts")),
        "oversized scope deleted ordinary call: {edges:?}"
    );
    assert!(
        !edges.iter().any(|e| e.contains("identity=proven")),
        "oversized scope kept proven identity: {edges:?}"
    );
}

#[test]
fn rebound_forms_and_sibling_mutators_do_not_prove_identity() {
    let fx = index(&[
        (
            "a.ts",
            "export function helper() { return 1; }\nexport function other() { return 2; }\nexport function swap(flag: boolean) { if (flag) helper = other; return helper; }\n",
        ),
        (
            "main.ts",
            "import { helper } from './a';\nexport function apply_fn(cb: () => number) { return cb(); }\nexport function run_it() { return apply_fn(helper); }\n",
        ),
        (
            "b.ts",
            "export function helper() { return 1; }\nfunction other() { return 2; }\nexport function swap() { const identity = (helper: () => number) => helper; helper = other; return identity; }\nexport function apply_fn(cb: () => number) { return cb(); }\nexport function run_local() { return apply_fn(helper); }\n",
        ),
        (
            "target.py",
            "def helper():\n    return 1\n\ndef replace():\n    global helper\n    helper = lambda: 2\n",
        ),
        (
            "consumer.py",
            "from target import helper\n\ndef apply_fn(cb):\n    return cb()\n\ndef run_py():\n    return apply_fn(helper)\n",
        ),
        (
            "nested.py",
            "def apply_fn(cb):\n    return cb()\n\ndef outer():\n    def helper():\n        return 3\n    def mutator():\n        nonlocal helper\n        helper = lambda: 4\n    def inner():\n        return apply_fn(helper)\n    return inner\n",
        ),
        (
            "event.ts",
            "import { helper } from './a';\nexport function apply_fn(cb: () => number) { return cb(); }\nexport function register(bus: any) { apply_fn(helper); const inner = (helper: () => number) => bus.on('ready', helper); return inner; }\nexport function fire(bus: any) { bus.emit('ready'); }\n",
        ),
    ]);
    for (name, file, target) in [
        ("run_it", "main.ts", "helper@a.ts"),
        ("run_local", "b.ts", "helper@b.ts"),
        ("run_py", "consumer.py", "helper@target.py"),
        ("inner", "nested.py", "helper@nested.py"),
    ] {
        let edges = fx.edges(name, file);
        assert!(
            !edges.iter().any(|e| e.contains(target) && e.contains("identity=proven")),
            "{name} kept proven identity after rebound: {edges:?}"
        );
    }
    let fire = fx.edges("fire", "event.ts");
    assert!(
        !fire.iter().any(|e| e.contains("synthesizedBy=event-emitter identity=proven")),
        "event fallback laundered earlier proven reference: {fire:?}"
    );
}

#[test]
fn oversized_same_file_fnref_edge_survives_unproven() {
    let padding = "x".repeat(300_000);
    let main = format!(
        "export function helper() {{ return 1; }}\nexport function apply_fn(cb) {{ return cb(); }}\nexport function run_it() {{ const pad = '{padding}'; return apply_fn(helper); }}\n"
    );
    let fx = index(&[("main.ts", &main)]);
    let edges = fx.edges("run_it", "main.ts");
    assert!(
        edges.iter().any(|e| e.contains("references helper@main.ts") && e.contains("fnRef=true")),
        "oversized scope deleted same-file fnRef edge: {edges:?}"
    );
    assert!(
        !edges.iter().any(|e| e.contains("identity=proven")),
        "oversized scope kept proven identity: {edges:?}"
    );
}
