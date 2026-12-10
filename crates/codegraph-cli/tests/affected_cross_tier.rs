//! Upstream 532a3657 (#3320): `codegraphV affected` stops at a process boundary by default.
//!
//! The tier pass links a client's literal HTTP call onto the route that serves it, a socket event
//! onto its handler. Those links are real at runtime, but a test on the other side mocks that
//! boundary: an Angular service's spec stubs `HttpClient`, so a change to the controller it calls
//! doesn't affect it. Following them turned one backend change into the whole frontend's test
//! run. `affected` now leaves them out, and `--cross-tier` follows them again. The library call
//! keeps its answer; `get_file_dependents_in_process` is the one that leaves them out. Ported
//! from `__tests__/cli-affected-cross-tier.test.ts`; run through the built binary.
use codegraph_core::CodeGraph;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let files: &[(&str, &str)] = &[
        ("package.json", r#"{"name":"shop","dependencies":{"express":"^4.0.0"}}"#),
        // The server: a route and its handler, with a test that calls the handler.
        (
            "server/routes.js",
            "const app = require('express')()\nfunction listItems (req, res) { res.json([]) }\napp.get('/api/items', listItems)\nmodule.exports = { listItems }\n",
        ),
        ("server/routes.test.js", "const { listItems } = require('./routes')\ntest('lists items', () => listItems({}, { json () {} }))\n"),
        // The client: a literal call to that route, with a test that calls the client.
        ("client/api.js", "export async function loadItems () { return fetch('/api/items') }\n"),
        ("client/api.test.js", "import { loadItems } from './api'\ntest('loads items', () => loadItems())\n"),
    ];
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap().close();
    dir
}

/// The test files `affected --quiet` prints, one per line.
fn affected(root: &Path, args: &[&str]) -> Vec<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .current_dir(root)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("DO_NOT_TRACK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .stdin(Stdio::null())
        .arg("affected")
        .args(args)
        .args(["--quiet", "-p"])
        .arg(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "affected {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap().split('\n').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

#[test]
fn selects_only_the_server_side_for_a_server_change_by_default() {
    let dir = project();
    assert_eq!(affected(dir.path(), &["server/routes.js"]), ["server/routes.test.js"]);
}

#[test]
fn follows_the_client_call_to_the_route_again_with_cross_tier() {
    let dir = project();
    assert_eq!(affected(dir.path(), &["server/routes.js", "--cross-tier"]), ["client/api.test.js", "server/routes.test.js"]);
}

#[test]
fn keeps_the_library_calls_answer() {
    let dir = project();
    let cg = CodeGraph::open(dir.path().to_str().unwrap(), Default::default()).unwrap();
    let mut dependents = cg.get_file_dependents("server/routes.js").unwrap();
    dependents.sort();
    assert_eq!(dependents, ["client/api.js", "server/routes.test.js"]);
    assert_eq!(cg.get_file_dependents_in_process("server/routes.js").unwrap(), ["server/routes.test.js"]);
    cg.close();
}
