//! Upstream 49e0c09f (their #3483): a Rust method call on a value of an outside crate's type, or on
//! what that value's own methods return, can't mean a same-named inherent method of a project type:
//! `resp.status().is_success()` on a `reqwest::blocking::Response` is `StatusCode::is_success`, not
//! the project's `LocalResp::is_success`. A sibling crate stands in for reqwest, and only `app` is
//! indexed, so `ext` stays outside the project. Calls whose receiver can be the project's type keep
//! their edges. Ported from `__tests__/rust-outside-receiver.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const EXT: &str = r#"pub mod blocking {
    pub struct Response { code: u16 }
    impl Response {
        pub fn status(&self) -> super::StatusCode { super::StatusCode(self.code) }
    }
}
pub struct StatusCode(pub u16);
impl StatusCode {
    pub fn is_success(&self) -> bool { self.0 < 300 }
}
"#;

const APP: &str = r#"use ext::blocking::Response;

pub struct LocalResp;

impl LocalResp {
    pub fn is_success(&self) -> bool {
        true
    }
}

pub trait Wrap {
    fn local(&self) -> LocalResp;
}

impl Wrap for Response {
    fn local(&self) -> LocalResp {
        LocalResp
    }
}

fn check(resp: ext::blocking::Response) -> bool {
    resp.status().is_success()
}

fn check_ref(resp: &Response) -> bool {
    resp.status().is_success()
}

fn check_typed_local(code: u16) -> bool {
    let resp: ext::blocking::Response = make(code);
    let status: ext::StatusCode = resp.status();
    status.is_success()
}

fn make(_code: u16) -> Response {
    unimplemented!()
}

fn local_check(resp: &LocalResp) -> bool {
    resp.is_success()
}

fn wrapped(resp: &Response) -> bool {
    resp.local().is_success()
}

fn optional(o: Option<LocalResp>) -> bool {
    o.unwrap().is_success()
}

pub struct Parsed;

impl Parsed {
    pub fn parsed_ok(&self) -> bool {
        true
    }
}

impl std::str::FromStr for Parsed {
    type Err = ();
    fn from_str(_s: &str) -> Result<Self, ()> {
        Ok(Parsed)
    }
}

fn take(_p: &Parsed) {}

fn inferred(s: String) -> bool {
    let v = s.parse().unwrap();
    take(&v);
    v.parsed_ok()
}
"#;

/// Crates inside the indexed directory that the root's manifest names by `path`: one that is no
/// workspace member, and a member under another key.
const LOCAL_CRATES: &[(&str, &str)] = &[
    ("app/Cargo.toml", r#"[package]
name = "app"
version = "0.1.0"
edition = "2021"

[workspace]
members = ["core"]

[dependencies]
shared = { path = "shared" }
core2 = { package = "mycore", path = "core" }
"#),
    ("app/src/lib.rs", r#"fn shared_chain(r: shared::Resp) -> bool {
    r.status().code_ok()
}

fn renamed_chain(r: core2::CResp) -> bool {
    r.kid().kid_ok()
}
"#),
    ("app/shared/Cargo.toml", r#"[package]
name = "shared"
version = "0.1.0"
edition = "2021"
"#),
    ("app/shared/src/lib.rs", r#"pub struct Resp;
pub struct Code;
impl Resp {
    pub fn status(&self) -> Code { Code }
}
impl Code {
    pub fn code_ok(&self) -> bool { true }
}
"#),
    ("app/core/Cargo.toml", r#"[package]
name = "mycore"
version = "0.1.0"
edition = "2021"
"#),
    ("app/core/src/lib.rs", r#"pub struct CResp;
pub struct Kid;
impl CResp {
    pub fn kid(&self) -> Kid { Kid }
}
impl Kid {
    pub fn kid_ok(&self) -> bool { true }
}
"#),
];

fn index(local: bool) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    let ext_layout: [(&str, &str); 4] = [
        ("ext/Cargo.toml", "[package]\nname = \"ext\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("ext/src/lib.rs", EXT),
        ("app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\next = { path = \"../ext\" }\n"),
        ("app/src/lib.rs", APP),
    ];
    let files: &[(&str, &str)] = if local { LOCAL_CRATES } else { &ext_layout };
    for (rel, text) in files {
        let dest = dir.path().join(rel);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(dest, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().join("app").to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The project functions and methods `name` calls, by qualified name, sorted.
fn calls_of(cg: &CodeGraph, name: &str) -> Vec<String> {
    let Some(node) = cg.get_nodes_by_name(name).unwrap().into_iter().find(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method)) else {
        return vec![format!("<{name} is not indexed>")];
    };
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&node.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| cg.get_node(&e.target).unwrap().unwrap().qualified_name)
        .collect();
    out.sort();
    out
}

/// Every expectation a test misses, reported together.
#[derive(Default)]
struct Check(Vec<String>);

impl Check {
    /// @param name: the case; @param got: what the graph has; @param want: what it must have.
    fn eq(&mut self, name: &str, got: Vec<String>, want: &[&str]) {
        if got != want {
            self.0.push(format!("{name}: got {got:?}, want {want:?}"));
        }
    }
    fn done(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

#[test]
fn does_not_link_a_method_of_what_an_outside_type_returns_to_a_project_namesake() {
    let (_dir, cg) = index(false);
    let mut c = Check::default();
    c.eq("check", calls_of(&cg, "check"), &[]);
    c.eq("check_ref", calls_of(&cg, "check_ref"), &[]);
    let typed: Vec<String> = calls_of(&cg, "check_typed_local").into_iter().filter(|n| n.starts_with("LocalResp::")).collect();
    c.eq("check_typed_local", typed, &[]);
    c.done();
}

#[test]
fn keeps_calls_whose_receiver_can_be_the_project_type() {
    let (_dir, cg) = index(false);
    let mut c = Check::default();
    c.eq("local_check", calls_of(&cg, "local_check"), &["LocalResp::is_success"]);
    c.eq("wrapped", calls_of(&cg, "wrapped"), &["LocalResp::is_success", "Response::local"]);
    c.eq("optional", calls_of(&cg, "optional"), &["LocalResp::is_success"]);
    // A generic return a later use fixes: `v` is a `Parsed` by `take(&v)`.
    c.eq("inferred", calls_of(&cg, "inferred"), &["Parsed::parsed_ok", "take"]);
    c.done();
}

#[test]
fn keeps_chains_through_a_crate_the_manifest_names_by_path() {
    let (_dir, cg) = index(true);
    let mut c = Check::default();
    c.eq("shared_chain", calls_of(&cg, "shared_chain"), &["Code::code_ok", "Resp::status"]);
    c.eq("renamed_chain", calls_of(&cg, "renamed_chain"), &["CResp::kid", "Kid::kid_ok"]);
    c.done();
}
