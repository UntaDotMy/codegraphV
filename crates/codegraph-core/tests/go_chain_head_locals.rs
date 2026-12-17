//! Upstream 50587b1f and 66d42a56 (#3447, #3455): a Go local given a chain from `new(T)` or a literal
//! has the chain's return type, broken chains included; the head alone keeps its written type.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("go.mod", "module repro\n\ngo 1.21\n"),
    (
        "m.go",
        "package repro\n\ntype Router struct{}\ntype Route struct{}\n\nfunc (r *Router) Path(p string) *Route { return &Route{} }\nfunc (r *Route) Path(p string) *Route  { return r }\nfunc (r *Route) Host(h string) *Route  { return r }\nfunc (r *Route) Subrouter() *Router    { return &Router{} }\n\nfunc newChain() {\n\tsub := new(Route).Host(\"x\").Subrouter()\n\tsub.Path(\"/a\")\n}\n\nfunc literalChain() {\n\tsub := (&Route{}).Subrouter()\n\tsub.Path(\"/a\")\n}\n\nfunc literalFieldsChain() {\n\tsub := Route{}.Subrouter()\n\tsub.Path(\"/a\")\n}\n\nfunc newBroken() {\n\tsub := new(Route).\n\t\tHost(\"x\").\n\t\tSubrouter()\n\tsub.Path(\"/a\")\n}\n\nfunc literalBroken() {\n\tsub := (&Route{}).\n\t\tSubrouter()\n\tsub.Path(\"/a\")\n}\n\nfunc newAlone() {\n\tr := new(Route)\n\tr.Path(\"/a\")\n}\n\nfunc literalAlone() {\n\tr := &Route{}\n\tr.Path(\"/a\")\n}\n",
    ),
];

fn graph() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        fs::write(dir.path().join(rel), content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The `Path` methods a function calls, as qualified names. @param cg: indexed graph; @param name: function name.
fn path_calls(cg: &CodeGraph, name: &str) -> Vec<String> {
    let f = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.kind == NodeKind::Function && n.name == name)
        .unwrap_or_else(|| panic!("{name}"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&f.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| cg.get_node(&e.target).unwrap().unwrap())
        .filter(|n| n.name == "Path")
        .map(|n| n.qualified_name)
        .collect();
    out.sort();
    out
}

/// Every function whose `Path` calls differ, reported together. @param cg: indexed graph; @param cases: expected calls by function.
fn check(cg: &CodeGraph, cases: &[(&str, &[&str])]) {
    let misses: Vec<String> = cases
        .iter()
        .filter_map(|(name, want)| {
            let got = path_calls(cg, name);
            (got != *want).then(|| format!("{name}: got {got:?}, want {want:?}"))
        })
        .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn a_local_given_a_chain_from_new_or_a_literal_has_the_type_the_chain_returns() {
    let (_dir, cg) = graph();
    check(&cg, &[("newChain", &["Router::Path"]), ("literalChain", &["Router::Path"]), ("literalFieldsChain", &["Router::Path"])]);
}

#[test]
fn a_chain_broken_after_its_dots_has_the_type_it_returns() {
    let (_dir, cg) = graph();
    check(&cg, &[("newBroken", &["Router::Path"]), ("literalBroken", &["Router::Path"])]);
}

#[test]
fn a_local_given_the_head_alone_keeps_the_written_type() {
    let (_dir, cg) = graph();
    check(&cg, &[("newAlone", &["Route::Path"]), ("literalAlone", &["Route::Path"])]);
}
