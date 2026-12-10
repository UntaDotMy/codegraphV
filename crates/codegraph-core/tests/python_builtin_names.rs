//! Upstream 962e8796 (their #3232): a Python builtin written bare, `raise TimeoutError(…)`,
//! `sorted(xs)`, `class Bad(ValueError)`, in a file that neither defines nor imports the name, nor
//! star-imports a module that might, can only be the builtin. It must not link a project class or
//! function of that name in a file it doesn't import. Where the file does define or import the name,
//! or calls a method of that name on something, the name resolves as before. Ported from
//! `__tests__/python-builtin-names.test.ts`.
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

/// Every edge out of the nodes of `file`, but `contains`, as `kind target@file`.
fn edges_from(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut out: Vec<String> = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .filter(|n| n.file_path == file && matches!(n.kind, NodeKind::File | NodeKind::Function | NodeKind::Method | NodeKind::Class))
        .flat_map(|n| cg.get_outgoing_edges(&n.id).unwrap())
        .filter(|e| e.kind != EdgeKind::Contains)
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("{} {}@{}", e.kind.as_str(), t.qualified_name, t.file_path)
        })
        .collect();
    out.sort();
    out
}

fn into(got: Vec<String>, file: &str) -> Vec<String> {
    got.into_iter().filter(|e| e.contains(file)).collect()
}

const FAR: &str = "class TimeoutError(Exception):\n    pass\n\n\nclass ValueError(Exception):\n    pass\n\n\nclass KeyError(Exception):\n    pass\n";

#[test]
fn the_issues_repro_raising_or_returning_a_builtin_exception_links_no_project_class() {
    let t = [
        "def run():",
        "    raise TimeoutError(\"late\")",
        "",
        "",
        "def run2():",
        "    raise ValueError(\"bad\")",
        "",
        "",
        "def run3():",
        "    raise KeyError(\"k\")",
        "",
        "",
        "def run4():",
        "    return TimeoutError(\"late\")",
        "",
        "",
        "class Bad(ValueError):",
        "    pass",
        "",
    ]
    .join("\n");
    let (_dir, cg) = index(&[("other/far.py", FAR), ("t.py", &t)]);
    assert_eq!(into(edges_from(&cg, "t.py"), "other/far.py"), Vec::<String>::new());
}

#[test]
fn nor_does_a_builtin_function_call_link_a_project_function_of_its_name() {
    let (_dir, cg) = index(&[
        (
            "other/tools.py",
            "def filter(rows, pred):\n    return rows\n\n\ndef compile(src):\n    return src\n\n\ndef sorted(rows):\n    return rows\n\n\ndef format(x):\n    return x\n",
        ),
        ("t.py", "def go(rows):\n    a = list(filter(None, rows))\n    b = compile(\"1\", \"<s>\", \"eval\")\n    c = sorted(rows)\n    return format(a, \"\")\n"),
    ]);
    assert_eq!(into(edges_from(&cg, "t.py"), "other/tools.py"), Vec::<String>::new());
}

#[test]
fn still_links_the_name_a_file_imports() {
    let (_dir, cg) = index(&[
        ("other/__init__.py", ""),
        ("other/far.py", FAR),
        ("t.py", "from other.far import TimeoutError\n\n\ndef run():\n    raise TimeoutError(\"late\")\n"),
    ]);
    let got = edges_from(&cg, "t.py");
    assert!(got.iter().any(|e| e == "instantiates TimeoutError@other/far.py"), "{got:?}");
}

#[test]
fn still_links_the_class_a_file_defines_itself() {
    let (_dir, cg) = index(&[
        ("other/far.py", FAR),
        ("t.py", "class TimeoutError(Exception):\n    pass\n\n\ndef run():\n    raise TimeoutError(\"late\")\n"),
    ]);
    let got = edges_from(&cg, "t.py");
    assert!(got.iter().any(|e| e == "instantiates TimeoutError@t.py"), "{got:?}");
    assert_eq!(into(got, "other/far.py"), Vec::<String>::new());
}

#[test]
fn leaves_a_name_a_star_import_may_bring_as_it_was() {
    let (_dir, cg) = index(&[
        ("other/__init__.py", ""),
        ("other/far.py", FAR),
        ("t.py", "from other.far import *\n\n\ndef run():\n    raise TimeoutError(\"late\")\n"),
    ]);
    let got = edges_from(&cg, "t.py");
    assert!(got.iter().any(|e| e == "instantiates TimeoutError@other/far.py"), "{got:?}");
}

#[test]
fn still_links_a_method_of_that_name_called_on_self() {
    let (_dir, cg) = index(&[("t.py", "class Report:\n    def format(self):\n        return \"\"\n\n    def render(self):\n        return self.format()\n")]);
    let got = edges_from(&cg, "t.py");
    assert!(got.iter().any(|e| e == "calls Report::format@t.py"), "{got:?}");
}
