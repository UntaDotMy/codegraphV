//! Upstream 41cd7759 (their #3448): a Go local given what a local closure returns has the type the
//! closure's signature writes for that result. `_, r := split(new(Route))`, with
//! `split := func(r *Route) (*Route, *Router) {…}` above it, is a `*Router`; the line scan used to
//! find the closure's own parameter `r *Route`. A local given a call that can't be read is left
//! untyped, except the variable a `:=` only assigns, which keeps its declared type.
//! Ported from `__tests__/go-closure-results.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("go.mod", "module repro\n\ngo 1.21\n"),
    ("m.go", "package repro\n\ntype Router struct{}\ntype Route struct{}\n\nfunc (r *Router) Path(p string) *Route { return &Route{} }\nfunc (r *Route) Path(p string) *Route  { return r }\nfunc (r *Route) Subrouter() *Router    { return &Router{} }\n\nfunc closureSameName() {\n\tsplit := func(r *Route) (*Route, *Router) { return r, r.Subrouter() }\n\t_, r := split(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc closureRenamed() {\n\tsplit := func(x *Route) (*Route, *Router) { return x, x.Subrouter() }\n\t_, r := split(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc splitFn(r *Route) (*Route, *Router) { return r, r.Subrouter() }\n\nfunc topLevel() {\n\t_, r := splitFn(new(Route))\n\tr.Path(\"/b\")\n}\n"),
    ("more.go", "package repro\n\ntype Maker func() *Router\n\nfunc firstResult() {\n\tsplit := func(r *Route) (*Route, *Router) { return r, r.Subrouter() }\n\tr, _ := split(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc namedResults() {\n\tsplit := func(r *Route) (rt *Route, sub *Router) { return r, r.Subrouter() }\n\t_, r := split(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc severalLines() {\n\tvar mk = func(r *Route) *Router {\n\t\treturn r.Subrouter()\n\t}\n\tr := mk(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc inHeader() {\n\tmk := func(r *Route) *Router { return r.Subrouter() }\n\tif r := mk(new(Route)); r != nil {\n\t\tr.Path(\"/b\")\n\t}\n}\n\nfunc funcParam(mk func(r *Route) *Router) {\n\tr := mk(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc laterLink() {\n\tmk := func() *Route { return &Route{} }\n\tmk().Subrouter().Path(\"/b\")\n}\n\nfunc calledWhereWritten() {\n\tr := func(r *Route) *Router { return r.Subrouter() }(new(Route))\n\tr.Path(\"/b\")\n}\n\nfunc namedFuncType(mk Maker) {\n\teach := func(r *Route) {}\n\teach(nil)\n\tr := mk()\n\tr.Path(\"/b\")\n}\n\nfunc literalLocal() {\n\tr := &Route{}\n\tr.Path(\"/b\")\n}\n\nfunc varLocal() {\n\tvar r Router\n\tr.Path(\"/b\")\n}\n\nfunc paramLocal(r *Router) {\n\tr.Path(\"/b\")\n}\n\nfunc shadowedParam(r *Route) {\n\tfunc() {\n\t\tr := &Router{}\n\t\tr.Path(\"/b\")\n\t}()\n}\n\ntype Maker2 func() (*Router, error)\n\nfunc assignedResult(mk Maker2) (r *Router) {\n\teach := func(r *Route) {}\n\teach(nil)\n\tr, err := mk()\n\t_ = err\n\tr.Path(\"/b\")\n\treturn\n}\n\nfunc assignedParam(mk Maker2, r *Router) {\n\tr, err := mk()\n\t_ = err\n\tr.Path(\"/b\")\n}\n\nfunc assignedLocal(mk Maker2) {\n\tr := &Router{}\n\tr, err := mk()\n\t_ = err\n\tr.Path(\"/b\")\n}\n\nfunc declaredInInnerBlock(mk Maker2, r *Route) {\n\tif mk != nil {\n\t\tr, err := mk()\n\t\t_ = err\n\t\tr.Path(\"/b\")\n\t}\n}\n"),
];

fn graph() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        fs::write(dir.path().join(rel), content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The `Path` methods the function `name` calls, as their qualified names.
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

/// Every function whose `Path` calls differ, reported together.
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
fn types_the_issue_s_local_by_the_closure_s_second_result_not_by_the_closure_s_parameter_of_the_same_name() {
    let (_dir, cg) = graph();
    check(&cg, &[("closureSameName", &["Router::Path"])]);
}

#[test]
fn types_it_the_same_whatever_the_closure_calls_its_parameter() {
    let (_dir, cg) = graph();
    check(&cg, &[("closureRenamed", &["Router::Path"])]);
}

#[test]
fn still_reads_a_package_function_s_results() {
    let (_dir, cg) = graph();
    check(&cg, &[("topLevel", &["Router::Path"])]);
}

#[test]
fn reads_each_result_in_its_place_and_named_results() {
    let (_dir, cg) = graph();
    check(&cg, &[("firstResult", &["Route::Path"]), ("namedResults", &["Router::Path"])]);
}

#[test]
fn reads_a_literal_written_over_several_lines_a_var_and_an_if_header() {
    let (_dir, cg) = graph();
    check(&cg, &[("severalLines", &["Router::Path"]), ("inHeader", &["Router::Path"])]);
}

#[test]
fn reads_the_func_type_a_parameter_is_declared_with() {
    let (_dir, cg) = graph();
    check(&cg, &[("funcParam", &["Router::Path"])]);
}

#[test]
fn types_a_later_link_of_a_chain_that_starts_with_the_closure_s_call() {
    let (_dir, cg) = graph();
    check(&cg, &[("laterLink", &["Router::Path"])]);
}

#[test]
fn leaves_a_local_untyped_when_its_call_can_t_be_read_whatever_else_declares_the_name() {
    let (_dir, cg) = graph();
    check(&cg, &[("calledWhereWritten", &[]), ("namedFuncType", &[])]);
}

#[test]
fn keeps_the_type_of_a_name_that_an_unreadable_short_declaration_only_assigns() {
    let (_dir, cg) = graph();
    check(&cg, &[("assignedResult", &["Router::Path"]), ("assignedParam", &["Router::Path"]), ("assignedLocal", &["Router::Path"])]);
}

#[test]
fn does_not_give_a_new_variable_the_type_of_the_one_it_shadows() {
    let (_dir, cg) = graph();
    check(&cg, &[("declaredInInnerBlock", &[])]);
}

#[test]
fn still_types_a_local_by_the_literal_the_var_or_the_parameter_that_declares_it() {
    let (_dir, cg) = graph();
    check(&cg, &[("literalLocal", &["Route::Path"]), ("varLocal", &["Router::Path"]), ("paramLocal", &["Router::Path"]), ("shadowedParam", &["Router::Path"])]);
}
