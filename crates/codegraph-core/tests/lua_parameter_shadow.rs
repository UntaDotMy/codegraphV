//! A Lua call through a parameter of the same name stays unresolved; proven identities still link.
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
fn call_targets(cg: &CodeGraph, from: &Node) -> Vec<(String, String, u32)> {
    let mut targets: Vec<(String, String, u32)> = cg
        .get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .map(|n| (n.name, n.file_path, n.start_line))
        .collect();
    targets.sort();
    targets
}

#[test]
fn a_parameter_shadows_the_same_file_function() {
    let (_dir, cg) = index(&[(
        "a.lua",
        "local function compute() return 1 end\n\
         local function run(compute) return compute() end\n\
         local function go() return compute() end\n",
    )]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "a.lua")), []);
    assert_eq!(
        call_targets(&cg, &node(&cg, "go", "a.lua")),
        [("compute".into(), "a.lua".into(), 1)]
    );
    cg.close();
}

#[test]
fn an_enclosing_parameter_shadows_inside_a_closure() {
    let (_dir, cg) = index(&[(
        "a.lua",
        "local function compute() return 1 end\n\
         local function run(compute)\n  local function inner() return compute() end\n  return inner()\nend\n\
         local function go() return compute() end\n",
    )]);
    assert_eq!(call_targets(&cg, &node(&cg, "inner", "a.lua")), []);
    assert_eq!(
        call_targets(&cg, &node(&cg, "go", "a.lua")),
        [("compute".into(), "a.lua".into(), 1)]
    );
    cg.close();
}

#[test]
fn a_parameter_shadows_an_imported_namesake() {
    let (_dir, cg) = index(&[
        (
            "a.lua",
            "local compute = require(\"util\").compute\n\
             local function run(compute) return compute() end\n\
             local function go() return compute() end\n",
        ),
        ("util.lua", "local M = {}\nfunction M.compute() return 1 end\nreturn M\n"),
    ]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "a.lua")), []);
    assert_eq!(
        call_targets(&cg, &node(&cg, "go", "a.lua")),
        [("compute".into(), "util.lua".into(), 2)]
    );
    cg.close();
}

#[test]
fn a_parameter_shadows_a_module_alias() {
    let (_dir, cg) = index(&[(
        "a.lua",
        "local function helper() return 1 end\n\
         local compute = helper\n\
         local function run(compute) return compute() end\n\
         local function go() return compute() end\n",
    )]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "a.lua")), []);
    assert_eq!(
        call_targets(&cg, &node(&cg, "go", "a.lua")),
        [("helper".into(), "a.lua".into(), 1)]
    );
    cg.close();
}

#[test]
fn a_nested_local_function_rebinds_the_parameter() {
    let (_dir, cg) = index(&[(
        "a.lua",
        "local function compute() return 1 end\n\
         local function run(compute)\n  local function compute() return 2 end\n  return compute()\nend\n",
    )]);
    assert_eq!(
        call_targets(&cg, &node(&cg, "run", "a.lua")),
        [("compute".into(), "a.lua".into(), 3)]
    );
    cg.close();
}

#[test]
fn a_proven_local_alias_rebinds_the_parameter() {
    let (_dir, cg) = index(&[
        (
            "a.lua",
            "local function run(compute)\n  local compute = require(\"util\").compute\n  return compute()\nend\n",
        ),
        ("util.lua", "local M = {}\nfunction M.compute() return 1 end\nreturn M\n"),
    ]);
    assert_eq!(
        call_targets(&cg, &node(&cg, "run", "a.lua")),
        [("compute".into(), "util.lua".into(), 2)]
    );
    cg.close();
}

#[test]
fn a_typed_luau_parameter_shadows_the_same_file_function() {
    let (_dir, cg) = index(&[(
        "a.luau",
        "local function compute(): number return 1 end\n\
         local function run(compute: () -> number): number return compute() end\n\
         local function go(): number return compute() end\n",
    )]);
    assert_eq!(call_targets(&cg, &node(&cg, "run", "a.luau")), []);
    assert_eq!(
        call_targets(&cg, &node(&cg, "go", "a.luau")),
        [("compute".into(), "a.luau".into(), 1)]
    );
    cg.close();
}
