//! Upstream b2862791 + 723781d9 (their #3254, #3382): a Rust method passed as a value through its
//! path, `g.map(Graph::counts)`, references that method, as a free function passed by name already
//! does. The path names what the same path written as a call names: its module, the file's `use`
//! lines and `Self` decide, so a std type that only shares a project type's name
//! (`std::io::Error::other`) and another module's type of the same name never take the edge.
//! Variants and constants take none, nor does a method of an `impl Trait for T` block (which impl
//! Rust picks for a value is past what the index can tell) or another type's method. Ported from
//! `__tests__/rust-method-path-value.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    let cargo = ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    for (rel, content) in std::iter::once(&cargo).chain(files) {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

fn lines(l: &[&str]) -> String {
    l.join("\n")
}

/// What `name` references or calls, as `<kind> <file>:<qualified name>`, sorted.
fn out_of(cg: &CodeGraph, name: &str) -> Vec<String> {
    let Some(node) = cg.get_nodes_by_name(name).unwrap().into_iter().find(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method)) else {
        return vec![format!("<{name} is not indexed>")];
    };
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&node.id)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind, EdgeKind::References | EdgeKind::Calls))
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("{} {}:{}", e.kind.as_str(), t.file_path, t.qualified_name)
        })
        .collect();
    out.sort();
    out
}

fn with(got: Vec<String>, pred: impl Fn(&str) -> bool) -> Vec<String> {
    got.into_iter().filter(|e| pred(e)).collect()
}

fn assert_contains(got: Vec<String>, want: &str) {
    assert!(got.iter().any(|g| g == want), "want {want} in {got:?}");
}

/// Every expectation a test misses, reported together.
#[derive(Default)]
struct Misses(Vec<String>);

impl Misses {
    fn none(&mut self, what: &str, got: Vec<String>) {
        if !got.is_empty() {
            self.0.push(format!("{what}: got {got:?}, want none"));
        }
    }
    fn has(&mut self, what: &str, got: Vec<String>, want: &str) {
        if !got.iter().any(|g| g == want) {
            self.0.push(format!("{what}: got {got:?}, want it to contain {want}"));
        }
    }
    fn assert_none(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

const GRAPH: &str = "pub struct Graph { n: u32 }\n\nimpl Graph {\n    pub fn counts(&self) -> u32 { self.n }\n}\n";

fn is_ref_path(e: &str) -> bool {
    e.starts_with("references") && e.contains("::")
}

#[test]
fn references_the_method_as_a_free_function_passed_by_name_does() {
    let main = format!("{GRAPH}\nfn helper(x: u32) -> u32 {{ x + 1 }}\n\nfn report(g: Option<&Graph>) -> Option<u32> {{ g.map(Graph::counts) }}\n\nfn plain(v: Vec<u32>) -> Vec<u32> {{ v.into_iter().map(helper).collect() }}\n\nfn main() {{}}\n");
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    m.has("report", out_of(&cg, "report"), "references src/main.rs:Graph::counts");
    m.has("plain", out_of(&cg, "plain"), "references src/main.rs:helper");
    m.assert_none();
}

#[test]
fn follows_the_use_line_a_module_path_and_self() {
    let graph_rs = format!("{GRAPH}\nimpl Graph {{\n    fn double(x: u32) -> u32 {{ x * 2 }}\n    pub fn all(v: Vec<u32>) -> Vec<u32> {{ v.into_iter().map(Self::double).collect() }}\n}}\n");
    let (_dir, cg) = index(&[
        (
            "src/main.rs",
            "mod graph;\nmod other;\nuse crate::graph::Graph;\n\nfn report(g: Option<&Graph>) -> Option<u32> { g.map(Graph::counts) }\n\nfn elsewhere(g: Option<&other::Graph>) -> Option<u32> { g.map(other::Graph::counts) }\n\nfn main() {}\n",
        ),
        ("src/graph.rs", &graph_rs),
        ("src/other.rs", GRAPH),
    ]);
    let mut m = Misses::default();
    let report = with(out_of(&cg, "report"), |e| e.contains("counts"));
    if report != ["references src/graph.rs:Graph::counts"] {
        m.0.push(format!("report: {report:?}"));
    }
    let elsewhere = with(out_of(&cg, "elsewhere"), |e| e.contains("counts"));
    if elsewhere != ["references src/other.rs:Graph::counts"] {
        m.0.push(format!("elsewhere: {elsewhere:?}"));
    }
    let all = with(out_of(&cg, "all"), |e| e.contains("double"));
    if all != ["references src/graph.rs:Graph::double"] {
        m.0.push(format!("all: {all:?}"));
    }
    m.assert_none();
}

#[test]
fn never_takes_a_project_type_that_only_shares_the_name_of_a_std_or_dependency_type() {
    let use_io = lines(&[
        "use std::io::Error;",
        "pub fn imported(r: Result<u8, String>) -> Result<u8, Error> { r.map_err(Error::other) }",
        "pub fn called(m: String) -> Error { Error::other(m) }",
        "pub fn by_path(r: Result<u8, String>) -> Result<u8, std::io::Error> { r.map_err(std::io::Error::other) }",
        "pub fn dependency(r: Result<u8, String>) -> Result<u8, anyhow::Error> { r.map_err(anyhow::Error::new) }",
        "",
    ]);
    let (_dir, cg) = index(&[
        ("src/main.rs", "mod error;\nmod use_io;\nfn main() {}\n"),
        (
            "src/error.rs",
            "pub struct Error { m: String }\n\nimpl Error {\n    pub fn new(m: String) -> Error { Error { m } }\n    pub fn other(m: String) -> Error { Error { m } }\n}\n",
        ),
        ("src/use_io.rs", &use_io),
    ]);
    let mut m = Misses::default();
    for f in ["imported", "called", "by_path", "dependency"] {
        m.none(f, with(out_of(&cg, f), |e| e.contains("error.rs")));
    }
    m.assert_none();
}

#[test]
fn references_what_the_same_path_reaches_as_a_call_and_nothing_for_a_variant_or_a_constant() {
    let main = lines(&[
        "use std::io;",
        "pub trait SinkError { fn error_message(m: &str) -> Self; }",
        "impl SinkError for io::Error { fn error_message(m: &str) -> io::Error { io::Error::other(m.to_string()) } }",
        "pub trait Sink { type Error: SinkError; }",
        "pub enum Kind { Wrap(u32) }",
        "pub struct Limits;",
        "impl Limits { pub const MAX: u32 = 3; }",
        "",
        "fn as_value<S: Sink>(r: Result<u8, &str>, q: Result<u8, &str>) -> u32 {",
        "    let _ = r.map_err(S::Error::error_message);",
        "    let _ = q.map_err(io::Error::error_message);",
        "    let _: Vec<Kind> = vec![1u32].into_iter().map(Kind::Wrap).collect();",
        "    let m = Limits::MAX;",
        "    m",
        "}",
        "fn as_call<S: Sink>() {",
        r#"    let _ = S::Error::error_message("x");"#,
        r#"    let _ = io::Error::error_message("x");"#,
        "}",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let targets = |f: &str, kind: &str| -> Vec<String> {
        out_of(&cg, f).into_iter().filter(|e| e.starts_with(kind) && e.contains("error_message")).map(|e| e[kind.len()..].to_string()).collect()
    };
    let mut m = Misses::default();
    let (value, call) = (targets("as_value", "references"), targets("as_call", "calls"));
    if value != call {
        m.0.push(format!("as_value references {value:?}, as_call calls {call:?}"));
    }
    // A variant or a constant is no function: only the reads main already makes (the enum, the const).
    let reads = with(out_of(&cg, "as_value"), |e| e.contains("Wrap") || e.contains("MAX"));
    if reads != ["references src/main.rs:Limits::MAX"] {
        m.0.push(format!("as_value reads: {reads:?}"));
    }
    m.assert_none();
}

/// `String::from` given an `Idi` is the project's `impl From<Idi> for String`; given a `&str` it is the library's.
#[test]
fn references_a_std_types_method_only_where_the_projects_impl_is_the_one() {
    let main = lines(&[
        "pub enum Idi { Install }",
        "impl From<Idi> for String { fn from(_e: Idi) -> Self { String::new() } }",
        "pub fn labels(v: Vec<&str>) -> Vec<String> { v.into_iter().map(String::from).collect() }",
        "pub fn installs(v: Vec<Idi>) -> Vec<String> {",
        "    let _x = String::from(Idi::Install);",
        "    v.into_iter().map(String::from).collect()",
        "}",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    m.none("labels", with(out_of(&cg, "labels"), |e| e.contains("from")));
    m.has("installs", out_of(&cg, "installs"), "references src/main.rs:String::from");
    m.has("installs", out_of(&cg, "installs"), "calls src/main.rs:String::from");
    m.assert_none();
}

#[test]
fn never_takes_a_project_method_for_a_std_types_or_for_a_primitives() {
    let main = lines(&[
        "pub struct Name;",
        "impl Name {",
        "    pub fn from(s: &str) -> Name { Name }",
        "    pub fn max(a: u32, b: u32) -> u32 { a }",
        "}",
        "fn convert(v: Vec<&str>) -> Vec<String> { v.into_iter().map(String::from).collect() }",
        "fn biggest(v: Vec<u32>) -> Option<u32> { v.into_iter().reduce(u32::max) }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    for f in ["convert", "biggest"] {
        m.none(f, with(out_of(&cg, f), |e| e.contains("Name")));
    }
    m.assert_none();
}

#[test]
fn references_nothing_for_string_from_when_a_project_type_is_also_named_string() {
    let main = lines(&[
        "mod s { pub struct String; }",
        "pub enum Idi { Install }",
        "impl From<Idi> for String { fn from(_e: Idi) -> Self { String::new() } }",
        "pub fn labels(v: Vec<&str>) -> Vec<String> { v.into_iter().map(String::from).collect() }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    assert_eq!(with(out_of(&cg, "labels"), |e| e.starts_with("references") && e.contains("from")), Vec::<String>::new());
}

#[test]
fn references_a_macro_declared_types_inherent_method_and_a_traits_own_method() {
    let main = lines(&[
        "macro_rules! mk { ($n:ident) => { pub struct $n { n: u32 } }; }",
        "mk!(Graph);",
        "impl Graph { pub fn counts(&self) -> u32 { self.n } }",
        "pub trait Shape {",
        "    fn area(&self) -> u32;",
        "}",
        "pub fn report(g: Option<&Graph>) -> Option<u32> { g.map(Graph::counts) }",
        "pub fn areas(v: Vec<Box<dyn Shape>>) -> Vec<u32> { v.iter().map(Shape::area).collect() }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    m.has("report", out_of(&cg, "report"), "references src/main.rs:Graph::counts");
    m.has("areas", out_of(&cg, "areas"), "references src/main.rs:Shape::area");
    m.assert_none();
}

/// The `impl` that Rust picks for a value is the one the argument's type chooses, and only one that is written has a method to point at: not a derived one, nor the type's own method of the name.
#[test]
fn references_the_method_of_the_trait_impl_that_the_types_choose() {
    let main = lines(&[
        "use std::path::{Path, PathBuf};",
        "pub trait Probe {",
        "    fn exists(&self) -> bool;",
        "}",
        "impl Probe for Path {",
        "    fn exists(&self) -> bool { true }",
        "}",
        "pub trait PathExt {",
        "    fn normalize(&self) -> PathBuf;",
        "}",
        "impl PathExt for Path {",
        "    fn normalize(&self) -> PathBuf { self.to_path_buf() }",
        "}",
        "#[derive(Default)]",
        "pub struct SignalInfo { n: u32 }",
        "pub struct EventInfo { n: u32 }",
        "impl Default for EventInfo {",
        "    fn default() -> Self { EventInfo { n: 0 } }",
        "}",
        "pub struct ParseErr;",
        "pub struct One { code: u32 }",
        "impl From<ParseErr> for One {",
        "    fn from(_e: ParseErr) -> Self { One { code: 1 } }",
        "}",
        "pub struct V(u32);",
        "impl std::ops::Add for V {",
        "    type Output = V;",
        "    fn add(self, o: V) -> V { V(self.0 + o.0) }",
        "}",
        "pub struct E;",
        "pub struct A;",
        "impl E { pub fn new() -> E { E } } impl From<A> for E { fn from(_x: A) -> Self { E } }",
        "pub fn present(v: Vec<&Path>) -> bool { v.into_iter().any(Path::exists) }",
        "pub fn paths(v: Vec<&Path>) -> Vec<PathBuf> { v.into_iter().map(Path::normalize).collect() }",
        "pub fn infos() -> Vec<SignalInfo> { std::iter::repeat_with(SignalInfo::default).take(3).collect() }",
        "pub fn single(r: Result<u32, ParseErr>) -> Result<u32, One> { r.map_err(One::from) }",
        "pub fn total(v: Vec<V>) -> Option<V> { v.into_iter().reduce(V::add) }",
        "pub fn conv(r: Result<u32, A>) -> Result<u32, E> { r.map_err(E::from) }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    for f in ["present", "infos", "total"] {
        m.none(f, with(out_of(&cg, f), is_ref_path));
    }
    for (f, method) in [("paths", "Path::normalize"), ("single", "One::from"), ("conv", "E::from")] {
        m.has(f, out_of(&cg, f), &format!("references src/main.rs:{method}"));
    }
    m.assert_none();
}

#[test]
fn references_an_inherent_method_written_on_one_line_before_a_trait_impl() {
    let main = lines(&[
        "pub struct E;",
        "pub struct A;",
        "impl E { pub fn new() -> E { E } } impl From<A> for E { fn from(_x: A) -> Self { E } }",
        "pub fn ctor() -> Option<E> { let f = E::new; Some(f()) }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    assert_contains(out_of(&cg, "ctor"), "references src/main.rs:E::new");
}

#[test]
fn references_the_method_of_a_trait_impl_however_it_is_written() {
    let main = lines(&[
        "use std::path::Path;",
        "pub trait Probe { fn exists(&self) -> bool; }",
        "impl Probe",
        "    for Path",
        "{",
        "    fn exists(&self) -> bool { true }",
        "}",
        "pub struct A;",
        "pub struct B;",
        "pub struct W(u8);",
        "pub trait Conv<X> { fn conv(x: X) -> Self; }",
        "impl Conv<A> for W {",
        "    fn prep() { struct L; impl L { fn z() {} } }",
        "    fn conv(_x: A) -> Self { W(0) }",
        "}",
        "impl Conv<B> for W { fn prep2(_v: impl Copy) {} fn conv(_x: B) -> Self { W(1) } }",
        "#[derive(Default)]",
        "pub struct SignalInfo { n: u32 }",
        "pub struct EventInfo { n: u32 }",
        "#[cfg(unix)] impl Default for EventInfo {",
        "    fn default() -> Self { EventInfo { n: 0 } }",
        "}",
        "pub fn present(v: Vec<&Path>) -> bool { v.into_iter().any(Path::exists) }",
        "pub fn convs(v: Vec<B>) -> Vec<W> { v.into_iter().map(W::conv).collect() }",
        "pub fn infos() -> Vec<SignalInfo> { std::iter::repeat_with(SignalInfo::default).take(3).collect() }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    for f in ["present", "infos"] {
        m.none(f, with(out_of(&cg, f), is_ref_path));
    }
    m.has("convs", out_of(&cg, "convs"), "references src/main.rs:W::conv");
    m.assert_none();
}

#[test]
fn references_no_other_types_method_of_the_name() {
    let main = lines(&[
        "pub struct S;",
        "pub struct T;",
        "impl T { pub fn new() -> T { T } }",
        "pub fn many() -> Vec<S> { std::iter::repeat_with(S::new).take(3).collect() }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    assert_eq!(with(out_of(&cg, "many"), is_ref_path), Vec::<String>::new());
}

#[test]
fn references_a_traits_own_method_after_a_trait_impl_and_an_inherent_method_after_a_for_loop() {
    let main = lines(&[
        "pub struct A;",
        "pub struct G;",
        "mod m {",
        "    pub trait U { fn u(&self); }",
        "    impl U for super::A { fn u(&self) {} }",
        "    pub trait Shape { fn area(&self) -> u8 { 3 } }",
        "    pub fn areas(v: Vec<Box<dyn Shape>>) -> Vec<u8> { v.iter().map(Shape::area).collect() }",
        "}",
        "impl m::U for G { fn u(&self) {} }",
        "pub unsafe trait Sized2 { fn size(&self) -> u8 { 1 } }",
        "pub fn sizes(v: Vec<Box<dyn Sized2>>) -> Vec<u8> { v.iter().map(Sized2::size).collect() }",
        "impl G { fn a(&self) { for _i in 0..1 {} } pub fn counts(&self) -> u32 { 0 } }",
        "pub fn report(g: Option<&G>) -> Option<u32> { g.map(G::counts) }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    let mut m = Misses::default();
    m.has("areas", out_of(&cg, "areas"), "references src/main.rs:Shape::area");
    m.has("sizes", out_of(&cg, "sizes"), "references src/main.rs:Sized2::size");
    m.has("report", out_of(&cg, "report"), "references src/main.rs:G::counts");
    m.assert_none();
}

#[test]
fn references_the_method_through_a_renamed_import_a_type_alias_and_a_generic_bound() {
    let main = lines(&[
        "mod graph;",
        "use crate::graph::Graph as G;",
        "use crate::graph::Shape;",
        "pub type Gr = crate::graph::Graph;",
        "pub fn renamed(g: Option<&G>) -> Option<u32> { g.map(G::counts) }",
        "pub fn aliased(g: Option<&Gr>) -> Option<u32> { g.map(Gr::counts) }",
        "pub fn bound<T: Shape>(v: Vec<T>) -> Vec<u32> { v.iter().map(T::area).collect() }",
        "",
        "fn main() {}",
        "",
    ]);
    let graph_rs = lines(&[
        "pub struct Graph { n: u32 }",
        "impl Graph {",
        "    pub fn counts(&self) -> u32 { self.n }",
        "}",
        "pub trait Shape {",
        "    fn area(&self) -> u32 { 0 }",
        "}",
        "impl Shape for Graph {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main), ("src/graph.rs", &graph_rs)]);
    let mut m = Misses::default();
    m.has("renamed", out_of(&cg, "renamed"), "references src/graph.rs:Graph::counts");
    m.has("aliased", out_of(&cg, "aliased"), "references src/graph.rs:Graph::counts");
    m.has("bound", out_of(&cg, "bound"), "references src/graph.rs:Shape::area");
    m.assert_none();
}

#[test]
fn references_the_method_of_a_one_line_trait_impl_with_a_braced_const_argument() {
    let main = lines(&[
        "pub trait Tr2 { fn c2() -> u8; }",
        "pub struct C2<const N: usize>;",
        "impl<const N: usize> Tr2 for C2<{ N }> { fn c2() -> u8 { 1 } }",
        "pub fn vals(v: Vec<()>) -> Vec<u8> { v.into_iter().map(|_| ()).map(|()| 0).collect::<Vec<u8>>().into_iter().chain(std::iter::once_with(C2::c2)).collect() }",
        "",
        "fn main() {}",
        "",
    ]);
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    assert_eq!(with(out_of(&cg, "vals"), is_ref_path), ["references src/main.rs:C2::c2"]);
}

#[test]
fn adds_no_reference_to_a_path_that_is_called() {
    let main = format!("{GRAPH}\nfn run(g: &Graph) -> u32 {{ Graph::counts(g) }}\n\nfn main() {{}}\n");
    let (_dir, cg) = index(&[("src/main.rs", &main)]);
    assert_eq!(with(out_of(&cg, "run"), |e| e.contains("counts")), ["calls src/main.rs:Graph::counts"]);
}
