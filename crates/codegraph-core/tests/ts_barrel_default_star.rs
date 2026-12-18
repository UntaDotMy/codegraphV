//! `export *` never forwards a default export (ES ResolveExport): a default import from a
//! star-only barrel links nothing; named default re-exports and named star exports still link.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const IMPL: &str = "export default function gadget(): number { return 1 }\nexport function helper(): number { return 2 }\n";

/// @param files: relative path and content pairs to write and index.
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

/// `kind qualifiedName (file:line)` per call out of `name`, sorted. @param cg: indexed graph; @param name: function name.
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
fn a_star_barrel_forwards_no_default() {
    let (_dir, cg) = index(&[
        ("fx/impl.ts", IMPL),
        ("fx/index.ts", "export * from './impl'\n"),
        ("fx/outer.ts", "export * from './index'\n"),
        ("fx/mid.ts", "export { gadget as default } from './impl'\n"),
        ("fx/star-mid.ts", "export * from './mid'\n"),
        ("a.ts", "import Widget from './fx'\nexport function useDefault() { return Widget() }\n"),
        ("b.ts", "import { default as Thing } from './fx'\nexport function useDefaultAs() { return Thing() }\n"),
        ("c.ts", "import * as NS from './fx'\nexport function useNsDefault() { return NS.default() }\n"),
        ("d.ts", "import OuterThing from './fx/outer'\nexport function useOuterDefault() { return OuterThing() }\n"),
        ("e.ts", "import * as SM from './fx/star-mid'\nexport function useStarMidDefault() { return SM.default() }\n"),
        ("f.ts", "import { helper } from './fx'\nexport function useNamed() { return helper() }\n"),
    ]);
    for name in ["useDefault", "useDefaultAs", "useNsDefault", "useOuterDefault", "useStarMidDefault"] {
        assert_eq!(calls_from(&cg, name), Vec::<String>::new(), "{name}");
    }
    assert_eq!(calls_from(&cg, "useNamed"), ["function helper (fx/impl.ts:2)"]);
}

#[test]
fn a_named_default_re_export_and_the_barrels_own_default_still_link() {
    let (_dir, cg) = index(&[
        ("fx/impl.ts", IMPL),
        ("fx/index.ts", "export { default } from './impl'\n"),
        ("fx/named.ts", "export { default as Widget } from './impl'\n"),
        ("fx/own.ts", "export * from './impl'\nexport default function own(): number { return 3 }\n"),
        ("a.ts", "import Thing from './fx'\nexport function useDefault() { return Thing() }\n"),
        ("b.ts", "import { Widget } from './fx/named'\nexport function useNamedDefault() { return Widget() }\n"),
        ("c.ts", "import Own, { helper } from './fx/own'\nexport function useOwn() { return Own() + helper() }\n"),
    ]);
    assert_eq!(calls_from(&cg, "useDefault"), ["function gadget (fx/impl.ts:1)"]);
    assert_eq!(calls_from(&cg, "useNamedDefault"), ["function gadget (fx/impl.ts:1)"]);
    assert_eq!(calls_from(&cg, "useOwn"), ["function helper (fx/impl.ts:2)", "function own (fx/own.ts:2)"]);
}
