//! Cross-tier HTTP member calls: `client.verb('/path')` reaches the route it names when the
//! receiver is an HTTP client. Ported from the http-client cases of
//! `__tests__/ui-steps-cross-tier.test.ts` (an axios instance's literal base URL and a template hole
//! matched to a `:param`), plus a client created in the calling file, a receiver accepted by its
//! name, and receivers that are no client, which must link nothing.
use codegraph_core::CodeGraph;
use codegraph_types::{Edge, Node, NodeKind};
use std::fs;

struct Graph {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

fn index(files: &[(&str, &str)]) -> Graph {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let nodes = cg.store().get_all_nodes().unwrap();
    let edges = nodes.iter().flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap()).collect();
    Graph { nodes, edges }
}

impl Graph {
    fn node(&self, id: &str) -> &Node {
        self.nodes.iter().find(|n| n.id == id).unwrap()
    }

    /// `source -> route (callee)` for every http-client edge, sorted.
    fn http_edges(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .edges
            .iter()
            .filter(|e| meta(e, "synthesizedBy").as_deref() == Some("http-client"))
            .map(|e| {
                let target = self.node(&e.target);
                assert_eq!(target.kind, NodeKind::Route, "{e:?}");
                format!("{} -> {} ({})", self.node(&e.source).name, target.name, meta(e, "callee").unwrap_or_default())
            })
            .collect();
        out.sort();
        out
    }
}

fn meta(edge: &Edge, key: &str) -> Option<String> {
    edge.metadata.as_ref()?.get(key)?.as_str().map(String::from)
}

const FILES: &[(&str, &str)] = &[
    ("package.json", r#"{"name":"app","dependencies":{"express":"4","axios":"1","react":"19"}}"#),
    (
        "server/app.ts",
        "import express from 'express'\nimport { createUser, getUser, listOrders } from './users'\nconst app = express()\napp.post('/api/users', createUser)\napp.get('/api/users/:id', getUser)\napp.get('/api/users/:id/orders', listOrders)\nexport default app\n",
    ),
    (
        "server/users.ts",
        "export async function createUser(req, res) {\n  res.status(201).end()\n}\nexport async function getUser(req, res) {\n  res.json({})\n}\nexport async function listOrders(req, res) {\n  res.json([])\n}\n",
    ),
    ("web/lib/api.ts", "import axios from 'axios'\nexport const api = axios.create({ baseURL: '/api' })\n"),
    (
        "web/components/user-card.tsx",
        "import { api } from '../lib/api'\nexport function UserCard({ id }) {\n  async function load() {\n    const { data } = await api.get(`/users/${id}`)\n    return data\n  }\n  return null\n}\n",
    ),
    (
        "web/components/signup.tsx",
        "import axios from 'axios'\nconst http = axios.create({ baseURL: '/api' })\nexport async function save(body) {\n  return http.post('/users', body)\n}\n",
    ),
    (
        "web/components/orders.ts",
        "export async function remoteOrders(httpClient, id) {\n  return httpClient\n    .get(`/api/users/${id}/orders`)\n}\n",
    ),
    (
        "web/lib/cache.ts",
        "const cache = new Map()\nconst store = { post(path, body) { return body } }\nexport function lookup() {\n  return cache.get('/api/users/1')\n}\nexport function remember(body) {\n  return store.post('/api/users', body)\n}\n",
    ),
];

#[test]
fn client_member_calls_reach_the_routes_they_name() {
    let g = index(FILES);
    assert_eq!(
        g.http_edges(),
        [
            "load -> GET /api/users/:id (api.get)",
            "remoteOrders -> GET /api/users/:id/orders (httpClient.get)",
            "save -> POST /api/users (http.post)",
        ]
    );
}

#[test]
fn calls_on_a_receiver_that_is_no_client_link_no_route() {
    let g = index(FILES);
    let linked: Vec<String> = g.http_edges().into_iter().filter(|e| e.starts_with("lookup ") || e.starts_with("remember ")).collect();
    assert_eq!(linked, Vec::<String>::new());
}

/// A file whose only client calls are `$put`, `$patch` and `$delete` (the `$`-verbs the scan
/// accepts) names no other HTTP word, so only the file gate decides whether it is scanned.
#[test]
fn dollar_verb_calls_reach_their_routes() {
    let g = index(&[
        ("package.json", r#"{"name":"app","dependencies":{"express":"4","axios":"1"}}"#),
        (
            "server/app.ts",
            "import express from 'express'\nimport { updateUser, renameUser, removeUser } from './users'\nconst app = express()\napp.put('/api/users/:id', updateUser)\napp.patch('/api/users/:id/name', renameUser)\napp.delete('/api/users/:id', removeUser)\nexport default app\n",
        ),
        (
            "server/users.ts",
            "export async function updateUser(req, res) {\n  res.end()\n}\nexport async function renameUser(req, res) {\n  res.end()\n}\nexport async function removeUser(req, res) {\n  res.end()\n}\n",
        ),
        ("web/lib/api.ts", "import axios from 'axios'\nexport const api = axios.create({ baseURL: '/api' })\n"),
        (
            "web/users.ts",
            "import { api } from './lib/api'\nexport async function update(id, body) {\n  return api.$put(`/users/${id}`, body)\n}\nexport async function rename(id, name) {\n  return api.$patch(`/users/${id}/name`, { name })\n}\nexport async function remove(id) {\n  return api.$delete(`/users/${id}`)\n}\n",
        ),
    ]);
    assert_eq!(
        g.http_edges(),
        [
            "remove -> DELETE /api/users/:id (api.$delete)",
            "rename -> PATCH /api/users/:id/name (api.$patch)",
            "update -> PUT /api/users/:id (api.$put)",
        ]
    );
}
