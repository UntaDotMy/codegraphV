//! A watched instance's own syncs, run on the watcher's thread as the MCP server's are, release
//! what they freed. Its own test binary: the counter is process-wide.
use codegraph_core::memory::set_release_memory;
use codegraph_core::CodeGraph;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static RELEASES: AtomicUsize = AtomicUsize::new(0);

fn count_release() {
    RELEASES.fetch_add(1, Ordering::SeqCst);
}

#[test]
fn a_watcher_sync_of_an_edit_releases_memory() {
    set_release_memory(count_release);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.ts"), "export function a() { return 1; }\n").unwrap();
    let mut cg = CodeGraph::init_and_index(&dir.path().to_string_lossy(), None).unwrap();
    assert!(cg.watch(Default::default()).unwrap());
    cg.wait_until_watcher_ready(Duration::from_secs(10)).unwrap();
    let before = RELEASES.load(Ordering::SeqCst);
    std::fs::write(dir.path().join("a.ts"), "export function a() { return 2; }\n").unwrap();
    cg.ingest_watch_event("a.ts");
    cg.wait_until_watcher_idle(Duration::from_secs(20)).unwrap();
    assert!(RELEASES.load(Ordering::SeqCst) > before, "the watcher's sync of the edit released nothing");
    cg.unwatch();
}
