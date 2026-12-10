//! The first JS/TS batch of the upstream wave: the commits that need no receiver-typing reader
//! layer. One module per upstream commit, ported from that commit's own vitest file
//! (`__tests__/<name>.test.ts` as the commit leaves it; the only later upstream edits, 67178d8f and
//! eb992b52 in `sync-module-config-change.test.ts`, add PHP cases outside this batch):
//!  - ac6149c5: a call two fields deep from `this` links no built-in method name nor a property;
//!  - b2858dd6: a member a required project module lacks links nothing;
//!  - 5fd2d019 + f2fad8c1: a relative require of a directory reaches its package.json `main`, and
//!    a sync follows that `main` when it is retargeted;
//!  - bff60e89: a module namespace imported by name is the module; an `export *` barrel answers
//!    with a module's own export first;
//!  - d2facd72: a `workspaces` entry outside the project names no member;
//!  - 6e03cda6: a standard global an ES module neither declares nor imports links no namesake;
//!  - b66de29e: the members of a default-exported object are nodes (`default::m`);
//!  - e7dd9d01: an Express router or app is one by what the file makes it, not by its name;
//!  - 2ac6a591: a TanStack code-based tree under a root written any way composes its routes.
//!
//! Upstream runs some files on two parser backends (native kernel, wasm); Rust has one, so each
//! such case runs once.
#![allow(clippy::needless_raw_string_hashes)]

use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_types::{Edge, EdgeKind, Node, NodeKind};
use std::fs;
use std::path::Path;

/// An indexed temporary project.
pub struct Project {
    pub cg: CodeGraph,
    pub root: tempfile::TempDir,
}

pub fn write(dir: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

pub fn index(files: &[(&str, &str)]) -> Project {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), files);
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    Project { cg, root }
}

impl Project {
    pub fn node_of(&self, id: &str) -> Node {
        self.cg.get_node(id).unwrap().expect("edge end")
    }

    pub fn out(&self, id: &str, kinds: &[EdgeKind]) -> Vec<Edge> {
        self.cg.get_outgoing_edges(id).unwrap().into_iter().filter(|e| kinds.contains(&e.kind)).collect()
    }

    pub fn by_kinds(&self, kinds: &[NodeKind]) -> Vec<Node> {
        kinds.iter().flat_map(|k| self.cg.get_nodes_by_kind(*k).unwrap()).collect()
    }

    /// The nodes whose qualified name is `qualified`.
    pub fn by_qualified(&self, qualified: &str) -> Vec<Node> {
        self.cg.store().get_nodes_by_qualified_name_exact(qualified).unwrap()
    }

    /// `qualifiedName@file` at the other end of a node's `calls` edges, sorted.
    pub fn calls(&self, id: &str, incoming: bool) -> Vec<String> {
        let edges = if incoming { self.cg.get_incoming_edges(id).unwrap() } else { self.cg.get_outgoing_edges(id).unwrap() };
        let mut out: Vec<String> = edges
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .map(|e| self.node_of(if incoming { &e.source } else { &e.target }))
            .map(|n| format!("{}@{}", n.qualified_name, n.file_path))
            .collect();
        out.sort();
        out
    }

    /// `caller -> file:qualifiedName` for every `calls` edge out of `file`, sorted.
    pub fn calls_from_file(&self, file: &str) -> Vec<String> {
        let mut out = Vec::new();
        for n in self.cg.get_nodes_by_file(file).unwrap() {
            for e in self.out(&n.id, &[EdgeKind::Calls]) {
                let t = self.node_of(&e.target);
                out.push(format!("{} -> {}:{}", n.name, t.file_path, t.qualified_name));
            }
        }
        out.sort();
        out
    }
}

pub fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Every node, edge and unresolved reference, keyed so two indexes of one tree compare equal.
fn snapshot(cg: &CodeGraph) -> (Vec<String>, Vec<String>, Vec<String>) {
    let nodes = cg.store().get_all_nodes().unwrap();
    let mut ns: Vec<_> = nodes
        .iter()
        .map(|n| {
            let mut value = serde_json::to_value(n).unwrap();
            value.as_object_mut().unwrap().remove("updatedAt");
            value.to_string()
        })
        .collect();
    let mut es: Vec<_> = nodes
        .iter()
        .flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap())
        .map(|e| serde_json::to_string(&e).unwrap())
        .collect();
    let mut refs: Vec<_> = cg
        .store()
        .get_unresolved_references()
        .unwrap()
        .iter()
        .map(|r| {
            let mut value = serde_json::to_value(r).unwrap();
            value.as_object_mut().unwrap().remove("id");
            value.to_string()
        })
        .collect();
    ns.sort();
    es.sort();
    refs.sort();
    (ns, es, refs)
}

/// Upstream ac6149c5 (`ts-deep-this-chain-calls.test.ts`, #2948).
mod deep_this_chain {
    use super::*;

    /// What the method or function with this qualified name calls, as `kind qualifiedName (file:line)`.
    fn calls_from(p: &Project, qualified: &str) -> Vec<String> {
        let from = p
            .by_kinds(&[NodeKind::Method, NodeKind::Function])
            .into_iter()
            .find(|n| n.qualified_name == qualified)
            .unwrap_or_else(|| panic!("{qualified} should be indexed"));
        let mut out: Vec<String> = p
            .out(&from.id, &[EdgeKind::Calls])
            .iter()
            .map(|e| p.node_of(&e.target))
            .map(|t| format!("{} {} ({}:{})", t.kind.as_str(), t.qualified_name, t.file_path, t.start_line))
            .collect();
        out.sort();
        out
    }

    #[test]
    fn links_neither_a_built_in_method_name_nor_a_property() {
        let p = index(&[
            ("heap.ts", "export class BinaryHeap { push(x: number): void {} }\nexport interface Conf { includes: string[]; }\n"),
            (
                "use.ts",
                concat!(
                    "export class Scene {\n",
                    "  cache = { list: [] as number[], names: [] as string[] };\n",
                    "  a() { this.cache.list.push(1); }\n",
                    "  b(t: string) { return this.cache.names.includes(t); }\n",
                    "}\n",
                    "export function c(o: { data: number[] }) { o.data.push(1); }\n",
                ),
            ),
        ]);
        assert_eq!(calls_from(&p, "Scene::a"), Vec::<String>::new());
        assert_eq!(calls_from(&p, "Scene::b"), Vec::<String>::new());
        assert_eq!(calls_from(&p, "c"), Vec::<String>::new());
    }

    #[test]
    fn still_reaches_a_project_method_of_another_name() {
        let p = index(&[
            ("api.ts", "export class SceneApi { refreshAll(): void {} }\n"),
            (
                "portal.ts",
                concat!(
                    "import { SceneApi } from './api';\n",
                    "export class Portal {\n",
                    "  constructor(private collab: { api: SceneApi }) {}\n",
                    "  open() { this.collab.api.refreshAll(); }\n",
                    "}\n",
                ),
            ),
        ]);
        assert_eq!(calls_from(&p, "Portal::open"), strs(&["method SceneApi::refreshAll (api.ts:1)"]));
    }
}

/// Upstream b2858dd6 (`require-missing-member.test.ts`, #3272).
mod require_missing_member {
    use super::*;

    const DECOY: &str = "export class Decoy { missing() { return 42; } render() { return 1; } create() { return 2; } }\n";

    #[test]
    fn links_nothing_when_the_module_does_not_export_it() {
        let p = index(&[
            ("main.js", "const utils = require('./utils');\nfunction run() { return utils.missing(); }\nmodule.exports = run;\n"),
            ("utils.js", "exports.known = function known() { return 1; };\n"),
            ("decoy.js", DECOY),
            ("use.ts", "import utils from './utils';\nexport function go() { return utils.missing(); }\n"),
        ]);
        assert_eq!(p.calls_from_file("main.js"), Vec::<String>::new());
        assert_eq!(p.calls_from_file("use.ts"), Vec::<String>::new());
    }

    #[test]
    fn still_links_what_the_module_exports_or_what_its_stated_default_has() {
        let p = index(&[
            (
                "main.js",
                concat!(
                    "const utils = require('./utils');\nconst Widget = require('./widget');\nconst panel = require('./panel');\n",
                    "function run() { return utils.missing(); }\n",
                    "function make() { return Widget.create(); }\n",
                    "function draw() { return panel.render(); }\n",
                    "function lost() { return panel.missing(); }\n",
                ),
            ),
            ("utils.js", "exports.known = function known() { return 1; };\nexports.missing = function missing() { return 2; };\n"),
            ("widget.js", "module.exports = class Widget {\n  static create() { return new Widget(); }\n};\n"),
            ("panel.js", "class Panel {\n  render() { return 3; }\n}\nmodule.exports = new Panel();\n"),
            ("decoy.js", DECOY),
        ]);
        assert_eq!(
            p.calls_from_file("main.js"),
            strs(&["draw -> panel.js:Panel::render", "make -> widget.js:Widget::create", "run -> utils.js:missing"])
        );
    }

    #[test]
    fn reads_a_parameter_that_shadows_the_module_binding_as_itself() {
        let p = index(&[
            ("shadowed.js", "const utils = require('./utils');\nfunction run(utils) { return utils.missing(); }\nmodule.exports = run;\n"),
            ("plain.js", "function run(utils) { return utils.missing(); }\nmodule.exports = run;\n"),
            (
                "typed.ts",
                "import utils from './utils';\nimport { Decoy } from './decoy';\nexport function go(utils: Decoy) { return utils.missing(); }\n",
            ),
            ("utils.js", "exports.known = function known() { return 1; };\n"),
            ("decoy.js", DECOY),
        ]);
        // The parameter is read as any untyped receiver is; the module's lack of a `missing` says nothing of it.
        assert_ne!(p.calls_from_file("plain.js"), Vec::<String>::new());
        assert_eq!(p.calls_from_file("shadowed.js"), p.calls_from_file("plain.js"));
        assert_eq!(p.calls_from_file("typed.ts"), strs(&["go -> decoy.js:Decoy::missing"]));
    }

    #[test]
    fn keeps_the_guess_for_a_receiver_no_import_binds_and_a_package_binding_linking_nothing() {
        let p = index(&[
            ("package.json", r#"{"name":"app","dependencies":{"lodash":"^4.0.0"}}"#),
            (
                "main.js",
                "const _ = require('lodash');\nfunction pick() { return _.missing(); }\nfunction anyone(thing) { return thing.missing(); }\nmodule.exports = { pick, anyone };\n",
            ),
            ("decoy.js", DECOY),
        ]);
        let picked: Vec<String> = p.calls_from_file("main.js").into_iter().filter(|c| c.starts_with("pick")).collect();
        assert_eq!(picked, Vec::<String>::new());
    }
}

/// Upstream 5fd2d019, as f2fad8c1 leaves it (`require-directory-package-main.test.ts`), and
/// f2fad8c1's case of `sync-module-config-change.test.ts` (#2964).
mod require_directory_package_main {
    use super::*;
    use std::sync::OnceLock;

    const FILES: &[(&str, &str)] = &[
        ("package.json", r#"{"name":"srv","main":"srv.js"}"#),
        ("srv.js", "'use strict'\nfunction srv (opts) { return build(opts) }\nfunction build (o) { return o }\nmodule.exports = srv\n"),
        ("lib/index.js", "function helper () { return 1 }\nmodule.exports = helper\n"),
        ("lib/inner/package.json", r#"{"main":"entry.js"}"#),
        ("lib/inner/entry.js", "function inner () { return 2 }\nmodule.exports = inner\n"),
        ("lib/bare/package.json", r#"{"main":"./main"}"#),
        ("lib/bare/main.js", "function bare () { return 3 }\nmodule.exports = bare\n"),
        (
            "test/a.test.js",
            "'use strict'\nconst Srv = require('..')\nconst Srv2 = require('../')\nconst Srv3 = require('../srv')\nfunction t () { Srv(); Srv2(); Srv3() }\n",
        ),
        // A package.json a Windows editor saved with a byte-order mark.
        ("lib/bom/package.json", "\u{FEFF}{\"main\":\"entry.js\"}"),
        ("lib/bom/entry.js", "function bom () { return 4 }\nmodule.exports = bom\n"),
        ("c.js", "const bom = require('./lib/bom')\nfunction v () { bom() }\n"),
        // Nix imports a folder's default.nix, whatever else the folder holds.
        ("default.nix", "{ pkgs ? import <nixpkgs> {} }:\nlet web = import ./web { inherit pkgs; };\nin web\n"),
        ("web/default.nix", "{ pkgs }: pkgs.hello\n"),
        ("web/package.json", r#"{"main":"index.js"}"#),
        ("web/index.js", "function web () { return 5 }\nmodule.exports = web\n"),
        (
            "b.js",
            "const helper = require('./lib')\nconst inner = require('./lib/inner')\nconst bare = require('./lib/bare')\nfunction u () { helper(); inner(); bare() }\n",
        ),
    ];

    /// The `name file` of what each call in this project's function reaches: one shared index, as
    /// the upstream file's `beforeAll` builds.
    fn calls_of(file: &str, name: &str) -> Vec<String> {
        static RESULTS: OnceLock<std::collections::HashMap<(String, String), Vec<String>>> = OnceLock::new();
        let all = RESULTS.get_or_init(|| {
            let p = index(FILES);
            let mut out = std::collections::HashMap::new();
            for (file, name) in [("test/a.test.js", "t"), ("c.js", "v"), ("b.js", "u")] {
                let f = p.cg.get_nodes_by_file(file).unwrap().into_iter().find(|n| n.name == name).unwrap();
                let mut targets: Vec<String> = p
                    .out(&f.id, &[EdgeKind::Calls])
                    .iter()
                    .map(|e| p.node_of(&e.target))
                    .map(|t| format!("{} {}", t.name, t.file_path))
                    .collect();
                targets.sort();
                out.insert((file.to_string(), name.to_string()), targets);
            }
            let file = p.cg.get_nodes_by_file("default.nix").unwrap().into_iter().find(|n| n.kind == NodeKind::File).unwrap();
            let imports: Vec<String> = p.out(&file.id, &[EdgeKind::Imports]).iter().map(|e| p.node_of(&e.target).file_path).collect();
            out.insert(("default.nix".to_string(), "imports".to_string()), imports);
            out
        });
        all[&(file.to_string(), name.to_string())].clone()
    }

    #[test]
    fn reaches_the_package_roots_main_through_dot_dot_and_dot_dot_slash() {
        assert_eq!(calls_of("test/a.test.js", "t"), strs(&["srv srv.js", "srv srv.js", "srv srv.js"]));
    }

    #[test]
    fn reads_a_package_json_that_starts_with_a_byte_order_mark() {
        assert_eq!(calls_of("c.js", "v"), strs(&["bom lib/bom/entry.js"]));
    }

    #[test]
    fn leaves_other_languages_folder_imports_alone() {
        assert_eq!(calls_of("default.nix", "imports"), strs(&["web/default.nix"]));
    }

    #[test]
    fn reaches_a_subdirectorys_main_with_or_without_its_extension_and_still_an_index_js() {
        assert_eq!(calls_of("b.js", "u"), strs(&["bare lib/bare/main.js", "helper lib/index.js", "inner lib/inner/entry.js"]));
    }

    /// f2fad8c1: "a folder's package.json main retargeted, the importer untouched (#2964)".
    #[test]
    fn a_sync_follows_a_folders_package_json_main_retargeted() {
        let mut p = index(&[
            ("lib/package.json", r#"{"main":"a.js"}"#),
            ("lib/a.js", "function a () { return 1 }\nmodule.exports = a\n"),
            ("lib/b.js", "function b () { return 2 }\nmodule.exports = b\n"),
            ("app.js", "const lib = require('./lib')\nfunction go () { return lib() }\n"),
        ]);
        let go = |p: &Project| {
            let go = p.by_qualified("go").into_iter().next().unwrap();
            p.out(&go.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.target)).map(|t| format!("{}::{}", t.file_path, t.qualified_name)).collect::<Vec<_>>()
        };
        assert_eq!(go(&p), strs(&["lib/a.js::a"]));
        write(p.root.path(), &[("lib/package.json", r#"{"main":"b.js"}"#)]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert_eq!(go(&p), strs(&["lib/b.js::b"]));
        let incremental = snapshot(&p.cg);
        p.cg.index_all(&IndexOptions::default(), None, None).unwrap();
        assert_eq!(incremental, snapshot(&p.cg), "sync converges to a fresh index");
    }
}

/// Upstream bff60e89 (`js-namespace-reexports.test.ts`, #2951 and #3233).
mod namespace_reexports {
    use super::*;

    /// The calls made by the function with this name, as `kind qualifiedName (file:line)`.
    fn calls_from(p: &Project, name: &str) -> Vec<String> {
        let from = p.by_kinds(&[NodeKind::Function]).into_iter().find(|n| n.name == name).unwrap_or_else(|| panic!("{name} should be indexed"));
        let mut out: Vec<String> = p
            .out(&from.id, &[EdgeKind::Calls])
            .iter()
            .map(|e| p.node_of(&e.target))
            .map(|t| format!("{} {} ({}:{})", t.kind.as_str(), t.qualified_name, t.file_path, t.start_line))
            .collect();
        out.sort();
        out
    }

    const SCHEMAS: &[(&str, &str)] = &[
        ("schemas.ts", "export interface ZodString { ipv4(): this; nope(): this; }\nexport function ipv4(): ZodString { return null as any; }\n"),
        ("external.ts", "export * from \"./schemas.js\";\n"),
        ("index.ts", "import * as z from \"./external.js\";\nexport { z };\n"),
        ("index2.ts", "import * as ns from \"./schemas.js\";\nexport { ns };\n"),
        ("index3.ts", "export * as ns3 from \"./schemas.js\";\n"),
        ("outer.ts", "export { z } from \"./index.js\";\n"),
    ];

    fn with(base: &[(&'static str, &'static str)], more: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
        base.iter().chain(more).copied().collect()
    }

    #[test]
    fn a_module_namespace_imported_by_name_is_the_module() {
        let p = index(&with(
            SCHEMAS,
            &[
                ("b.ts", "import * as z from \"./external.js\";\nexport function fb() { z.ipv4(); }\n"),
                ("a.ts", "import { z } from \"./index.js\";\nexport function fa() { z.ipv4(); }\n"),
                ("c.ts", "import { ns } from \"./index2.js\";\nexport function fc() { ns.ipv4(); }\n"),
                ("d.ts", "import { ns3 } from \"./index3.js\";\nexport function fd() { ns3.ipv4(); }\n"),
                ("e.ts", "import { z } from \"./outer.js\";\nexport function fe() { z.ipv4(); }\n"),
            ],
        ));
        for f in ["fb", "fa", "fc", "fd", "fe"] {
            assert_eq!(calls_from(&p, f), strs(&["function ipv4 (schemas.ts:2)"]), "{f}");
        }
    }

    #[test]
    fn links_no_method_of_another_type_to_a_member_the_module_does_not_export() {
        let p = index(&with(SCHEMAS, &[("a.ts", "import { z } from \"./index.js\";\nexport function fa() { z.nope(); }\n")]));
        assert_eq!(calls_from(&p, "fa"), Vec::<String>::new());
    }

    const FX: &[(&str, &str)] = &[
        ("fx/deaf.ts", "export const DEAF = {\n  log: async () => undefined,\n  mark: async () => undefined,\n}\n"),
        ("fx/mark.ts", "export const mark = (entry: unknown): string => String(entry)\n"),
    ];

    #[test]
    fn an_export_star_barrel_answers_with_a_modules_own_export_before_an_objects_method() {
        let p = index(&with(
            FX,
            &[
                ("fx/index.ts", "export * from './deaf.js'\nexport * from './mark.js'\n"),
                ("c.ts", "import { mark } from './fx'\nexport function useNamed() { return mark(1) }\n"),
                ("d.ts", "import * as NS from './fx'\nexport function useNs() { return NS.mark(1) }\n"),
            ],
        ));
        assert_eq!(calls_from(&p, "useNamed"), strs(&["function mark (fx/mark.ts:1)"]));
        assert_eq!(calls_from(&p, "useNs"), strs(&["function mark (fx/mark.ts:1)"]));
    }

    #[test]
    fn does_so_through_export_star_as_default_from_a_barrel_of_itself() {
        let p = index(&with(
            FX,
            &[
                ("fx/index.ts", "export * from './deaf.js'\nexport * from './mark.js'\nexport * as default from '.'\n"),
                ("e.ts", "import Fixtures from './fx'\nexport function useDefault() { return Fixtures.mark(1) }\n"),
            ],
        ));
        assert_eq!(calls_from(&p, "useDefault"), strs(&["function mark (fx/mark.ts:1)"]));
    }

    #[test]
    fn still_answers_with_a_member_when_no_module_exports_the_name_itself() {
        let p = index(&[
            ("fx/deaf.ts", "export const DEAF = {\n  mark: async () => undefined,\n}\nexport const { mark } = DEAF\n"),
            ("fx/log.ts", "export const log = (s: string): void => {}\n"),
            ("fx/index.ts", "export * from './log.js'\nexport * from './deaf.js'\n"),
            ("c.ts", "import { mark } from './fx'\nexport function useNamed() { return mark(1) }\n"),
        ]);
        assert_eq!(calls_from(&p, "useNamed"), strs(&["function DEAF::mark (fx/deaf.ts:2)"]));
    }
}

/// Upstream d2facd72 (`workspace-outside-project.test.ts`, #3093).
mod workspace_outside_project {
    use super::*;
    use codegraph_resolve::workspace_packages::load_workspace_packages;

    /// A temp folder holding `files`; the project is its `app/` folder.
    fn layout(files: &[(&str, String)]) -> (tempfile::TempDir, String) {
        let root = tempfile::tempdir().unwrap();
        let borrowed: Vec<(&str, &str)> = files.iter().map(|(f, t)| (*f, t.as_str())).collect();
        write(root.path(), &borrowed);
        let project = root.path().join("app").to_str().unwrap().replace('\\', "/");
        (root, project)
    }

    /// The issue's layout: an app importing `left-pad2`, a sibling folder (outside the app) named that.
    fn issue_layout(app: serde_json::Value, extra: &[(&str, String)]) -> (tempfile::TempDir, String) {
        let mut package = serde_json::json!({ "name": "app" });
        for (k, v) in app.as_object().unwrap() {
            package[k] = v.clone();
        }
        package["dependencies"] = serde_json::json!({ "left-pad2": "^1.0.0" });
        let mut files: Vec<(&str, String)> = vec![
            ("app/package.json", package.to_string()),
            ("app/src/util.ts", "export function pad(s: string) { return s; }\n".into()),
            ("app/src/main.ts", "import { pad } from 'left-pad2';\nexport function run() { return pad('x'); }\n".into()),
            ("sibling/package.json", r#"{"name":"left-pad2","main":"index.ts"}"#.into()),
            ("sibling/index.ts", "export function pad(s: string) { return s; }\n".into()),
        ];
        files.extend(extra.iter().cloned());
        layout(&files)
    }

    fn callees_of_run(project: &str) -> Vec<String> {
        let cg = CodeGraph::init_and_index(project, None).unwrap();
        let run = cg.get_nodes_by_name("run").unwrap().into_iter().find(|n| n.name == "run").unwrap();
        let mut out: Vec<String> = cg
            .get_outgoing_edges(&run.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .map(|e| cg.get_node(&e.target).unwrap().unwrap())
            .map(|n| format!("{} @ {}", n.name, n.file_path))
            .collect();
        out.sort();
        cg.close();
        out
    }

    fn member_names(project: &str) -> Vec<String> {
        let mut names: Vec<String> = load_workspace_packages(project).map(|w| w.by_name.keys().cloned().collect()).unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn does_not_bind_an_import_of_a_package_outside_the_project_to_a_project_namesake() {
        let (_root, project) = issue_layout(serde_json::json!({ "workspaces": ["../sibling"] }), &[]);
        assert_eq!(member_names(&project), Vec::<String>::new());
        assert_eq!(callees_of_run(&project), Vec::<String>::new());
    }

    #[test]
    fn names_no_member_through_a_parent_glob_a_climbing_path_or_yarns_object_form() {
        let mut failures = Vec::new();
        for app in [
            serde_json::json!({ "workspaces": ["../*"] }),
            serde_json::json!({ "workspaces": ["packages/../../sibling"] }),
            serde_json::json!({ "workspaces": { "packages": ["../sibling"] } }),
        ] {
            let (_root, project) = issue_layout(app.clone(), &[]);
            let (members, callees) = (member_names(&project), callees_of_run(&project));
            if !members.is_empty() || !callees.is_empty() {
                failures.push(format!("{app}: members {members:?}, callees {callees:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn names_no_member_through_pnpm_workspace_yaml_or_an_absolute_path() {
        let (_root, project) =
            issue_layout(serde_json::json!({}), &[("app/pnpm-workspace.yaml", "packages:\n  - '../sibling'\n".into())]);
        assert_eq!(member_names(&project), Vec::<String>::new());
        // `path.resolve(project, '..', 'sibling')`: lexical, as upstream builds it.
        let sibling = Path::new(&project).parent().unwrap().join("sibling").to_str().unwrap().replace('\\', "/");
        let (_absolute_root, absolute) = issue_layout(serde_json::json!({ "workspaces": [sibling] }), &[]);
        assert_eq!(member_names(&absolute), Vec::<String>::new());
    }

    #[test]
    fn keeps_members_inside_the_project_written_with_or_without_dot_slash() {
        let (_root, project) = layout(&[
            ("app/package.json", r#"{"name":"app","workspaces":["./packages/*","../sibling"]}"#.into()),
            ("app/packages/left-pad2/package.json", r#"{"name":"left-pad2","main":"index.ts"}"#.into()),
            ("app/packages/left-pad2/index.ts", "export function pad(s: string) { return s; }\n".into()),
            ("app/src/util.ts", "export function pad(s: string) { return s; }\n".into()),
            ("app/src/main.ts", "import { pad } from 'left-pad2';\nexport function run() { return pad('x'); }\n".into()),
            ("sibling/package.json", r#"{"name":"outside-pkg"}"#.into()),
        ]);
        assert_eq!(member_names(&project), strs(&["left-pad2"]));
        assert_eq!(callees_of_run(&project), strs(&["pad @ packages/left-pad2/index.ts"]));
    }
}

/// Upstream 6e03cda6 (`js-unimported-global-calls.test.ts`, #3238).
mod unimported_global_calls {
    use super::*;

    /// `caller -kind-> file:name` for every call and instantiation out of `file`, sorted.
    fn links_from(p: &Project, file: &str) -> Vec<String> {
        let mut out = Vec::new();
        for n in p.cg.get_nodes_by_file(file).unwrap() {
            for e in p.out(&n.id, &[EdgeKind::Calls, EdgeKind::Instantiates]) {
                let t = p.node_of(&e.target);
                out.push(format!("{} -{}-> {}:{}", n.name, e.kind.as_str(), t.file_path, t.name));
            }
        }
        out.sort();
        out
    }

    const DECOYS: &str = concat!(
        "export function parseInt(s: string) { return s.length; }\nexport class Response { constructor(_body: string) {} }\n",
        "export function structuredClone(x: unknown) { return x; }\nexport class URL { constructor(_u: string) {} }\n",
    );

    #[test]
    fn links_no_other_modules_export_of_that_name() {
        let p = index(&[
            ("lib/other.ts", DECOYS),
            (
                "use.ts",
                concat!(
                    "export function parse(s: string) { return parseInt(s, 10); }\n",
                    "export function reply() { return new Response('ok'); }\n",
                    "export function stamp() { return Date.now(); }\n",
                    "export function copy(x: object) { return structuredClone(x); }\n",
                    "export function link() { return new URL('x'); }\n",
                ),
            ),
            ("use.js", "export function parse(s) { return parseInt(s, 10); }\n"),
        ]);
        assert_eq!(links_from(&p, "use.ts"), Vec::<String>::new());
        assert_eq!(links_from(&p, "use.js"), Vec::<String>::new());
    }

    #[test]
    fn still_links_the_modules_own_an_imported_and_a_global_declaration_of_the_name() {
        let p = index(&[
            ("lib/other.ts", DECOYS),
            ("polyfills/atob.js", "function atob(s) { return s; }\n"),
            ("types/global.d.ts", "export {};\ndeclare global {\n  function queueMicrotask(cb: () => void): void;\n}\n"),
            ("polyfills/btoa.js", "export const installed = true;\nwindow.btoa = function btoa(s) { return s; };\n"),
            ("own.ts", "class Event { constructor(readonly type: string) {} }\nexport function fire() { return new Event('x'); }\n"),
            ("imported.ts", "import { parseInt } from './lib/other';\nexport function parse(s: string) { return parseInt(s); }\n"),
            (
                "globals.ts",
                concat!(
                    "export function decode(s: string) { return atob(s); }\n",
                    "export function later(cb: () => void) { return queueMicrotask(cb); }\n",
                    "export function load() { return btoa('x'); }\n",
                ),
            ),
            ("scripts/page.js", "function boot() { return atob(\"x\"); }\n"),
            ("lazy.ts", "export function later() { return import('./lib/other').then(({ URL }) => new URL('x')); }\n"),
        ]);
        assert_eq!(links_from(&p, "own.ts"), strs(&["fire -instantiates-> own.ts:Event"]));
        assert_eq!(links_from(&p, "imported.ts"), strs(&["parse -calls-> lib/other.ts:parseInt"]));
        assert_eq!(
            links_from(&p, "globals.ts"),
            strs(&[
                "decode -calls-> polyfills/atob.js:atob",
                "later -calls-> types/global.d.ts:queueMicrotask",
                "load -calls-> polyfills/btoa.js:btoa",
            ])
        );
        assert_eq!(links_from(&p, "scripts/page.js"), strs(&["boot -calls-> polyfills/atob.js:atob"]));
        assert_eq!(links_from(&p, "lazy.ts"), strs(&["later -instantiates-> lib/other.ts:URL"]));
    }

    #[test]
    fn keeps_an_apps_auto_imported_exports_linked_by_name() {
        let p = index(&[
            ("package.json", r#"{"name":"app","dependencies":{"nuxt":"^3.0.0"}}"#),
            ("composables/useRequest.ts", "export class Request { constructor(readonly url: string) {} }\n"),
            ("utils/format.ts", "export function make() { return new Request('x'); }\n"),
        ]);
        assert_eq!(links_from(&p, "utils/format.ts"), strs(&["make -instantiates-> composables/useRequest.ts:Request"]));
    }
}

/// Upstream b66de29e (`js-default-export-object-members.test.ts` and its two cases of
/// `vuex-dispatch-synthesizer.test.ts`, #3393).
mod default_export_object_members {
    use super::*;

    /// The one node with this qualified name in `file`.
    fn node(p: &Project, qualified: &str, file: &str) -> Node {
        let found: Vec<Node> = p.by_qualified(qualified).into_iter().filter(|n| n.file_path == file).collect();
        assert_eq!(found.len(), 1, "{qualified}@{file}: {found:?}");
        found.into_iter().next().unwrap()
    }

    fn callees(p: &Project, qualified: &str, file: &str) -> Vec<String> {
        p.calls(&node(p, qualified, file).id, false)
    }

    fn callers(p: &Project, qualified: &str, file: &str) -> Vec<String> {
        p.calls(&node(p, qualified, file).id, true)
    }

    #[test]
    fn gives_the_issues_default_exported_object_its_members_in_js_ts_and_tsx() {
        let p = index(&[
            ("src/helper.js", "export function helper() { return 1; }\n"),
            ("src/a_named.js", "export const named = { namedM() { return 1; }, namedAsync: async () => 1 };\n"),
            (
                "src/b_default.js",
                concat!(
                    "import { helper } from \"./helper\";\n",
                    "export default {\n",
                    "  defaultM() { return helper(); },\n",
                    "  async defaultAsync() { return 2; },\n",
                    "  arrowM: () => helper(),\n",
                    "  fnM: function () { return 3; },\n",
                    "  value: 42,\n",
                    "};\n",
                ),
            ),
            (
                "src/c_default.ts",
                "import { helper } from \"./helper\";\nexport default {\n  tsM(): number { return helper(); },\n  tsArrow: (): number => 2,\n};\n",
            ),
            (
                "src/d_default.tsx",
                "import { helper } from \"./helper\";\nexport default {\n  tsxM() { return helper(); },\n  render: () => <div>{helper()}</div>,\n};\n",
            ),
            (
                "src/use.ts",
                "import ts from \"./c_default\";\nimport tsx from \"./d_default\";\nexport function useTs() { return ts.tsM() + tsx.tsxM(); }\n",
            ),
        ]);
        for (qn, file) in [
            ("default::defaultM", "src/b_default.js"),
            ("default::defaultAsync", "src/b_default.js"),
            ("default::arrowM", "src/b_default.js"),
            ("default::fnM", "src/b_default.js"),
            ("default::tsM", "src/c_default.ts"),
            ("default::tsArrow", "src/c_default.ts"),
            ("default::tsxM", "src/d_default.tsx"),
            ("default::render", "src/d_default.tsx"),
            ("named::namedM", "src/a_named.js"),
            ("named::namedAsync", "src/a_named.js"),
        ] {
            let member = node(&p, qn, file);
            assert_eq!(member.kind, NodeKind::Function, "{qn}");
            // A member of the module's default export is exported with it.
            assert_eq!(member.is_exported, Some(true), "{qn}");
        }
        assert_eq!(node(&p, "default::defaultAsync", "src/b_default.js").is_async, Some(true));
        // `query defaultM` finds it.
        let by_name: Vec<String> = p.cg.get_nodes_by_name("defaultM").unwrap().into_iter().map(|n| n.qualified_name).collect();
        assert_eq!(by_name, strs(&["default::defaultM"]));

        // The owner is the statement, a constant named for the export, and holds the functions;
        // a value member is no node of its own.
        let owner = node(&p, "default", "src/b_default.js");
        assert_eq!(owner.kind, NodeKind::Constant);
        assert_eq!(owner.is_exported, Some(true));
        assert_eq!(owner.start_line, 2);
        let mut contained: Vec<String> = p.out(&owner.id, &[EdgeKind::Contains]).iter().map(|e| p.node_of(&e.target).name).collect();
        contained.sort();
        assert_eq!(contained, strs(&["arrowM", "defaultAsync", "defaultM", "fnM"]));
        assert!(p.cg.get_nodes_by_name("value").unwrap().is_empty());

        // The calls in a member are the member's, not the file's.
        assert_eq!(callees(&p, "default::defaultM", "src/b_default.js"), strs(&["helper@src/helper.js"]));
        assert_eq!(callees(&p, "default::arrowM", "src/b_default.js"), strs(&["helper@src/helper.js"]));
        assert_eq!(callees(&p, "default::render", "src/d_default.tsx"), strs(&["helper@src/helper.js"]));
        for file in ["src/b_default.js", "src/c_default.ts", "src/d_default.tsx"] {
            let file_node = p.cg.get_nodes_by_file(file).unwrap().into_iter().find(|n| n.kind == NodeKind::File).unwrap();
            assert!(p.out(&file_node.id, &[EdgeKind::Calls]).is_empty(), "{file}");
        }
        // A TS module's default import reaches the members too.
        assert_eq!(callees(&p, "useTs", "src/use.ts"), strs(&["default::tsM@src/c_default.ts", "default::tsxM@src/d_default.tsx"]));
    }

    #[test]
    fn reaches_the_members_through_the_default_import_and_this_m_between_them() {
        let p = index(&[
            (
                "store/actions.js",
                concat!(
                    "import api from \"../api\";\n",
                    "export default {\n",
                    "  async fetchUser({ commit }, id) {\n",
                    "    const user = await api.getUser(id);\n",
                    "    commit(\"SET_USER\", user);\n",
                    "    return user;\n",
                    "  },\n",
                    "  refresh(ctx) { return this.fetchUser(ctx, 0); },\n",
                    "  bare(ctx) { return fetchUser(ctx, 1); },\n",
                    "};\n",
                ),
            ),
            ("api/index.js", "export function helper() { return 0; }\nexport default {\n  getUser(id) { return fetch(\"/u/\" + id); },\n};\n"),
            (
                "app.js",
                "import actions from \"./store/actions\";\nexport function load() { return actions.fetchUser({}, 1); }\nexport function again() { return actions.refresh({}); }\n",
            ),
        ]);
        assert_eq!(callees(&p, "load", "app.js"), strs(&["default::fetchUser@store/actions.js"]));
        assert_eq!(callees(&p, "again", "app.js"), strs(&["default::refresh@store/actions.js"]));
        // `api.getUser()` through the default import of a module that also exports a function of its own.
        assert_eq!(callees(&p, "default::fetchUser", "store/actions.js"), strs(&["default::getUser@api/index.js"]));
        // A sibling's `this.fetchUser()` is the object's own; a bare call is not.
        assert_eq!(callees(&p, "default::refresh", "store/actions.js"), strs(&["default::fetchUser@store/actions.js"]));
        assert_eq!(callees(&p, "default::bare", "store/actions.js"), Vec::<String>::new());
        assert_eq!(
            callers(&p, "default::fetchUser", "store/actions.js"),
            strs(&["default::refresh@store/actions.js", "load@app.js"])
        );
    }

    #[test]
    fn keeps_a_call_through_the_default_import_in_step_with_edits_of_the_module() {
        let mut p = index(&[
            ("store/actions.js", "export default {\n  other() { return 1; },\n};\n"),
            ("app.js", "import actions from \"./store/actions\";\nexport function load() { return actions.fetchUser(); }\n"),
        ]);
        // A member the object lacks is a use of the object, as with a named literal.
        assert_eq!(callees(&p, "load", "app.js"), strs(&["default@store/actions.js"]));
        write(p.root.path(), &[("store/actions.js", "// moved\nexport default {\n  other() { return 1; },\n  fetchUser() { return 2; },\n};\n")]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert_eq!(callees(&p, "load", "app.js"), strs(&["default::fetchUser@store/actions.js"]));
        write(p.root.path(), &[("store/actions.js", "export default {\n  renamed() { return 3; },\n};\n")]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert!(p.by_qualified("default::fetchUser").is_empty());
        assert_eq!(callees(&p, "load", "app.js"), strs(&["default@store/actions.js"]));
    }

    #[test]
    fn reads_a_vuex_store_module_split_into_files_and_keeps_a_whole_module_as_it_was() {
        let p = index(&[
            ("store/user/actions.js", "export default {\n  login({ commit }, token) { commit(\"SET_TOKEN\", token); },\n};\n"),
            ("store/user/mutations.js", "export default {\n  SET_TOKEN(state, token) { state.token = token; },\n};\n"),
            (
                "store/user/index.js",
                concat!(
                    "import actions from \"./actions\";\n",
                    "import mutations from \"./mutations\";\n",
                    "export default {\n",
                    "  namespaced: true,\n",
                    "  state: () => ({ token: \"\" }),\n",
                    "  actions,\n",
                    "  mutations,\n",
                    "};\n",
                ),
            ),
            ("store/cart/actions.js", "// cart actions, see getters\nexport default {\n  checkout({ commit }) { commit(\"CLEAR\"); },\n};\n"),
            (
                "store/app.js",
                concat!(
                    "export default {\n",
                    "  namespaced: true,\n",
                    "  state: () => ({ open: false }),\n",
                    "  mutations: { TOGGLE(state) { state.open = !state.open; } },\n",
                    "  actions: { toggle({ commit }) { commit(\"TOGGLE\"); } },\n",
                    "};\n",
                ),
            ),
        ]);
        assert_eq!(node(&p, "default::login", "store/user/actions.js").kind, NodeKind::Function);
        assert_eq!(node(&p, "default::SET_TOKEN", "store/user/mutations.js").kind, NodeKind::Function);
        assert_eq!(node(&p, "default::state", "store/user/index.js").kind, NodeKind::Function);
        assert_eq!(node(&p, "default::checkout", "store/cart/actions.js").kind, NodeKind::Function);
        // The whole module keeps its collections' functions, and no owner.
        assert_eq!(node(&p, "TOGGLE", "store/app.js").kind, NodeKind::Function);
        assert_eq!(node(&p, "toggle", "store/app.js").kind, NodeKind::Function);
        assert!(p.by_qualified("default").into_iter().all(|n| n.file_path != "store/app.js"));
    }

    #[test]
    fn leaves_a_vue_components_options_to_the_vue_extractor() {
        let p = index(&[
            ("src/helper.js", "export function helper() { return 1; }\n"),
            (
                "src/Panel.vue",
                concat!(
                    "<template><button @click=\"save\">Save</button></template>\n",
                    "<script>\n",
                    "import { helper } from \"./helper\";\n",
                    "export default {\n",
                    "  name: \"Panel\",\n",
                    "  data() { return { n: helper() }; },\n",
                    "  mounted() { this.save(); },\n",
                    "  methods: {\n",
                    "    save() { return helper(); },\n",
                    "  },\n",
                    "};\n",
                    "</script>\n",
                ),
            ),
        ]);
        for qn in ["Panel::data", "Panel::mounted", "Panel::save"] {
            assert_eq!(node(&p, qn, "src/Panel.vue").kind, NodeKind::Method, "{qn}");
        }
        assert!(p.by_qualified("default").is_empty());
        assert!(p.cg.get_nodes_by_file("src/Panel.vue").unwrap().iter().all(|n| !n.qualified_name.starts_with("default::")));
        assert_eq!(callees(&p, "Panel::mounted", "src/Panel.vue"), strs(&["Panel::save@src/Panel.vue"]));
    }

    #[test]
    fn leaves_an_object_without_a_function_member_a_wrapped_one_and_a_minified_bundle_as_they_were() {
        let p = index(&[
            ("config.js", "export default { name: \"app\", port: 8080, plugins: [] };\n"),
            ("computed.js", "const KEY = \"go\";\nexport default { [KEY]() { return 1; } };\n"),
            ("as-const.ts", "export default { asConst() { return 1; } } as const;\n"),
            ("satisfies.ts", "type R = { check(): number };\nexport default { satisfiesM() { return 1; } } satisfies R;\n"),
            ("vendor/lib.min.js", "export default{a:function(){return 1},b:function(){return 2}};\n"),
        ]);
        assert!(p.by_qualified("default").is_empty());
        for name in ["asConst", "satisfiesM", "a", "b"] {
            assert!(p.cg.get_nodes_by_name(name).unwrap().is_empty(), "{name}");
        }
    }

    /// The `vuex-dispatch` edges, as `source -> target` (with ` @file` when `with_file`), sorted.
    fn vuex_edges(p: &Project, with_file: bool) -> Vec<String> {
        let mut out = Vec::new();
        for n in p.cg.store().get_all_nodes().unwrap() {
            for e in p.cg.get_outgoing_edges(&n.id).unwrap() {
                let by = e.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str());
                if by != Some("vuex-dispatch") {
                    continue;
                }
                let t = p.node_of(&e.target);
                out.push(if with_file {
                    format!("{} -> {} @{}", n.qualified_name, t.qualified_name, t.file_path)
                } else {
                    format!("{} -> {}", n.qualified_name, t.qualified_name)
                });
            }
        }
        out.sort();
        out
    }

    #[test]
    fn bridges_a_store_split_into_files_whose_collections_only_the_store_file_names() {
        let p = index(&[
            (
                "store/index.js",
                concat!(
                    "import Vuex from 'vuex';\n",
                    "import actions from './actions';\n",
                    "import mutations from './mutations';\n",
                    "import getters from './getters';\n",
                    "import api from '../api';\n",
                    "export function createStore() {\n",
                    "  return new Vuex.Store({ state: { lists: {} }, actions, mutations, getters, plugins: [api.plugin] });\n",
                    "}\n",
                ),
            ),
            (
                "store/actions.js",
                concat!(
                    "export default {\n",
                    "  FETCH_LIST({ commit, dispatch }, type) {\n",
                    "    commit('SET_LIST', { type });\n",
                    "    return dispatch('ENSURE_ITEMS');\n",
                    "  },\n",
                    "  ENSURE_ITEMS() { return 1; },\n",
                    "  patchList({ commit }, patch) { commit('patchList', patch); },\n",
                    "};\n",
                ),
            ),
            (
                "store/mutations.js",
                "export default {\n  SET_LIST(state, { type }) { state.lists[type] = []; },\n  patchList(state, patch) { Object.assign(state.lists, patch); },\n};\n",
            ),
            ("store/getters.js", "export default {\n  ENSURE_ITEMS: (state) => state.lists,\n};\n"),
            ("api/index.js", "export default {\n  FETCH_LIST(type) { return fetch('/' + type); },\n  plugin() {},\n};\n"),
            (
                "views/List.vue",
                concat!(
                    "<template><div /></template>\n",
                    "<script>\n",
                    "export default {\n",
                    "  methods: {\n",
                    "    load() { return this.$store.dispatch('FETCH_LIST', 'top'); },\n",
                    "  },\n",
                    "};\n",
                    "</script>\n",
                ),
            ),
        ]);
        // `dispatch` runs an action and `commit` a mutation, whichever file is nearer.
        assert_eq!(
            vuex_edges(&p, true),
            strs(&[
                "List::load -> default::FETCH_LIST @store/actions.js",
                "default::FETCH_LIST -> default::ENSURE_ITEMS @store/actions.js",
                "default::FETCH_LIST -> default::SET_LIST @store/mutations.js",
                "default::patchList -> default::patchList @store/mutations.js",
            ])
        );
    }

    #[test]
    fn commits_a_mutation_and_dispatches_an_action_not_a_namesake_in_another_collection() {
        let p = index(&[
            (
                "store/user.js",
                concat!(
                    "const getters = { load: (state) => state.user };\n",
                    "const actions = {\n",
                    "  load({ commit }) { commit('load', 1); },\n",
                    "};\n",
                    "const mutations = {\n",
                    "  load(state, user) { state.user = user; },\n",
                    "};\n",
                    "export default { namespaced: true, state: { user: null }, getters, actions, mutations };\n",
                ),
            ),
            ("app.js", "import store from './store/user';\nexport function start() { return store.dispatch('user/load'); }\n"),
        ]);
        assert_eq!(vuex_edges(&p, false), strs(&["actions::load -> mutations::load", "start -> actions::load"]));
    }
}

/// Upstream e7dd9d01 (`express-router-names.test.ts`, #3473).
mod express_router_names {
    use super::*;
    use codegraph_resolve::frameworks::express::ExpressResolver;
    use codegraph_resolve::types::FrameworkResolver;
    use std::collections::HashMap;
    use std::time::Instant;

    /// The routes a file's text registers, by name, in the file's order.
    fn routes_in(source: &str, file: &str) -> Vec<String> {
        ExpressResolver.extract(file, source).map(|r| r.nodes.into_iter().map(|n| n.name).collect()).unwrap_or_default()
    }

    fn routes(source: &str) -> Vec<String> {
        routes_in(source, "routes.ts")
    }

    /// What each route refers to or calls: "GET /x references:listUsers".
    fn handlers(source: &str) -> Vec<String> {
        let Some(r) = ExpressResolver.extract("routes.ts", source) else { return Vec::new() };
        let name_of: HashMap<String, String> = r.nodes.iter().map(|n| (n.id.clone(), n.name.clone())).collect();
        r.references
            .iter()
            .map(|x| format!("{} {}:{}", name_of.get(&x.from_node_id).cloned().unwrap_or_default(), x.reference_kind.as_str(), x.reference_name))
            .collect()
    }

    #[test]
    fn reads_the_issues_two_files() {
        assert_eq!(
            routes("import { Router } from \"express\";\nconst routes = Router();\nroutes.get(\"/\", OrderController.index);\nroutes.post(\"/\", OrderController.store);\nexport default routes;\n"),
            strs(&["GET /", "POST /"])
        );
        assert_eq!(
            routes("import express from \"express\";\nconst itemRoutes = express.Router();\nitemRoutes.get(\"/\", ItemController.index);\nitemRoutes.post(\"/\", ItemController.store);\nexport default itemRoutes;\n"),
            strs(&["GET /", "POST /"])
        );
    }

    #[test]
    fn reads_an_app_made_by_express() {
        assert_eq!(
            routes_in("const express = require('express');\nconst api = express();\napi.get('/health', health);\napi.use('/v1', v1);\n", "server.js"),
            strs(&["GET /health", "USE /v1"])
        );
    }

    #[test]
    fn reads_a_declaration_with_a_type_with_options_exported_or_made_with_new() {
        assert_eq!(
            routes(concat!(
                "import express, { Router } from 'express';\n",
                "const typed: Router = Router();\n",
                "const qualified: express.Router = express.Router();\n",
                "const child = Router({ mergeParams: true });\n",
                "export const usersRouter = Router();\n",
                "const made = new Router();\n",
                "const madeQualified = new express.Router({ strict: true });\n",
                "typed.get('/a', a);\n",
                "qualified.get('/b', b);\n",
                "child.get('/:id', c);\n",
                "usersRouter.get('/d', d);\n",
                "made.get('/e', e);\n",
                "madeQualified.get('/f', f);\n",
            )),
            strs(&["GET /a", "GET /b", "GET /:id", "GET /d", "GET /e", "GET /f"])
        );
    }

    #[test]
    fn reads_var_let_several_declared_at_once_and_a_name_assigned_later() {
        assert_eq!(
            routes_in(
                concat!(
                    "var express = require('express');\n",
                    "var admin = express.Router(), reports = express.Router();\n",
                    "let late;\n",
                    "late = express.Router();\n",
                    "admin.get('/a', a);\n",
                    "reports.get('/r', r);\n",
                    "late.get('/l', l);\n",
                ),
                "routes.js"
            ),
            strs(&["GET /a", "GET /r", "GET /l"])
        );
    }

    #[test]
    fn follows_the_names_express_and_router_are_imported_under() {
        assert_eq!(routes("import { Router as R } from 'express';\nconst users = R();\nusers.get('/u', listUsers);\n"), strs(&["GET /u"]));
        assert_eq!(
            routes("import ex from 'express';\nconst admin = ex();\nconst v1 = ex.Router();\nadmin.get('/a', a);\nv1.get('/v', v);\n"),
            strs(&["GET /a", "GET /v"])
        );
        assert_eq!(routes("import * as e from 'express';\nconst site = e();\nsite.get('/s', s);\n"), strs(&["GET /s"]));
        assert_eq!(
            routes_in("const { Router } = require('express');\nconst things = Router();\nthings.get('/t', t);\n", "things.js"),
            strs(&["GET /t"])
        );
        assert_eq!(
            routes_in("const { json, Router: MakeRouter } = require('express');\nconst more = MakeRouter();\nmore.get('/m', m);\n", "more.js"),
            strs(&["GET /m"])
        );
        assert_eq!(
            routes_in("const MakeRouter = require('express').Router;\nconst other = MakeRouter();\nother.get('/o', o);\n", "other.js"),
            strs(&["GET /o"])
        );
    }

    #[test]
    fn reads_a_router_or_an_app_made_straight_from_require() {
        assert_eq!(
            routes_in("const pages = require('express').Router();\nconst web = require('express')();\npages.get('/p', p);\nweb.get('/w', w);\n", "web.js"),
            strs(&["GET /p", "GET /w"])
        );
    }

    #[test]
    fn reads_express_promise_router_whose_export_is_the_router() {
        assert_eq!(
            routes("import PromiseRouter from 'express-promise-router';\nconst accounts = PromiseRouter();\naccounts.get('/accounts', list);\n"),
            strs(&["GET /accounts"])
        );
        assert_eq!(
            routes_in("const makeRouter = require('express-promise-router');\nconst orders = makeRouter();\norders.post('/orders', create);\n", "orders.js"),
            strs(&["POST /orders"])
        );
    }

    #[test]
    fn reads_a_router_held_on_a_class() {
        assert_eq!(
            routes(concat!(
                "import { Router } from 'express';\n",
                "export class UserRoutes {\n",
                "  public readonly routes = Router();\n",
                "  private api: Router;\n",
                "  constructor() {\n",
                "    this.api = Router();\n",
                "    this.routes.get('/users', this.list);\n",
                "    this.api.post('/users', this.create);\n",
                "  }\n",
                "}\n",
            )),
            strs(&["GET /users", "POST /users"])
        );
        assert_eq!(
            routes_in(
                "const express = require('express');\nclass Server {\n  constructor() {\n    this.http = express();\n    this.http.get('/ping', ping);\n  }\n}\n",
                "server.js"
            ),
            strs(&["GET /ping"])
        );
    }

    #[test]
    fn reads_a_function_handed_the_app_or_the_router_by_the_type_of_its_parameter() {
        assert_eq!(
            routes("import type { Router } from 'express';\nexport function register(api: Router) {\n  api.get('/a', a);\n}\n"),
            strs(&["GET /a"])
        );
        assert_eq!(
            routes(concat!(
                "import express from 'express';\n",
                "export default (web: express.Application) => {\n",
                "  web.post('/b', b);\n",
                "};\n",
                "export const mount = (server: express.Express, sub: express.IRouter): void => {\n",
                "  server.get('/c', c);\n",
                "  sub.use('/d', d);\n",
                "};\n",
            )),
            strs(&["POST /b", "GET /c", "USE /d"])
        );
        assert_eq!(
            routes(concat!(
                "import { Application, Express, IRouter } from 'express';\n",
                "function a(one: Application, two?: Express, three: IRouter | undefined = undefined) {\n",
                "  one.get('/1', h);\n",
                "  two.get('/2', h);\n",
                "  three.get('/3', h);\n",
                "}\n",
            )),
            strs(&["GET /1", "GET /2", "GET /3"])
        );
    }

    #[test]
    fn reads_a_variable_or_a_field_declared_with_the_type_and_filled_in_elsewhere() {
        assert_eq!(
            routes("import { Router } from 'express';\nlet shared: Router;\nexport function setRoutes(made: Router) {\n  shared = made;\n  shared.get('/shared', h);\n}\n"),
            strs(&["GET /shared"])
        );
    }

    #[test]
    fn reads_the_type_from_jsdoc_in_a_javascript_file() {
        assert_eq!(
            routes_in(
                "/**\n * @param {import('express').Router} api\n * @param {object} deps\n */\nmodule.exports = (api, deps) => {\n  api.get('/j', deps.list);\n};\n",
                "routes.js"
            ),
            strs(&["GET /j"])
        );
        assert_eq!(
            routes_in(
                concat!(
                    "/** @param {express.Application} [server] the app */\n",
                    "function attach(server) {\n",
                    "  server.post('/k', k);\n",
                    "}\n",
                    "/** @type {import('express').Router} */\n",
                    "const held = make();\n",
                    "held.get('/held', h);\n",
                ),
                "attach.js"
            ),
            strs(&["POST /k", "GET /held"])
        );
    }

    #[test]
    fn reads_the_chained_route_form_on_such_a_receiver() {
        assert_eq!(
            routes("import { Router } from 'express';\nconst products = Router();\nproducts.route('/:id').get(getProduct).put(protect, updateProduct);\n"),
            strs(&["GET /:id", "PUT /:id"])
        );
    }

    #[test]
    fn reads_what_typescript_and_babel_compile_an_import_to() {
        assert_eq!(
            routes_in(
                "\"use strict\";\nconst express_1 = require(\"express\");\nconst storage = (0, express_1.Router)();\nstorage.get(\"/b/:bucket\", list);\n",
                "lib/storage.js"
            ),
            strs(&["GET /b/:bucket"])
        );
        assert_eq!(
            routes_in(
                concat!(
                    "\"use strict\";\n",
                    "const express_1 = __importDefault(require(\"express\"));\n",
                    "const hub = (0, express_1.default)();\n",
                    "const plain = express_1.default();\n",
                    "hub.get(\"/hub\", a);\n",
                    "plain.get(\"/plain\", b);\n",
                ),
                "lib/hub.js"
            ),
            strs(&["GET /hub", "GET /plain"])
        );
        assert_eq!(
            routes_in(
                concat!(
                    "var _express = _interopRequireDefault(require(\"express\"));\n",
                    "var site = (0, _express.default)();\n",
                    "var pages = _express.default.Router();\n",
                    "site.get('/site', a);\n",
                    "pages.get('/pages', b);\n",
                ),
                "lib/site.js"
            ),
            strs(&["GET /site", "GET /pages"])
        );
    }

    #[test]
    fn reads_every_name_of_a_chained_assignment() {
        assert_eq!(
            routes_in(
                "var express = require('express');\nvar admin = module.exports = express.Router();\nadmin.get('/admin', a);\nexports.api = express.Router();\nexports.api.get('/api', b);\n",
                "admin.js"
            ),
            strs(&["GET /admin", "GET /api"])
        );
    }

    #[test]
    fn binds_the_handler_as_it_does_for_router() {
        let source = concat!(
            "import { Router } from 'express';\n",
            "const orders = Router();\n",
            "orders.get('/', auth, OrderController.index);\n",
            "orders.post('/', async (req, res) => {\n",
            "  const saved = await saveOrder(req.body);\n",
            "  res.status(201).json(present(saved));\n",
            "});\n",
        );
        let h = handlers(source);
        for want in ["GET / references:index", "POST / calls:saveOrder", "POST / calls:present"] {
            assert!(h.iter().any(|x| x == want), "{want} in {h:?}");
        }
        assert!(!h.iter().any(|x| x.starts_with("GET / calls:")), "{h:?}");
    }

    #[test]
    fn a_map_a_cache_or_a_set_of_parameters_is_no_route() {
        assert_eq!(
            routes(concat!(
                "const cache = new Map();\n",
                "const params = new URLSearchParams(location.search);\n",
                "cache.get('/users', fallback);\n",
                "cache.delete('/users', now);\n",
                "params.get('/x', y);\n",
                "store.all('/k', v);\n",
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn an_http_client_is_no_route() {
        assert_eq!(
            routes(concat!(
                "import axios from 'axios';\n",
                "const client = axios.create({ baseURL });\n",
                "const api = makeClient();\n",
                "export const load = () => client.get('/users', { params });\n",
                "export const save = (body) => api.post('/users', body);\n",
                "export const swap = (body) => http.put('/users/1', body);\n",
                "export class Users {\n",
                "  constructor(private http: HttpClient, private router: Router) {}\n",
                "  remove() { return this.http.delete('/api/users/1', options); }\n",
                "}\n",
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_test_agent_is_no_route() {
        assert_eq!(
            routes_in(
                "const request = require('supertest');\nconst agent = request.agent(app);\nrequest(app).get('/x', done);\nagent.post('/login', done);\nnock.get('/y', reply);\n",
                "app.test.js"
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_name_that_only_resembles_one_is_no_route() {
        assert_eq!(
            routes(concat!(
                "import userRoutes from './userRoutes';\n",
                "const routes = loadRoutes();\n",
                "const apiRouter = buildRouter();\n",
                "userRoutes.get('/a', a);\n",
                "routes.get('/b', b);\n",
                "apiRouter.get('/c', c);\n",
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_type_or_a_factory_that_only_resembles_one_is_no_route() {
        assert_eq!(
            routes(concat!(
                "const a: RouterOptions = {};\n",
                "const b: ExpressRequest = req;\n",
                "const c: ApplicationConfig = cfg;\n",
                "const d = createRouter();\n",
                "const e = useRouter();\n",
                "const f = new VueRouter({ routes: [] });\n",
                "const g: Map<string, Router> = new Map();\n",
                "a.get('/a', x);\n",
                "b.get('/b', x);\n",
                "c.get('/c', x);\n",
                "d.get('/d', x);\n",
                "e.get('/e', x);\n",
                "f.get('/f', x);\n",
                "g.get('/g', x);\n",
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_router_only_compared_with_or_declared_in_a_comment_is_no_route() {
        assert_eq!(
            routes(concat!(
                "import { Router } from 'express';\n",
                "// const client = Router();\n",
                "/* let other: Router; */\n",
                "/** const documented = express(); */\n",
                "if (kind === Router()) run();\n",
                "const same = left == express();\n",
                "const less = count <= express();\n",
                "client.get('/a', x);\n",
                "other.get('/b', x);\n",
                "documented.get('/c', x);\n",
                "kind.get('/e', x);\n",
                "left.get('/f', x);\n",
                "same.get('/g', x);\n",
                "count.get('/h', x);\n",
                "less.get('/i', x);\n",
            )),
            Vec::<String>::new()
        );
    }

    #[test]
    fn the_result_of_a_call_on_a_new_router_is_no_route() {
        assert_eq!(
            routes("import express from 'express';\nconst res = await request(express()).get('/x');\nconst stack = express.Router().stack;\nres.get('/a', x);\nstack.get('/b', x);\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn leaves_a_file_that_builds_an_elysia_app_to_the_elysia_reader() {
        assert_eq!(
            routes("import { Elysia } from 'elysia';\nimport { Router } from 'express';\nconst legacy = Router();\nlegacy.get('/legacy', h);\n"),
            Vec::<String>::new()
        );
    }

    #[test]
    fn keeps_app_and_router_receivers_by_name_wherever_they_come_from() {
        assert_eq!(
            routes_in(
                concat!(
                    "module.exports = function (app, passport) {\n",
                    "  app.get('/login', show);\n",
                    "  this.router.post('/login', passport.authenticate('local'), done);\n",
                    "  server.app.get('/nested', nested);\n",
                    "  $app.get('/dollar', dollar);\n",
                    "};\n",
                ),
                "routes.js"
            ),
            strs(&["GET /login", "POST /login", "GET /nested", "GET /dollar"])
        );
    }

    /// Upstream's allowance: well under a second is expected; a quadratic look costs minutes.
    const ALLOWED_MS: u128 = 20_000;

    fn timed(file: &str, text: &str) -> (Vec<String>, u128) {
        let started = Instant::now();
        let names = routes_in(text, file);
        (names, started.elapsed().as_millis())
    }

    #[test]
    fn a_large_file_with_every_router_on_one_line_is_read_in_the_time_its_size_asks_for() {
        let mut text = String::from("var express=require('express');function helper(x){return x}");
        let mut count = 0;
        while text.len() < 5 * 1024 * 1024 / 2 {
            text.push_str(&format!("var r{count}=express.Router();r{count}.get(\"/m{count}\",function(a,b){{b.json(helper({count}))}});"));
            count += 1;
        }
        let (names, ms) = timed("server.js", &text);
        assert!(ms < ALLOWED_MS, "{ms} ms");
        assert_eq!(names.len(), count);
        assert_eq!(names[5], "GET /m5");
        assert_eq!(names[count - 1], format!("GET /m{}", count - 1));
    }

    #[test]
    fn a_large_file_of_typed_routers_far_from_their_routes_is_read_in_the_time_its_size_asks_for() {
        let count = 20_000;
        let declared: String = (0..count).map(|i| format!("export const routes{i}: Router = Router({{ mergeParams: true }});\n")).collect();
        let used: String = (0..count).map(|i| format!("routes{i}.post('/p{i}', (req, res) => {{ res.json(save({i})); }});\n")).collect();
        // Requests on a client between them, which stay requests.
        let requests: String = (0..count).map(|i| format!("export const load{i} = () => client.get('/things/{i}', {{ params }});\n")).collect();
        let (names, ms) = timed("routes.ts", &format!("import {{ Router }} from 'express';\n{declared}{requests}{used}"));
        assert!(ms < ALLOWED_MS, "{ms} ms");
        assert_eq!(names.len(), count);
        assert_eq!(names[0], "POST /p0");
        assert_eq!(names[count - 1], format!("POST /p{}", count - 1));
    }

    const PROJECT: &[(&str, &str)] = &[
        ("package.json", "{ \"name\": \"repro\", \"dependencies\": { \"express\": \"^4.18.0\", \"axios\": \"^1.0.0\" } }\n"),
        (
            "src/app.ts",
            concat!(
                "import express from \"express\";\n",
                "import userRoutes from \"./routes/userRoutes\";\n",
                "import orderRoutes from \"./routes/orderRoutes\";\n",
                "import itemRoutes from \"./routes/itemRoutes\";\n",
                "import { mountReports } from \"./routes/reports\";\n",
                "\n",
                "const app = express();\n",
                "app.use(\"/users\", userRoutes);\n",
                "app.use(\"/orders\", orderRoutes);\n",
                "app.use(\"/items\", itemRoutes);\n",
                "mountReports(app);\n",
                "export default app;\n",
            ),
        ),
        (
            "src/controllers.ts",
            concat!(
                "export const UserController = { index() {}, store() {} };\n",
                "export const OrderController = { index() {}, store() {} };\n",
                "export const ItemController = { index() {}, store() {} };\n",
                "export function listRecentOrders(req: unknown, res: unknown) {}\n",
                "export function importItems(req: unknown, res: unknown) {}\n",
            ),
        ),
        (
            "src/routes/userRoutes.ts",
            "import { Router } from \"express\";\nimport { UserController } from \"../controllers\";\nconst router = Router();\nrouter.get(\"/\", UserController.index);\nrouter.post(\"/\", UserController.store);\nexport default router;\n",
        ),
        (
            "src/routes/orderRoutes.ts",
            concat!(
                "import { Router } from \"express\";\n",
                "import { OrderController, listRecentOrders } from \"../controllers\";\n",
                "const routes = Router();\n",
                "routes.get(\"/\", OrderController.index);\n",
                "routes.post(\"/\", OrderController.store);\n",
                "routes.get(\"/recent\", listRecentOrders);\n",
                "export default routes;\n",
            ),
        ),
        (
            "src/routes/itemRoutes.ts",
            concat!(
                "import express from \"express\";\n",
                "import { ItemController, importItems } from \"../controllers\";\n",
                "const itemRoutes = express.Router();\n",
                "itemRoutes.get(\"/\", ItemController.index);\n",
                "itemRoutes.post(\"/\", ItemController.store);\n",
                "itemRoutes.post(\"/import\", authorize, importItems);\n",
                "export default itemRoutes;\n",
            ),
        ),
        // A router named like an HTTP client, registered inside a function.
        (
            "src/routes/reports.ts",
            concat!(
                "import express, { Router } from \"express\";\n",
                "\n",
                "export function listInternalUsers(req: express.Request, res: express.Response) {\n",
                "  res.json([]);\n",
                "}\n",
                "\n",
                "export function mountReports(server: express.Express) {\n",
                "  const api = Router();\n",
                "  api.get(\"/users\", listInternalUsers);\n",
                "  server.use(\"/internal\", api);\n",
                "}\n",
            ),
        ),
        // A real client beside them.
        (
            "src/client.ts",
            "import axios from \"axios\";\nconst client = axios.create({ timeout: 1000 });\nexport async function loadOrders() {\n  return client.get(\"/orders\", { params: { page: 1 } });\n}\n",
        ),
    ];

    fn routes_of_file(p: &Project, file: &str) -> Vec<String> {
        let mut out: Vec<String> = p.cg.get_nodes_by_kind(NodeKind::Route).unwrap().into_iter().filter(|r| r.file_path == file).map(|r| r.name).collect();
        out.sort();
        out
    }

    fn refers_to(p: &Project, file: &str, name: &str) -> Vec<String> {
        let route = p
            .cg
            .get_nodes_by_kind(NodeKind::Route)
            .unwrap()
            .into_iter()
            .find(|r| r.file_path == file && r.name == name)
            .unwrap_or_else(|| panic!("{file} {name}"));
        let mut out: Vec<String> = p.out(&route.id, &[EdgeKind::References]).iter().map(|e| p.node_of(&e.target).qualified_name).collect();
        out.sort();
        out
    }

    /// The routes a function's HTTP requests reach.
    fn requests(p: &Project, function: &str) -> Vec<String> {
        let from = p.cg.get_nodes_by_kind(NodeKind::Function).unwrap().into_iter().find(|n| n.name == function).unwrap_or_else(|| panic!("{function}"));
        let mut out: Vec<String> = p
            .cg
            .get_outgoing_edges(&from.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str()) == Some("http-client"))
            .map(|e| p.node_of(&e.target).name)
            .collect();
        out.sort();
        out
    }

    #[test]
    fn indexed_finds_the_routes_of_every_router_in_the_issues_project_under_its_mount() {
        let p = index(PROJECT);
        assert_eq!(routes_of_file(&p, "src/routes/userRoutes.ts"), strs(&["GET /users", "POST /users"]));
        assert_eq!(routes_of_file(&p, "src/routes/orderRoutes.ts"), strs(&["GET /orders", "GET /orders/recent", "POST /orders"]));
        assert_eq!(routes_of_file(&p, "src/routes/itemRoutes.ts"), strs(&["GET /items", "POST /items", "POST /items/import"]));
    }

    #[test]
    fn indexed_links_each_route_to_its_handler() {
        let p = index(PROJECT);
        assert_eq!(refers_to(&p, "src/routes/orderRoutes.ts", "GET /orders/recent"), strs(&["listRecentOrders"]));
        assert_eq!(refers_to(&p, "src/routes/itemRoutes.ts", "POST /items/import"), strs(&["importItems"]));
    }

    #[test]
    fn indexed_reads_a_registration_on_a_router_named_like_a_client_as_a_route_not_a_request() {
        let p = index(PROJECT);
        assert_eq!(routes_of_file(&p, "src/routes/reports.ts"), strs(&["GET /users", "USE /internal"]));
        assert_eq!(refers_to(&p, "src/routes/reports.ts", "GET /users"), strs(&["listInternalUsers"]));
        assert_eq!(requests(&p, "mountReports"), Vec::<String>::new());
    }

    #[test]
    fn indexed_still_links_a_real_client_to_the_route_it_requests() {
        let p = index(PROJECT);
        assert_eq!(requests(&p, "loadOrders"), strs(&["GET /orders"]));
    }
}

/// Upstream 2ac6a591 (`tanstack-router.test.ts`: the code-based root cases and the end-to-end
/// app whose root takes its context's type).
mod tanstack_root {
    use super::*;
    use codegraph_resolve::frameworks::tanstack_router::parse_tanstack_routes;

    const SRC: &str = concat!(
        "import { createRootRoute, createRoute } from '@tanstack/react-router'\n",
        "const rootRoute = createRootRoute({ component: RootComponent })\n",
        "const indexRoute = createRoute({\n",
        "  getParentRoute: () => rootRoute,\n",
        "  path: '/',\n",
        "  component: IndexComponent,\n",
        "})\n",
        "const postsLayoutRoute = createRoute({\n",
        "  getParentRoute: () => rootRoute,\n",
        "  path: 'posts',\n",
        "  component: PostsLayoutComponent,\n",
        "})\n",
        "const postsIndexRoute = createRoute({\n",
        "  getParentRoute: () => postsLayoutRoute,\n",
        "  path: '/',\n",
        "  component: PostsIndexComponent,\n",
        "})\n",
        "const postRoute = createRoute({\n",
        "  getParentRoute: () => postsLayoutRoute,\n",
        "  path: '$postId',\n",
        "  component: PostComponent,\n",
        "})\n",
        "const pathlessRoute = createRoute({\n",
        "  getParentRoute: () => rootRoute,\n",
        "  id: 'pathless',\n",
        "  component: PathlessComponent,\n",
        "})\n",
        "const routeARoute = createRoute({\n",
        "  getParentRoute: () => pathlessRoute,\n",
        "  path: '/route-a',\n",
        "  component: RouteAComponent,\n",
        "})\n",
    );
    const ROOT: &str = "const rootRoute = createRootRoute({ component: RootComponent })\n";

    type Shape = Vec<(String, Option<String>, bool)>;

    fn shape(source: &str) -> Shape {
        parse_tanstack_routes(source).into_iter().map(|r| (r.path, r.component, r.index)).collect()
    }

    fn with_root(root: &str) -> String {
        assert!(SRC.contains(ROOT));
        SRC.replace(ROOT, root)
    }

    #[test]
    fn composes_the_same_routes_under_a_root_written_any_way() {
        let expected = shape(SRC);
        assert!(!expected.is_empty());
        let mut failures = Vec::new();
        for (what, root) in [
            ("with nothing", "const rootRoute = createRootRoute()\n"),
            ("with nothing, over two lines", "const rootRoute = createRootRoute(\n)\n"),
            ("exported, with a type", "export const rootRoute: AnyRoute = createRootRoute()\n"),
            ("with options in a variable", "const rootRoute = createRootRoute(rootOptions)\n"),
            ("with type arguments", "const rootRoute = createRootRoute<RouterContext>({ component: RootComponent })\n"),
            ("with its context's type", "const rootRoute = createRootRouteWithContext<RouterContext>()({ component: RootComponent })\n"),
            ("with its context's type and nothing else", "const rootRoute = createRootRouteWithContext<RouterContext>()()\n"),
            (
                "with a context written as an object type",
                "const rootRoute = createRootRouteWithContext<{ auth: Auth }>()({\n  component: RootComponent,\n})\n",
            ),
            (
                "with a context type that holds arrows, generics and a comparison-like default",
                concat!(
                    "const rootRoute = createRootRouteWithContext<{\n",
                    "  auth: Auth\n",
                    "  load: (id: string) => Promise<Map<string, Array<Post>>>\n",
                    "  mode: 'a>b' | 'c<d'\n",
                    "}>()({\n",
                    "  component: RootComponent,\n",
                    "})\n",
                ),
            ),
            (
                "with a context that is a function type",
                "const rootRoute = createRootRouteWithContext<() => RouterContext>()({ component: RootComponent })\n",
            ),
        ] {
            let got = shape(&with_root(root));
            if got != expected {
                failures.push(format!("{what}: {got:?}"));
            }
        }
        assert!(failures.is_empty(), "expected {expected:?}\n{failures:#?}");
    }

    #[test]
    fn a_root_is_never_an_address_of_its_own_however_it_is_written() {
        let mut failures = Vec::new();
        for root in [
            "export const Route = createRootRoute()\n",
            "export const Route = createRootRouteWithContext<RouterContext>()({ component: RootComponent })\n",
            "export const Route = createRootRouteWithContext<{ auth: Auth }>()()\n",
        ] {
            let source = format!("import {{ createRootRoute, createRootRouteWithContext }} from '@tanstack/react-router'\n{root}");
            let got = shape(&source);
            if !got.is_empty() {
                failures.push(format!("{root}: {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn still_composes_nothing_under_a_parent_the_file_does_not_declare() {
        // No root here at all: it is imported from another file.
        assert_eq!(shape(&with_root("import { rootRoute } from './root'\n")), Shape::new());
        // The factory kept, never called: `rootRoute` is not a route.
        assert_eq!(shape(&with_root("const rootRoute = createRootRouteWithContext<RouterContext>()\n")), Shape::new());
        // Type arguments that never close, and a call that is none.
        assert_eq!(shape(&with_root("const rootRoute = createRootRoute<RouterContext;\n")), Shape::new());
        assert_eq!(shape(&with_root("const rootRoute = createRootRoute\n")), Shape::new());
    }

    #[test]
    fn a_route_other_than_the_root_still_needs_its_options_written_out() {
        let via_variable = with_root(ROOT) + "const extraRoute = createRoute(extraOptions)\nconst otherRoute = createRoute()\n";
        assert_eq!(shape(&via_variable), shape(SRC));
    }

    const MAIN: &str = concat!(
        "import { Link, Outlet, createRootRouteWithContext, createRoute, createRouter, useNavigate } from '@tanstack/react-router'\n",
        "const rootRoute = createRootRouteWithContext<{\n",
        "  auth: Auth\n",
        "}>()({\n",
        "  component: RootComponent,\n",
        "})\n",
        "function RootComponent() {\n  return <Outlet />\n}\n",
        "const indexRoute = createRoute({\n",
        "  getParentRoute: () => rootRoute,\n",
        "  path: '/',\n",
        "  component: IndexComponent,\n",
        "})\n",
        "function IndexComponent() {\n",
        "  return <Link to=\"/dashboard/invoices/$invoiceId\" params={{ invoiceId: 3 }}>An invoice</Link>\n",
        "}\n",
        "const dashboardLayoutRoute = createRoute({\n",
        "  getParentRoute: () => rootRoute,\n",
        "  path: 'dashboard',\n",
        "  component: DashboardLayoutComponent,\n",
        "})\n",
        "function DashboardLayoutComponent() {\n  return <Outlet />\n}\n",
        "const dashboardIndexRoute = createRoute({\n",
        "  getParentRoute: () => dashboardLayoutRoute,\n",
        "  path: '/',\n",
        "  component: DashboardIndexComponent,\n",
        "})\n",
        "function DashboardIndexComponent() {\n  return <div>Dashboard</div>\n}\n",
        "const invoiceRoute = createRoute({\n",
        "  getParentRoute: () => dashboardLayoutRoute,\n",
        "  path: 'invoices/$invoiceId',\n",
        "  component: InvoiceComponent,\n",
        "})\n",
        "function InvoiceComponent() {\n",
        "  const navigate = useNavigate()\n",
        "  function done() {\n",
        "    navigate({ to: '/dashboard' })\n",
        "  }\n",
        "  return <button onClick={done} />\n",
        "}\n",
        "const routeTree = rootRoute.addChildren([indexRoute, dashboardLayoutRoute.addChildren([dashboardIndexRoute, invoiceRoute])])\n",
        "export const router = createRouter({ routeTree, context: { auth: undefined! } })\n",
    );

    fn app() -> Project {
        index(&[("package.json", r#"{"name":"app","dependencies":{"react":"19","@tanstack/react-router":"1"}}"#), ("src/main.tsx", MAIN)])
    }

    #[test]
    fn a_code_based_app_whose_root_is_written_with_its_context_has_its_routes_each_bound_to_its_component() {
        let p = app();
        let routes = p.cg.get_nodes_by_kind(NodeKind::Route).unwrap();
        let mut names: Vec<String> = routes.iter().map(|r| r.name.clone()).collect();
        names.sort();
        assert_eq!(names, strs(&["/", "/dashboard", "/dashboard/invoices/:invoiceId"]));
        let component_of = |name: &str| {
            let r = routes.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("no route {name}: {names:?}"));
            p.out(&r.id, &[EdgeKind::Calls]).first().map(|e| p.node_of(&e.target).name)
        };
        assert_eq!(component_of("/").as_deref(), Some("IndexComponent"));
        // The index under the layout is the page at `/dashboard`.
        assert_eq!(component_of("/dashboard").as_deref(), Some("DashboardIndexComponent"));
        assert_eq!(component_of("/dashboard/invoices/:invoiceId").as_deref(), Some("InvoiceComponent"));
    }

    #[test]
    fn a_code_based_app_whose_root_is_written_with_its_context_has_the_navigation_between_them() {
        let p = app();
        let nav_targets = |function: &str| {
            let from = p.cg.get_nodes_by_name(function).unwrap().into_iter().find(|n| n.kind == NodeKind::Function).unwrap();
            let mut out: Vec<String> = p.out(&from.id, &[EdgeKind::Navigates]).iter().map(|e| p.node_of(&e.target).name).collect();
            out.sort();
            out
        };
        assert_eq!(nav_targets("done"), strs(&["/dashboard"]));
        assert_eq!(nav_targets("IndexComponent"), strs(&["/dashboard/invoices/:invoiceId"]));
    }
}
