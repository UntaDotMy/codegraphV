//! Upstream dc53ff33 (their #3237): the extractor encoded a Go call on what `new(T)` returns as a
//! package factory's chain, `new().Host`, which dropped the T that types the receiver, so the
//! method went to whichever `Host` sorted nearest: gorilla/mux's route tests reached `Router`'s
//! methods. `new(T)` and `make(T, …)` now keep the named type they write (`new(Route).Host`,
//! `make(pkg.Set).Add`); any other builtin call keeps the bare name. The resolver reads the type
//! where the call is and takes its method, or links nothing for a type from outside the project.
//! Ported from `__tests__/go-new-receiver.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_extract::extract_source;
use codegraph_types::{EdgeKind, Language, NodeKind};
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("go.mod", "module example.com/p\n\ngo 1.22\n"),
    ("a_router.go", "package p\n\ntype Router struct{}\n\nfunc (r *Router) Host(h string) *Router { return r }\n\nfunc (r *Router) Path(p string) *Router { return r }\n\nfunc (r *Router) Schemes(s string) *Route { return nil }\n\nfunc (r *Router) Add(k string) {}\n\nfunc (r *Router) Ping() {}\n\nfunc (r *Router) Reticulate(s string) {}\n"),
    ("b_route.go", "package p\n\ntype Route struct{}\n\nfunc (r *Route) Host(h string) *Route { return r }\n\nfunc (r *Route) Path(p string) *Route { return r }\n\nfunc (r *Route) Schemes(s string) *Route { return r }\n\nfunc (r *Route) Subrouter() *Router { return nil }\n\ntype Set map[string]struct{}\n\nfunc (s Set) Add(k string) { s[k] = struct{}{} }\n\ntype List []int\n\nfunc (l List) Len() int { return len(l) }\n\ntype Base struct{}\n\nfunc (b *Base) Ping() {}\n\ntype Derived struct{ Base }\n"),
    ("use.go", "package p\n\nimport (\n\t\"github.com/acme/spline\"\n\n\t\"example.com/p/sub\"\n)\n\nfunc viaNew() *Route {\n\treturn new(Route).Host(\"x\")\n}\n\nfunc viaLiteral() *Route {\n\treturn (&Route{}).Host(\"y\")\n}\n\nfunc viaVar() *Route {\n\tr := new(Route)\n\treturn r.Host(\"z\")\n}\n\nfunc viaNewChain() *Route {\n\treturn new(Route).\n\t\tHost(\"x\").\n\t\tPath(\"/p\")\n}\n\nfunc viaPackage() *sub.Route {\n\treturn new(sub.Route).Host(\"w\")\n}\n\nfunc viaMake() {\n\tmake(Set).Add(\"k\")\n}\n\nfunc viaAppend(list List) int {\n\treturn append(list, 1).Len()\n}\n\nfunc viaEmbedded() {\n\tnew(Derived).Ping()\n}\n\nfunc viaRepeated() *Route {\n\treturn new(Route).Schemes(\"https\").Subrouter().Schemes(\"ftp\")\n}\n\nfunc viaOutside() {\n\tnew(spline.Reticulator).Reticulate(\"x\")\n}\n"),
    ("sub/route.go", "package sub\n\ntype Route struct{}\n\nfunc (r *Route) Host(h string) *Route { return r }\n"),
];

#[test]
fn new_t_m_and_make_t_m_the_bare_name_for_any_other_builtin_call() {
    let source = "package p\n\nfunc f(list List) {\n\tnew(Route).Host(\"x\")\n\tmake(pkg.Set, 8).Add(\"k\")\n\t_ = append(list, 1).Len()\n\tNew().Host(\"y\")\n\tnew(List[ int ]).Len()\n\tnew(*Route).Host(\"z\")\n}\n";
    let result = extract_source("use.go", source, Language::Go).unwrap();
    let mut refs: Vec<String> = result
        .unresolved_references
        .iter()
        .filter(|r| r.reference_kind.as_str() == "calls")
        .map(|r| format!("{} {}:{}", r.reference_name, r.line, r.column))
        .collect();
    refs.sort();
    let mut want = vec![
        "new(Route).Host 4:1",
        "make(pkg.Set).Add 5:1",
        "Len 6:5",
        // A package's own factory keeps its shape: the resolver reads what `New` returns.
        "New().Host 7:1",
        "new(List[int]).Len 8:1",
        // A pointer type has no methods of its own.
        "Host 9:1",
        // The builtin calls themselves.
        "new 4:1",
        "make 5:1",
        "append 6:5",
        "New 7:1",
        "new 8:1",
        "new 9:1",
    ];
    want.sort();
    assert_eq!(refs, want);
}

fn graph() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// `<line> <target file>::<target qualified name>` for every call the function `name` in use.go makes.
fn calls(cg: &CodeGraph, name: &str) -> Vec<String> {
    let f = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.file_path == "use.go" && n.name == name && n.kind == NodeKind::Function)
        .unwrap_or_else(|| panic!("{name}"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&f.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("{} {}::{}", e.line.unwrap_or(0), t.file_path, t.qualified_name)
        })
        .collect();
    out.sort();
    out
}

/// Every function whose calls differ, reported together.
fn check(cg: &CodeGraph, cases: &[(&str, &[&str])]) {
    let misses: Vec<String> = cases
        .iter()
        .filter_map(|(name, want)| {
            let got = calls(cg, name);
            (got != *want).then(|| format!("{name}: got {got:?}, want {want:?}"))
        })
        .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn links_the_issue_s_new_route_host_to_route_s_method_as_the_literal_and_the_local_already_were() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaNew", &["10 b_route.go::Route::Host"]), ("viaLiteral", &["14 b_route.go::Route::Host"]), ("viaVar", &["19 b_route.go::Route::Host"])]);
}

#[test]
fn follows_the_chain_on_to_the_method_the_first_link_returns() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaNewChain", &["23 b_route.go::Route::Host", "23 b_route.go::Route::Path"])]);
}

#[test]
fn reads_a_type_written_through_a_project_package() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaPackage", &["29 sub/route.go::Route::Host"])]);
}

#[test]
fn types_make_and_append_the_same_way() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaMake", &["33 b_route.go::Set::Add"]), ("viaAppend", &["37 b_route.go::List::Len"])]);
}

#[test]
fn reaches_a_method_embedding_promotes_into_the_type() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaEmbedded", &["41 b_route.go::Base::Ping"])]);
}

#[test]
fn tells_the_first_link_from_a_later_one_of_the_same_name() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaRepeated", &["45 a_router.go::Router::Schemes", "45 b_route.go::Route::Schemes", "45 b_route.go::Route::Subrouter"])]);
}

#[test]
fn links_nothing_for_a_type_from_outside_the_project_rather_than_a_namesake_s_method() {
    let (_dir, cg) = graph();
    check(&cg, &[("viaOutside", &[])]);
}
