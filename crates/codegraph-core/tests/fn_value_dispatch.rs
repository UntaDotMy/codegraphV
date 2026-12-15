//! Function-value dispatch (0.0.17 accuracy): a function handed on as a
//! value — `apply_fn(helper)`, `let f = helper; f()`, `return helper` —
//! is reachable flow, but only a `references` edge was recorded, so
//! callers/impact/multi-hop stopped at the passer. The value reference
//! the resolver already pinned to one identity (import alias, scope and
//! shadowing decided there) becomes a synthesized `calls` edge from the
//! enclosing function when the site hands the value on: call argument,
//! assignment, return, array/object element. A mere mention
//! (`helper.name`, `helper === other`, a string, a comment) and a
//! shadowed local of the same name must not link. Same-named functions
//! in other modules are present so a name-only guess lands visibly wrong.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

struct Fixture {
    cg: CodeGraph,
    _root: tempfile::TempDir,
}

fn index(files: &[(&str, &str)]) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in files {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    Fixture { cg, _root: root }
}

impl Fixture {
    /// `name@file` call targets of the function/method `name` in `file`.
    fn callees(&self, name: &str, file: &str) -> Vec<String> {
        let nodes = self.cg.store().get_all_nodes().unwrap();
        let node = nodes
            .iter()
            .find(|n| n.name == name && n.file_path == file)
            .unwrap_or_else(|| panic!("no node {name} in {file}"));
        let mut out: Vec<String> = self
            .cg
            .get_outgoing_edges(&node.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .filter_map(|e| self.cg.get_node(&e.target).unwrap())
            .map(|n| format!("{}@{}", n.name, n.file_path))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

#[derive(Default)]
struct Checks(Vec<String>);

impl Checks {
    fn has(&mut self, case: &str, actual: &[String], expected: &str) {
        if !actual.iter().any(|a| a == expected) {
            self.0.push(format!("{case}: missing {expected}, actual {actual:?}"));
        }
    }
    fn lacks(&mut self, case: &str, actual: &[String], forbidden: &str) {
        if actual.iter().any(|a| a == forbidden) {
            self.0.push(format!("{case}: forbidden {forbidden}, actual {actual:?}"));
        }
    }
    fn finish(self) {
        assert!(
            self.0.is_empty(),
            "{} case(s) failed:\n  {}",
            self.0.len(),
            self.0.join("\n  ")
        );
    }
}

#[test]
fn ts_fn_value_dispatch() {
    let fx = index(&[
        (
            "a.ts",
            "export function helper() { return 1; }\n\
             export function other() { return 2; }\n",
        ),
        (
            "b.ts",
            "export function helper() { return 9; }\n",
        ),
        (
            "main.ts",
            "import { helper as util, other } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function run_it() { return apply_fn(util); }\n\
             export function pick() { return util; }\n\
             export function table() { const fns = [util, other]; return fns[0](); }\n\
             export function mention() { return util.name; }\n\
             export function compare() { return util === other; }\n\
             export function shadow() { const util = () => 3; return apply_fn(util); }\n",
        ),
    ]);
    let mut c = Checks::default();
    let run_it = fx.callees("run_it", "main.ts");
    c.has("callback-arg", &run_it, "helper@a.ts");
    c.has("callback-arg-callee", &run_it, "apply_fn@main.ts");
    c.lacks("callback-arg-duplicate", &run_it, "helper@b.ts");
    c.has("return-value", &fx.callees("pick", "main.ts"), "helper@a.ts");
    let table = fx.callees("table", "main.ts");
    c.has("array-element", &table, "helper@a.ts");
    c.has("array-element-other", &table, "other@a.ts");
    c.lacks("member-mention", &fx.callees("mention", "main.ts"), "helper@a.ts");
    let compare = fx.callees("compare", "main.ts");
    c.lacks("comparison", &compare, "helper@a.ts");
    c.lacks("comparison-other", &compare, "other@a.ts");
    c.lacks("shadow-local", &fx.callees("shadow", "main.ts"), "helper@a.ts");
    c.finish();
}

#[test]
fn python_fn_value_dispatch() {
    let fx = index(&[
        ("a.py", "def helper():\n    return 1\n"),
        ("b.py", "def helper():\n    return 9\n"),
        (
            "main.py",
            "from a import helper as util\n\n\
             def apply_fn(cb):\n    return cb()\n\n\
             def run_it():\n    return apply_fn(util)\n\n\
             def pick():\n    return util\n\n\
             def shadow():\n    util = lambda: 3\n    return apply_fn(util)\n",
        ),
    ]);
    let mut c = Checks::default();
    let run_it = fx.callees("run_it", "main.py");
    c.has("py-callback-arg", &run_it, "helper@a.py");
    c.lacks("py-callback-duplicate", &run_it, "helper@b.py");
    c.has("py-return-value", &fx.callees("pick", "main.py"), "helper@a.py");
    c.lacks("py-shadow-local", &fx.callees("shadow", "main.py"), "helper@a.py");
    c.finish();
}

#[test]
fn rust_fn_value_dispatch() {
    let fx = index(&[
        (
            "Cargo.toml",
            "[package]\nname='x'\nversion='0.1.0'\nedition='2021'\n",
        ),
        (
            "src/lib.rs",
            "pub fn helper() -> i32 { 1 }\n\
             pub fn apply_fn<F: Fn() -> i32>(cb: F) -> i32 { cb() }\n\
             pub fn run_it() -> i32 { apply_fn(helper) }\n\
             pub fn alias() -> i32 { let f = helper; f() }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.has(
        "rust-callback-arg",
        &fx.callees("run_it", "src/lib.rs"),
        "helper@src/lib.rs",
    );
    c.has(
        "rust-let-alias",
        &fx.callees("alias", "src/lib.rs"),
        "helper@src/lib.rs",
    );
    c.finish();
}

#[test]
fn go_fn_value_dispatch() {
    let fx = index(&[
        ("go.mod", "module x\n\ngo 1.22\n"),
        (
            "a.go",
            "package x\n\n\
             func Helper() int { return 1 }\n\
             func ApplyFn(cb func() int) int { return cb() }\n\
             func RunIt() int { return ApplyFn(Helper) }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.has("go-func-value", &fx.callees("RunIt", "a.go"), "Helper@a.go");
    c.finish();
}
