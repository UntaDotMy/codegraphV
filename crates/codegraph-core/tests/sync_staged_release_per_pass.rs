//! Each pass thread of a staged refresh hands back the memory a pass freed as soon as the pass
//! ends, so a thread's heap never holds every earlier pass's garbage while its next pass grows.
//! On codegraph's own tree this kept the pass threads' anonymous peak at 327 and 337 MB in two
//! runs, against 356-413 MB releasing only once they had all ended.
//!
//! Only releases on the pass threads (`codegraph-synth-*`) count: a sync also releases on its own
//! thread once the threads end and once it is done. The count is process-wide; this file holds one
//! test, so no other test's sync adds to it.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_resolve::callback_synthesizer::{fail_staging_on_this_thread, take_last_refresh, Refresh};
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

static RELEASES: AtomicUsize = AtomicUsize::new(0);

fn count_release() {
    if std::thread::current().name().is_some_and(|name| name.starts_with("codegraph-synth-")) {
        RELEASES.fetch_add(1, Ordering::SeqCst);
    }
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
    // The pass threads' releases for one edit, on the path `staged` picks.
    let mut released = |tag: &str, staged: bool| {
        write(dir.path(), "src/App.tsx", &format!("import {{ Team }} from './Team';\nimport {{ Crew }} from './Crew';\n\nexport function App() {{\n  return <main><{tag} /></main>;\n}}\n"));
        let before = RELEASES.load(Ordering::SeqCst);
        let _ = take_last_refresh();
        fail_staging_on_this_thread(!staged);
        cg.sync(&IndexOptions::default(), None).unwrap();
        fail_staging_on_this_thread(false);
        assert_eq!(take_last_refresh(), Some(if staged { Refresh::Staged } else { Refresh::InTransaction }));
        RELEASES.load(Ordering::SeqCst) - before
    };
    // Control: refused, the pass threads run no pass, so they release nothing.
    assert_eq!(released("Crew", false), 0, "pass threads that ran no pass released");
    let staged = released("Team", true);
    assert!(staged >= 1, "a staged refresh's pass threads released {staged} time(s): never after a pass");
}
