//! Upstream 0ae76391 (#3320): a test's request is served by the program it tests.
//!
//! The test-request pass links a Spring or Laravel test's request (MockMvc's `get("/owners")`,
//! `$this->get('/about')`) to the route it reaches. It matched the request against every route in
//! the index, whatever its language. So in a repository with a Java backend and a TypeScript
//! server, a Java test's request that no Java route serves landed on the server's catch-all
//! `GET /*`. That edge made the Java suite a dependent of the server's code, and `affected`
//! selected Java tests for a change to the web app. Ported from the "#3320" cases of
//! `__tests__/test-request-edges.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::NodeKind;
use std::fs;

const SPRING_POM: &str =
    "<project><dependencies><dependency><artifactId>spring-boot-starter-web</artifactId></dependency></dependencies></project>";

const SPRING_CONTROLLER: &str = r#"package app.owner;
import org.springframework.web.bind.annotation.*;
@Controller
class OwnerController {
    @GetMapping("/owners/new")
    public String initCreationForm() { return "owners/form"; }
    @PostMapping("/owners/new")
    public String processCreationForm() { return "redirect:/owners"; }
    @GetMapping("/owners/{ownerId}/edit")
    public String initUpdateOwnerForm(@PathVariable int ownerId) { return "owners/form"; }
    @GetMapping("/owners")
    public String processFindForm() { return "owners/list"; }
}
"#;

const LARAVEL: &[(&str, &str)] = &[
    ("artisan", "#!/usr/bin/env php\n<?php\n"),
    ("composer.json", r#"{"require":{"laravel/framework":"^11.0"}}"#),
    (
        "routes/api.php",
        "<?php\nRoute::post('me', [AuthController::class, 'login']);\nRoute::delete('songs/{song}', [SongController::class, 'destroy']);\nRoute::put('songs/{song}/rating', [SongController::class, 'rate']);\nRoute::get('settings', [SettingController::class, 'show']);\n",
    ),
    ("routes/web.php", "<?php\nRoute::get('/books/{slug}', [BookController::class, 'show']);\nRoute::get('/about', [PageController::class, 'about']);\n"),
    ("app/Http/Controllers/AuthController.php", "<?php\nclass AuthController { public function login() {} }\n"),
    ("app/Http/Controllers/SongController.php", "<?php\nclass SongController { public function destroy() {} public function rate() {} }\n"),
    ("app/Http/Controllers/BookController.php", "<?php\nclass BookController { public function show() {} }\n"),
    ("app/Http/Controllers/PageController.php", "<?php\nclass PageController { public function about() {} }\n"),
    ("app/Http/Controllers/SettingController.php", "<?php\nclass SettingController { public function show() {} }\n"),
];

const EXPRESS_CATCH_ALL: &[(&str, &str)] = &[
    ("package.json", r#"{"name":"web","dependencies":{"express":"^4.19.0"}}"#),
    (
        "web/server.ts",
        "import express from 'express';\nimport { render } from './render';\nconst app = express();\napp.get('/*', (req, res) => { res.send(render(req.path)); });\napp.listen(4000);\n",
    ),
    ("web/render.ts", "export function render(path: string) { return path; }\n"),
];

const MOCKMVC_HEALTH: &str = r#"package app.owner;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.get;
class HealthTests {
    private MockMvc mockMvc;
    void testHealth() throws Exception {
        mockMvc.perform(get("/management/health")).andExpect(status().isOk());
    }
    void testOwners() throws Exception {
        mockMvc.perform(get("/owners")).andExpect(status().isOk());
    }
}
"#;

fn indexed(groups: &[&[(&str, &str)]]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in groups.iter().flat_map(|g| g.iter()) {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// Every test-request edge as `test → route`.
fn requests(cg: &CodeGraph) -> Vec<String> {
    let mut out = Vec::new();
    for route in cg.get_nodes_by_kind(NodeKind::Route).unwrap() {
        for edge in cg.get_incoming_edges(&route.id).unwrap() {
            let by = edge.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str());
            if by == Some("test-request") {
                let test = cg.get_node(&edge.source).unwrap().unwrap();
                out.push(format!("{} → {}", test.name, route.name));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_java_tests_request_is_not_linked_to_a_typescript_servers_route() {
    let (_dir, cg) = indexed(&[
        EXPRESS_CATCH_ALL,
        &[
            ("pom.xml", SPRING_POM),
            ("src/main/java/app/owner/OwnerController.java", SPRING_CONTROLLER),
            ("src/test/java/app/owner/HealthTests.java", MOCKMVC_HEALTH),
        ],
    ]);
    // `/owners` reaches its Java route as before; `/management/health`, which no Java route
    // serves, reaches nothing.
    assert_eq!(requests(&cg), ["testOwners → GET /owners"]);
    let routes: Vec<String> = cg.get_nodes_by_kind(NodeKind::Route).unwrap().into_iter().map(|r| r.name).collect();
    assert!(routes.contains(&"GET /*".to_string()), "{routes:?}");
    let dependents = cg.get_file_dependents("web/render.ts").unwrap();
    assert!(!dependents.contains(&"src/test/java/app/owner/HealthTests.java".to_string()), "{dependents:?}");
}

#[test]
fn a_kotlin_tests_request_is_still_linked_to_a_java_route() {
    let (_dir, cg) = indexed(&[&[
        ("pom.xml", SPRING_POM),
        ("src/main/java/app/owner/OwnerController.java", SPRING_CONTROLLER),
        (
            "src/test/kotlin/app/owner/OwnerControllerTests.kt",
            "package app.owner\nclass OwnerControllerTests {\n    lateinit var mockMvc: MockMvc\n    fun listsOwners() {\n        mockMvc.get(\"/owners\").andExpect { status { isOk() } }\n    }\n}\n",
        ),
    ]]);
    assert_eq!(requests(&cg), ["listsOwners → GET /owners"]);
}

#[test]
fn a_laravel_tests_request_is_not_linked_to_a_javascript_servers_route() {
    let (_dir, cg) = indexed(&[
        LARAVEL,
        EXPRESS_CATCH_ALL,
        &[(
            "tests/Feature/PageTest.php",
            "<?php\nclass PageTest extends TestCase {\n    public function testAbout() { $this->get('/about'); }\n    public function testPricing() { $this->get('/pricing'); }\n}\n",
        )],
    ]);
    assert_eq!(requests(&cg), ["testAbout → GET /about"]);
}

/// Not one of upstream's cases. Their catch-all `GET /*` is a route of wildcards only, which
/// upstream b7c57f76 stops matching on its own; a literal route of the other program's keeps this
/// pass's own rule tested.
#[test]
fn a_java_tests_request_is_not_linked_to_a_typescript_route_that_spells_it() {
    let (_dir, cg) = indexed(&[&[
        ("package.json", r#"{"name":"web","dependencies":{"express":"^4.19.0"}}"#),
        (
            "web/server.ts",
            "import express from 'express';\nconst app = express();\nfunction health(req, res) { res.send('ok'); }\napp.get('/management/health', health);\napp.listen(4000);\n",
        ),
        ("pom.xml", SPRING_POM),
        ("src/main/java/app/owner/OwnerController.java", SPRING_CONTROLLER),
        ("src/test/java/app/owner/HealthTests.java", MOCKMVC_HEALTH),
    ]]);
    let routes: Vec<String> = cg.get_nodes_by_kind(NodeKind::Route).unwrap().into_iter().map(|r| r.name).collect();
    assert!(routes.contains(&"GET /management/health".to_string()), "{routes:?}");
    assert_eq!(requests(&cg), ["testOwners → GET /owners"]);
}
