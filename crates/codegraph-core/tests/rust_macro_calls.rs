//! Upstream 4fb11bc4 (their #3384, issue #3251): a call written inside `format!`, `assert_eq!`,
//! `vec!`, `write!`, `println!` or serde_json's `json!` links, and a variant in a `matches!`
//! pattern references its enum. Tree-sitter leaves a macro's arguments as a flat token tree, which
//! the extractor walked only for Rocket's `routes!` and `catchers!`. A macro with a syntax of its
//! own, a pattern's tuple variant and a literal's method stay unlinked. Ported from
//! `__tests__/rust-macro-calls.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn index(main: &str) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"repro_macro\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nserde_json = \"1\"\n",
    )
    .unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/main.rs"), main).unwrap();
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The calls and references out of the function or method named `name`, as `kind qualifiedName`.
fn out_of(cg: &CodeGraph, name: &str) -> Vec<String> {
    let Some(node) = cg.get_nodes_by_name(name).unwrap().into_iter().find(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method)) else {
        return vec![format!("<{name} is not indexed>")];
    };
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&node.id)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind, EdgeKind::Calls | EdgeKind::References))
        .map(|e| format!("{} {}", e.kind.as_str(), cg.get_node(&e.target).unwrap().unwrap().qualified_name))
        .collect();
    out.sort();
    out
}

const ISSUE: &str = r#"use serde_json::json;
use std::fmt;

pub enum Code {
    Bad,
    Good,
}

impl Code {
    pub fn is_known(self) -> bool {
        matches!(self, Code::Bad | Code::Good)
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Code::Bad => "bad",
            Code::Good => "good",
        }
    }
}

pub struct Error {
    code: Code,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "error {}", self.code.as_str())
    }
}

fn label() -> String {
    "x".to_string()
}

fn count() -> usize {
    3
}

fn size() -> usize {
    2
}

fn in_format() -> String {
    format!("label {}", label())
}

fn in_assert() {
    assert_eq!(count(), 3);
}

fn in_vec() -> Vec<bool> {
    vec![false; size()]
}

fn in_json() -> serde_json::Value {
    json!({"label": label(), "count": count()})
}

fn plain() -> String {
    label()
}

fn main() {
    let e = Error { code: Code::Good };
    println!("{e} {} {} {:?}", in_format(), plain(), in_vec());
    in_assert();
    let _ = in_json();
    let _ = Code::Good.is_known();
}
"#;

/// Every expectation a test misses, reported together.
#[derive(Default)]
struct Misses(Vec<String>);

impl Misses {
    fn eq(&mut self, what: &str, got: Vec<String>, want: &[&str]) {
        if got != want {
            self.0.push(format!("{what}: got {got:?}, want {want:?}"));
        }
    }
    fn has(&mut self, what: &str, got: Vec<String>, want: &[&str]) {
        if !want.iter().all(|w| got.iter().any(|g| g == w)) {
            self.0.push(format!("{what}: got {got:?}, want it to contain {want:?}"));
        }
    }
    fn assert_none(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

#[test]
fn links_the_issues_calls_in_format_assert_eq_vec_json_write_and_println() {
    let (_dir, cg) = index(ISSUE);
    let mut m = Misses::default();
    m.eq("in_format", out_of(&cg, "in_format"), &["calls label"]);
    m.eq("in_assert", out_of(&cg, "in_assert"), &["calls count"]);
    m.eq("in_vec", out_of(&cg, "in_vec"), &["calls size"]);
    m.eq("in_json", out_of(&cg, "in_json"), &["calls count", "calls label"]);
    m.has("fmt", out_of(&cg, "fmt"), &["calls Code::as_str"]);
    m.has("main", out_of(&cg, "main"), &["calls in_format", "calls in_vec", "calls plain"]);
    m.assert_none();
}

#[test]
fn references_an_enum_through_the_variants_of_a_matches_pattern() {
    let (_dir, cg) = index(ISSUE);
    let mut got = out_of(&cg, "is_known");
    got.dedup();
    assert_eq!(got, ["references Code"]);
}

#[test]
fn leaves_a_macro_with_a_syntax_of_its_own_a_patterns_tuple_variant_and_a_literals_method_alone() {
    let (_dir, cg) = index(r#"macro_rules! dsl { ($($t:tt)*) => {}; }
fn helper() -> u8 { 1 }
fn other() -> u8 { 2 }
fn guarded(x: Option<u8>) -> bool {
    matches!(x, Some(helper) if other() > 0)
}
fn untouched() {
    dsl!(helper() => other());
    println!("{}", dsl!(helper()));
    let _ = format!("{}", "s".len());
}
fn main() { let _ = guarded(None); untouched(); }
"#);
    let mut m = Misses::default();
    m.eq("guarded", out_of(&cg, "guarded"), &["calls other"]);
    m.eq("untouched", out_of(&cg, "untouched"), &[]);
    m.assert_none();
}
