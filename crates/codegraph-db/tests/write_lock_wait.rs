//! A write on a writable store waits out another connection's write lock (the busy timeout)
//! instead of failing at once, even after the transaction has read. SQLite skips the busy
//! handler when a deferred transaction that already reads asks for the write lock.

use codegraph_db::{OpenOptions, Store};
use std::time::Duration;

/// A writable store, then a second connection that holds its write lock for a moment. The
/// store opens first: its open may write, and would otherwise wait the hold out itself.
fn locked_for_a_moment() -> (tempfile::TempDir, Store, std::thread::JoinHandle<()>) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("codegraph.db");
    drop(Store::initialize(&db).unwrap());
    let store = Store::open(&db, OpenOptions::default()).unwrap();
    let holder = rusqlite::Connection::open(&db).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        holder.execute_batch("COMMIT").unwrap();
    });
    (dir, store, release)
}

fn read_then_write(store: &Store) -> rusqlite::Result<()> {
    store.conn().query_row("SELECT count(*) FROM nodes", [], |r| r.get::<_, i64>(0))?;
    store.conn().execute("INSERT INTO project_metadata (key, value, updated_at) VALUES ('k', 'v', 0)", [])?;
    Ok(())
}

#[test]
fn a_transaction_that_read_first_waits_for_another_writer() {
    let (_dir, store, release) = locked_for_a_moment();
    let result = store.transaction(|| Ok(read_then_write(&store)?));
    release.join().unwrap();
    result.unwrap();
}

#[test]
fn a_batch_that_read_first_waits_for_another_writer() {
    let (_dir, store, release) = locked_for_a_moment();
    store.begin_batch().unwrap();
    let written = read_then_write(&store);
    let committed = written.is_ok().then(|| store.commit_batch());
    store.rollback_batch();
    release.join().unwrap();
    written.unwrap();
    committed.unwrap().unwrap();
}

#[test]
fn a_read_only_store_still_opens_read_transactions() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("codegraph.db");
    drop(Store::initialize(&db).unwrap());
    let store = Store::open(&db, OpenOptions { read_only: true }).unwrap();
    let count = store
        .transaction(|| Ok(store.conn().query_row("SELECT count(*) FROM nodes", [], |r| r.get::<_, i64>(0))?))
        .unwrap();
    assert_eq!(count, 0);
    store.begin_batch().unwrap();
    store.conn().query_row("SELECT count(*) FROM nodes", [], |r| r.get::<_, i64>(0)).unwrap();
    store.rollback_batch();
}
