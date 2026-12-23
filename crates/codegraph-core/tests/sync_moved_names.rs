//! A sync asks again about the calls whose answer hangs on what it changed elsewhere: the declared
//! type of a name, whether a name is exported, a type's own name.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_types::EdgeKind;
use std::fs;
use std::path::Path;

/// Everything the index holds, comparable between two indexes. @param cg: the index.
fn snapshot(cg: &CodeGraph) -> [Vec<String>; 3] {
    // @param value: a row; @param volatile: what differs from one index to the next.
    let text = |value: serde_json::Value, volatile: &str| {
        let mut value = value;
        value.as_object_mut().unwrap().remove(volatile);
        value.to_string()
    };
    let nodes = cg.store().get_all_nodes().unwrap();
    let edges = nodes.iter().flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap());
    let edges = edges.map(|e| serde_json::to_string(&e).unwrap()).collect();
    let refs = cg.store().get_unresolved_references().unwrap();
    let refs = refs.iter().map(|r| text(serde_json::to_value(r).unwrap(), "id")).collect();
    let mut all: [Vec<String>; 3] = [nodes.iter().map(|n| text(serde_json::to_value(n).unwrap(), "updatedAt")).collect(), edges, refs];
    all.iter_mut().for_each(|rows| rows.sort());
    all
}

/// The files and names a function calls, sorted. @param cg: the index; @param caller: the function's name.
fn calls(cg: &CodeGraph, caller: &str) -> Vec<String> {
    let nodes = cg.store().get_all_nodes().unwrap();
    let from = nodes.iter().find(|n| n.name == caller).unwrap();
    let edges = cg.store().get_outgoing_edges(&from.id, &[EdgeKind::Calls], None).unwrap();
    let found = edges.iter().filter_map(|e| nodes.iter().find(|n| n.id == e.target));
    let mut found: Vec<String> = found.map(|n| format!("{}:{}", n.file_path, n.qualified_name)).collect();
    found.sort();
    found
}

/// Write files into a folder; no text removes the file. @param root: the folder; @param files: path and text of each.
fn write(root: &Path, files: &[(&str, Option<&str>)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match text {
            Some(text) => fs::write(path, text).unwrap(),
            None => fs::remove_file(path).unwrap(),
        }
    }
}

/// Index `before`, sync `edit`, and hold the result against a fresh index of the same files.
/// @param label: names the case; @param before: the project; @param edit: what changes; @param caller: a function; @param reached: what it calls before and after.
fn check(label: &str, before: &[(&str, &str)], edit: &[(&str, Option<&str>)], caller: &str, reached: [&[&str]; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<(&str, Option<&str>)> = before.iter().map(|(path, text)| (*path, Some(*text))).collect();
    write(dir.path(), &files);
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    assert_eq!(calls(&cg, caller), reached[0], "{label}: before");
    write(dir.path(), edit);
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(calls(&cg, caller), reached[1], "{label}: after the sync");
    let synced = snapshot(&cg);
    cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert_eq!(synced, snapshot(&cg), "{label}: a fresh index");
}

const TYPES: &str = "export class A { go() {} }\nexport class B { go() {} }\n";

#[test]
fn a_changed_type_moves_calls_in_files_that_never_name_it() {
    let made = "import { A, B } from './types';\nexport function make(): A { return new A(); }\nexport function other(): B { return new B(); }\n";
    let held = "import { make } from './make';\nexport const held = make();\n";
    let used = "import { held } from './held';\nexport function use() { held.go(); }\n";
    let project = [("types.ts", TYPES), ("make.ts", made), ("held.ts", held), ("use.ts", used)];
    let after = made.replace("make(): A { return new A(); }", "make(): B { return new B(); }");
    check("return type", &project, &[("make.ts", Some(&after))], "use", [&["types.ts:A::go"], &["types.ts:B::go"]]);
}

#[test]
fn a_changed_member_moves_the_call_after_it() {
    let model = "import { A, B } from './types';\nexport interface Model { part: A; spare: B }\n";
    let used = "import { Model } from './model';\nexport function use(m: Model) { m.part.go(); }\n";
    let project = [("types.ts", TYPES), ("model.ts", model), ("use.ts", used)];
    let after = model.replace("part: A", "part: B");
    check("member type", &project, &[("model.ts", Some(&after))], "use", [&["types.ts:A::go"], &["types.ts:B::go"]]);
}

#[test]
fn a_global_declaration_is_seen_without_an_import() {
    let globals = "interface Host { stop(): void }\ninterface Other { stop(): void }\ndeclare const host: Host;\n";
    let used = "export function use() { host.stop(); }\n";
    let after = globals.replace("host: Host", "host: Other");
    let project = [("globals.d.ts", globals), ("use.ts", used)];
    check("global", &project, &[("globals.d.ts", Some(&after))], "use", [&["globals.d.ts:Host::stop"], &["globals.d.ts:Other::stop"]]);
}

#[test]
fn an_export_added_to_a_definition_that_stays_binds_its_imports() {
    let hidden = "function helper() {}\nexport function open() { helper(); }\n";
    let used = "import { helper } from './lib';\nexport function use() { helper(); }\n";
    let shown = hidden.replacen("function helper", "export function helper", 1);
    let project = [("lib.ts", hidden), ("use.ts", used)];
    check("export added", &project, &[("lib.ts", Some(&shown))], "use", [&[], &["lib.ts:helper"]]);
    let project = [("lib.ts", shown.as_str()), ("use.ts", used)];
    check("export removed", &project, &[("lib.ts", Some(hidden))], "use", [&["lib.ts:helper"], &[]]);
}

#[test]
fn a_removed_file_leaves_each_of_its_callers_references_once() {
    let parts = "export class A { go() {} }\n";
    let more = "export class B { go() {} }\n";
    let used = "import { A } from './a';\nimport { B } from './b';\nexport function use(x: A | B) { x.go(); }\n";
    let project = [("a.ts", parts), ("b.ts", more), ("use.ts", used)];
    check("one part removed", &project, &[("b.ts", None)], "use", [&["a.ts:A::go", "b.ts:B::go"], &["a.ts:A::go"]]);
    check("both parts removed", &project, &[("a.ts", None), ("b.ts", None)], "use", [&["a.ts:A::go", "b.ts:B::go"], &[]]);
}

#[test]
fn a_renamed_type_moves_the_calls_on_what_it_typed() {
    let shapes = "pub struct Square;\nimpl Square { pub fn area(&self) -> u32 { 1 } }\n";
    let used = "use crate::shapes::Square;\npub struct Holder { pub shape: Square }\nimpl Holder { pub fn total(&self) -> u32 { self.shape.area() } }\n";
    let renamed = shapes.replace("Square", "Circle");
    let project = [("src/lib.rs", "pub mod shapes;\npub mod used;\n"), ("src/shapes.rs", shapes), ("src/used.rs", used)];
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<(&str, Option<&str>)> = project.iter().map(|(path, text)| (*path, Some(*text))).collect();
    write(dir.path(), &files);
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    for text in [renamed.as_str(), shapes, renamed.as_str()] {
        write(dir.path(), &[("src/shapes.rs", Some(text))]);
        cg.sync(&IndexOptions::default(), None).unwrap();
        let synced = snapshot(&cg);
        cg.index_all(&IndexOptions::default(), None, None).unwrap();
        assert_eq!(synced, snapshot(&cg), "{text}");
    }
}
