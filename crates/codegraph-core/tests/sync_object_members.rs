//! Upstream bbaf7185 (#3015): a call through an object literal another module exports
//! (`__testing.bar()` after `import { __testing } from './lib'`) binds to the member the literal
//! names, or to the object when it names none. An edit to the literal adds, drops or rebinds a
//! member without declaring a name, so a sync left the unchanged caller on its old target. Each
//! case compares the synced graph with a fresh index of the same files. Ported from
//! `__tests__/sync-object-members.test.ts`.
use codegraph_core::{CodeGraph, IndexOptions};
use std::fs;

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

/// The edges written through `ref_name`, as `source -> kind file::qualifiedName`.
fn targets_of(cg: &CodeGraph, ref_name: &str) -> Vec<String> {
    let nodes = cg.store().get_all_nodes().unwrap();
    let mut out: Vec<String> = nodes
        .iter()
        .flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap())
        .filter(|e| e.kind != codegraph_types::EdgeKind::Imports)
        .filter(|e| e.metadata.as_ref().and_then(|m| m.get("refName")).and_then(|v| v.as_str()) == Some(ref_name))
        .map(|e| {
            let source = nodes.iter().find(|n| n.id == e.source).unwrap();
            let target = nodes.iter().find(|n| n.id == e.target).unwrap();
            format!("{} -> {} {}::{}", source.name, target.kind.as_str(), target.file_path, target.qualified_name)
        })
        .collect();
    out.sort();
    out
}

/// The resolution edges `file` makes through a member of `name` (`name.member`), as
/// `(row id, refName, target file)`: a re-opened edge is deleted and inserted again under a new
/// id. Only an edge into a file the sync did not re-extract keeps its id otherwise: the edges into
/// an edited file are re-attached to its new nodes under new ids (#899).
fn member_edges_through(cg: &CodeGraph, file: &str, name: &str) -> Vec<(i64, String, String)> {
    let mut out: Vec<(i64, String, String)> = cg
        .store()
        .get_resolution_edges_through(file, &[name.to_string()])
        .unwrap()
        .into_iter()
        .filter_map(|e| {
            let ref_name = e.edge.metadata.as_ref()?.get("refName")?.as_str()?.to_string();
            ref_name.starts_with(&format!("{name}.")).then(|| (e.edge_id, ref_name, e.target_file_path.unwrap_or_default()))
        })
        .collect();
    out.sort();
    out
}

/// How many references the sync's object-member pass re-opens for an edit of `file`, run on the
/// graph as it stands and `file` as it is on disk.
fn object_member_reopens(cg: &CodeGraph, root: &std::path::Path, file: &str) -> usize {
    let read_lines = |path: &str| fs::read_to_string(root.join(path)).ok().map(|text| codegraph_resolve::ctx::split_lines(&text));
    codegraph_resolve::module_importers::reopen_references_through_object_members(
        cg.store(),
        &codegraph_resolve::module_importers::ImportReader::new(root.to_str().unwrap()),
        &[codegraph_resolve::module_importers::ChangedFile { path: file.to_string(), language: codegraph_types::Language::TypeScript }],
        &read_lines,
    )
    .unwrap()
}

fn write(root: &std::path::Path, files: &[(&str, &str)]) {
    for (path, source) in files {
        let path = root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, source).unwrap();
    }
}

/// Index `before`, write `after` over it and sync; also index the final tree afresh.
fn sync_edit(before: &[(&str, &str)], after: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), before);
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    write(dir.path(), after);
    cg.sync(&IndexOptions::default(), None).unwrap();
    (dir, cg)
}

fn assert_converges(cg: &mut CodeGraph) {
    let synced = snapshot(cg);
    cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert_eq!(synced, snapshot(cg), "the synced graph is the one a fresh index builds");
}

fn lib(members: &str) -> String {
    format!("function foo() {{ return 1; }}\nfunction bar() {{ return 2; }}\nexport function baz() {{ return 3; }}\nexport const __testing = {{ {members} }};\n")
}

const CALLER: (&str, &str) = ("src/lib.test.ts", "import { __testing } from './lib';\nexport function t() { return __testing.bar(); }\n");

#[test]
fn an_edit_that_adds_the_member() {
    let (_dir, mut cg) = sync_edit(&[CALLER, ("src/lib.ts", &lib("foo"))], &[("src/lib.ts", &lib("foo, bar"))]);
    assert_eq!(targets_of(&cg, "__testing.bar"), ["t -> function src/lib.ts::bar"]);
    assert_eq!(cg.store().get_unresolved_references().unwrap().iter().filter(|r| r.reference_name.starts_with("__testing.")).count(), 0);
    assert_converges(&mut cg);
}

#[test]
fn an_edit_that_removes_the_member() {
    let (_dir, mut cg) = sync_edit(&[CALLER, ("src/lib.ts", &lib("foo, bar"))], &[("src/lib.ts", &lib("foo"))]);
    assert_eq!(targets_of(&cg, "__testing.bar"), ["t -> constant src/lib.ts::__testing"]);
    assert_converges(&mut cg);
}

#[test]
fn an_edit_that_points_the_member_at_another_binding() {
    let (_dir, mut cg) = sync_edit(&[CALLER, ("src/lib.ts", &lib("foo, bar"))], &[("src/lib.ts", &lib("foo, bar: baz"))]);
    assert_eq!(targets_of(&cg, "__testing.bar"), ["t -> function src/lib.ts::baz"]);
    assert_converges(&mut cg);
}

#[test]
fn an_edit_that_writes_the_member_inline() {
    let (_dir, mut cg) = sync_edit(&[CALLER, ("src/lib.ts", &lib("foo, bar"))], &[("src/lib.ts", &lib("foo, bar() { return 4; }"))]);
    assert_eq!(targets_of(&cg, "__testing.bar"), ["t -> function src/lib.ts::__testing::bar"]);
    assert_converges(&mut cg);
}

#[test]
fn a_facade_whose_members_come_from_another_module_under_an_alias_and_a_barrel() {
    let before = [
        ("src/impl.ts", "export function foo() { return 1; }\nexport function bar() { return 2; }\n"),
        ("src/api.ts", "import { foo, bar } from './impl';\nexport const api = { foo, bar };\n"),
        ("src/index.ts", "export { api } from './api';\n"),
        ("src/use.ts", "import { api as A } from './api';\nexport function use() { return A.bar(); }\n"),
        ("src/viaBarrel.ts", "import { api } from './index';\nexport function viaBarrel() { return api.bar(); }\n"),
    ];
    let (_dir, mut cg) = sync_edit(&before, &[("src/api.ts", "import { foo, bar } from './impl';\nexport const api = { foo };\n")]);
    assert_eq!(targets_of(&cg, "A.bar"), ["use -> constant src/api.ts::api"]);
    assert_eq!(targets_of(&cg, "api.bar"), ["viaBarrel -> constant src/api.ts::api"]);
    assert_converges(&mut cg);
}

#[test]
fn a_member_naming_an_import_under_another_name_is_left_alone_by_an_edit_that_keeps_it() {
    let api = |extra: &str| format!("import {{ getUser as fetchUser }} from './users';\nexport const api = {{ fetchUser }};\n{extra}");
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("src/users.ts", "export function getUser() { return 1; }\n"),
            ("src/api.ts", &api("")),
            ("src/page.ts", "import { api } from './api';\nexport function page() { return api.fetchUser(); }\n"),
        ],
    );
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    // Its target is in users.ts, which the edit leaves alone, so a re-open is the only thing that
    // gives it a new id.
    let before = member_edges_through(&cg, "src/page.ts", "api");
    assert_eq!(before.iter().map(|(_, r, f)| format!("{r} {f}")).collect::<Vec<_>>(), ["api.fetchUser src/users.ts"]);
    write(dir.path(), &[("src/api.ts", &api("export const later = 2;\n"))]);
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(member_edges_through(&cg, "src/page.ts", "api"), before, "no edge through api was re-opened");
    assert_eq!(targets_of(&cg, "api.fetchUser"), ["page -> function src/users.ts::getUser"]);
    assert_converges(&mut cg);
}

/// The edges into lib.ts are re-attached under new ids on any edit of it (#899), so row ids cannot
/// tell here whether the pass re-opened one. The pass itself is asked instead, on the synced graph:
/// it reads the same edges and the same text it read inside the sync, so what it would re-open
/// there it re-opens here. This measures the settled graph, not the pass inside the sync.
#[test]
fn an_edit_that_leaves_the_members_alone_reopens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[CALLER, ("src/lib.ts", &lib("foo, bar"))]);
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    write(dir.path(), &[("src/lib.ts", &lib("foo, bar").replace("return 2;", "return 2 + 0;"))]);
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(object_member_reopens(&cg, dir.path(), "src/lib.ts"), 0, "no edge through __testing is re-opened");
    assert_eq!(targets_of(&cg, "__testing.bar"), ["t -> function src/lib.ts::bar"]);
    assert_converges(&mut cg);
}

/// The control for the test above: the same question, asked where the literal no longer has the
/// member the call landed on, is answered with that call.
#[test]
fn the_pass_reopens_the_call_through_a_member_the_literal_dropped() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[CALLER, ("src/lib.ts", &lib("foo, bar"))]);
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    assert_eq!(targets_of(&cg, "__testing.bar"), ["t -> function src/lib.ts::bar"]);
    write(dir.path(), &[("src/lib.ts", &lib("foo"))]);
    assert_eq!(object_member_reopens(&cg, dir.path(), "src/lib.ts"), 1, "the call to bar is re-opened");
}
