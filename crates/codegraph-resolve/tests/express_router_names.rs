//! Express routes on an app or router under any name (upstream e7dd9d01, v1.6.6).
//! Ported from `__tests__/express-router-names.test.ts`, positive and negative cases.
use codegraph_resolve::frameworks::express::ExpressResolver;
use codegraph_resolve::types::FrameworkResolver;
use codegraph_types::EdgeKind;

/// @param file route file path.
/// @param src source text.
fn names_in(file: &str, src: &str) -> Vec<String> {
    ExpressResolver.extract(file, src).unwrap().nodes.into_iter().map(|node| node.name).collect()
}

/// @param src source text.
fn names(src: &str) -> Vec<String> {
    names_in("routes.ts", src)
}

#[test]
fn router_or_app_under_any_name_registers_routes() {
    assert_eq!(
        names(
            r#"import { Router } from "express";
const routes = Router();
routes.get("/", OrderController.index);
routes.post("/", OrderController.store);
export default routes;
"#
        ),
        ["GET /", "POST /"]
    );
    assert_eq!(
        names(
            r#"import express from "express";
const itemRoutes = express.Router();
itemRoutes.get("/", ItemController.index);
itemRoutes.post("/", ItemController.store);
export default itemRoutes;
"#
        ),
        ["GET /", "POST /"]
    );
    assert_eq!(
        names_in(
            "server.js",
            r#"const express = require('express');
const api = express();
api.get('/health', health);
api.use('/v1', v1);
"#
        ),
        ["GET /health", "USE /v1"]
    );
}

#[test]
fn typed_exported_options_and_new_routers_register_routes() {
    assert_eq!(
        names(
            r#"import express, { Router } from 'express';
const typed: Router = Router();
const qualified: express.Router = express.Router();
const child = Router({ mergeParams: true });
export const usersRouter = Router();
const made = new Router();
const madeQualified = new express.Router({ strict: true });
typed.get('/a', a);
qualified.get('/b', b);
child.get('/:id', c);
usersRouter.get('/d', d);
made.get('/e', e);
madeQualified.get('/f', f);
"#
        ),
        ["GET /a", "GET /b", "GET /:id", "GET /d", "GET /e", "GET /f"]
    );
    assert_eq!(
        names_in(
            "routes.js",
            r#"var express = require('express');
var admin = express.Router(), reports = express.Router();
let late;
late = express.Router();
admin.get('/a', a);
reports.get('/r', r);
late.get('/l', l);
"#
        ),
        ["GET /a", "GET /r", "GET /l"]
    );
}

#[test]
fn import_aliases_and_require_forms_register_routes() {
    assert_eq!(
        names("import { Router as R } from 'express';\nconst users = R();\nusers.get('/u', listUsers);\n"),
        ["GET /u"]
    );
    assert_eq!(
        names("import ex from 'express';\nconst admin = ex();\nconst v1 = ex.Router();\nadmin.get('/a', a);\nv1.get('/v', v);\n"),
        ["GET /a", "GET /v"]
    );
    assert_eq!(names("import * as e from 'express';\nconst site = e();\nsite.get('/s', s);\n"), ["GET /s"]);
    assert_eq!(
        names_in("things.js", "const { Router } = require('express');\nconst things = Router();\nthings.get('/t', t);\n"),
        ["GET /t"]
    );
    assert_eq!(
        names_in(
            "more.js",
            "const { json, Router: MakeRouter } = require('express');\nconst more = MakeRouter();\nmore.get('/m', m);\n"
        ),
        ["GET /m"]
    );
    assert_eq!(
        names_in("other.js", "const MakeRouter = require('express').Router;\nconst other = MakeRouter();\nother.get('/o', o);\n"),
        ["GET /o"]
    );
    assert_eq!(
        names_in(
            "web.js",
            "const pages = require('express').Router();\nconst web = require('express')();\npages.get('/p', p);\nweb.get('/w', w);\n"
        ),
        ["GET /p", "GET /w"]
    );
    assert_eq!(
        names("import PromiseRouter from 'express-promise-router';\nconst accounts = PromiseRouter();\naccounts.get('/accounts', list);\n"),
        ["GET /accounts"]
    );
    assert_eq!(
        names_in(
            "orders.js",
            "const makeRouter = require('express-promise-router');\nconst orders = makeRouter();\norders.post('/orders', create);\n"
        ),
        ["POST /orders"]
    );
}

#[test]
fn class_fields_and_typed_parameters_register_routes() {
    assert_eq!(
        names(
            r#"import { Router } from 'express';
export class UserRoutes {
  public readonly routes = Router();
  private api: Router;
  constructor() {
this.api = Router();
this.routes.get('/users', this.list);
this.api.post('/users', this.create);
  }
}
"#
        ),
        ["GET /users", "POST /users"]
    );
    assert_eq!(
        names_in(
            "server.js",
            r#"const express = require('express');
class Server {
  constructor() {
this.http = express();
this.http.get('/ping', ping);
  }
}
"#
        ),
        ["GET /ping"]
    );
    assert_eq!(
        names("import type { Router } from 'express';\nexport function register(api: Router) {\n  api.get('/a', a);\n}\n"),
        ["GET /a"]
    );
    assert_eq!(
        names(
            r#"import express from 'express';
export default (web: express.Application) => {
  web.post('/b', b);
};
export const mount = (server: express.Express, sub: express.IRouter): void => {
  server.get('/c', c);
  sub.use('/d', d);
};
"#
        ),
        ["POST /b", "GET /c", "USE /d"]
    );
    assert_eq!(
        names(
            r#"import { Application, Express, IRouter } from 'express';
function a(one: Application, two?: Express, three: IRouter | undefined = undefined) {
  one.get('/1', h);
  two.get('/2', h);
  three.get('/3', h);
}
"#
        ),
        ["GET /1", "GET /2", "GET /3"]
    );
    assert_eq!(
        names(
            r#"import { Router } from 'express';
let shared: Router;
export function setRoutes(made: Router) {
  shared = made;
  shared.get('/shared', h);
}
"#
        ),
        ["GET /shared"]
    );
}

#[test]
fn jsdoc_types_chained_route_and_compiled_imports_register_routes() {
    assert_eq!(
        names_in(
            "routes.js",
            r#"/**
 * @param {import('express').Router} api
 * @param {object} deps
 */
module.exports = (api, deps) => {
  api.get('/j', deps.list);
};
"#
        ),
        ["GET /j"]
    );
    assert_eq!(
        names_in(
            "attach.js",
            r#"/** @param {express.Application} [server] the app */
function attach(server) {
  server.post('/k', k);
}
/** @type {import('express').Router} */
const held = make();
held.get('/held', h);
"#
        ),
        ["POST /k", "GET /held"]
    );
    assert_eq!(
        names(
            "import { Router } from 'express';\nconst products = Router();\nproducts.route('/:id').get(getProduct).put(protect, updateProduct);\n"
        ),
        ["GET /:id", "PUT /:id"]
    );
    assert_eq!(
        names_in(
            "lib/storage.js",
            "\"use strict\";\nconst express_1 = require(\"express\");\nconst storage = (0, express_1.Router)();\nstorage.get(\"/b/:bucket\", list);\n"
        ),
        ["GET /b/:bucket"]
    );
    assert_eq!(
        names_in(
            "lib/hub.js",
            "\"use strict\";\nconst express_1 = __importDefault(require(\"express\"));\nconst hub = (0, express_1.default)();\nconst plain = express_1.default();\nhub.get(\"/hub\", a);\nplain.get(\"/plain\", b);\n"
        ),
        ["GET /hub", "GET /plain"]
    );
    assert_eq!(
        names_in(
            "lib/site.js",
            "var _express = _interopRequireDefault(require(\"express\"));\nvar site = (0, _express.default)();\nvar pages = _express.default.Router();\nsite.get('/site', a);\npages.get('/pages', b);\n"
        ),
        ["GET /site", "GET /pages"]
    );
    assert_eq!(
        names_in(
            "admin.js",
            "var express = require('express');\nvar admin = module.exports = express.Router();\nadmin.get('/admin', a);\nexports.api = express.Router();\nexports.api.get('/api', b);\n"
        ),
        ["GET /admin", "GET /api"]
    );
}

#[test]
fn any_name_router_binds_handlers_like_router() {
    let src = r#"import { Router } from 'express';
const orders = Router();
orders.get('/', auth, OrderController.index);
orders.post('/', async (req, res) => {
  const saved = await saveOrder(req.body);
  res.status(201).json(present(saved));
});
"#;
    let result = ExpressResolver.extract("routes.ts", src).unwrap();
    let by_id: std::collections::HashMap<&str, &str> =
        result.nodes.iter().map(|node| (node.id.as_str(), node.name.as_str())).collect();
    let refs: Vec<String> = result
        .references
        .iter()
        .map(|reference| {
            format!(
                "{} {}:{}",
                by_id[reference.from_node_id.as_str()],
                if reference.is_kind(EdgeKind::Calls) { "calls" } else { "references" },
                reference.reference_name
            )
        })
        .collect();
    assert!(refs.contains(&"GET / references:index".to_string()), "{refs:?}");
    assert!(refs.contains(&"POST / calls:saveOrder".to_string()), "{refs:?}");
    assert!(refs.contains(&"POST / calls:present".to_string()), "{refs:?}");
    assert!(!refs.iter().any(|reference| reference.starts_with("GET / calls:")), "{refs:?}");
}

#[test]
fn receiver_not_shown_to_be_a_router_is_no_route() {
    assert_eq!(
        names(
            r#"const cache = new Map();
const params = new URLSearchParams(location.search);
cache.get('/users', fallback);
cache.delete('/users', now);
params.get('/x', y);
store.all('/k', v);
"#
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        names(
            r#"import axios from 'axios';
const client = axios.create({ baseURL });
const api = makeClient();
export const load = () => client.get('/users', { params });
export const save = (body) => api.post('/users', body);
export const swap = (body) => http.put('/users/1', body);
export class Users {
  constructor(private http: HttpClient, private router: Router) {}
  remove() { return this.http.delete('/api/users/1', options); }
}
"#
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        names_in(
            "app.test.js",
            r#"const request = require('supertest');
const agent = request.agent(app);
request(app).get('/x', done);
agent.post('/login', done);
nock.get('/y', reply);
"#
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        names(
            r#"import userRoutes from './userRoutes';
const routes = loadRoutes();
const apiRouter = buildRouter();
userRoutes.get('/a', a);
routes.get('/b', b);
apiRouter.get('/c', c);
"#
        ),
        Vec::<String>::new()
    );
}

#[test]
fn resembling_type_factory_comment_or_comparison_is_no_route() {
    assert_eq!(
        names(
            r#"const a: RouterOptions = {};
const b: ExpressRequest = req;
const c: ApplicationConfig = cfg;
const d = createRouter();
const e = useRouter();
const f = new VueRouter({ routes: [] });
const g: Map<string, Router> = new Map();
a.get('/a', x);
b.get('/b', x);
c.get('/c', x);
d.get('/d', x);
e.get('/e', x);
f.get('/f', x);
g.get('/g', x);
"#
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        names(
            r#"import { Router } from 'express';
// const client = Router();
/* let other: Router; */
/** const documented = express(); */
if (kind === Router()) run();
const same = left == express();
const less = count <= express();
client.get('/a', x);
other.get('/b', x);
documented.get('/c', x);
kind.get('/e', x);
left.get('/f', x);
same.get('/g', x);
count.get('/h', x);
less.get('/i', x);
"#
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        names(
            r#"import express from 'express';
const res = await request(express()).get('/x');
const stack = express.Router().stack;
res.get('/a', x);
stack.get('/b', x);
"#
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        names(
            r#"import { Elysia } from 'elysia';
import { Router } from 'express';
const legacy = Router();
legacy.get('/legacy', h);
"#
        ),
        Vec::<String>::new()
    );
}

#[test]
fn app_and_router_stay_receivers_by_name() {
    assert_eq!(
        names_in(
            "routes.js",
            r#"module.exports = function (app, passport) {
  app.get('/login', show);
  this.router.post('/login', passport.authenticate('local'), done);
  server.app.get('/nested', nested);
  $app.get('/dollar', dollar);
};
"#
        ),
        ["GET /login", "POST /login", "GET /nested", "GET /dollar"]
    );
}

#[test]
fn many_routers_under_their_own_names_all_register() {
    let count = 4_000;
    let mut one_line = String::from("var express=require('express');function helper(x){return x}");
    for i in 0..count {
        one_line.push_str(&format!(
            "var r{i}=express.Router();r{i}.get(\"/m{i}\",function(a,b){{b.json(helper({i}))}});"
        ));
    }
    let found = names_in("server.js", &one_line);
    assert_eq!(found.len(), count);
    assert_eq!(found[5], "GET /m5");
    assert_eq!(found[count - 1], format!("GET /m{}", count - 1));

    let mut typed = String::from("import { Router } from 'express';\n");
    for i in 0..count {
        typed.push_str(&format!("export const routes{i}: Router = Router({{ mergeParams: true }});\n"));
    }
    for i in 0..count {
        typed.push_str(&format!("export const load{i} = () => client.get('/things/{i}', {{ params }});\n"));
    }
    for i in 0..count {
        typed.push_str(&format!("routes{i}.post('/p{i}', (req, res) => {{ res.json(save({i})); }});\n"));
    }
    let found = names(&typed);
    assert_eq!(found.len(), count);
    assert_eq!(found[0], "POST /p0");
    assert_eq!(found[count - 1], format!("POST /p{}", count - 1));
}
