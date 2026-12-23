//! A bare name with several namesakes and no import, qualifier or positional evidence stays unresolved.
//! A unique name, a proven import and the caller's own copy still resolve.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, Node};
use std::fs;

/// @param files: fixture paths and contents to index.
fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (relative, content) in files {
        let path = dir.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// @param cg: indexed graph; @param name: symbol name; @param file: declaring file.
fn node(cg: &CodeGraph, name: &str, file: &str) -> Node {
    cg.get_nodes_by_name(name)
        .unwrap()
        .into_iter()
        .find(|n| n.file_path == file)
        .unwrap_or_else(|| panic!("no {name} in {file}"))
}

/// @param cg: indexed graph; @param from: calling node.
fn call_targets(cg: &CodeGraph, from: &Node) -> Vec<String> {
    cg.get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .map(|n| n.file_path)
        .collect()
}

#[test]
fn an_equidistant_python_namesake_stays_unresolved() {
    let (_dir, cg) = index(&[
        ("x/a/util.py", "def compute():\n    return 1\n"),
        ("y/b/util.py", "def compute():\n    return 2\n"),
        ("z/main.py", "def run():\n    return compute()\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "z/main.py")), Vec::<String>::new());
    cg.close();
}

#[test]
fn an_equidistant_typescript_namesake_stays_unresolved() {
    let (_dir, cg) = index(&[
        ("a/helper.ts", "export function helper(): number { return 1; }\n"),
        ("b/helper.ts", "export function helper(): number { return 2; }\n"),
        ("c/use.ts", "export function use(): number { return helper(); }\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "use", "c/use.ts")), Vec::<String>::new());
    cg.close();
}

#[test]
fn an_exported_flag_alone_does_not_break_a_far_tie() {
    let (_dir, cg) = index(&[
        ("a/helper.ts", "export function helper(): number { return 1; }\n"),
        ("b/helper.ts", "function helper(): number { return 2; }\nexport {};\n"),
        ("c/use.ts", "export function use(): number { return helper(); }\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "use", "c/use.ts")), Vec::<String>::new());
    cg.close();
}

/// A file without `import` and `export` is a script: what it declares is seen everywhere.
#[test]
fn a_scripts_function_is_global() {
    let (_dir, cg) = index(&[
        ("a/helper.ts", "export function helper(): number { return 1; }\n"),
        ("b/helper.ts", "function helper(): number { return 2; }\n"),
        ("c/use.ts", "export function use(): number { return helper(); }\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "use", "c/use.ts")), ["b/helper.ts"]);
    cg.close();
}

#[test]
fn a_deep_equidistant_distinct_namesake_still_resolves() {
    let (_dir, cg) = index(&[
        ("a/b/c/x/alpha.py", "def compute():\n    return 1\n"),
        ("a/b/c/y/beta.py", "def compute():\n    return 2\n"),
        ("a/b/c/shared/main.py", "def run():\n    return compute()\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "a/b/c/shared/main.py")).len(), 1);
    cg.close();
}

#[test]
fn a_unique_name_still_resolves() {
    let (_dir, cg) = index(&[
        ("x/a/util.py", "def solo():\n    return 1\n"),
        ("z/main.py", "def run():\n    return solo()\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "z/main.py")), ["x/a/util.py"]);
    cg.close();
}

#[test]
fn a_proven_import_still_resolves_among_namesakes() {
    let (_dir, cg) = index(&[
        ("x/a/util.py", "def compute():\n    return 1\n"),
        ("y/b/util.py", "def compute():\n    return 2\n"),
        ("z/main.py", "from x.a.util import compute\n\ndef run():\n    return compute()\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "z/main.py")), ["x/a/util.py"]);
    cg.close();
}

#[test]
fn same_directory_namesakes_still_resolve() {
    let (_dir, cg) = index(&[
        ("app/a.py", "def compute():\n    return 1\n"),
        ("app/b.py", "def compute():\n    return 2\n"),
        ("app/main.py", "def run():\n    return compute()\n"),
    ]);
    let targets = call_targets(&cg, &node(&cg, "run", "app/main.py"));
    assert_eq!(targets.len(), 1);
    assert!(targets[0].starts_with("app/"));
    cg.close();
}

#[test]
fn the_callers_own_copy_still_resolves() {
    let (_dir, cg) = index(&[
        ("src/app/util.py", "def compute():\n    return 1\n"),
        ("src/other/util.py", "def compute():\n    return 2\n"),
        ("src/app/main.py", "def run():\n    return compute()\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "src/app/main.py")), ["src/app/util.py"]);
    cg.close();
}
