//! Upstream bff60e89 (their #3233): an `export *` barrel's sources are tried in order, and a
//! source with no export of the name must not answer with a member of an object it exports (the
//! #2945 last answer) before a later source's own export is tried. The member answer is a second
//! pass over the same sources. Ported from the barrel cases of
//! `__tests__/js-namespace-reexports.test.ts`; its namespace-export cases belong to the rest of
//! bff60e89 and are not ported here.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const DEAF: &str = "export const DEAF = {\n  log: async () => undefined,\n  mark: async () => undefined,\n}\n";
const MARK: &str = "export const mark = (entry: unknown): string => String(entry)\n";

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

/// `kind qualifiedName (file:line)` for each call out of the function `name`, sorted.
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
fn answers_with_a_module_s_own_export_before_an_object_s_same_named_method() {
    let (_dir, cg) = index(&[
        ("fx/deaf.ts", DEAF),
        ("fx/mark.ts", MARK),
        ("fx/index.ts", "export * from './deaf.js'\nexport * from './mark.js'\n"),
        ("c.ts", "import { mark } from './fx'\nexport function useNamed() { return mark(1) }\n"),
        ("d.ts", "import * as NS from './fx'\nexport function useNs() { return NS.mark(1) }\n"),
    ]);
    let (named, ns) = (calls_from(&cg, "useNamed"), calls_from(&cg, "useNs"));
    assert_eq!((named.as_slice(), ns.as_slice()), (&["function mark (fx/mark.ts:1)".to_string()][..], &["function mark (fx/mark.ts:1)".to_string()][..]));
}

#[test]
fn still_answers_with_a_member_when_no_module_exports_the_name_itself() {
    let (_dir, cg) = index(&[
        ("fx/deaf.ts", "export const DEAF = {\n  mark: async () => undefined,\n}\nexport const { mark } = DEAF\n"),
        ("fx/log.ts", "export const log = (s: string): void => {}\n"),
        ("fx/index.ts", "export * from './log.js'\nexport * from './deaf.js'\n"),
        ("c.ts", "import { mark } from './fx'\nexport function useNamed() { return mark(1) }\n"),
    ]);
    assert_eq!(calls_from(&cg, "useNamed"), ["function DEAF::mark (fx/deaf.ts:2)"]);
}
