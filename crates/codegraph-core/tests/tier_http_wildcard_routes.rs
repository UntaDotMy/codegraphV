//! Upstream b7c57f76: a request is matched to a route by what the route spells, not by its shape.
//!
//! The cross-tier pass links a client's request to the one route that serves it. A route made
//! only of wildcards and parameters (`/**`, `/*splat`, `/[...slug]`, `/:bucket/:object`, Laravel's
//! `/{any}`) has the shape of every request of its length: a fallback page, a proxy, a 404, a file
//! server. So each request that reached no other route landed on it, whoever it was meant for, and
//! such a route also tied with the one that did spell the request's prefix, which then linked
//! nothing. A route now matches a request only when a segment the route spells is one the request
//! spells too. With a literal before the wildcard (`/api/*`, `/files/*path`) a route still serves
//! every request under that prefix, a more specific route still wins over it, and `/` is spelled
//! by both sides. The rule is in the matcher every framework's routes go through, for a client's
//! request and for a test's. Ported from `__tests__/tier-http-wildcard-routes.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::NodeKind;
use std::fs;

const PACKAGE: &str = r#"{"name":"app","dependencies":{"express":"^4.19.0","axios":"^1.0.0"}}"#;

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

fn route_names(cg: &CodeGraph) -> Vec<String> {
    let mut names: Vec<String> = cg.get_nodes_by_kind(NodeKind::Route).unwrap().into_iter().map(|r| r.name).collect();
    names.sort();
    names
}

/// The routes the requests of the function or method `name` reach, by the pass that links them.
fn reached(cg: &CodeGraph, name: &str, pass: &str) -> Vec<String> {
    let mut from = cg.get_nodes_by_kind(NodeKind::Function).unwrap();
    from.extend(cg.get_nodes_by_kind(NodeKind::Method).unwrap());
    let from: Vec<_> = from.into_iter().filter(|n| n.name == name).collect();
    assert_eq!(from.len(), 1, "{name}");
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&from[0].id)
        .unwrap()
        .into_iter()
        .filter(|e| e.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str()) == Some(pass))
        .map(|e| cg.get_node(&e.target).unwrap().unwrap().name)
        .collect();
    out.sort();
    out
}

const SERVER: &str = r#"const express = require('express')
const app = express()
function home (req, res) { res.send('home') }
function getUser (req, res) { res.json({}) }
function proxyApi (req, res) { res.end() }
function sendFile (req, res) { res.end() }
function download (req, res) { res.end() }
function fallback (req, res) { res.sendStatus(404) }
function anyPost (req, res) { res.sendStatus(404) }
function anyPut (req, res) { res.sendStatus(404) }
function anyPatch (req, res) { res.sendStatus(404) }
function anyDelete (req, res) { res.sendStatus(404) }
app.get('/', home)
app.get('/api/users/:id', getUser)
app.all('/api/*', proxyApi)
app.get('/files/*path', sendFile)
app.get('/:bucket/:object', download)
app.get('/**', fallback)
app.post('/*', anyPost)
app.put('/*splat', anyPut)
app.patch('/{*splat}', anyPatch)
app.delete('/:rest*', anyDelete)
module.exports = app
"#;

const CLIENT: &str = r#"const axios = require('axios')
// Requests to someone else's API: no route here spells any of them.
async function loadAccounts (project) { return axios.get(`/v1/projects/${project}/accounts`) }
async function createAccount (body) { return axios.post('/v1/accounts', body) }
async function replaceAccount (body) { return axios.put('/v1/accounts/7', body) }
async function patchAccount (body) { return axios.patch('/v1/accounts/7', body) }
async function removeAccount () { return axios.delete('/v1/accounts/7') }
async function loadRole (role) { return axios.get(`/roles/${role}`) }
async function listTags (registry) { return fetch(`${registry}/tags/list`) }
async function loadPage () { return fetch('/about') }
// Requests this server spells.
async function loadHome () { return fetch('/') }
async function loadUser (id) { return fetch(`/api/users/${id}`) }
async function loadUserThroughBase (api, id) { return fetch(`${api}/api/users/${id}`) }
async function loadReport () { return fetch('/api/reports/2024/q1') }
async function createUser (body) { return axios.post('/api/users', body) }
async function loadFile () { return fetch('/files/docs/readme.md') }
// Two segments under the prefix, the shape of `/:bucket/:object` too.
async function loadReports () { return fetch('/api/reports') }
async function loadKind (kind) { return fetch(`/api/${kind}`) }
module.exports = { loadAccounts, createAccount, replaceAccount, patchAccount, removeAccount, loadRole, listTags, loadPage, loadHome, loadUser, loadUserThroughBase, loadReport, createUser, loadFile, loadReports, loadKind }
"#;

fn beside_wildcards() -> (tempfile::TempDir, CodeGraph) {
    indexed(&[("package.json", PACKAGE), ("src/server.js", SERVER), ("src/client.js", CLIENT)])
}

/// Each `(function, expected routes)` as a line, so one run shows every mismatch.
fn check(cg: &CodeGraph, pass: &str, cases: &[(&str, &[&str])]) {
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(name, expected)| {
            let got = reached(cg, name, pass);
            (got != *expected).then(|| format!("{name}: expected {expected:?}, got {got:?}"))
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn reads_every_route_wildcards_included() {
    let (_dir, cg) = beside_wildcards();
    assert_eq!(
        route_names(&cg),
        [
            "ALL /api/*", "DELETE /:rest*", "GET /", "GET /**", "GET /:bucket/:object", "GET /api/users/:id", "GET /files/*path",
            "PATCH /{*splat}", "POST /*", "PUT /*splat",
        ]
    );
}

#[test]
fn links_no_request_to_a_route_that_is_only_a_wildcard_however_it_is_written() {
    let (_dir, cg) = beside_wildcards();
    check(
        &cg,
        "http-client",
        &[
            ("loadAccounts", &[]),   // was GET /**
            ("loadPage", &[]),       // was GET /**
            ("createAccount", &[]),  // was POST /*
            ("replaceAccount", &[]), // was PUT /*splat
            ("patchAccount", &[]),   // was PATCH /{*splat}
            ("removeAccount", &[]),  // was DELETE /:rest*
        ],
    );
}

#[test]
fn nor_to_a_route_that_is_only_parameters() {
    let (_dir, cg) = beside_wildcards();
    // Behind a base URL the route is matched by its tail, which spells nothing either.
    check(&cg, "http-client", &[("loadRole", &[]), ("listTags", &[])]); // both were GET /:bucket/:object
}

#[test]
fn still_links_a_request_to_the_route_that_spells_it_the_specific_one_before_the_wildcard() {
    let (_dir, cg) = beside_wildcards();
    check(
        &cg,
        "http-client",
        &[("loadHome", &["GET /"]), ("loadUser", &["GET /api/users/:id"]), ("loadUserThroughBase", &["GET /api/users/:id"])],
    );
}

#[test]
fn still_links_a_request_under_a_prefix_to_the_wildcard_that_spells_the_prefix() {
    let (_dir, cg) = beside_wildcards();
    check(
        &cg,
        "http-client",
        &[("loadReport", &["ALL /api/*"]), ("createUser", &["ALL /api/*"]), ("loadFile", &["GET /files/*path"])],
    );
}

#[test]
fn and_no_longer_loses_that_link_to_a_tie_with_a_route_of_the_same_shape() {
    let (_dir, cg) = beside_wildcards();
    // `GET /:bucket/:object` scored what `ALL /api/*` did, and a tie links nothing.
    check(&cg, "http-client", &[("loadReports", &["ALL /api/*"]), ("loadKind", &["ALL /api/*"])]);
}

/// The routes a request reaches in a project whose server has the one route `route`
/// (`get /**`), or `Err` with what went wrong.
fn served(route: &str, request: &str) -> Result<Vec<String>, String> {
    let (method, path) = route.split_once(' ').unwrap();
    let server = format!("const app = require('express')()\nfunction handle (req, res) {{ res.end() }}\napp.{method}('{path}', handle)\n");
    let client = format!("const axios = require('axios')\nasync function request (id, body) {{ return {request} }}\nmodule.exports = {{ request }}\n");
    let (_dir, cg) = indexed(&[("package.json", PACKAGE), ("src/server.js", &server), ("src/client.js", &client)]);
    let routes = route_names(&cg);
    if routes.len() != 1 {
        return Err(format!("routes {routes:?}"));
    }
    Ok(reached(&cg, "request", "http-client"))
}

/// Each `(route, request, expected)` as a line, so one run shows every mismatch.
fn check_served(cases: &[(&str, &str, &[&str])]) {
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(route, request, expected)| match served(route, request) {
            Ok(got) if got == *expected => None,
            got => Some(format!("{route} for {request}: expected {expected:?}, got {got:?}")),
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

// Each wildcard as the frameworks the matcher reads write it: Express 4 and 5, Spring and Ant
// paths, Rails, Gin and Axum, Next and SvelteKit, ASP.NET.
#[test]
fn a_route_that_spells_nothing_serves_no_request() {
    check_served(&[
        ("get /**", "axios.get('/v1/accounts')", &[]),
        ("get /*", "axios.get('/accounts')", &[]),
        ("all /*", "axios.post('/v1/accounts', body)", &[]),
        ("get /*splat", "axios.get('/v1/accounts')", &[]),
        ("get /*filepath", "fetch('/v1/accounts')", &[]),
        ("get /{*splat}", "axios.get('/v1/accounts')", &[]),
        ("get /{**rest}", "axios.get('/v1/accounts')", &[]),
        ("get /:rest*", "axios.get('/v1/accounts')", &[]),
        ("get /[...slug]", "axios.get('/v1/accounts')", &[]),
        ("get /:id", "axios.get('/accounts')", &[]),
        ("get /{any}", "axios.get('/login')", &[]),
        ("get /[page]", "fetch('/about')", &[]),
        ("get /<name>", "fetch('/about')", &[]),
        ("get /:tenant/:id", "axios.get(`/accounts/${id}`)", &[]),
        ("get /:tenant/*", "axios.get('/acme/accounts/7')", &[]),
        ("get /{tenant}/{*rest}", "axios.get('/acme/accounts/7')", &[]),
    ]);
}

#[test]
fn a_route_that_spells_part_of_the_request_serves_it() {
    check_served(&[
        ("get /api/*", "axios.get('/api/accounts')", &["GET /api/*"]),
        ("get /api/**", "axios.get('/api/accounts/7')", &["GET /api/**"]),
        ("all /api/*", "axios.post('/api/accounts', body)", &["ALL /api/*"]),
        ("get /static/*filepath", "fetch('/static/css/site.css')", &["GET /static/*filepath"]),
        ("get /docs/{*rest}", "fetch('/docs/guide/intro')", &["GET /docs/{*rest}"]),
        ("get /files/:path*", "fetch('/files/a/b.txt')", &["GET /files/:path*"]),
        ("get /api/[...slug]", "fetch('/api/accounts/7')", &["GET /api/[...slug]"]),
        ("get /api/*", "axios.get(`/api/${id}`)", &["GET /api/*"]),
        ("get /accounts/:id", "axios.get(`/accounts/${id}`)", &["GET /accounts/:id"]),
        ("get /accounts/:id", "axios.get('/accounts/7')", &["GET /accounts/:id"]),
        ("get /:lang/docs", "fetch('/en/docs')", &["GET /:lang/docs"]),
        ("get /{tenant}/accounts/{id}", "axios.get(`/acme/accounts/${id}`)", &["GET /{tenant}/accounts/{id}"]),
        ("get /", "fetch('/')", &["GET /"]),
    ]);
}

#[test]
fn a_tests_request_reaches_the_route_that_spells_it_and_no_fallback_of_its_own_program() {
    let (_dir, cg) = indexed(&[
        (
            "pom.xml",
            "<project><dependencies><dependency><artifactId>spring-boot-starter-web</artifactId></dependency></dependencies></project>",
        ),
        (
            "src/main/java/app/web/PageController.java",
            r#"package app.web;
import org.springframework.web.bind.annotation.*;
@Controller
class PageController {
    @GetMapping("/owners")
    public String owners() { return "owners/list"; }
    @GetMapping("/{page}")
    public String page(@PathVariable String page) { return page; }
    @GetMapping("/**")
    public String notFound() { return "404"; }
}
"#,
        ),
        (
            "src/test/java/app/web/PageControllerTests.java",
            r#"package app.web;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.get;
class PageControllerTests {
    private MockMvc mockMvc;
    void testOwners() throws Exception {
        mockMvc.perform(get("/owners")).andExpect(status().isOk());
    }
    void testHealth() throws Exception {
        mockMvc.perform(get("/management/health")).andExpect(status().isOk());
    }
    void testLogin() throws Exception {
        mockMvc.perform(get("/login")).andExpect(status().isOk());
    }
}
"#,
        ),
    ]);
    assert_eq!(route_names(&cg), ["GET /**", "GET /owners", "GET /{page}"]);
    check(
        &cg,
        "test-request",
        &[
            ("testOwners", &["GET /owners"]),
            ("testHealth", &[]), // was GET /**
            ("testLogin", &[]),  // was GET /{page}
        ],
    );
}
