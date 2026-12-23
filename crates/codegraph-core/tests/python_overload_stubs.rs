//! Upstream 0ac95cb5 (their #2963): a name declared with `typing.overload` is a run of defs in one
//! scope, the `@overload` stubs and below them the def without the decorator, which every call runs.
//! Resolving by name took the first stub, so calls, imports and decorator uses all landed there. A
//! resolved reference whose target is a stub now moves to the first def below it in the same scope
//! that is no stub, and a sync sees a Python name's def count change.
//! Ported from `__tests__/python-overload-stubs.test.ts`.
use codegraph_core::{CodeGraph, IndexOptions};
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn write(dir: &std::path::Path, files: &[(&str, &str)]) {
    for (rel, source) in files {
        let abs = dir.join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, source).unwrap();
    }
}

fn graph(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// Every edge into a def named `name`, as `kind from-name -> def line`.
fn into(cg: &CodeGraph, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for n in cg.get_all_nodes().unwrap().into_iter().filter(|n| n.name == name && matches!(n.kind, NodeKind::Function | NodeKind::Method)) {
        for e in cg.get_incoming_edges(&n.id).unwrap().into_iter().filter(|e| e.kind != EdgeKind::Contains) {
            let from = cg.get_node(&e.source).unwrap().map(|s| s.name).unwrap_or_default();
            out.push(format!("{} {} -> {}", e.kind.as_str(), from, n.start_line));
        }
    }
    out.sort();
    out
}

fn calls_into(cg: &CodeGraph, name: &str) -> Vec<String> {
    into(cg, name).into_iter().filter(|e| e.starts_with("calls ")).collect()
}

const DECO: &str = "import typing as t\n\n\n@t.overload\ndef command(name: t.Callable) -> int: ...\n\n\n@t.overload\ndef command(name: str | None = None) -> str: ...\n\n\ndef command(name=None):\n    return real_work(name)\n\n\ndef real_work(n):\n    return n\n\n\nclass Prompt:\n    @t.overload\n    @classmethod\n    def ask(cls, p: str) -> str: ...\n\n    @t.overload\n    @classmethod\n    def ask(cls, p: str, d: int) -> int: ...\n\n    @classmethod\n    def ask(cls, p, d=None):\n        return real_work(p)\n";

const USE: &str = "import pkg\nfrom pkg import command, Prompt\n\n\n@pkg.command()\ndef cli():\n    pass\n\n\ndef run():\n    command(\"x\")\n    Prompt.ask(\"y\")\n";

#[test]
fn the_issue_s_repro_calls_the_decorator_use_and_the_imports_reach_the_implementation() {
    let (_dir, cg) = graph(&[("pkg/deco.py", DECO), ("pkg/__init__.py", "from .deco import command, Prompt\n"), ("use.py", USE)]);
    let command = into(&cg, "command");
    let stray: Vec<&String> = command.iter().filter(|e| !e.ends_with("-> 12")).collect();
    assert!(stray.is_empty(), "{command:?}");
    assert!(command.contains(&"calls run -> 12".to_string()), "{command:?}");
    assert!(command.iter().any(|e| e.starts_with("imports ")), "{command:?}");
    assert_eq!(into(&cg, "ask"), ["calls run -> 30"]);
    // The path from run reaches real_work through the implementation.
    let imp = cg.get_all_nodes().unwrap().into_iter().find(|n| n.kind == NodeKind::Function && n.name == "command" && n.start_line == 12).unwrap();
    let callees: Vec<String> = cg
        .get_outgoing_edges(&imp.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap().map(|t| t.name))
        .collect();
    assert_eq!(callees, ["real_work"]);
}

#[test]
fn reads_the_decorator_written_bare_imported_from_typing() {
    let source = "from typing import overload\n\n\n@overload\ndef go(x: int) -> int: ...\n\n\n@overload\ndef go(x: str) -> str: ...\n\n\ndef go(x):\n    return x\n";
    let (_dir, cg) = graph(&[("lib.py", source), ("use.py", "from lib import go\n\n\ndef main():\n    return go(1)\n")]);
    let impl_line = source.split('\n').position(|l| l == "def go(x):").unwrap() + 1;
    assert_eq!(calls_into(&cg, "go"), [format!("calls main -> {impl_line}")]);
}

#[test]
fn reads_the_decorator_written_under_an_alias() {
    let source = "from typing import overload as ov\n\n\n@ov\ndef go(x: int) -> int: ...\n\n\n@ov\ndef go(x: str) -> str: ...\n\n\ndef go(x):\n    return x\n";
    let (_dir, cg) = graph(&[("lib.py", source), ("use.py", "from lib import go\n\n\ndef main():\n    return go(1)\n")]);
    let impl_line = source.split('\n').position(|l| l == "def go(x):").unwrap() + 1;
    assert_eq!(calls_into(&cg, "go"), [format!("calls main -> {impl_line}")]);
}

#[test]
fn reads_the_decorator_written_through_the_typing_module() {
    let source = "import typing\n\n\n@typing.overload\ndef go(x: int) -> int: ...\n\n\n@typing.overload\ndef go(x: str) -> str: ...\n\n\ndef go(x):\n    return x\n";
    let (_dir, cg) = graph(&[("lib.py", source), ("use.py", "from lib import go\n\n\ndef main():\n    return go(1)\n")]);
    let impl_line = source.split('\n').position(|l| l == "def go(x):").unwrap() + 1;
    assert_eq!(calls_into(&cg, "go"), [format!("calls main -> {impl_line}")]);
}

#[test]
fn reads_the_decorator_written_from_typing_extensions() {
    let source = "from typing_extensions import overload\n\n\n@overload\ndef go(x: int) -> int: ...\n\n\n@overload\ndef go(x: str) -> str: ...\n\n\ndef go(x):\n    return x\n";
    let (_dir, cg) = graph(&[("lib.py", source), ("use.py", "from lib import go\n\n\ndef main():\n    return go(1)\n")]);
    let impl_line = source.split('\n').position(|l| l == "def go(x):").unwrap() + 1;
    assert_eq!(calls_into(&cg, "go"), [format!("calls main -> {impl_line}")]);
}

#[test]
fn reads_the_decorator_written_with_a_blank_line_and_a_comment_before_the_def() {
    let source = "from typing import overload\n\n\n@overload\n\n# int in, int out\ndef go(x: int) -> int: ...\n\n\n@overload\n\n# int in, int out\ndef go(x: str) -> str: ...\n\n\ndef go(x):\n    return x\n";
    let (_dir, cg) = graph(&[("lib.py", source), ("use.py", "from lib import go\n\n\ndef main():\n    return go(1)\n")]);
    let impl_line = source.split('\n').position(|l| l == "def go(x):").unwrap() + 1;
    assert_eq!(calls_into(&cg, "go"), [format!("calls main -> {impl_line}")]);
}

#[test]
fn reaches_the_implementation_of_an_overloaded_method_called_on_an_instance() {
    let (_dir, cg) = graph(&[("store.py", "from typing import overload\n\n\nclass Store:\n    @overload\n    def get(self, key: int) -> int: ...\n    @overload\n    def get(self, key: str) -> str: ...\n    def get(self, key):\n        return key\n\n\ndef use():\n    s = Store()\n    return s.get(1)\n")]);
    assert_eq!(into(&cg, "get"), ["calls use -> 9"]);
}

#[test]
fn keeps_the_stub_when_no_implementation_follows_it_as_in_a_protocol() {
    let (_dir, cg) = graph(&[("proto.py", "from typing import Protocol, overload\n\n\nclass Reader(Protocol):\n    @overload\n    def read(self, n: int) -> bytes: ...\n    @overload\n    def read(self) -> bytes: ...\n\n\ndef use(r: Reader):\n    return r.read(1)\n")]);
    assert_eq!(into(&cg, "read"), ["calls use -> 6"]);
}

#[test]
fn a_later_definition_takes_the_name_from_another_library_s_overloads() {
    let (_dir, cg) = graph(&[("lib.py", "from plum import overload\n\n\n@overload\ndef go(x: int):\n    return x\n\n\n@overload\ndef go(x: str):\n    return x\n\n\ndef go(x):\n    return x\n"), ("use.py", "from lib import go\n\n\ndef main():\n    return go(1)\n")]);
    assert_eq!(calls_into(&cg, "go"), ["calls main -> 14"]);
}

const STUBS: &str = "from typing import overload\n\n\n@overload\ndef go(x: int) -> int: ...\n\n\n@overload\ndef go(x: str) -> str: ...\n";
const IMPL: &str = "\n\ndef go(x):\n    return x\n";
const USER: &str = "from lib import go\n\n\ndef main():\n    return go(1)\n";

#[test]
fn a_sync_moves_the_callers_to_an_implementation_added_below_the_stubs_and_back_when_it_goes() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("lib.py", STUBS), ("use.py", USER)]);
    let mut cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    assert_eq!(calls_into(&cg, "go"), ["calls main -> 5"]);

    write(dir.path(), &[("lib.py", &format!("{STUBS}{IMPL}"))]);
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(calls_into(&cg, "go"), ["calls main -> 12"], "after adding the implementation");

    write(dir.path(), &[("lib.py", STUBS)]);
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(calls_into(&cg, "go"), ["calls main -> 5"], "after removing it");
}
