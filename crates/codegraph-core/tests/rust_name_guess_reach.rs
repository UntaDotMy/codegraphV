//! What a Rust call can't reach by its name alone (upstream be3a0e08, #3252): an associated
//! function without `self` through a method call; a method of an `impl <std trait> for T` by a
//! guess whose receiver says nothing of `T`; another type's method for `Type::m` where `Type`'s
//! own `m` is derived. The issue's two crates side by side, only `app` indexed, so `ext` stays
//! outside the project. Calls whose receiver type is read keep their edges.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};

const EXT: &str = r#"pub struct Builder { on: bool }
impl Builder {
    pub fn new() -> Self { Builder { on: false } }
    pub fn enable(mut self) -> Self { self.on = true; self }
    pub fn build(self) -> bool { self.on }
}
pub struct GzBuilder { m: u32 }
impl GzBuilder {
    pub fn new() -> Self { GzBuilder { m: 0 } }
    pub fn mtime(mut self, m: u32) -> Self { self.m = m; self }
    pub fn write(self, sink: Vec<u8>, level: u32) -> Encoder { Encoder { sink, level: level + self.m } }
}
pub struct Encoder { sink: Vec<u8>, level: u32 }
impl Encoder {
    pub fn finish(self) -> Result<Sink, ()> { Ok(Sink { data: self.sink, level: self.level }) }
}
pub struct Sink { data: Vec<u8>, level: u32 }
impl Sink {
    pub fn flush(&mut self) -> Result<(), ()> { self.data.clear(); Ok(()) }
}
pub fn stdout() -> Sink { Sink { data: vec![], level: 0 } }
"#;

const APP: &str = r#"use std::io::Write;

#[derive(Default)]
pub struct Rules {
    n: u32,
}

pub struct Tokens {
    n: u32,
}

impl Default for Tokens {
    fn default() -> Self {
        Tokens { n: 1 }
    }
}

fn rules() -> Rules {
    Rules::default()
}

pub struct Graph {
    n: u32,
}

impl Graph {
    pub fn build(n: u32) -> Graph {
        Graph { n }
    }
}

fn runtime() -> bool {
    ext::Builder::new().enable().build()
}

pub struct Log {
    buf: Vec<u8>,
}

impl Write for Log {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.write(b"")?;
        Ok(())
    }
}

fn take_lock(p: &str) -> std::io::Result<std::fs::File> {
    let open = move || -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(p)
    };
    open()
}

fn write_single(data: Vec<u8>) -> Result<(), ()> {
    let enc = ext::GzBuilder::new().mtime(0).write(data, 6);
    enc.finish()?.flush()?;
    Ok(())
}

fn to_stdout() -> Result<(), ()> {
    let mut stdout = ext::stdout();
    stdout.flush()
}

fn main() {
    let r = rules();
    let t = Tokens::default();
    let g = Graph::build(r.n + t.n);
    let mut l = Log { buf: vec![] };
    let _ = l.write(b"x");
    let _ = l.flush();
    let _ = (runtime(), g.n, take_lock("x").is_ok(), write_single(vec![]), to_stdout());
}
"#;

fn index() -> (tempfile::TempDir, CodeGraph) {
    let root = tempfile::tempdir().unwrap();
    let files = [
        ("ext/Cargo.toml", "[package]\nname = \"ext\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("ext/src/lib.rs", EXT),
        (
            "app/Cargo.toml",
            "[package]\nname = \"repro_receiver\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\next = { path = \"../ext\" }\n",
        ),
        ("app/src/main.rs", APP),
    ];
    for (rel, text) in files {
        let dest = root.path().join(rel);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().join("app").to_str().unwrap(), None).unwrap();
    (root, cg)
}

/// The project functions and methods `name` calls, by qualified name, sorted.
fn calls_of(cg: &CodeGraph, name: &str) -> Vec<String> {
    let nodes = cg.get_nodes_by_file("src/main.rs").unwrap();
    let Some(caller) = nodes
        .iter()
        .find(|n| n.name == name && matches!(n.kind, NodeKind::Function | NodeKind::Method))
    else {
        panic!("no function {name}");
    };
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&caller.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| cg.get_node(&e.target).unwrap().unwrap().qualified_name)
        .collect();
    out.sort();
    out
}

#[test]
fn none_of_the_issues_five_shapes_links_a_same_named_project_method() {
    let (_root, cg) = index();
    assert_eq!(calls_of(&cg, "rules"), Vec::<String>::new(), "Rules::default() on a derived Default");
    assert_eq!(calls_of(&cg, "runtime"), Vec::<String>::new(), "an outside builder's .build()");
    let take_lock: Vec<String> = calls_of(&cg, "take_lock").into_iter().filter(|n| n.starts_with("Log::")).collect();
    assert_eq!(take_lock, Vec::<String>::new(), "std's OpenOptions .write(true)");
    assert_eq!(calls_of(&cg, "write_single"), Vec::<String>::new(), "an outside encoder's .write and .flush");
    assert_eq!(calls_of(&cg, "to_stdout"), Vec::<String>::new(), "an outside stdout's .flush");
}

#[test]
fn calls_through_a_path_a_typed_receiver_and_self_keep_their_edges() {
    let (_root, cg) = index();
    assert_eq!(
        calls_of(&cg, "main"),
        [
            "Graph::build",
            "Log::flush",
            "Log::write",
            "Tokens::default",
            "rules",
            "runtime",
            "take_lock",
            "to_stdout",
            "write_single",
        ]
    );
    assert_eq!(calls_of(&cg, "flush"), ["Log::write"]);
}
