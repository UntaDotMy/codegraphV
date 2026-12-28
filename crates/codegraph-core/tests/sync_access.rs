//! A temporary loss of access must not be mistaken for deleting a source file.
use codegraph_core::{CodeGraph, IndexOptions};
use std::fs;

#[test]
fn a_real_deletion_removes_the_file_once() {
    for scoped in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("item.ts");
        fs::write(&file, "export function oldName() {}").unwrap();
        let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
        fs::remove_file(file).unwrap();
        let options = IndexOptions { paths: scoped.then(|| vec!["item.ts".into()]), ..Default::default() };
        let result = cg.sync(&options, None).unwrap();
        assert_eq!(result.files_removed, 1);
        assert!(result.failed_file_paths.is_none());
        assert_eq!(cg.sync(&options, None).unwrap().files_removed, 0);
    }
}

#[cfg(windows)]
#[test]
fn retry_after_an_exclusive_open_preserves_the_previous_definition() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("item.ts");
    fs::write(&file, "export function oldName() {}").unwrap();
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    fs::write(&file, "export function changedName() { return 42 }").unwrap();
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let result = cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(result.files_removed, 0);
    assert!(result.failed_file_paths.unwrap().iter().any(|p| p == "item.ts"));
    assert!(cg.store().get_all_nodes().unwrap().iter().any(|n| n.name == "oldName"));
    drop(lock);
    assert_eq!(cg.sync(&IndexOptions::default(), None).unwrap().files_modified, 1);
    assert!(cg.store().get_all_nodes().unwrap().iter().any(|n| n.name == "changedName"));
}

#[cfg(unix)]
#[test]
fn unreadable_parent_keeps_the_index_until_access_returns() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("nested");
    fs::create_dir(&parent).unwrap();
    let file = parent.join("item.ts");
    fs::write(&file, "export function original() {}").unwrap();
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let permissions = fs::metadata(&parent).unwrap().permissions();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read_dir(&parent).is_ok() {
        fs::set_permissions(&parent, permissions).unwrap();
        return;
    }
    for scoped in [true, false] {
        let options = IndexOptions { paths: scoped.then(|| vec!["nested/item.ts".into()]), ..Default::default() };
        let result = cg.sync(&options, None).unwrap();
        assert_eq!(result.files_removed, 0);
        assert!(cg.store().get_all_nodes().unwrap().iter().any(|n| n.name == "original"));
    }
    fs::set_permissions(&parent, permissions).unwrap();
    fs::write(&file, "export function revised() { return 1 }").unwrap();
    assert_eq!(cg.sync(&IndexOptions::default(), None).unwrap().files_modified, 1);
}
