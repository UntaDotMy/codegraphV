//! Upstream 34ce0f49 (their #3345): a JS/TS file's import binds a name for the whole module, but a
//! call means the binding in scope where it is written:
//! - `this.findAll()` names a member of the instance, never the file's `import { findAll }`,
//!   however the class wraps it (#2954);
//! - `stream.onAbort()` reads `stream` where it is written: a parameter or a local of that name is
//!   the receiver, and a member of an imported FUNCTION is no call of the function itself (#2953);
//! - a local, a nested function or a parameter in a function AROUND the calling one shadows the
//!   import as one in the calling function does, and the call is that local declaration's (#2949).
//!
//! Ported from `__tests__/js-import-binding-scope.test.ts`. Each test reports every expectation
//! it misses, not only the first.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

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

/// The calls made by the function or method with this qualified name, as
/// `kind qualifiedName (file:line)`.
fn calls_from(cg: &CodeGraph, qualified_name: &str) -> Vec<String> {
    let mut candidates = cg.get_nodes_by_kind(NodeKind::Function).unwrap();
    candidates.extend(cg.get_nodes_by_kind(NodeKind::Method).unwrap());
    let Some(from) = candidates.into_iter().find(|n| n.qualified_name == qualified_name) else {
        return vec![format!("<{qualified_name} is not indexed>")];
    };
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

/// Every expectation a test misses, reported together.
#[derive(Default)]
struct Misses(Vec<String>);

impl Misses {
    fn eq(&mut self, what: &str, got: Vec<String>, want: &[&str]) {
        if got != want {
            self.0.push(format!("{what}: got {got:?}, want {want:?}"));
        }
    }
    fn check(&mut self, what: &str, ok: bool, got: &[String]) {
        if !ok {
            self.0.push(format!("{what}: got {got:?}"));
        }
    }
    fn assert_none(self) {
        assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
    }
}

// --- this.m() is the instance member, not the file import of m (#2954) -------------------------

#[test]
fn links_a_wrapper_class_method_and_an_arrow_field_to_their_own_class() {
    let (_dir, cg) = index(&[
        ("lib.ts", "export function findAll(q: string): string[] { return [q]; }\nexport const getFactor = (w: number): number => w;\n"),
        (
            "tools.ts",
            "import { findAll, getFactor } from './lib';\n\
             export class Tools {\n\
             \x20 run(q: string) { return this.findAll(q); }\n\
             \x20 private findAll(q: string): string[] { return findAll(q).concat('own'); }\n\
             \x20 size(w: number) { return this.getFactor(w); }\n\
             \x20 private getFactor = (w: number): number => getFactor(w) * 2;\n\
             }\n",
        ),
    ]);
    let mut m = Misses::default();
    m.eq("Tools::run", calls_from(&cg, "Tools::run"), &["method Tools::findAll (tools.ts:4)"]);
    m.eq("Tools::size", calls_from(&cg, "Tools::size"), &["method Tools::getFactor (tools.ts:6)"]);
    // The wrappers' own bare calls still mean the import.
    m.eq("Tools::findAll", calls_from(&cg, "Tools::findAll"), &["function findAll (lib.ts:1)"]);
    m.assert_none();
}

// --- x.m() reads x where it is written (#2953) -------------------------------------------------

const STREAMING: &str = "export interface StreamApi { onAbort(f: () => void): void; write(s: string): void; }\n\
export function stream(c: unknown, cb: (s: StreamApi) => Promise<void>): Response { return null as any; }\n";

#[test]
fn takes_a_callback_parameter_named_like_the_import_for_the_parameter() {
    let (_dir, cg) = index(&[
        ("streaming.ts", STREAMING),
        (
            "app.ts",
            "import { stream } from './streaming';\n\
             export function handlerA(c: unknown) {\n\
             \x20 return stream(c, async (stream) => {\n\
             \x20   stream.onAbort(() => {});\n\
             \x20   stream.write('x');\n\
             \x20 });\n\
             }\n",
        ),
    ]);
    let mut m = Misses::default();
    m.eq(
        "handlerA",
        calls_from(&cg, "handlerA"),
        &["function stream (streaming.ts:2)", "method StreamApi::onAbort (streaming.ts:1)", "method StreamApi::write (streaming.ts:1)"],
    );
    m.assert_none();
}

#[test]
fn never_links_a_parameter_or_a_local_named_like_the_import_to_the_imported_function() {
    let (_dir, cg) = index(&[
        ("streaming.ts", STREAMING),
        (
            "app.ts",
            "import { stream } from './streaming';\n\
             export function handlerC(stream: { onAbort(f: () => void): void }) {\n\
             \x20 stream.onAbort(() => {});\n\
             }\n\
             export function localConst() {\n\
             \x20 const stream = { onAbort(f: () => void) {} };\n\
             \x20 stream.onAbort(() => {});\n\
             }\n",
        ),
    ]);
    let mut m = Misses::default();
    // (What a parameter written with an object type calls is no import's.)
    let handler = calls_from(&cg, "handlerC");
    m.check("handlerC", !handler.contains(&"function stream (streaming.ts:2)".to_string()), &handler);
    let local: Vec<String> = calls_from(&cg, "localConst").into_iter().filter(|t| t.contains("streaming.ts")).collect();
    m.eq("localConst", local, &[]);
    m.assert_none();
}

#[test]
fn links_no_member_of_an_imported_function_to_the_function_but_call_and_apply_still_call_it() {
    let (_dir, cg) = index(&[
        ("streaming.ts", STREAMING),
        (
            "app.ts",
            "import { stream } from './streaming';\n\
             export function asAny() {\n\
             \x20 (stream as any).onAbort();\n\
             }\n\
             export function viaCall(c: unknown) {\n\
             \x20 return stream.call(undefined, c, async () => {});\n\
             }\n\
             export function direct(c: unknown) {\n\
             \x20 return stream(c, async () => {});\n\
             }\n",
        ),
    ]);
    let mut m = Misses::default();
    m.eq("asAny", calls_from(&cg, "asAny"), &[]);
    m.eq("viaCall", calls_from(&cg, "viaCall"), &["function stream (streaming.ts:2)"]);
    m.eq("direct", calls_from(&cg, "direct"), &["function stream (streaming.ts:2)"]);
    m.assert_none();
}

// --- a local shadows a project import in the functions around the call too (#2949) -------------

const SKIP_LIB: &str = "export function skipString(j: number): number { return j + 1; }\n";

#[test]
fn links_each_call_to_the_binding_in_scope_where_it_is_written() {
    let (_dir, cg) = index(&[
        ("lib.ts", SKIP_LIB),
        (
            "use.ts",
            "import { skipString } from './lib';\n\
             export function scanA(s: string) {\n\
             \x20 const skipString = (j: number): number => j + 2;\n\
             \x20 return skipString(0);\n\
             }\n\
             export function scanB(s: string) {\n\
             \x20 function skipString(j: number): number { return j + 3; }\n\
             \x20 return skipString(0);\n\
             }\n\
             export function scanC(s: string) { return skipString(0); }\n\
             export function scanD(s: string) {\n\
             \x20 const skipString = (j: number): number => j + 2;\n\
             \x20 const skipValue = (j: number): number => skipString(j);\n\
             \x20 return skipValue(0);\n\
             }\n\
             export function scanE(s: string) {\n\
             \x20 function skipString(j: number): number { return j + 3; }\n\
             \x20 const skipValue = (j: number): number => skipString(j);\n\
             \x20 return skipValue(0);\n\
             }\n",
        ),
    ]);
    let mut m = Misses::default();
    m.eq("scanA", calls_from(&cg, "scanA"), &["function scanA::skipString (use.ts:3)"]);
    m.eq("scanB", calls_from(&cg, "scanB"), &["function scanB::skipString (use.ts:7)"]);
    m.eq("scanC", calls_from(&cg, "scanC"), &["function skipString (lib.ts:1)"]);
    m.eq("scanD::skipValue", calls_from(&cg, "scanD::skipValue"), &["function scanD::skipString (use.ts:12)"]);
    m.eq("scanE::skipValue", calls_from(&cg, "scanE::skipValue"), &["function scanE::skipString (use.ts:17)"]);
    m.assert_none();
}

#[test]
fn keeps_the_import_for_a_call_outside_the_shadowing_function() {
    let (_dir, cg) = index(&[
        ("lib.ts", SKIP_LIB),
        (
            "use.ts",
            "import { skipString } from './lib';\n\
             export function outer() {\n\
             \x20 function inner() { const skipString = (j: number) => j; return skipString(1); }\n\
             \x20 return skipString(0) + inner();\n\
             }\n",
        ),
    ]);
    let outer: Vec<String> = calls_from(&cg, "outer").into_iter().filter(|t| t.contains("skipString")).collect();
    assert_eq!(outer, ["function skipString (lib.ts:1)"]);
}
