//! Upstream 1e590ea6 (their #3296/#3379): a PHP `require`/`include` with a static path inside a
//! function or method body includes its file there, so the function depends on it, the way a call
//! from the function is the function's. Only top-level includes were extracted, so a pipeline step
//! a function runs by requiring a file left no edge, and impact from the step's code stopped at the
//! included file. Ported from `__tests__/php-nested-include.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;
use std::sync::{Mutex, OnceLock};

const FILES: &[(&str, &str)] = &[
    ("lib.php", "<?php\nclass PriceConverter\n{\n    public static function calcBasePrice($amount)\n    {\n        return $amount * 2;\n    }\n}\n"),
    ("steps/create.php", "<?php\n$total = PriceConverter::calcBasePrice($amount);\n"),
    ("steps/finish.php", "<?php\n$done = true;\n"),
    ("book.php", "<?php\nrequire_once 'lib.php';\n\nfunction book_order($amount)\n{\n    require 'steps/create.php';\n    return $total;\n}\n\nfunction entry_point()\n{\n    return book_order(10);\n}\n\nclass Pipeline\n{\n    public function finish($path)\n    {\n        include_once('steps/finish.php');\n        require $path;\n        return true;\n    }\n}\n"),
];

/// One index for every test, as upstream's `beforeAll`.
fn graph() -> &'static (tempfile::TempDir, Mutex<CodeGraph>) {
    static G: OnceLock<(tempfile::TempDir, Mutex<CodeGraph>)> = OnceLock::new();
    G.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        for (rel, content) in FILES {
            let abs = dir.path().join(rel);
            fs::create_dir_all(abs.parent().unwrap()).unwrap();
            fs::write(abs, content).unwrap();
        }
        let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
        (dir, Mutex::new(cg))
    })
}

#[test]
fn links_the_function_or_the_method_to_the_file_it_includes_a_top_level_include_stays_the_file_s() {
    let cg = graph().1.lock().unwrap();
    let mut got: Vec<String> = Vec::new();
    for s in cg.get_all_nodes().unwrap() {
        for e in cg.get_outgoing_edges(&s.id).unwrap() {
            if e.kind != EdgeKind::Imports {
                continue;
            }
            let t = cg.get_node(&e.target).unwrap().unwrap();
            if t.kind == NodeKind::File {
                got.push(format!("{} {} -> {} @{}", s.kind.as_str(), s.qualified_name, t.file_path, e.line.unwrap_or(0)));
            }
        }
    }
    got.sort();
    assert_eq!(
        got,
        [
            "file book.php -> lib.php @2",
            "function book_order -> steps/create.php @6",
            "method Pipeline::finish -> steps/finish.php @19",
        ]
    );
}

#[test]
fn lets_impact_climb_from_the_included_file_s_code_to_the_function_and_its_callers() {
    let cg = graph().1.lock().unwrap();
    let method = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.kind == NodeKind::Method && n.name == "calcBasePrice")
        .expect("calcBasePrice");
    let reached: Vec<String> = cg.get_impact_radius(&method.id, 4).unwrap().nodes.values().map(|n| n.name.clone()).collect();
    for want in ["book_order", "entry_point"] {
        assert!(reached.iter().any(|n| n == want), "{want} not in impact: {reached:?}");
    }
}
