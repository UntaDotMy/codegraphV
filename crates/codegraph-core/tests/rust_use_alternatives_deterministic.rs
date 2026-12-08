//! A Rust `use` that names two items — the cfg-gated alternatives a module re-exports under one
//! name, as tokio does for `SchedulerMetrics` (real and mock) — must resolve a `Type::new` call
//! through it the same way on every index. The items were kept in a `HashSet`, whose iteration
//! order is seeded per set, so which alternative a call bound to changed from run to run.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const FILES: [(&str, &str); 5] = [
    ("Cargo.toml", "[package]\nname = \"alt\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ("src/lib.rs", "mod metrics;\npub mod worker;\n"),
    (
        "src/metrics/mod.rs",
        "#[cfg(feature = \"metrics\")]\nmod scheduler;\n#[cfg(feature = \"metrics\")]\npub use scheduler::SchedulerMetrics;\n\n\
         #[cfg(not(feature = \"metrics\"))]\nmod mock;\n#[cfg(not(feature = \"metrics\"))]\npub use mock::SchedulerMetrics;\n",
    ),
    (
        "src/metrics/scheduler.rs",
        "pub struct SchedulerMetrics {}\n\nimpl SchedulerMetrics {\n    pub fn new() -> Self {\n        SchedulerMetrics {}\n    }\n}\n",
    ),
    (
        "src/metrics/mock.rs",
        "pub struct SchedulerMetrics {}\n\nimpl SchedulerMetrics {\n    pub fn new() -> Self {\n        SchedulerMetrics {}\n    }\n}\n",
    ),
];

const WORKER: &str = "use crate::metrics::SchedulerMetrics;\n\npub fn start() {\n    let _m = SchedulerMetrics::new();\n}\n";

/// The file of every `calls` target of `start`, in a fresh index of the fixture.
fn start_callees() -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    for (relative, text) in FILES.iter().chain([("src/worker.rs", WORKER)].iter()) {
        let path = dir.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let start = cg
        .get_nodes_by_kind(NodeKind::Function)
        .unwrap()
        .into_iter()
        .find(|n| n.name == "start")
        .expect("start is indexed");
    cg.get_outgoing_edges(&start.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| {
            cg.get_node(&e.target)
                .unwrap()
                .map_or("?".into(), |t| t.file_path)
        })
        .collect()
}

#[test]
fn a_call_through_a_use_of_cfg_alternatives_binds_the_same_one_every_time() {
    // The first alternative the `use` reaches, in source order: the TypeScript reference keeps
    // these in a `Set`, which iterates in insertion order.
    let expected = vec!["src/metrics/scheduler.rs".to_string()];
    for run in 0..12 {
        assert_eq!(start_callees(), expected, "index {run}");
    }
}
