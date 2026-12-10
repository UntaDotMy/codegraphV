//! Upstream 3d27a988 (#2974): a call to another company's API is not a call to the project's own
//! route.
//!
//! `fetch('https://api.github.com/users/' + name)` linked the project's own `GET /users/:id`: the
//! URL's host was dropped before its path was matched. An absolute URL now matches the project's
//! routes only when its host can be the project's: loopback (a dev server), a host the code fills
//! in, or the host of the client's own base URL. A literal base URL keeps its path prefix, whatever
//! its host. Ported from `__tests__/tier-http-third-party-host.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::NodeKind;
use std::fs;

fn indexed() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    let files: &[(&str, &str)] = &[
        ("package.json", r#"{"name":"app","dependencies":{"express":"^4.0.0","axios":"^1.0.0"}}"#),
        (
            "src/server.js",
            "const app = require('express')()\nfunction getUser (req, res) { res.json({}) }\nfunction getApiUser (req, res) { res.json({}) }\napp.get('/users/:id', getUser)\napp.get('/v2/users/:id', getApiUser)\n",
        ),
        (
            "src/client.js",
            // The issue's two calls, then this machine, and a host the code fills in.
            "async function loadGithubProfile (name) { return fetch(`https://api.github.com/users/${name}`) }\n\
             async function loadOwn (id) { return fetch(`/users/${id}`) }\n\
             async function loadLocal (id) { return fetch(`http://localhost:3000/users/${id}`) }\n\
             async function loadLoopback (id) { return fetch(`http://127.0.0.1:3000/users/${id}`) }\n\
             async function loadConfigured (host, id) { return fetch(`https://${host}/users/${id}`) }\n",
        ),
        (
            "src/api.js",
            // A literal base URL keeps its prefix; its own host is the client's.
            "const axios = require('axios')\n\
             const api = axios.create({ baseURL: 'https://api.example.com/v2' })\n\
             async function viaBase (id) { return api.get(`/users/${id}`) }\n\
             async function sameHost (id) { return api.get(`https://api.example.com/v2/users/${id}`) }\n\
             async function otherHost (id) { return api.get(`https://other.example.org/users/${id}`) }\n",
        ),
    ];
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The routes a function's http-client calls reach, by name.
fn reaches(cg: &CodeGraph, name: &str) -> Vec<String> {
    let found: Vec<_> = cg.get_nodes_by_kind(NodeKind::Function).unwrap().into_iter().filter(|n| n.name == name).collect();
    assert_eq!(found.len(), 1, "no single function {name}");
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&found[0].id)
        .unwrap()
        .into_iter()
        .filter(|e| e.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str()) == Some("http-client"))
        .map(|e| cg.get_node(&e.target).unwrap().unwrap().name)
        .collect();
    out.sort();
    out
}

#[test]
fn links_no_route_of_the_projects_for_a_third_party_apis_url() {
    let (_dir, cg) = indexed();
    assert_eq!(reaches(&cg, "loadGithubProfile"), Vec::<String>::new());
    assert_eq!(reaches(&cg, "loadOwn"), ["GET /users/:id"]);
}

#[test]
fn links_a_loopback_host_and_a_host_the_code_fills_in() {
    let (_dir, cg) = indexed();
    assert_eq!(reaches(&cg, "loadLocal"), ["GET /users/:id"]);
    assert_eq!(reaches(&cg, "loadLoopback"), ["GET /users/:id"]);
    assert_eq!(reaches(&cg, "loadConfigured"), ["GET /users/:id"]);
}

#[test]
fn keeps_a_literal_base_urls_prefix_and_its_host_as_the_clients_own() {
    let (_dir, cg) = indexed();
    assert_eq!(reaches(&cg, "viaBase"), ["GET /v2/users/:id"]);
    assert_eq!(reaches(&cg, "sameHost"), ["GET /v2/users/:id"]);
    assert_eq!(reaches(&cg, "otherHost"), Vec::<String>::new());
}
