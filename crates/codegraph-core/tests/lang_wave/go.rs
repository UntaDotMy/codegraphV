//! Go: upstream b550b651 (a method chain continued after a dot). Upstream 932ed66b's Go cases live
//! in `python.rs`, beside the Python ones of the same commit.

/// Upstream b550b651 (`go-chained-receivers.test.ts`, #3455): the case the commit adds. A local whose
/// value is a method chain split across lines after a dot has the type the chain returns. The file's
/// older cases came with earlier ports.
mod go_chained_receivers {
    use crate::*;

    #[test]
    fn types_local_values_from_method_chains_continued_after_a_dot() {
        let main = r#"package main

type Route struct{}
type Router struct{}

func NewRoute() *Route { return &Route{} }
func (r *Route) Host(name string) *Route { return r }
func (r *Route) Subrouter() *Router { return &Router{} }
func (r *Route) Path(p string) {}
func (r *Router) Path(p string) {}

func oneLine() {
    sub := NewRoute().Host("x").Subrouter()
    sub.Path("/a")
}

func shortDeclaration() {
    sub := NewRoute().
        Host("x").  // A selector can continue after a line comment.
        Subrouter()
    sub.Path("/a")
}

func varDeclaration() {
    route := NewRoute()
    var sub = route.Host("x").
        Subrouter()
    sub.Path("/a")
}

func headerDeclaration() {
    if sub := NewRoute().
        Host("x").Subrouter(); sub != nil {
        sub.Path("/a")
    }
}
"#;
        let p = index(&[("main.go", main)]);
        for name in ["oneLine", "shortDeclaration", "varDeclaration", "headerDeclaration"] {
            let from = p.by_kinds(&[NodeKind::Function]).into_iter().find(|n| n.name == name).unwrap_or_else(|| panic!("no {name}"));
            let paths: Vec<String> = p
                .out(&from.id, &[EdgeKind::Calls, EdgeKind::Instantiates])
                .iter()
                .map(|e| {
                    let t = p.node_of(&e.target);
                    format!("{} {} {}", e.kind, t.kind, t.qualified_name)
                })
                .filter(|s| s.ends_with("::Path"))
                .collect();
            assert_eq!(paths, strs(&["calls method Router::Path"]), "{name}");
        }
    }
}
