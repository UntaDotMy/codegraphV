//! The passes of a parallel synthesis start slowest first, by the time each took last on this
//! project (`synthesis_pass_ms`), so the slowest doesn't start last and finish late. The order
//! changes only when each pass runs: the graph must stay the one a fresh index builds.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_resolve::callback_synthesizer::{take_last_refresh, take_last_start_order, Refresh};
use std::fs;
use std::path::Path;

const KEY: &str = "synthesis_pass_ms";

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
    ("src/events.ts", "import { EventEmitter } from 'events';\nexport const bus = new EventEmitter();\nexport function onSaved() { return 1; }\nbus.on('saved', onSaved);\nexport function save() { bus.emit('saved'); }\n"),
    ("src/registry.ts", "export function alpha() { return 1; }\nexport function beta() { return 2; }\nconst handlers = { alpha, beta };\nexport function run(name: 'alpha' | 'beta') { return handlers[name](); }\n"),
];

fn project() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in JSX {
        write(dir.path(), rel, content);
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// Edit App.tsx to render `tag`, sync, and return the order the staged refresh started its passes in.
fn staged_sync(dir: &Path, cg: &mut CodeGraph, tag: &str) -> Vec<&'static str> {
    write(dir, "src/App.tsx", &format!("import {{ Team }} from './Team';\nimport {{ Crew }} from './Crew';\n\nexport function App() {{\n  return <main><{tag} /></main>;\n}}\n"));
    let _ = take_last_refresh();
    let _ = take_last_start_order();
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(take_last_refresh(), Some(Refresh::Staged));
    take_last_start_order()
}

/// Store a time for every pass in `order`: `ms(position)`.
fn forge(cg: &CodeGraph, order: &[&str], ms: impl Fn(usize) -> u64) {
    let map: serde_json::Map<String, serde_json::Value> =
        order.iter().enumerate().map(|(i, name)| (name.to_string(), ms(i).into())).collect();
    cg.store().set_metadata(KEY, &serde_json::Value::Object(map).to_string()).unwrap();
}

/// Every edge, sorted, as JSON.
fn edges(cg: &CodeGraph) -> Vec<String> {
    let mut out: Vec<String> = cg
        .store()
        .get_all_nodes()
        .unwrap()
        .iter()
        .flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap())
        .map(|e| serde_json::to_string(&e).unwrap())
        .collect();
    out.sort();
    out
}

#[test]
fn an_index_records_each_pass_time_and_a_sync_starts_the_slowest_first() {
    let (dir, mut cg) = project();
    let stored = cg.store().get_metadata(KEY).unwrap().expect("an index recorded no pass times");
    let times: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&stored).unwrap();
    assert!(!times.is_empty() && times.values().all(serde_json::Value::is_u64), "{stored}");

    let first = staged_sync(dir.path(), &mut cg, "Crew");
    assert!(first.len() > 2, "{first:?}");
    // The pass handed out last becomes the slowest on record: the next sync starts it first.
    let last = *first.last().unwrap();
    forge(&cg, &first, |i| if i + 1 == first.len() { 1_000_000 } else { 1 });
    let next = staged_sync(dir.path(), &mut cg, "Team");
    assert_eq!(next.first(), Some(&last), "{next:?}");
    // The sync recorded its own times over the forged ones.
    let after: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(&cg.store().get_metadata(KEY).unwrap().unwrap()).unwrap();
    assert!(after[last].as_u64().unwrap() < 1_000_000, "{after:?}");
}

#[test]
fn passes_started_in_reverse_build_the_graph_a_fresh_index_builds() {
    let (dir, mut cg) = project();
    let first = staged_sync(dir.path(), &mut cg, "Crew");
    // The later a pass started this time, the slower on record: the next sync starts them in reverse.
    forge(&cg, &first, |i| i as u64 + 1);
    let next = staged_sync(dir.path(), &mut cg, "Team");
    let reversed: Vec<&str> = first.iter().rev().copied().collect();
    assert_eq!(next, reversed);
    let synced = edges(&cg);
    cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert_eq!(synced, edges(&cg), "a sync whose passes started in reverse converges to a fresh index");
}
