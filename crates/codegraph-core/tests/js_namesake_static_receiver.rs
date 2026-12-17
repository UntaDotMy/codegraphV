//! Upstream 1.6.6 (#3429): a JS/TS value only named like a class (`ky` beside `class Ky`) is an
//! instance, so it never links to that class's static method; the class itself and instance methods still link.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::collections::BTreeSet;
use std::fs;

/// Index an in-memory fixture project.
/// @param files - relative path and source pairs.
fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, source) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// Call edges leaving one file, as `caller -> callee` qualified names.
/// @param cg - indexed fixture; @param file - relative source path.
fn calls_from(cg: &CodeGraph, file: &str) -> BTreeSet<String> {
    cg.get_nodes_by_file(file)
        .unwrap()
        .into_iter()
        .flat_map(|n| {
            cg.get_outgoing_edges(&n.id)
                .unwrap()
                .into_iter()
                .filter(|e| e.kind == EdgeKind::Calls)
                .filter_map(move |e| {
                    let target = cg.get_node(&e.target).unwrap()?;
                    Some(format!("{} -> {}", n.qualified_name, target.qualified_name))
                })
        })
        .collect()
}

#[test]
fn a_value_named_like_a_class_links_no_static_method() {
    let (_dir, cg) = index(&[
        (
            "src/ky.js",
            "export class Ky {\n  static create() {}\n  run() {}\n}\nexport class Sub extends Ky {}\n",
        ),
        (
            "src/use.js",
            "import { Ky, Sub } from './ky';\n\
             export function viaValue(ky) { ky.create(); ky.run(); }\n\
             export function viaSub(sub) { sub.create(); sub.run(); }\n\
             export function viaClass() { Ky.create(); Sub.create(); }\n\
             const alias = Ky;\n\
             export function viaAlias() { alias.create(); }\n",
        ),
    ]);
    let calls = calls_from(&cg, "src/use.js");
    assert!(!calls.contains("viaValue -> Ky::create"), "static leaked to a value: {calls:?}");
    assert!(!calls.contains("viaSub -> Ky::create"), "inherited static leaked to a value: {calls:?}");
    for want in ["viaValue -> Ky::run", "viaSub -> Ky::run", "viaClass -> Ky::create", "viaAlias -> Ky::create"] {
        assert!(calls.contains(want), "missing {want} in {calls:?}");
    }
    cg.close();
}

#[test]
fn a_receiver_typed_as_another_type_links_no_namesake_static() {
    let (_dir, cg) = index(&[
        (
            "src/ky.ts",
            "export class Ky {\n  static create(): Ky { return new Ky(); }\n}\n\
             export interface KyClient {\n  run(): void;\n}\n",
        ),
        (
            "src/use.ts",
            "import { Ky, KyClient } from './ky';\n\
             export function viaClient(ky: KyClient): void { ky.create(); }\n\
             export function viaClass(): Ky { return Ky.create(); }\n",
        ),
    ]);
    let calls = calls_from(&cg, "src/use.ts");
    assert!(!calls.contains("viaClient -> Ky::create"), "static leaked to another type: {calls:?}");
    assert!(calls.contains("viaClass -> Ky::create"), "missing class call in {calls:?}");
    cg.close();
}

#[test]
fn an_instance_method_of_the_same_name_still_links() {
    let (_dir, cg) = index(&[
        (
            "src/store.js",
            "export class Store {\n  static load() {}\n  load() {}\n}\n",
        ),
        (
            "src/use.js",
            "export function viaValue(store) { store.load(); }\n",
        ),
    ]);
    let targets: Vec<_> = cg
        .get_nodes_by_file("src/use.js")
        .unwrap()
        .into_iter()
        .flat_map(|n| cg.get_outgoing_edges(&n.id).unwrap())
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .filter(|t| t.qualified_name == "Store::load")
        .collect();
    assert_eq!(targets.len(), 1, "expected one Store::load edge, got {targets:?}");
    assert_ne!(targets[0].is_static, Some(true), "value linked to the static load");
    cg.close();
}
