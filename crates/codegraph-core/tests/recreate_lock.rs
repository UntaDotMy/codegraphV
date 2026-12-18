use codegraph_core::{CodeGraph, IndexOptions};
use std::{fs, path::Path};

fn fixture() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir(d.path().join("src")).unwrap();
    fs::write(d.path().join("src/a.ts"), "export function alpha(){return 1;}\n").unwrap();
    d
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
    let lock_path = Path::new(root).join(".codegraphV/codegraph.lock");
    assert!(lock_path.exists(), "the rebuild lock is held");
    let result = cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert!(result.success, "{result:?}");
    assert!(!lock_path.exists(), "the first index_all released the lock");
    assert!(!cg.get_nodes_by_name("alpha").unwrap().is_empty());
    cg.close();
}
