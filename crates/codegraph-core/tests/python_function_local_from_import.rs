//! Upstream d2f3f07e (their #3377, issue #3229): a `from x import name` written inside a Python
//! function binds `name` in that function only. Calls of `name` elsewhere in the file run the
//! file's own `def name`, not the import. The importing function's own call still reaches the
//! import, and an import the module makes (at the top, under `try:`, or in a function that
//! declares the name `global`) still binds every call in the file. Ported from
//! `__tests__/python-function-local-from-import.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

const CORE: &[(&str, &str)] = &[("pkg/__init__.py", ""), ("pkg/core.py", "def reverts(raw):\n    return [raw]\n")];

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in CORE.iter().chain(files) {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The `calls` edges out of the function named `name` in `file`, as `name@file`.
fn callees(cg: &CodeGraph, file: &str, name: &str) -> Vec<String> {
    let from = cg
        .get_nodes_by_file(file)
        .unwrap()
        .into_iter()
        .find(|n| n.name == name && n.kind.as_str() == "function")
        .unwrap_or_else(|| panic!("{name} should be indexed in {file}"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .map(|t| format!("{}@{}", t.name, t.file_path))
        .collect();
    out.sort();
    out
}

#[test]
fn the_issue_s_repro_the_wrapper_reaches_the_import_the_file_s_other_calls_the_wrapper() {
    let t = "def reverts(raw):\n    from pkg.core import reverts     # local to this function\n    return reverts(raw)\n\ndef test_one():\n    return reverts(1)                # t.py's own reverts\n\ndef test_two():\n    return [reverts(x) for x in (1, 2)]\n";
    let (_dir, cg) = index(&[("t.py", t)]);
    assert_eq!(callees(&cg, "t.py", "reverts"), ["reverts@pkg/core.py"]);
    assert_eq!(callees(&cg, "t.py", "test_one"), ["reverts@t.py"]);
    assert_eq!(callees(&cg, "t.py", "test_two"), ["reverts@t.py"]);
}

#[test]
fn keeps_a_module_level_import_binding_every_call_in_the_file() {
    let t = "from pkg.core import reverts\n\n\ndef helper():\n    from pkg.core import reverts\n    return reverts(0)\n\n\ndef test_one():\n    return reverts(1)\n";
    let (_dir, cg) = index(&[("t.py", t)]);
    assert_eq!(callees(&cg, "t.py", "helper"), ["reverts@pkg/core.py"]);
    assert_eq!(callees(&cg, "t.py", "test_one"), ["reverts@pkg/core.py"]);
}

#[test]
fn keeps_an_import_under_a_module_level_try_and_one_a_function_makes_global() {
    let a = "try:\n    from pkg.core import reverts\nexcept ImportError:\n    reverts = None\n\n\ndef test_one():\n    return reverts(1)\n";
    let b = "reverts = None\n\n\ndef setup():\n    global reverts\n    from pkg.core import reverts\n\n\ndef test_one():\n    return reverts(1)\n";
    let (_dir, cg) = index(&[("a.py", a), ("b.py", b)]);
    assert_eq!(callees(&cg, "a.py", "test_one"), ["reverts@pkg/core.py"]);
    assert_eq!(callees(&cg, "b.py", "test_one"), ["reverts@pkg/core.py"]);
}
