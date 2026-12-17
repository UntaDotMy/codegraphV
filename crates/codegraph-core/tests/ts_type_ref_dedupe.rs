//! TypeScript type-position references: one fact per occurrence, and a name
//! bound by a local type parameter never links to a same-name definition.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;
use std::path::Path;

/// @param files: fixture paths and contents.
fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in files {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    (root, cg)
}

/// @param cg: indexed fixture graph.
fn reference_edges(cg: &CodeGraph) -> Vec<String> {
    let mut out = Vec::new();
    for node in cg.store().get_all_nodes().unwrap() {
        for edge in cg.get_outgoing_edges(&node.id).unwrap() {
            if edge.kind != EdgeKind::References {
                continue;
            }
            let Some(target) = cg.get_node(&edge.target).unwrap() else {
                continue;
            };
            out.push(format!(
                "{} -> {}@{}:{}",
                node.qualified_name,
                target.qualified_name,
                edge.line.unwrap_or(0),
                edge.column.unwrap_or(0)
            ));
        }
    }
    out.sort();
    out
}

/// @param edges: raw edges; @param needle: substring counted.
fn count(edges: &[String], needle: &str) -> usize {
    edges.iter().filter(|e| e.contains(needle)).count()
}

const A: &str = "\
export class Real { m() {} }
export class Payload { m() {} }
export namespace ns { export class Shape { m() {} } }
export function shadow<Payload>(x: Payload): Payload { return x; }
export function constrained<Payload extends Real, Other = Real>(x: Payload): Other { return x as unknown as Other; }
export class Holder<Payload> { field: Payload; other: Real; method(v: Payload): Real { return this.other; } }
export interface Repo<Payload> { get(id: Payload): Real; }
export type Wrap<Payload> = { p: Payload; q: Real };
export type Fn = <Payload>(x: Payload) => Payload;
export type Mapped = { [Payload in Real]: Payload };
export type Cond<X> = X extends infer Payload ? Payload : Real;
export const arrow = <Payload>(x: Payload): Payload => x;
export function nested<Payload>(x: Payload) { const inner = <Payload>(y: Payload): Payload => y; return inner(x); }
export function plain(x: Real): Real { return x; }
export const qualified = (x: ns.Shape): ns.Shape => x;
export function outer(x: Payload): Payload { return x; }
";

#[test]
fn type_parameter_names_never_link_to_the_same_name_class() {
    let (_root, cg) = index(&[
        ("a.ts", A),
        (
            "b.ts",
            "import type { Real } from './a';\nexport const imported = (x: Real): Real => x;\n",
        ),
    ]);
    let edges = reference_edges(&cg);
    assert_eq!(count(&edges, "-> Payload@"), 2, "{edges:?}");
    assert_eq!(count(&edges, "outer -> Payload@"), 2, "{edges:?}");
    let unresolved: Vec<String> = cg
        .store()
        .get_unresolved_references()
        .unwrap()
        .iter()
        .filter(|r| r.reference_kind.as_str() == "references")
        .map(|r| format!("{}@{}:{}", r.reference_name, r.line, r.column))
        .collect();
    assert!(
        unresolved.iter().all(|r| !r.starts_with("Payload@")
            && !r.starts_with("Other@")
            && !r.starts_with("X@")),
        "{unresolved:?}"
    );
    cg.close();
}

#[test]
fn real_imported_and_qualified_types_still_link_once_per_occurrence() {
    let (_root, cg) = index(&[
        ("a.ts", A),
        (
            "b.ts",
            "import type { Real } from './a';\nexport const imported = (x: Real): Real => x;\n",
        ),
    ]);
    let edges = reference_edges(&cg);
    assert_eq!(count(&edges, "constrained -> Real@"), 2, "{edges:?}");
    assert_eq!(count(&edges, "-> Real@"), 12, "{edges:?}");
    assert_eq!(count(&edges, "qualified -> ns::Shape@"), 2, "{edges:?}");
    let mut deduped = edges.clone();
    deduped.dedup();
    assert_eq!(edges, deduped, "duplicate reference edges: {edges:?}");
    cg.close();
}
