use codegraph_core::{CodeGraph, IndexOptions};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/a.ts"), "export function alpha(){return 1;}\n").unwrap();
    d
}

fn lock_path(root: &str) -> PathBuf {
    Path::new(root).join(".codegraphV/codegraph.lock")
}

#[test]
fn recreate_refuses_a_held_lock_and_leaves_the_index_untouched() {
    let d = fixture();
    let root = d.path().to_str().unwrap();
    let cg = CodeGraph::init_and_index(root, None).unwrap();
    cg.close();
    let db = d.path().join(".codegraphV/codegraph.db");
    let before = fs::read(&db).unwrap();
    let mut other = codegraph_core::utils::FileLock::new(d.path().join(".codegraphV/codegraph.lock"));
    other.acquire().unwrap();
    let err = CodeGraph::recreate(root).err().expect("a held lock refuses the rebuild");
    assert!(err.to_string().contains("file lock"), "{err}");
    assert_eq!(fs::read(&db).unwrap(), before, "the database was not replaced");
    other.release();
}

#[test]
fn recreate_holds_the_lock_until_the_first_index_all() {
    let d = fixture();
    let root = d.path().to_str().unwrap();
    CodeGraph::init_and_index(root, None).unwrap().close();
    let mut cg = CodeGraph::recreate(root).unwrap();
    assert!(lock_path(root).exists(), "the rebuild lock is held");
    let result = cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert!(result.success, "{result:?}");
    assert!(!lock_path(root).exists(), "the first index_all released the lock");
    assert!(!cg.get_nodes_by_name("alpha").unwrap().is_empty());
    let again = cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert!(again.success, "a second index_all re-acquires normally: {again:?}");
    assert!(!lock_path(root).exists(), "the second index_all released its lock");
    cg.close();
}

#[test]
fn index_all_early_error_releases_the_rebuild_lock() {
    let d = fixture();
    let root = d.path().to_str().unwrap();
    CodeGraph::init_and_index(root, None).unwrap().close();
    let mut cg = CodeGraph::recreate(root).unwrap();
    assert!(lock_path(root).exists(), "the rebuild lock is held");
    // The node/edge count is index_all's first fallible step under the lock.
    cg.store().conn().execute_batch("ALTER TABLE nodes RENAME TO nodes_gone;").unwrap();
    let err = cg
        .index_all(&IndexOptions::default(), None, None)
        .err()
        .expect("the missing table fails index_all early");
    assert!(err.to_string().contains("nodes"), "{err}");
    assert!(!lock_path(root).exists(), "the early error released the rebuild lock");
    cg.store().conn().execute_batch("ALTER TABLE nodes_gone RENAME TO nodes;").unwrap();
    let result = cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert!(result.success, "index_all after the error re-acquires normally: {result:?}");
    assert!(!cg.get_nodes_by_name("alpha").unwrap().is_empty());
    cg.close();
}

#[test]
fn close_releases_the_rebuild_lock() {
    let d = fixture();
    let root = d.path().to_str().unwrap();
    CodeGraph::init_and_index(root, None).unwrap().close();
    let cg = CodeGraph::recreate(root).unwrap();
    assert!(lock_path(root).exists(), "the rebuild lock is held");
    cg.close();
    assert!(!lock_path(root).exists(), "close() released the rebuild lock");
    let mut cg = CodeGraph::open(root, Default::default()).unwrap();
    let result = cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert!(result.success, "index_all after close() is normal: {result:?}");
    assert!(!cg.get_nodes_by_name("alpha").unwrap().is_empty());
    cg.close();
}
