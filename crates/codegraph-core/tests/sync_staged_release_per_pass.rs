//! Each pass thread of a staged refresh hands back the memory a pass freed as soon as the pass
//! ends, so a thread's heap never holds every earlier pass's garbage while its next pass grows.
//! On codegraph's own tree this kept the pass threads' anonymous peak at 327 and 337 MB in two
//! runs, against 356-413 MB releasing only once they had all ended.
//!
//! The releases run on the pass threads, so the count is process-wide; this file holds one test,
//! so no other test's sync adds to it.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_resolve::callback_synthesizer::{take_last_refresh, Refresh};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

static RELEASES: AtomicUsize = AtomicUsize::new(0);

fn count_release() {
    RELEASES.fetch_add(1, Ordering::SeqCst);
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
fn a_staged_refresh_releases_memory_after_each_pass_as_well_as_once_its_threads_end() {
    codegraph_core::memory::set_release_memory(count_release);
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in JSX {
        write(dir.path(), rel, content);
    }
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    write(dir.path(), "src/App.tsx", "import { Team } from './Team';\nimport { Crew } from './Crew';\n\nexport function App() {\n  return <main><Crew /></main>;\n}\n");
    let before = RELEASES.load(Ordering::SeqCst);
    let _ = take_last_refresh();
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(take_last_refresh(), Some(Refresh::Staged));
    let released = RELEASES.load(Ordering::SeqCst) - before;
    // Once after the threads end, plus once after every pass a thread ran.
    assert!(released > 1, "a staged refresh released {released} time(s): only once its threads ended, never after a pass");
}
