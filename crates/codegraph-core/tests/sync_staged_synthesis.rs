//! A sync rebuilds the synthesized edges off the write transaction: the passes run in parallel
//! against read-only connections whose `edges` hide the old synthesized rows, and one short
//! transaction swaps the old set for the new. The graph must be the one a fresh index builds, the
//! staged path must be the one that ran, and a stage its pass threads refuse falls back to the
//! in-transaction path with the same graph.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_resolve::callback_synthesizer::{fail_staging_on_this_thread, take_last_refresh, Refresh};
use std::fs;
use std::path::Path;

type Snapshot = (Vec<String>, Vec<String>, Vec<String>, Vec<String>);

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
    let mut inputs: Vec<String> = {
        let mut stmt = cg.store().conn().prepare("SELECT file_path FROM synthesis_inputs").unwrap();
        stmt.query_map([], |r| r.get::<_, String>(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    ns.sort();
    es.sort();
    refs.sort();
    inputs.sort();
    (ns, es, refs, inputs)
}

fn assert_converges(cg: &mut CodeGraph) {
    let incremental = snapshot(cg);
    cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert_eq!(incremental, snapshot(cg), "sync converges to a fresh index");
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

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        write(dir.path(), rel, content);
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// Sync and report which synthesis path ran.
fn sync(cg: &mut CodeGraph) -> Option<Refresh> {
    let _ = take_last_refresh();
    cg.sync(&IndexOptions::default(), None).unwrap();
    take_last_refresh()
}

const GO: &[(&str, &str)] = &[
    ("go.mod", "module example.com/app\n\ngo 1.22\n"),
    ("shapes/shape.go", "package shapes\n\ntype Shape interface {\n\tArea() int\n}\n\ntype Square struct{}\n\ntype Circle struct{}\n"),
    ("shapes/square_area.go", "package shapes\n\nfunc (s Square) Area() int { return 1 }\n"),
    ("app/main.go", "package main\n\nimport \"example.com/app/shapes\"\n\nfunc total(s shapes.Shape) int { return s.Area() }\n"),
];
const CIRCLE_AREA: (&str, &str) = ("shapes/circle_area.go", "package shapes\n\nfunc (c Circle) Area() int { return 2 }\n");

#[test]
fn go_method_and_implements_edges_follow_an_added_and_a_removed_file() {
    let (dir, mut cg) = index(GO);
    let before = synthesized(&cg);
    assert!(before.contains(&"go-method-contains Square>Area".to_string()), "{before:?}");
    assert!(!before.iter().any(|e| e.starts_with("go-method-contains Circle")), "{before:?}");

    write(dir.path(), CIRCLE_AREA.0, CIRCLE_AREA.1);
    assert_eq!(sync(&mut cg), Some(Refresh::Staged));
    let added = synthesized(&cg);
    assert!(added.contains(&"go-method-contains Circle>Area".to_string()), "{added:?}");
    assert!(added.iter().any(|e| e.starts_with("go-implements Circle>")), "{added:?}");
    assert_converges(&mut cg);

    fs::remove_file(dir.path().join(CIRCLE_AREA.0)).unwrap();
    assert_eq!(sync(&mut cg), Some(Refresh::Staged));
    assert_eq!(synthesized(&cg), before, "removing the file takes its synthesized edges with it");
    assert_converges(&mut cg);
}

const JSX: &[(&str, &str)] = &[
    ("package.json", "{\"name\":\"app\",\"dependencies\":{\"react\":\"18.0.0\"}}\n"),
    ("src/Team.tsx", "export function Team() {\n  return <div>team</div>;\n}\n"),
    ("src/Crew.tsx", "export function Crew() {\n  return <div>crew</div>;\n}\n"),
    ("src/App.tsx", "import { Team } from './Team';\nimport { Crew } from './Crew';\n\nexport function App() {\n  return <main><Team /></main>;\n}\n"),
];

#[test]
fn rendered_component_edges_follow_an_edit_both_ways() {
    let (dir, mut cg) = index(JSX);
    let before = synthesized(&cg);
    assert!(before.iter().any(|e| e.ends_with(" App>Team")), "{before:?}");
    assert!(!before.iter().any(|e| e.ends_with(" App>Crew")), "{before:?}");

    write(dir.path(), "src/App.tsx", "import { Team } from './Team';\nimport { Crew } from './Crew';\n\nexport function App() {\n  return <main><Crew /></main>;\n}\n");
    assert_eq!(sync(&mut cg), Some(Refresh::Staged));
    let after = synthesized(&cg);
    assert!(after.iter().any(|e| e.ends_with(" App>Crew")), "the new tag links: {after:?}");
    assert!(!after.iter().any(|e| e.ends_with(" App>Team")), "the old tag's edge is gone: {after:?}");
    assert_converges(&mut cg);
}

#[test]
fn a_stage_that_cannot_run_falls_back_to_the_same_graph() {
    let (dir, mut cg) = index(GO);
    write(dir.path(), CIRCLE_AREA.0, CIRCLE_AREA.1);
    fail_staging_on_this_thread(true);
    let ran = sync(&mut cg);
    fail_staging_on_this_thread(false);
    assert_eq!(ran, Some(Refresh::InTransaction));
    assert!(synthesized(&cg).contains(&"go-method-contains Circle>Area".to_string()));
    assert_converges(&mut cg);
}

/// The edit below touches only `src/App.tsx`, whose own edges go with its old nodes; `Page`'s
/// edge into `Team` is synthesized too and outlives every sync.
const PAGE: (&str, &str) = ("src/Page.tsx", "import { Team } from './Team';

export function Page() {
  return <section><Team /></section>;
}
");

#[test]
fn another_connection_never_sees_the_synthesized_edges_gone() {
    let files: Vec<(&str, &str)> = JSX.iter().copied().chain([PAGE]).collect();
    let (dir, mut cg) = index(&files);
    assert!(synthesized(&cg).iter().any(|e| e.ends_with(" Page>Team")), "{:?}", synthesized(&cg));
    let db = cg.store().path().to_path_buf();
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watcher = {
        let (db, done) = (db.clone(), done.clone());
        std::thread::spawn(move || {
            let conn = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let sql = format!(
                "SELECT count(*) FROM edges JOIN nodes ON nodes.id = edges.source WHERE nodes.file_path <> 'src/App.tsx' AND {}",
                codegraph_db::sync_queries::SYNTHESIZED_EDGE.replace("metadata", "edges.metadata")
            );
            let (mut reads, mut fewest) = (0u64, i64::MAX);
            while !done.load(std::sync::atomic::Ordering::Relaxed) {
                if let Ok(n) = conn.query_row(&sql, [], |r| r.get::<_, i64>(0)) {
                    fewest = fewest.min(n);
                    reads += 1;
                }
            }
            (reads, fewest)
        })
    };
    // Both paths swap the set in one transaction.
    for (n, staged) in [true, true, true, false, false, false].into_iter().enumerate() {
        let tag = if n % 2 == 0 { "Crew" } else { "Team" };
        write(dir.path(), "src/App.tsx", &format!("import {{ Team }} from './Team';
import {{ Crew }} from './Crew';

export function App() {{
  return <main><{tag} /></main>;
}}
"));
        fail_staging_on_this_thread(!staged);
        let ran = sync(&mut cg);
        fail_staging_on_this_thread(false);
        assert_eq!(ran, Some(if staged { Refresh::Staged } else { Refresh::InTransaction }));
    }
    done.store(true, std::sync::atomic::Ordering::Relaxed);
    let (reads, fewest) = watcher.join().unwrap();
    assert!(reads > 0, "the reader never ran");
    assert!(fewest > 0, "a reader saw {fewest} synthesized edges outside the edited file during a sync ({reads} reads)");
}

thread_local! {
    /// Releases the hook ran on this thread: a sync's staged refresh runs on the syncing thread.
    static RELEASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn count_release() {
    RELEASES.with(|n| n.set(n.get() + 1));
}

#[test]
fn a_staged_refresh_releases_memory_once_its_pass_threads_end() {
    codegraph_core::memory::set_release_memory(count_release);
    let (dir, mut cg) = index(JSX);
    let before = RELEASES.with(std::cell::Cell::get);
    write(dir.path(), "src/App.tsx", "import { Crew } from './Crew';\n\nexport function App() {\n  return <main><Crew /></main>;\n}\n");
    assert_eq!(sync(&mut cg), Some(Refresh::Staged));
    // On the syncing thread: once the pass threads end, and once the sync, having changed a file,
    // is done.
    assert_eq!(RELEASES.with(std::cell::Cell::get) - before, 2, "a staged refresh's sync releases twice");
}

#[test]
fn an_index_releases_memory_once_its_parallel_passes_end() {
    codegraph_core::memory::set_release_memory(count_release);
    let before = RELEASES.with(std::cell::Cell::get);
    let (_dir, _cg) = index(JSX);
    let released = RELEASES.with(std::cell::Cell::get) - before;
    // One release on this thread once parsing ends, and one once the parallel passes end. The
    // passes run on threads only where there is more than one core.
    if std::thread::available_parallelism().map_or(1, |n| n.get()) > 1 {
        assert_eq!(released, 2, "after parsing, and once the parallel passes end");
    } else {
        assert_eq!(released, 1, "after parsing only: no pass threads ran");
    }
}
