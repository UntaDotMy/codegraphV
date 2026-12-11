//! A Rust path whose first segment is a module that a glob `use` brings in (`gzip::write()` in a
//! `mod tests { use super::*; }` whose parent declares `pub mod gzip;`) walks to that module, as
//! Rust looks the name up: the module's own items, then its `use`s, then its globs. A glob sees
//! everything of a module it is written inside (`use super::*`), and only the `pub` part of any
//! other. A `use` written in a function binds the module there alone, ahead of the file's own
//! (upstream 1ddbe699, their #3334 / issue #3253).
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn index(files: &[(&str, &str)], manifest: &str) -> (tempfile::TempDir, CodeGraph) {
    let root = tempfile::tempdir().unwrap();
    let cargo = format!("[package]\nname = \"repro\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{manifest}");
    let all = std::iter::once(("Cargo.toml", cargo.as_str())).chain(files.iter().copied());
    for (relative, content) in all {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    (root, cg)
}

/// The `calls` targets of function `func` in `file`, as `<file>:<qualified name>`, sorted.
fn calls_of(cg: &CodeGraph, file: &str, func: &str) -> Vec<String> {
    let nodes = cg.store().get_nodes_by_file(file).unwrap();
    let node = nodes
        .iter()
        .find(|n| n.name == func && matches!(n.kind, NodeKind::Function | NodeKind::Method))
        .unwrap_or_else(|| panic!("missing {file}:{func}"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&node.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| {
            let t = cg.get_node(&e.target).unwrap().unwrap();
            format!("{}:{}", t.file_path, t.qualified_name)
        })
        .collect();
    out.sort();
    out
}

const GZIP: &str = "pub fn read() -> u8 {\n    1\n}\n\npub fn write() {}\n";

#[test]
fn links_gzip_write_in_an_inline_mod_tests_whose_use_super_brings_the_module_in() {
    let (_root, cg) = index(
        &[
            ("src/lib.rs", "pub mod store;\n"),
            (
                "src/store/mod.rs",
                "pub mod gzip;

pub fn load() -> u8 {
    gzip::read()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes() {
        gzip::write();
        let _ = load();
    }
}
",
            ),
            ("src/store/gzip.rs", GZIP),
        ],
        "",
    );
    assert_eq!(calls_of(&cg, "src/store/mod.rs", "load"), ["src/store/gzip.rs:read"]);
    assert_eq!(calls_of(&cg, "src/store/mod.rs", "writes"), ["src/store/gzip.rs:write", "src/store/mod.rs:load"]);
    cg.close();
}

#[test]
fn links_it_from_a_test_module_in_a_file_of_its_own_from_a_private_module_and_through_an_inline_module() {
    let (_root, cg) = index(
        &[
            ("src/lib.rs", "pub mod store;\n"),
            (
                "src/store/mod.rs",
                "mod gzip;

pub mod helper {
    pub fn run() {}
}

#[cfg(test)]
mod tests;
",
            ),
            ("src/store/gzip.rs", GZIP),
            (
                "src/store/tests.rs",
                "use super::*;

#[test]
fn writes_from_file() {
    gzip::write();
    helper::run();
}
",
            ),
        ],
        "",
    );
    assert_eq!(calls_of(&cg, "src/store/tests.rs", "writes_from_file"), ["src/store/gzip.rs:write", "src/store/mod.rs:run"]);
    cg.close();
}

#[test]
fn links_it_through_a_glob_of_another_module_but_only_to_what_that_module_makes_public() {
    // `hidden` here is the dependency crate: store's private module is not what
    // `use crate::store::*` passes on.
    let (_root, cg) = index(
        &[
            ("src/lib.rs", "pub mod store;\npub mod other;\n"),
            ("src/store/mod.rs", "pub mod gzip;\nmod hidden;\n"),
            ("src/store/gzip.rs", GZIP),
            ("src/store/hidden.rs", "pub fn reveal() {}\n"),
            (
                "src/other.rs",
                "use crate::store::*;

pub fn outside() {
    gzip::write();
    hidden::reveal();
}
",
            ),
        ],
        "\n[dependencies]\nhidden = \"1\"\n",
    );
    assert_eq!(calls_of(&cg, "src/other.rs", "outside"), ["src/store/gzip.rs:write"]);
    cg.close();
}

#[test]
fn links_a_module_a_use_inside_the_function_binds_ahead_of_the_file_s_own_use_of_that_name() {
    let (_root, cg) = index(
        &[
            ("src/lib.rs", "pub mod a;\npub mod b;\npub mod store;\npub mod c;\n"),
            ("src/a.rs", "pub fn write() {}\n"),
            ("src/b.rs", "pub fn write() {}\n"),
            ("src/store/mod.rs", "pub mod gzip;\n"),
            ("src/store/gzip.rs", GZIP),
            (
                "src/c.rs",
                "use crate::a as m;

pub fn explicit() {
    use crate::store::gzip;
    gzip::write();
}

pub fn shadowed() {
    use crate::b as m;
    m::write();
}

pub fn file_level() {
    m::write();
}
",
            ),
        ],
        "",
    );
    assert_eq!(calls_of(&cg, "src/c.rs", "explicit"), ["src/store/gzip.rs:write"]);
    assert_eq!(calls_of(&cg, "src/c.rs", "shadowed"), ["src/b.rs:write"]);
    assert_eq!(calls_of(&cg, "src/c.rs", "file_level"), ["src/a.rs:write"]);
    cg.close();
}

#[test]
fn ends_a_walk_through_modules_that_glob_each_other_and_links_nothing_a_glob_does_not_bring_in() {
    let (_root, cg) = index(
        &[
            ("src/lib.rs", "pub mod store;\n"),
            (
                "src/store/mod.rs",
                "pub use self::inner::*;

pub mod inner {
    pub use super::*;

    pub fn run() {
        missing::call();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing() {
        absent::call();
    }
}
",
            ),
        ],
        "",
    );
    assert_eq!(calls_of(&cg, "src/store/mod.rs", "run"), Vec::<String>::new());
    assert_eq!(calls_of(&cg, "src/store/mod.rs", "nothing"), Vec::<String>::new());
    cg.close();
}
