//! A sync that changed the graph hands what it freed back to the OS, through the release hook the
//! binary sets, on the syncing thread; one that found nothing changed does not.
use codegraph_core::memory::set_release_memory;
use codegraph_core::{CodeGraph, IndexOptions};
use std::cell::Cell;

thread_local! {
    /// Releases the hook ran on this thread.
    static RELEASES: Cell<usize> = const { Cell::new(0) };
}

fn count_release() {
    RELEASES.with(|n| n.set(n.get() + 1));
}

fn releases() -> usize {
    RELEASES.with(Cell::get)
}

fn project() -> (tempfile::TempDir, CodeGraph) {
    set_release_memory(count_release);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.ts"), "export function a() { return 1; }\n").unwrap();
    let cg = CodeGraph::init_and_index(&dir.path().to_string_lossy(), None).unwrap();
    (dir, cg)
}

#[test]
fn a_sync_that_changed_a_file_releases_once() {
    let (dir, mut cg) = project();
    std::fs::write(dir.path().join("a.ts"), "export function a() { return 2; }\n").unwrap();
    let before = releases();
    let result = cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(result.files_modified, 1, "{result:?}");
    assert_eq!(releases() - before, 1);
}

#[test]
fn a_sync_that_removed_a_file_releases_once() {
    let (dir, mut cg) = project();
    std::fs::write(dir.path().join("b.ts"), "export function b() { return 1; }\n").unwrap();
    cg.sync(&IndexOptions::default(), None).unwrap();
    std::fs::remove_file(dir.path().join("b.ts")).unwrap();
    let before = releases();
    let result = cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(result.files_removed, 1, "{result:?}");
    assert_eq!(releases() - before, 1);
}

#[test]
fn a_sync_that_found_nothing_changed_releases_nothing() {
    let (_dir, mut cg) = project();
    let before = releases();
    let result = cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(result.files_added + result.files_modified + result.files_removed, 0, "{result:?}");
    assert_eq!(releases() - before, 0);
}
