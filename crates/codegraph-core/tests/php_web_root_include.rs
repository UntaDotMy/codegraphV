//! PHP `$_SERVER['DOCUMENT_ROOT']` includes (upstream #3298): linked only
//! under a configured or clearly inferred web root, else abstained.
use codegraph_core::{CodeGraph, IndexOptions};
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
    import_edges_of(&cg)
}

/// File-to-file import edges of an indexed graph, sorted.
/// @param cg indexed graph.
fn import_edges_of(cg: &CodeGraph) -> Vec<String> {
    let mut got: Vec<String> = Vec::new();
    for source in cg.get_all_nodes().unwrap() {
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
    got.dedup();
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

#[test]
fn configured_web_root_is_normalized_and_beats_inference() {
    let edges = import_edges(&[
        ("codegraph.json", "{\"webRoot\": \"./site\\\\htdocs/\"}\n"),
        (
            "site/htdocs/index.php",
            "<?php\nrequire_once($_SERVER[\"DOCUMENT_ROOT\"] . \"/inc/a.php\");\ninclude $_SERVER[ 'DOCUMENT_ROOT' ] . DIRECTORY_SEPARATOR . 'inc' . DIRECTORY_SEPARATOR . 'b.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/../lib/c.php';\nfunction page() {\n    require $_SERVER['DOCUMENT_ROOT'] . '/inc/d.php';\n}\n",
        ),
        ("site/htdocs/inc/a.php", "<?php\n$a = 1;\n"),
        ("site/htdocs/inc/b.php", "<?php\n$b = 2;\n"),
        ("site/htdocs/inc/d.php", "<?php\n$d = 4;\n"),
        ("site/lib/c.php", "<?php\n$c = 3;\n"),
    ]);
    assert_eq!(
        edges,
        [
            "site/htdocs/index.php -> site/htdocs/inc/a.php",
            "site/htdocs/index.php -> site/htdocs/inc/b.php",
            "site/htdocs/index.php -> site/htdocs/inc/d.php",
            "site/htdocs/index.php -> site/lib/c.php",
        ]
    );
    let root_edges = import_edges(&[
        ("codegraph.json", "{\"webRoot\": \".\"}\n"),
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/lib/f1.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/lib/f2.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/lib/f3.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/config.php';\n",
        ),
        ("public/lib/f1.php", "<?php\n$f1 = 1;\n"),
        ("public/lib/f2.php", "<?php\n$f2 = 2;\n"),
        ("public/lib/f3.php", "<?php\n$f3 = 3;\n"),
        ("public/config.php", "<?php\n$c = 1;\n"),
        ("config.php", "<?php\n$c = 9;\n"),
    ]);
    assert_eq!(root_edges, ["public/index.php -> config.php"]);
}

#[test]
fn invalid_configured_web_root_counts_as_unset() {
    for config in ["{\"webRoot\": \"\"}\n", "{\"webRoot\": \"/var/www/html\"}\n", "{\"webRoot\": 42}\n"] {
        let edges = import_edges(&[
            ("codegraph.json", config),
            (
                "public/index.php",
                "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\n",
            ),
            ("public/inc/a.php", "<?php\n$a = 1;\n"),
            ("inc/a.php", "<?php\n$a = 9;\n"),
        ]);
        assert_eq!(edges, Vec::<String>::new(), "config {config}");
    }
}

#[test]
fn configured_include_loads_exactly_as_written() {
    let edges = import_edges(&[
        ("codegraph.json", "{\"webRoot\": \"public\"}\n"),
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/header';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/missing.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/../../outside.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/' . $page;\nrequire $_SERVER['DOCUMENT_ROOT'] . 'inc/header.php';\nrequire '$_SERVER[DOCUMENT_ROOT]/inc/header.php';\n",
        ),
        ("public/inc/header.php", "<?php\n$h = 1;\n"),
        ("outside.php", "<?php\n$o = 1;\n"),
    ]);
    assert_eq!(edges, Vec::<String>::new());
}

#[test]
fn sync_follows_configured_web_root_changes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (rel, content) in [
        ("codegraph.json", "{\"webRoot\": \"public\"}\n"),
        ("public/index.php", "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\n"),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("inc/a.php", "<?php\n$a = 9;\n"),
    ] {
        let abs = root.join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let mut cg = CodeGraph::init_and_index(root.to_str().unwrap(), None).unwrap();
    assert_eq!(import_edges_of(&cg), ["public/index.php -> public/inc/a.php"]);
    fs::write(root.join("codegraph.json"), "{\"webRoot\": \".\"}\n").unwrap();
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(import_edges_of(&cg), ["public/index.php -> inc/a.php"]);
    fs::write(root.join("codegraph.json"), "{}\n").unwrap();
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(import_edges_of(&cg), Vec::<String>::new());
    fs::write(root.join("codegraph.json"), "{\"webRoot\": \"public\"}\n").unwrap();
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(import_edges_of(&cg), ["public/index.php -> public/inc/a.php"]);
}

#[test]
fn sync_follows_an_inferred_root_that_moves() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (rel, content) in [
        (
            "public/index.php",
            "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/b.php';\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/c.php';\n",
        ),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("public/inc/b.php", "<?php\n$b = 2;\n"),
        ("public/inc/c.php", "<?php\n$c = 3;\n"),
    ] {
        let abs = root.join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let mut cg = CodeGraph::init_and_index(root.to_str().unwrap(), None).unwrap();
    assert_eq!(import_edges_of(&cg).len(), 3);
    for name in ["a", "b", "c"] {
        let abs = root.join(format!("inc/{name}.php"));
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, "<?php\n$x = 9;\n").unwrap();
    }
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(import_edges_of(&cg), Vec::<String>::new());
}

#[test]
fn index_between_web_root_edit_and_sync_still_follows_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (rel, content) in [
        ("codegraph.json", "{\"webRoot\": \"public\"}\n"),
        ("public/index.php", "<?php\nrequire $_SERVER['DOCUMENT_ROOT'] . '/inc/a.php';\n"),
        ("public/inc/a.php", "<?php\n$a = 1;\n"),
        ("inc/a.php", "<?php\n$a = 9;\n"),
    ] {
        let abs = root.join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let mut cg = CodeGraph::init_and_index(root.to_str().unwrap(), None).unwrap();
    assert_eq!(import_edges_of(&cg), ["public/index.php -> public/inc/a.php"]);
    fs::write(root.join("codegraph.json"), "{\"webRoot\": \".\"}\n").unwrap();
    cg.index_all(&IndexOptions::default(), None, None).unwrap();
    assert_eq!(import_edges_of(&cg), ["public/index.php -> inc/a.php"]);
    cg.sync(&IndexOptions::default(), None).unwrap();
    assert_eq!(import_edges_of(&cg), ["public/index.php -> inc/a.php"]);
}
