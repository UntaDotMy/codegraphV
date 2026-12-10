//! Upstream ffaaf6f2 (their #3239): a Python `import X` names a module, never a symbol.
//!
//! `import time` is the standard library's module, and a project function that happens to be
//! named `time` is not what the file imports. It only ever links to a module file, as the module of
//! a `from X import y` already did (#2584). The names a from-import takes keep linking to whatever
//! symbol they are. Ported from `__tests__/python-import-module-target.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The `imports` edges out of a file or a function in it, as `kind:name@file`.
fn imports_of(cg: &CodeGraph, from_file: &str) -> Vec<String> {
    let file = cg.get_nodes_by_kind(NodeKind::File).unwrap().into_iter().find(|n| n.file_path == from_file);
    let file = file.unwrap_or_else(|| panic!("{from_file} should be indexed"));
    let mut sources = vec![file];
    sources.extend(cg.get_nodes_by_kind(NodeKind::Function).unwrap().into_iter().filter(|n| n.file_path == from_file));
    let mut out: Vec<String> = sources
        .iter()
        .flat_map(|n| cg.get_outgoing_edges(&n.id).unwrap())
        .filter(|e| e.kind == EdgeKind::Imports)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .map(|n| format!("{}:{}@{}", n.kind.as_str(), n.name, n.file_path))
        .collect();
    out.sort();
    out
}

fn functions(imports: Vec<String>) -> Vec<String> {
    imports.into_iter().filter(|e| e.starts_with("function:")).collect()
}

const CLOCK: &str = "def time():\n    return 0\n";

#[test]
fn the_issues_repro_import_time_does_not_link_a_project_function_named_time() {
    let (_dir, cg) = indexed(&[
        ("clock.py", CLOCK),
        ("use.py", "import time\n\ndef wait():\n    time.sleep(0.1)\n    return time.monotonic()\n"),
    ]);
    assert_eq!(imports_of(&cg, "use.py"), Vec::<String>::new());
    let time = cg.get_nodes_by_kind(NodeKind::Function).unwrap().into_iter().find(|n| n.name == "time").unwrap();
    let kinds: Vec<String> =
        cg.get_incoming_edges(&time.id).unwrap().into_iter().filter(|e| e.kind != EdgeKind::Contains).map(|e| e.kind.as_str().to_string()).collect();
    assert_eq!(kinds, Vec::<String>::new());
}

#[test]
fn nor_does_import_json_copy_random_or_logging() {
    let mut misses = Vec::new();
    for name in ["json", "copy", "random", "logging"] {
        let helpers = format!("def {name}():\n    return 0\n");
        let use_py = format!("import {name}\n\n\ndef go():\n    return {name}.x()\n");
        let (_dir, cg) = indexed(&[("helpers.py", &helpers), ("use.py", &use_py)]);
        let got = imports_of(&cg, "use.py");
        if !got.is_empty() {
            misses.push(format!("import {name}: {got:?}"));
        }
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

/// Every way of writing the statement upstream tests, plus one of this port's own.
const WRITTEN: &[(&str, &str)] = &[
    ("aliased", "import time as t\n"),
    ("second of a list", "import os, time\n"),
    ("after a semicolon", "x = 1; import time\n"),
    ("inside a function", "def wait():\n    import time\n    return time.monotonic()\n"),
    ("after a compound statement", "if True: import time\n"),
    ("continued from the line above", "import os, \\\n    time\n"),
    // Not upstream's: a column counted in UTF-16 units, after text outside ASCII.
    ("after non-ASCII text on the line", "s = \"héllo — ok\"; import time\n"),
];

#[test]
fn nor_does_an_import_statement_written_any_other_way() {
    let mut misses = Vec::new();
    for (label, code) in WRITTEN {
        let (_dir, cg) = indexed(&[("clock.py", CLOCK), ("use.py", code)]);
        let got = functions(imports_of(&cg, "use.py"));
        if !got.is_empty() {
            misses.push(format!("{label}: {got:?}"));
        }
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn still_links_an_import_of_a_project_module_to_its_file() {
    let (_dir, cg) = indexed(&[
        ("clock.py", CLOCK),
        ("pkg/__init__.py", ""),
        ("pkg/timing.py", "def time():\n    return 0\n"),
        ("use.py", "import pkg.timing\n\n\ndef go():\n    return pkg.timing.time()\n"),
    ]);
    let imports = imports_of(&cg, "use.py");
    assert!(imports.contains(&"file:timing.py@pkg/timing.py".to_string()), "{imports:?}");
    assert_eq!(functions(imports), Vec::<String>::new());
}

#[test]
fn keeps_the_function_a_from_import_takes_by_that_name() {
    let (_dir, cg) = indexed(&[("clock.py", CLOCK), ("use.py", "from clock import time\n\n\ndef go():\n    return time()\n")]);
    let imports = imports_of(&cg, "use.py");
    assert!(imports.contains(&"function:time@clock.py".to_string()), "{imports:?}");
}
