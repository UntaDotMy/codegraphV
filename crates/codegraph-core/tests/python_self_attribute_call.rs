//! Upstream 905b1fd7 (their #2958): a Python `self.x()` or `cls.x()` names a member of the instance
//! or the class: a method the class has or inherits, or an attribute holding a callable. It never
//! means a module-level function or variable of another file, and when the class binds the
//! attribute itself it means what that binding holds: a parameter (`self.create_app =
//! create_app`), an instance (`self.out = Layer()`), a tuple's element, not a same-named symbol
//! somewhere else, another class's method included. What the binding names under its own name,
//! the class's own and inherited methods, a mixin's call into the class it is mixed into, and a
//! function of the caller's own file still link. Ported from
//! `__tests__/python-self-attribute-call.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, source) in files {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, source).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The `calls` edges out of a function or method named `caller`, as `qualifiedName@file`, sorted.
fn callees(cg: &CodeGraph, caller: &str) -> Vec<String> {
    let from: Vec<_> = cg
        .get_nodes_by_name(caller)
        .unwrap()
        .into_iter()
        .filter(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method))
        .collect();
    assert!(!from.is_empty(), "{caller} should be indexed");
    let mut out: Vec<String> = from
        .iter()
        .flat_map(|n| cg.get_outgoing_edges(&n.id).unwrap())
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .map(|n| format!("{}@{}", n.qualified_name, n.file_path))
        .collect();
    out.sort();
    out
}

#[test]
fn the_issue_s_repro_an_attribute_set_from_a_parameter_is_not_another_file_s_function() {
    let (_dir, cg) = index(&[
        ("pkg/cli.py", "class ScriptInfo:\n    def __init__(self, create_app=None):\n        self.create_app = create_app\n\n    def load_app(self):\n        if self.create_app is not None:\n            return self.create_app()\n        return None\n"),
        ("examples/factory.py", "def create_app():\n    return object()\n"),
    ]);
    assert_eq!(callees(&cg, "load_app"), [] as [&str; 0]);
}

#[test]
fn an_attribute_holding_an_instance_runs_its_call_method_and_nothing_of_that_name_elsewhere() {
    let (_dir, cg) = index(&[
        ("other/features.py", "def out(x):\n    return x\n"),
        ("scripts/export.py", "games = []\nout = (games.copy())\n"),
        ("lab/model.py", "class Layer:\n    def __call__(self, x):\n        return x\n\nclass MLP:\n    def __init__(self):\n        self.out = Layer()\n    def forward(self, x):\n        return self.out(x)\n"),
    ]);
    assert_eq!(callees(&cg, "forward"), ["Layer::__call__@lab/model.py"] as [&str; 1]);
}

#[test]
fn nor_is_an_attribute_a_tuple_binds() {
    let (_dir, cg) = index(&[
        ("harness/runner.py", "def run(*args):\n    return args\n"),
        ("tests/test_git.py", "import unittest\n\n\ndef _git_repo(path):\n    return path, print\n\n\nclass GitTest(unittest.TestCase):\n    def setUp(self):\n        self.repo, self.run = _git_repo(\"x\")\n\n    def test_add(self):\n        self.run(\"git\", \"add\", \"-A\")\n"),
    ]);
    assert_eq!(callees(&cg, "test_add"), [] as [&str; 0]);
}

#[test]
fn nor_another_class_s_method_of_that_name_when_the_class_binds_the_attribute() {
    let (_dir, cg) = index(&[
        ("a/handlers.py", "class Other:\n    def callback(self):\n        pass\n"),
        ("b/svc.py", "class Svc:\n    def __init__(self, callback):\n        self.callback = callback\n\n    def fire(self):\n        self.callback()\n"),
    ]);
    assert_eq!(callees(&cg, "fire"), [] as [&str; 0]);
}

#[test]
fn nor_on_cls_a_class_attribute() {
    let (_dir, cg) = index(&[
        ("other/hooks.py", "def factory():\n    return 1\n"),
        ("app.py", "class Builder:\n    factory = None\n\n    @classmethod\n    def build(cls):\n        return cls.factory()\n"),
    ]);
    assert_eq!(callees(&cg, "build"), [] as [&str; 0]);
}

#[test]
fn keeps_the_class_s_own_and_inherited_methods() {
    let (_dir, cg) = index(&[
        ("base.py", "class Base:\n    def helper(self):\n        return 1\n"),
        ("child.py", "from base import Base\n\n\nclass Child(Base):\n    def save(self):\n        return 1\n\n    def run(self):\n        self.save()\n        return self.helper()\n"),
        ("other.py", "def helper():\n    return 2\n\n\ndef save():\n    return 3\n"),
    ]);
    assert_eq!(callees(&cg, "run"), ["Base::helper@base.py", "Child::save@child.py"] as [&str; 2]);
}

#[test]
fn reaches_a_subclass_s_override_and_the_fallback_that_the_class_binds() {
    let (_dir, cg) = index(&[
        ("mixin.py", "class ListMixin:\n    def __init__(self):\n        if not hasattr(self, \"_set_single\"):\n            self._set_single = self._set_single_rebuild\n\n    def _set_single_rebuild(self, i, v):\n        return None\n\n    def __setitem__(self, i, v):\n        self._set_single(i, v)\n"),
        ("line.py", "from mixin import ListMixin\n\n\nclass LineString(ListMixin):\n    def _set_single(self, i, v):\n        return None\n"),
    ]);
    assert_eq!(callees(&cg, "__setitem__"), ["LineString::_set_single@line.py", "ListMixin::_set_single_rebuild@mixin.py"] as [&str; 2]);
}

#[test]
fn keeps_a_mixin_s_call_into_the_class_it_is_mixed_into() {
    let (_dir, cg) = index(&[
        ("views.py", "class ListView:\n    def get_queryset(self):\n        return []\n"),
        ("mixins.py", "class FilterMixin:\n    def filtered(self):\n        return self.get_queryset()\n"),
    ]);
    assert_eq!(callees(&cg, "filtered"), ["ListView::get_queryset@views.py"] as [&str; 1]);
}

#[test]
fn keeps_what_a_binding_names_under_its_own_name() {
    let (_dir, cg) = index(&[
        ("tools.py", "def helper():\n    return 1\n\n\ndef _cmp(a, b):\n    return a == b\n"),
        ("svc.py", "from tools import helper, _cmp\n\n\nclass Svc:\n    _cmp = staticmethod(_cmp)\n\n    def __init__(self):\n        self.helper = helper\n\n    def go(self):\n        self.helper()\n        return self._cmp(1, 2)\n"),
    ]);
    assert_eq!(callees(&cg, "go"), ["_cmp@tools.py", "helper@tools.py"] as [&str; 2]);
}

#[test]
fn keeps_a_function_of_the_caller_s_own_file_and_a_class_an_attribute_holds() {
    let (_dir, cg) = index(&[
        ("graphs.py", "class Graph:\n    pass\n"),
        ("cmp.py", "import graphs\n\n\ndef _is_comparable_to(a, b):\n    return True\n\n\nclass Holder:\n    def __init__(self):\n        self.Graph = graphs.Graph\n\n    def eq(self, other):\n        self.Graph()\n        return self._is_comparable_to(other)\n"),
    ]);
    assert_eq!(callees(&cg, "eq"), ["_is_comparable_to@cmp.py"] as [&str; 1]);
}
