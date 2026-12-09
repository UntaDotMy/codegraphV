//! SQLite's global memory statistics take one process-wide lock on every allocation, which
//! stops parallel resolve workers from scaling (DEV-87). The store turns them off before SQLite
//! starts. Its own test binary, so no other test starts SQLite first.

use codegraph_db::{OpenOptions, Store};

#[test]
fn memory_statistics_are_off_once_a_store_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codegraph.db");
    drop(Store::initialize(&path).unwrap());
    let store = Store::open(&path, OpenOptions { read_only: true }).unwrap();
    // Statistics off: SQLite stops counting, so its usage reads 0 while a connection is open.
    let used = unsafe { rusqlite::ffi::sqlite3_memory_used() };
    assert_eq!(used, 0, "SQLite still counts its memory use (statistics on)");
    drop(store);
}

#[test]
fn a_connection_counts_its_own_heap_with_statistics_off() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("codegraph.db");
    drop(Store::initialize(&path).unwrap());
    let store = Store::open(&path, OpenOptions { read_only: true }).unwrap();
    store.conn().query_row("SELECT count(*) FROM nodes", [], |r| r.get::<_, i64>(0)).unwrap();
    let before = store.sqlite_heap_bytes();
    // TEMP tables live in memory (temp_store = MEMORY), in the connection's own page cache.
    store.conn().execute_batch("CREATE TEMP TABLE filler(b); INSERT INTO filler VALUES (randomblob(1048576));").unwrap();
    let grown = store.sqlite_heap_bytes() - before;
    assert!(grown >= 512 << 10, "1 MB in a TEMP table grew the counted heap by only {grown} bytes");
}
