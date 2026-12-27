//! Upstream 3c230869 (their #3497): a call on a closure's parameter, or on what
//! `if let Some(x) = opt.as_mut()` binds, has a type that is not written beside it but follows from
//! the value it is taken from. With `rpc.as_mut().is_none_or(|r| r.stop().is_ok())` as the one
//! caller of `Rpc::stop`, the call stayed unlinked once a `Control::stop` also existed.
//!
//! Every case has `Rpc::stop`, `Control::stop` and `Failure::stop`, so a pass means the receiver's
//! type was read, not that a unique name was matched. Ported from
//! `__tests__/rust-element-binding-receiver.test.ts`.
use codegraph_core::CodeGraph;
use std::fs;

const TYPES: &str = "
pub struct Rpc { id: u32 }
impl Rpc {
    pub fn new() -> Self { Self { id: 1 } }
    pub fn stop(&mut self) -> Result<(), ()> { Ok(()) }
}
pub struct Control;
impl Control {
    pub fn stop(&self, reason: u32) -> Result<(), ()> { let _ = reason; Ok(()) }
}
pub struct Failure;
impl Failure {
    pub fn stop(&self) {}
}
";

/// One crate whose `lib.rs` is the shared types followed by `body`.
fn index(body: &str) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("Cargo.toml"), "[package]\nname=\"elements\"\nversion=\"0.1.0\"\nedition=\"2021\"\n").unwrap();
    fs::write(dir.path().join("src/lib.rs"), format!("{TYPES}{body}")).unwrap();
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The functions and methods that call `Owner::stop`, sorted.
fn callers_of(cg: &CodeGraph, owner: &str) -> Vec<String> {
    let want = format!("{owner}::stop");
    let Some(method) = cg.get_nodes_by_name("stop").unwrap().into_iter().find(|n| n.qualified_name == want) else {
        return vec![format!("<{want} is not indexed>")];
    };
    let mut out: Vec<String> = cg.get_callers(&method.id, 1).unwrap().into_iter().map(|c| c.node.name).collect();
    out.sort();
    out.dedup();
    out
}

/// Every expectation a test misses, reported together.
struct Check<'a>(&'a CodeGraph, Vec<String>);

impl Check<'_> {
    fn eq(&mut self, owner: &str, want: &[&str]) {
        let got = callers_of(self.0, owner);
        if got != want {
            self.1.push(format!("{owner}::stop callers: got {got:?}, want {want:?}"));
        }
    }
    fn done(self) {
        assert!(self.1.is_empty(), "\n{}", self.1.join("\n"));
    }
}

#[test]
fn links_the_reported_shape_a_call_inside_a_closure_on_an_option() {
    let (_dir, cg) = index(
        "
pub fn run_turn() -> bool {
    let mut rpc: Option<Rpc> = Some(Rpc::new());
    let settled = rpc.as_mut().is_none_or(|r| r.stop().is_ok());
    settled
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &["run_turn"]);
    c.eq("Control", &[]);
    c.eq("Failure", &[]);
    c.done();
}

#[test]
fn follows_a_chain_broken_over_lines_a_block_body_and_a_closure_that_is_not_the_first_argument() {
    let (_dir, cg) = index(
        "
pub fn chained(rpc: &mut Option<Rpc>) -> bool {
    rpc
        .as_mut()
        .is_none_or(|r| r.stop().is_ok())
}
pub fn block(all: &mut Vec<Rpc>) {
    all.iter_mut().for_each(|r| {
        let _ = r.stop();
    });
}
pub fn second_argument(rpc: Option<Rpc>) -> bool {
    rpc.map_or(true, |mut r| r.stop().is_ok())
}
pub fn moved(all: Vec<Rpc>) {
    all.into_iter().for_each(move |mut r| { let _ = r.stop(); });
}
pub fn by_reference(all: &[Rpc]) -> usize {
    all.iter().filter(|&r| r.id > 0).count()
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &["block", "chained", "moved", "second_argument"]);
    c.eq("Control", &[]);
    c.done();
}

#[test]
fn routes_each_call_to_the_item_type_of_its_own_receiver() {
    let (_dir, cg) = index(
        "
pub fn stop_rpcs(all: &mut Vec<Rpc>) {
    all.iter_mut().for_each(|r| { let _ = r.stop(); });
}
pub fn stop_controls(all: &Vec<Control>) {
    all.iter().for_each(|r| { let _ = r.stop(3); });
}
pub fn on_error(result: Result<Rpc, Failure>) {
    let _ = result.map_err(|r| r.stop());
}
pub fn on_success(result: Result<Rpc, Failure>) {
    let _ = result.map(|mut r| r.stop());
}
pub fn either(result: Result<Control, Failure>) {
    result.map_or_else(|e| e.stop(), |c| { let _ = c.stop(1); });
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &["on_success", "stop_rpcs"]);
    c.eq("Control", &["either", "stop_controls"]);
    c.eq("Failure", &["either", "on_error"]);
    c.done();
}

#[test]
fn reads_a_tuple_pattern_a_field_of_the_enclosing_type_and_a_functions_return() {
    let (_dir, cg) = index(
        "
fn find() -> Option<Rpc> { None }
pub struct Pool { rpcs: Vec<Rpc>, current: Option<Box<Rpc>>, controls: Vec<Control> }
impl Pool {
    pub fn stop_all(&mut self) {
        self.rpcs.iter_mut().for_each(|r| { let _ = r.stop(); });
    }
    pub fn stop_current(&mut self) -> bool {
        self.current.as_mut().is_none_or(|r| r.stop().is_ok())
    }
    pub fn stop_controls(&self) {
        self.controls.iter().for_each(|c| { let _ = c.stop(1); });
    }
}
pub fn numbered(all: &mut Vec<Rpc>) {
    all.iter_mut().enumerate().for_each(|(i, r)| { let _ = (i, r.stop()); });
}
pub fn returned() {
    find().map(|mut r| r.stop());
}
pub fn returned_then_borrowed() {
    let mut rpc = find();
    rpc.as_mut().map(|r| r.stop());
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &["numbered", "returned", "returned_then_borrowed", "stop_all", "stop_current"]);
    c.eq("Control", &["stop_controls"]);
    c.done();
}

#[test]
fn links_if_let_while_let_and_let_else_over_a_borrowed_or_taken_option() {
    let (_dir, cg) = index(
        "
pub fn if_let() {
    let mut rpc: Option<Rpc> = Some(Rpc::new());
    if let Some(r) = rpc.as_mut() {
        let _ = r.stop();
    }
}
pub fn while_let(mut queue: Vec<Rpc>) {
    let mut next: Option<Rpc> = queue.pop();
    while let Some(mut r) = next.take() {
        let _ = r.stop();
    }
}
pub fn let_else(rpc: &mut Option<Rpc>) {
    let Some(r) = rpc.as_mut() else { return; };
    let _ = r.stop();
}
pub fn if_ok(result: &Result<Rpc, Failure>) {
    if let Err(r) = result.as_ref() {
        r.stop();
    }
}
pub fn unwrapped(rpc: &mut Option<Rpc>) {
    let r = rpc.as_mut().unwrap();
    let _ = r.stop();
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &["if_let", "let_else", "unwrapped", "while_let"]);
    c.eq("Failure", &["if_ok"]);
    c.eq("Control", &[]);
    c.done();
}

/// Only the closure whose second parameter the types make an `Rpc` has the call; the others have a value of another type.
#[test]
fn leaves_the_call_unlinked_rather_than_pick_one_of_the_three_methods() {
    let (_dir, cg) = index(
        "
pub struct Wrapper { inner: Rpc }
impl Wrapper {
    pub fn map<F: FnOnce(u32) -> u32>(&self, f: F) -> u32 { f(1) }
}
fn apply<F: Fn(u32)>(f: F) { f(1) }
pub fn two_parameters(all: &Vec<Rpc>) -> u32 {
    all.iter().fold(0, |sum, r| sum + r.stop())
}
pub fn mapped_to_something_else(all: &Vec<Rpc>) {
    all.iter().map(|x| x.id).for_each(|r| { let _ = r.stop(); });
}
pub fn primitive_items(items: &[u32]) {
    items.iter().for_each(|r| { let _ = r.stop(); });
}
pub fn nested_container(all: &Vec<Option<Rpc>>) {
    all.iter().for_each(|r| { let _ = r.stop(); });
}
pub fn bound_to_a_name() {
    let f = |r| r.stop();
    let _ = f;
}
pub fn handed_to_a_function() {
    apply(|r| { let _ = r.stop(); });
}
pub fn project_method_of_the_same_name(wrapper: &Wrapper) {
    wrapper.map(|r| r.stop());
}
pub fn from_outside(all: outside::Things) {
    all.iter().for_each(|r| { let _ = r.stop(); });
}
pub fn first_argument_is_a_value(rpc: Option<Rpc>, other: Option<Control>) {
    rpc.map_or(other.map(|c| c.stop(0).is_ok()).unwrap_or(false), |_| true);
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &["two_parameters"]);
    // The one typed call in there is still read: `other.map(|c| …)` is on an Option<Control>.
    c.eq("Control", &["first_argument_is_a_value"]);
    c.eq("Failure", &[]);
    c.done();
}

#[test]
fn does_not_link_a_method_the_item_type_does_not_have() {
    let (_dir, cg) = index(
        "
pub struct Plain;
impl Plain { pub fn id(&self) -> u32 { 1 } }
pub fn no_such_method(all: &Vec<Plain>) {
    all.iter().for_each(|r| { let _ = r.stop(); });
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Rpc", &[]);
    c.eq("Control", &[]);
    c.eq("Failure", &[]);
    c.done();
}

#[test]
fn a_type_written_on_the_parameter_still_decides() {
    let (_dir, cg) = index(
        "
pub fn typed(all: &Vec<Control>) {
    all.iter().for_each(|r: &Control| { let _ = r.stop(2); });
}
",
    );
    let mut c = Check(&cg, vec![]);
    c.eq("Control", &["typed"]);
    c.eq("Rpc", &[]);
    c.done();
}
