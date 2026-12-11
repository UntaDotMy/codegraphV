//! A Rust struct's named fields are indexed, and each function that reads or
//! sets one links to it at the line it does (real-usage report, finding 3: a
//! query for the `fail_fast` field found only a test named after it).
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};

const MCP: &str = r#"pub struct Batch {
    commands: Vec<String>,
    /// Stop starting commands once one failed.
    pub fail_fast: bool,
}

pub struct Other {
    commands: usize,
}

fn parse(fail_fast: bool) -> Batch {
    Batch { commands: Vec::new(), fail_fast }
}

fn parse_named(stop: bool) -> Batch {
    Batch { commands: Vec::new(), fail_fast: stop }
}

fn run(batch: &Batch, failed: bool) -> usize {
    let mut count = 0;
    if batch.fail_fast && failed {
        count += 1;
    }
    count + batch.commands.len()
}

fn unrelated(batch: &Batch) -> bool {
    batch.fail_fast()
}
"#;

fn index() -> (CodeGraph, tempfile::TempDir) {
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("mcp.rs"), MCP).unwrap();
    let mut cg = CodeGraph::init(root.path().to_str().unwrap()).unwrap();
    cg.index_all(&Default::default(), None, None).unwrap();
    (cg, root)
}

#[test]
fn a_named_field_is_a_node_of_its_struct() {
    let (cg, _root) = index();
    let fields: Vec<_> = cg.get_nodes_by_kind(NodeKind::Field).unwrap();
    let mut names: Vec<String> = fields.iter().map(|n| format!("{} {}", n.qualified_name, n.start_line)).collect();
    names.sort();
    assert_eq!(names, ["Batch::commands 2", "Batch::fail_fast 4", "Other::commands 8"]);
    let fail_fast = fields.iter().find(|n| n.name == "fail_fast").unwrap();
    assert_eq!(fail_fast.signature.as_deref(), Some("fail_fast: bool"));
    assert_eq!(fail_fast.docstring.as_deref().map(str::trim), Some("Stop starting commands once one failed."));
}

#[test]
fn each_function_that_reads_or_sets_a_field_links_to_it_at_that_line() {
    let (cg, _root) = index();
    let fail_fast = cg.get_nodes_by_kind(NodeKind::Field).unwrap().into_iter().find(|n| n.name == "fail_fast").unwrap();
    let mut users: Vec<String> = cg
        .get_incoming_edges(&fail_fast.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::References)
        .map(|e| format!("{} {}", cg.get_node(&e.source).unwrap().unwrap().name, e.line.unwrap_or(0)))
        .collect();
    users.sort();
    // `parse` sets it by shorthand, `parse_named` by name, `run` reads it; the
    // method call `batch.fail_fast()` in `unrelated` is not a field read.
    assert_eq!(users, ["parse 12", "parse_named 16", "run 21"]);
    // A method call of the field's name (`batch.fail_fast()` in `unrelated`) is no call to it.
    let calls: Vec<_> = cg.get_incoming_edges(&fail_fast.id).unwrap().into_iter().filter(|e| e.kind == EdgeKind::Calls).collect();
    assert!(calls.is_empty(), "{calls:?}");
}

#[test]
fn a_name_two_fields_share_links_neither() {
    let (cg, _root) = index();
    for field in cg.get_nodes_by_kind(NodeKind::Field).unwrap().into_iter().filter(|n| n.name == "commands") {
        let incoming = cg.get_incoming_edges(&field.id).unwrap();
        assert!(incoming.iter().all(|e| e.kind != EdgeKind::References), "{}: {incoming:?}", field.qualified_name);
    }
}
