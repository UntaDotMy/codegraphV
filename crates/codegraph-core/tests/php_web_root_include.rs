//! PHP `$_SERVER['DOCUMENT_ROOT']` includes (upstream #3298): extraction keeps
//! the written form, resolution links it only under a configured or clearly
//! inferred web root, and abstains on thin or rival evidence.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

/// Index `files` in a fresh directory and list file-to-file import edges.
/// @param files project-relative path and content pairs.
fn import_edges(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let mut got: Vec<String> = Vec::new();
    for source in cg.get_all_nodes().unwrap() {
        if source.kind != NodeKind::File {
            continue;
        }
        for edge in cg.get_outgoing_edges(&source.id).unwrap() {
            if edge.kind != EdgeKind::Imports {
                continue;
            }
            let target = cg.get_node(&edge.target).unwrap().unwrap();
            if target.kind == NodeKind::File {
                got.push(format!("{} -> {}", source.file_path, target.file_path));
            }
        }
    }
    got.sort();
    got
}

#[test]
fn clear_evidence_links_document_root_includes_under_the_inferred_root() {
    let edges = import_edges(&[
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\nrequire $_SERVER[\"DOCUMENT_ROOT\"] . '/inc/b.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . DIRECTORY_SEPARATOR . 'inc' . DIRECTORY_SEPARATOR . 'c.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . $dynamic;\nrequire $_SERVER['OTHER'] . '/inc/a.php';\n",
        ),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("public/inc/b.php", "<?php\n$b = 2;\n"),
        ("public/inc/c.php", "<?php\n$c = 3;\n"),
    ]);
    assert_eq!(
        edges,
        [
            "public/index.php -> public/inc/a.php",
            "public/index.php -> public/inc/b.php",
            "public/index.php -> public/inc/c.php",
        ]
    );
}

#[test]
fn thin_evidence_abstains_instead_of_guessing_a_relative_file() {
    let edges = import_edges(&[
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/b.php';\n",
        ),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("public/inc/b.php", "<?php\n$b = 2;\n"),
    ]);
    assert_eq!(edges, Vec::<String>::new());
}

#[test]
fn rival_roots_abstain() {
    let edges = import_edges(&[
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/b.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/c.php';\n",
        ),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("public/inc/b.php", "<?php\n$b = 2;\n"),
        ("public/inc/c.php", "<?php\n$c = 3;\n"),
        ("inc/a.php", "<?php\n$a = 1;\n"),
        ("inc/b.php", "<?php\n$b = 2;\n"),
        ("inc/c.php", "<?php\n$c = 3;\n"),
    ]);
    assert_eq!(edges, Vec::<String>::new());
}

#[test]
fn configured_web_root_links_a_single_include() {
    let edges = import_edges(&[
        ("codegraph.json", "{\"webRoot\": \"public\"}\n"),
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\n",
        ),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("inc/a.php", "<?php\n$a = 9;\n"),
    ]);
    assert_eq!(edges, ["public/index.php -> public/inc/a.php"]);
}
