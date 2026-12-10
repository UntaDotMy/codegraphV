//! Upstream 7c838508 (#3576): a `.cfc` whose `queryExecute( '…' )` has no double quote after it is
//! indexed with its symbols, and a sync picks it up, instead of hanging.
//!
//! The bundled cfscript grammar's scanner spun forever at the end of the input after
//! `queryExecute(` and a single-quoted string when no `"` followed anywhere in the file, inside
//! the parse, where no parse budget can stop it: `init` never finished on such a file. The
//! extract-level cases are in `codegraph-extract/tests/cfml_query_scanner.rs`. The whole index and
//! sync run on their own thread under a deadline, so a regression fails here instead of hanging
//! the suite.
use codegraph_core::{CodeGraph, IndexOptions};
use std::sync::mpsc;
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(60);

#[test]
fn indexes_the_file_with_its_symbols_and_a_sync_picks_it_up_instead_of_hanging() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_string();
    std::fs::write(dir.path().join("Ok.cfc"), "component { function ok() { other(); } }\n").unwrap();
    let added = "component {\n\tfunction list() {\n\t\treturn queryExecute( 'DROP TABLE IF EXISTS #variables.plain#', {}, { datasource: variables.pg } );\n\t}\n}\n";
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut cg = CodeGraph::init(&root).unwrap();
        let indexed = cg.index_all(&IndexOptions::default(), None, None).unwrap();
        std::fs::write(std::path::Path::new(&root).join("Svc.cfc"), added).unwrap();
        let synced = cg.sync(&IndexOptions::default(), None).unwrap();
        let mut nodes: Vec<String> =
            cg.get_nodes_by_file("Svc.cfc").unwrap().into_iter().map(|n| format!("{}:{}", n.kind.as_str(), n.name)).collect();
        nodes.sort();
        cg.close();
        let _ = tx.send((indexed.files_errored, indexed.files_indexed, synced.files_added, nodes));
    });
    let (errored, indexed, added, nodes) =
        rx.recv_timeout(DEADLINE).unwrap_or_else(|e| panic!("indexing and syncing did not finish within {DEADLINE:?}: {e}"));
    assert_eq!((errored, indexed, added), (0, 1, 1));
    assert_eq!(nodes, ["class:Svc", "file:Svc.cfc", "method:list"]);
    drop(dir);
}
