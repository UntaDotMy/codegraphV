//! Synthesis pass threads bound their resolver caches by `CODEGRAPHV_SYNTH_CACHE_SIZE`, not by the
//! main context's limit. The caches are memos: at the smallest legal limit (one entry, so nearly
//! every lookup misses) a staged sync still builds the graph a fresh index with roomy caches
//! builds. The variable is process-wide, so this file holds one test.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_resolve::callback_synthesizer::{take_last_pass_cache_limit, take_last_refresh, Refresh};
use std::fs;
use std::path::Path;

type Snapshot = (Vec<String>, Vec<String>, Vec<String>);

fn snapshot(cg: &CodeGraph) -> Snapshot {
    let nodes = cg.store().get_all_nodes().unwrap();
    let mut ns: Vec<_> = nodes
        .iter()
        .map(|n| {
            let mut value = serde_json::to_value(n).unwrap();
            value.as_object_mut().unwrap().remove("updatedAt");
            value.to_string()
        })
        .collect();
    let mut es: Vec<_> = nodes
        .iter()
        .flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap())
        .map(|e| serde_json::to_string(&e).unwrap())
        .collect();
    let mut refs: Vec<_> = cg
        .store()
        .get_unresolved_references()
        .unwrap()
        .iter()
        .map(|r| {
            let mut value = serde_json::to_value(r).unwrap();
            value.as_object_mut().unwrap().remove("id");
            value.to_string()
        })
        .collect();
    ns.sort();
    es.sort();
    refs.sort();
    (ns, es, refs)
}

/// The synthesized edges, as `synthesizedBy source>target`, by node name.
fn synthesized(cg: &CodeGraph) -> Vec<String> {
    let nodes = cg.store().get_all_nodes().unwrap();
    let name = |id: &str| nodes.iter().find(|n| n.id == id).map_or_else(|| id.to_string(), |n| n.name.clone());
    let mut out: Vec<String> = nodes
        .iter()
        .flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap())
        .filter_map(|e| {
            let by = e.metadata.as_ref()?.get("synthesizedBy")?.as_str()?.to_string();
            Some(format!("{by} {}>{}", name(&e.source), name(&e.target)))
        })
        .collect();
    out.sort();
    out
}

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

const JSX: &[(&str, &str)] = &[
    ("package.json", "{\"name\":\"app\",\"dependencies\":{\"react\":\"18.0.0\"}}\n"),
    ("src/Team.tsx", "export function Team() {\n  return <div>team</div>;\n}\n"),
    ("src/Crew.tsx", "export function Crew() {\n  return <div>crew</div>;\n}\n"),
    ("src/App.tsx", "import { Team } from './Team';\nimport { Crew } from './Crew';\n\nexport function App() {\n  return <main><Team /></main>;\n}\n"),
];

#[test]
fn pass_threads_use_the_synthesis_limit_and_a_sync_still_matches_a_fresh_index() {
    std::env::set_var("CODEGRAPHV_SYNTH_CACHE_SIZE", "1");
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in JSX {
        write(dir.path(), rel, content);
    }
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    assert!(synthesized(&cg).iter().any(|e| e.ends_with(" App>Team")), "{:?}", synthesized(&cg));

    write(dir.path(), "src/App.tsx", "import { Team } from './Team';\nimport { Crew } from './Crew';\n\nexport function App() {\n  return <main><Crew /></main>;\n}\n");
    let _ = take_last_refresh();
    let _ = take_last_pass_cache_limit();
    cg.sync(&IndexOptions::default(), None).unwrap();
    // A staged refresh always runs its passes on pass threads, so the limit they used is known.
    assert_eq!(take_last_refresh(), Some(Refresh::Staged));
    assert_eq!(take_last_pass_cache_limit(), Some(1), "the pass threads' entry limit");
    let after = synthesized(&cg);
    assert!(after.iter().any(|e| e.ends_with(" App>Crew")), "the new tag links: {after:?}");
    assert!(!after.iter().any(|e| e.ends_with(" App>Team")), "the old tag's edge is gone: {after:?}");

    // The reference: a fresh index whose pass threads cache as much as the main context.
    let incremental = snapshot(&cg);
    std::env::set_var("CODEGRAPHV_SYNTH_CACHE_SIZE", "5000");
    cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert_eq!(incremental, snapshot(&cg), "the sync at a one-entry limit matches a fresh index");
}
