//! A bare call of a name destructured from a namespace import links to the proven member;
//! ambiguous, default-star and unproven bindings abstain.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

/// @param files: relative paths with contents to index.
/// @returns the temp directory and the indexed graph.
fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// @param cg: the indexed graph; @param name: the calling function's name.
/// @returns sorted `kind qualifiedName (file:line)` call targets.
fn calls_from(cg: &CodeGraph, name: &str) -> Vec<String> {
    let from = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.kind == NodeKind::Function && n.name == name)
        .unwrap_or_else(|| panic!("{name} should be indexed"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("{} {} ({}:{})", t.kind.as_str(), t.qualified_name, t.file_path, t.start_line)
        })
        .collect();
    out.sort();
    out
}

#[test]
fn links_shorthand_and_aliased_members_through_a_named_barrel() {
    let (_dir, cg) = index(&[
        ("a.ts", "export function helperA(): number { return 1; }\nexport function helperB(): number { return 2; }\n"),
        ("other.ts", "export function helperA(): number { return 9; }\n"),
        ("barrel.ts", "export { helperA, helperB } from './a';\n"),
        (
            "main.ts",
            "import * as barrel from './barrel';\n\
             const { helperA } = barrel;\n\
             const { helperB: assistB } = barrel;\n\
             export function runNamed(): number { return helperA(); }\n\
             export function runAlias(): number { return assistB(); }\n\
             export function runInside(): number { const { helperB } = barrel; return helperB(); }\n",
        ),
    ]);
    assert_eq!(calls_from(&cg, "runNamed"), ["function helperA (a.ts:1)"]);
    assert_eq!(calls_from(&cg, "runAlias"), ["function helperB (a.ts:2)"]);
    assert_eq!(calls_from(&cg, "runInside"), ["function helperB (a.ts:2)"]);
}

#[test]
fn links_a_direct_module_member_and_an_explicit_default() {
    let (_dir, cg) = index(&[
        ("a.ts", "export function helperA(): number { return 1; }\nexport default function defaultFn(): number { return 4; }\n"),
        ("barrel.ts", "export { default } from './a';\n"),
        (
            "main.ts",
            "import * as direct from './a';\n\
             import * as barrel from './barrel';\n\
             const { helperA: directA } = direct;\n\
             const { default: defFn } = barrel;\n\
             export function runDirect(): number { return directA(); }\n\
             export function runDefault(): number { return defFn(); }\n",
        ),
    ]);
    assert_eq!(calls_from(&cg, "runDirect"), ["function helperA (a.ts:1)"]);
    assert_eq!(calls_from(&cg, "runDefault"), ["function defaultFn (a.ts:2)"]);
}

#[test]
fn abstains_on_ambiguous_star_and_default_star() {
    let (_dir, cg) = index(&[
        ("a.ts", "export function helperA(): number { return 1; }\nexport default function defaultFn(): number { return 4; }\n"),
        ("b.ts", "export function helperA(): number { return 2; }\n"),
        ("barrel.ts", "export * from './a';\nexport * from './b';\n"),
        (
            "main.ts",
            "import * as barrel from './barrel';\n\
             const { helperA } = barrel;\n\
             const { default: defFn } = barrel;\n\
             export function runAmbiguous(): number { return helperA(); }\n\
             export function runDefaultStar(): number { return defFn(); }\n",
        ),
    ]);
    assert_eq!(calls_from(&cg, "runAmbiguous"), Vec::<String>::new());
    assert_eq!(calls_from(&cg, "runDefaultStar"), Vec::<String>::new());
}

#[test]
fn abstains_on_unproven_shadowed_and_mutable_bindings() {
    let (_dir, cg) = index(&[
        ("a.ts", "export function helperA(): number { return 1; }\n"),
        ("barrel.ts", "export { helperA } from './a';\n"),
        (
            "main.ts",
            "import * as barrel from './barrel';\n\
             const { helperA } = barrel;\n\
             const source = { helperA: (): number => 9 };\n\
             const { helperA: maybeA } = source;\n\
             let { helperA: letA } = barrel;\n\
             const { helperA: withDefault = (): number => 9 } = barrel;\n\
             export function runUnproven(): number { return maybeA(); }\n\
             export function runMutable(): number { return letA(); }\n\
             export function runDefaulted(): number { return withDefault(); }\n\
             export function runShadow(helperA: () => number): number { return helperA(); }\n",
        ),
    ]);
    assert_eq!(calls_from(&cg, "runUnproven"), Vec::<String>::new());
    assert_eq!(calls_from(&cg, "runMutable"), Vec::<String>::new());
    assert_eq!(calls_from(&cg, "runDefaulted"), Vec::<String>::new());
    assert_eq!(calls_from(&cg, "runShadow"), Vec::<String>::new());
}
