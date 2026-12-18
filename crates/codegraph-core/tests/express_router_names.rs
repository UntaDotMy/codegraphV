//! Express routes on an app or router under any name (upstream e7dd9d01, v1.6.6).
//! Ported from `__tests__/express-router-names.test.ts`: mounts, handlers and client requests.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

/// @param files fixture paths and contents.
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

/// @param cg indexed graph.
/// @param file route file path.
fn routes_in(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut names: Vec<String> = cg
        .get_nodes_by_kind(NodeKind::Route)
        .unwrap()
        .into_iter()
        .filter(|route| route.file_path == file)
        .map(|route| route.name)
        .collect();
    names.sort();
    names
}

/// @param cg indexed graph.
/// @param file route file path; @param name route name.
fn refers_to(cg: &CodeGraph, file: &str, name: &str) -> Vec<String> {
    let route = cg
        .get_nodes_by_kind(NodeKind::Route)
        .unwrap()
        .into_iter()
        .find(|route| route.file_path == file && route.name == name)
        .unwrap_or_else(|| panic!("{file} {name}"));
    let mut names: Vec<String> = cg
        .get_outgoing_edges(&route.id)
        .unwrap()
        .into_iter()
        .filter(|edge| edge.kind == EdgeKind::References)
        .map(|edge| cg.get_node(&edge.target).unwrap().unwrap().qualified_name)
        .collect();
    names.sort();
    names
}

/// @param cg indexed graph.
/// @param function requesting function name.
fn requests(cg: &CodeGraph, function: &str) -> Vec<String> {
    let from = cg
        .get_nodes_by_kind(NodeKind::Function)
        .unwrap()
        .into_iter()
        .find(|node| node.name == function)
        .unwrap_or_else(|| panic!("{function}"));
    let mut names: Vec<String> = cg
        .get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|edge| {
            edge.metadata
                .as_ref()
                .and_then(|metadata| metadata.get("synthesizedBy"))
                .and_then(|value| value.as_str())
                == Some("http-client")
        })
        .map(|edge| cg.get_node(&edge.target).unwrap().unwrap().name)
        .collect();
    names.sort();
    names
}

fn project() -> (tempfile::TempDir, CodeGraph) {
    indexed(&[
        (
            "package.json",
            r#"{"name":"repro","dependencies":{"express":"^4.18.0","axios":"^1.0.0"}}"#,
        ),
        (
            "src/app.ts",
            r#"import express from "express";
import userRoutes from "./routes/userRoutes";
import orderRoutes from "./routes/orderRoutes";
import itemRoutes from "./routes/itemRoutes";
import { mountReports } from "./routes/reports";

const app = express();
app.use("/users", userRoutes);
app.use("/orders", orderRoutes);
app.use("/items", itemRoutes);
mountReports(app);
export default app;
"#,
        ),
        (
            "src/controllers.ts",
            r#"export const UserController = { index() {}, store() {} };
export const OrderController = { index() {}, store() {} };
export const ItemController = { index() {}, store() {} };
export function listRecentOrders(req: unknown, res: unknown) {}
export function importItems(req: unknown, res: unknown) {}
"#,
        ),
        (
            "src/routes/userRoutes.ts",
            r#"import { Router } from "express";
import { UserController } from "../controllers";
const router = Router();
router.get("/", UserController.index);
router.post("/", UserController.store);
export default router;
"#,
        ),
        (
            "src/routes/orderRoutes.ts",
            r#"import { Router } from "express";
import { OrderController, listRecentOrders } from "../controllers";
const routes = Router();
routes.get("/", OrderController.index);
routes.post("/", OrderController.store);
routes.get("/recent", listRecentOrders);
export default routes;
"#,
        ),
        (
            "src/routes/itemRoutes.ts",
            r#"import express from "express";
import { ItemController, importItems } from "../controllers";
const itemRoutes = express.Router();
itemRoutes.get("/", ItemController.index);
itemRoutes.post("/", ItemController.store);
itemRoutes.post("/import", authorize, importItems);
export default itemRoutes;
"#,
        ),
        (
            "src/routes/reports.ts",
            r#"import express, { Router } from "express";

export function listInternalUsers(req: express.Request, res: express.Response) {
  res.json([]);
}

export function mountReports(server: express.Express) {
  const api = Router();
  api.get("/users", listInternalUsers);
  server.use("/internal", api);
}
"#,
        ),
        (
            "src/client.ts",
            r#"import axios from "axios";
const client = axios.create({ timeout: 1000 });
export async function loadOrders() {
  return client.get("/orders", { params: { page: 1 } });
}
"#,
        ),
    ])
}

#[test]
fn finds_routes_of_every_router_under_its_mount() {
    let (_dir, cg) = project();
    assert_eq!(routes_in(&cg, "src/routes/userRoutes.ts"), ["GET /users", "POST /users"]);
    assert_eq!(
        routes_in(&cg, "src/routes/orderRoutes.ts"),
        ["GET /orders", "GET /orders/recent", "POST /orders"]
    );
    assert_eq!(
        routes_in(&cg, "src/routes/itemRoutes.ts"),
        ["GET /items", "POST /items", "POST /items/import"]
    );
}

#[test]
fn links_each_route_to_its_handler() {
    let (_dir, cg) = project();
    assert_eq!(refers_to(&cg, "src/routes/orderRoutes.ts", "GET /orders/recent"), ["listRecentOrders"]);
    assert_eq!(refers_to(&cg, "src/routes/itemRoutes.ts", "POST /items/import"), ["importItems"]);
}

#[test]
fn reads_a_client_named_router_as_a_route_not_a_request() {
    let (_dir, cg) = project();
    assert_eq!(routes_in(&cg, "src/routes/reports.ts"), ["GET /users", "USE /internal"]);
    assert_eq!(refers_to(&cg, "src/routes/reports.ts", "GET /users"), ["listInternalUsers"]);
    assert_eq!(requests(&cg, "mountReports"), Vec::<String>::new());
}

#[test]
fn still_links_a_real_client_to_the_route_it_requests() {
    let (_dir, cg) = project();
    assert_eq!(requests(&cg, "loadOrders"), ["GET /orders"]);
}
