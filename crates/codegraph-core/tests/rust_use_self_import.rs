//! A Rust `use` whose path starts with the name it brings in (upstream 73cd6e48, #3611).
//! rustfmt's import-sorting test `tests/source/imports/imports_granularity_crate.rs` writes `use a::{c,d,b};`, `use a::{d, e, b, a, f};`, `use g::a;`, `use h::{a};`: the module `a` is whatever the `use`s binding `a` walk to, and each of them starts with `a`. The lookup followed every such `use` again at every step down to its depth cut, so the work was the number of those `use`s to the eighth power, and indexing rustfmt never ended. Each shape is one way to start that loop. At one to three lines each builds the graph pinned for it; at two hundred it indexes at all, and builds the same graph, one line at a time. None of them is a program that compiles: no `mod` declares `a`, so the call of it reaches nothing.
use codegraph_core::CodeGraph;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

const MANIFEST: &str = "[package]\nname = \"repro\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const OTHER: &str = "pub fn a() {}\npub fn b() {}\n";
const LIB: &str = "src/lib.rs";
/// Lines enough that the loop could not finish: upstream, eight `use a::a;` took 22 s before the
/// fix, and each line more nearly tripled it.
const LARGE: usize = 200;
/// What a large shape is given: the fixed lookups take well under a second in a release build,
/// and these tests run in a debug one.
const LARGE_LIMIT: Duration = Duration::from_secs(60);

/// The graph as the database holds it, each list sorted.
#[derive(Debug, PartialEq)]
struct Graph {
    /// `calls` edges, `<file>:<qualified name> -> <file>:<qualified name>`.
    calls: Vec<String>,
    /// `imports` edges, `<file>:<line> -> <file>:<qualified name>`.
    imports: Vec<String>,
    /// Unresolved references, `<file>:<line>:<name>`.
    refs: Vec<String>,
}

fn graph(mut calls: Vec<String>, mut imports: Vec<String>, mut refs: Vec<String>) -> Graph {
    calls.sort();
    imports.sort();
    refs.sort();
    Graph { calls, imports, refs }
}

/// Indexes `files` in a new project and reads its graph; panics if the index takes over `limit`.
fn index(files: &[(String, String)], manifest: bool, limit: Duration) -> Graph {
    let root = tempfile::tempdir().unwrap();
    let mut all: Vec<(String, String)> = files.to_vec();
    if manifest {
        all.push(("Cargo.toml".into(), MANIFEST.into()));
    }
    for (rel, text) in &all {
        let dest = root.path().join(rel);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest, text).unwrap();
    }
    let dir = root.path().to_str().unwrap().to_string();
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let indexed = CodeGraph::init_and_index(&dir, None).map(drop).map_err(|e| e.to_string());
        let _ = done.send(indexed);
    });
    match finished.recv_timeout(limit) {
        Ok(Ok(())) => {}
        Ok(Err(error)) => panic!("the index failed: {error}"),
        Err(_) => panic!("the index did not finish within {limit:?}"),
    }
    graph_of(root.path())
}

fn graph_of(root: &Path) -> Graph {
    let db = rusqlite::Connection::open_with_flags(
        root.join(".codegraphV").join("codegraph.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let label = |file: String, name: String, kind: String| {
        if kind == "file" {
            format!("{file}:")
        } else {
            format!("{file}:{name}")
        }
    };
    let mut calls = Vec::new();
    let mut imports = Vec::new();
    let mut edges = db
        .prepare(
            "SELECT e.kind, e.line, s.file_path, s.qualified_name, s.kind, t.file_path, t.qualified_name, t.kind \
             FROM edges e JOIN nodes s ON s.id = e.source JOIN nodes t ON t.id = e.target",
        )
        .unwrap();
    let rows = edges
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<i64>>(1)?,
                (r.get(2)?, r.get(3)?, r.get(4)?),
                (r.get(5)?, r.get(6)?, r.get(7)?),
            ))
        })
        .unwrap();
    for row in rows {
        let (kind, line, (sf, sn, sk), (tf, tn, tk)) = row.unwrap();
        match kind.as_str() {
            "calls" => calls.push(format!("{} -> {}", label(sf, sn, sk), label(tf, tn, tk))),
            "imports" => imports.push(format!("{sf}:{} -> {}", line.unwrap_or(0), label(tf, tn, tk))),
            _ => {}
        }
    }
    let mut refs_query = db.prepare("SELECT file_path, line, reference_name FROM unresolved_refs").unwrap();
    let refs = refs_query
        .query_map([], |r| {
            Ok(format!("{}:{}:{}", r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    graph(calls, imports, refs)
}

fn lines(from: usize, to: usize, step: usize) -> Vec<usize> {
    (from..=to).step_by(step).collect()
}

fn at(lines: Vec<usize>, f: impl Fn(usize) -> String) -> Vec<String> {
    lines.into_iter().map(f).collect()
}

/// The graph of a shape whose call reaches nothing. @param call: the call, `<file>:<line>:<name>`; @param imports: the `imports` edges; @param refs: the other unresolved references.
fn no_call(call: String, imports: Vec<String>, mut refs: Vec<String>) -> Graph {
    refs.push(call);
    graph(Vec::new(), imports, refs)
}

fn lib(text: String) -> Vec<(String, String)> {
    vec![(LIB.into(), text), ("src/other.rs".into(), OTHER.into())]
}

struct Shape {
    files: fn(usize) -> Vec<(String, String)>,
    graph: fn(usize) -> Graph,
}

/// `n` lines of `use a::a;`. @param n: how often the lines are repeated.
const USE_A_A: Shape = Shape {
    files: |n| lib(format!("{}\npub fn f() {{ a(); }}\n", "use a::a;\n".repeat(n))),
    graph: |n| {
        no_call(
            format!("{LIB}:{}:a", n + 2),
            at(lines(1, n, 1), |l| format!("{LIB}:{l} -> src/other.rs:a")),
            at(lines(1, n, 1), |l| format!("{LIB}:{l}:a::a")),
        )
    },
};

/// Two names passing each other on: `use a::b; use b::a;`. @param n: how often the lines are repeated.
const PASSING: Shape = Shape {
    files: |n| lib(format!("{}\npub fn f() {{ a(); }}\n", "use a::b;\nuse b::a;\n".repeat(n))),
    graph: |n| {
        let mut imports = at(lines(1, 2 * n, 2), |l| format!("{LIB}:{l} -> src/other.rs:a"));
        imports.extend(at(lines(2, 2 * n, 2), |l| format!("{LIB}:{l} -> src/other.rs:b")));
        let mut refs = at(lines(1, 2 * n, 2), |l| format!("{LIB}:{l}:a::b"));
        refs.extend(at(lines(2, 2 * n, 2), |l| format!("{LIB}:{l}:b::a")));
        no_call(format!("{LIB}:{}:a", 2 * n + 2), imports, refs)
    },
};

/// A glob beside each: `use a::*; use a::a;`. @param n: how often the lines are repeated.
const GLOB: Shape = Shape {
    files: |n| lib(format!("{}\npub fn f() {{ a(); }}\n", "use a::*;\nuse a::a;\n".repeat(n))),
    graph: |n| {
        no_call(
            format!("{LIB}:{}:a", 2 * n + 2),
            at(lines(2, 2 * n, 2), |l| format!("{LIB}:{l} -> src/other.rs:a")),
            at(lines(2, 2 * n, 2), |l| format!("{LIB}:{l}:a::a")),
        )
    },
};

/// A pub glob beside each: `pub use a::*; pub use a::a;`. @param n: how often the lines are repeated.
const PUB_GLOB: Shape = Shape {
    files: |n| lib(format!("{}\npub fn f() {{ a(); }}\n", "pub use a::*;\npub use a::a;\n".repeat(n))),
    graph: GLOB.graph,
};

/// Inside an inline `mod m { … }`. @param n: how often the lines are repeated.
const INLINE: Shape = Shape {
    files: |n| lib(format!("pub mod m {{\n{}\n    pub fn f() {{ a(); }}\n}}\n", "    use a::a;\n".repeat(n))),
    graph: |n| {
        no_call(
            format!("{LIB}:{}:a", n + 3),
            at(lines(2, n + 1, 1), |l| format!("{LIB}:{l} -> src/other.rs:a")),
            at(lines(2, n + 1, 1), |l| format!("{LIB}:{l}:a::a")),
        )
    },
};

/// Through `self::`: `use self::a::a;`. @param n: how often the lines are repeated.
const SELF: Shape = Shape {
    files: |n| lib(format!("{}\npub fn f() {{ a(); }}\n", "use self::a::a;\n".repeat(n))),
    graph: |n| {
        let mut refs = at(lines(1, n, 1), |l| format!("{LIB}:{l}:self"));
        refs.extend(at(lines(1, n, 1), |l| format!("{LIB}:{l}:self::a::a")));
        no_call(format!("{LIB}:{}:a", n + 2), vec![], refs)
    },
};

/// Through `crate::`: `use crate::a::a;`. @param n: how often the lines are repeated.
const CRATE: Shape = Shape {
    files: |n| lib(format!("{}\npub fn f() {{ a(); }}\n", "use crate::a::a;\n".repeat(n))),
    graph: |n| {
        let mut refs = at(lines(1, n, 1), |l| format!("{LIB}:{l}:crate"));
        refs.extend(at(lines(1, n, 1), |l| format!("{LIB}:{l}:crate::a::a")));
        no_call(format!("{LIB}:{}:a", n + 2), vec![], refs)
    },
};

/// Through `super::` from an inline module: `use super::m::a::b; use super::m::a;`. @param n: how often the lines are repeated.
const SUPER: Shape = Shape {
    files: |n| {
        lib(format!(
            "pub mod m {{\n{}\n    pub fn f() {{ b(); }}\n}}\n",
            "    use super::m::a::b;\n    use super::m::a;\n".repeat(n)
        ))
    },
    graph: |n| {
        let mut refs = at(lines(2, 2 * n + 1, 1), |l| format!("{LIB}:{l}:super"));
        refs.extend(at(lines(3, 2 * n + 1, 2), |l| format!("{LIB}:{l}:super::m::a")));
        refs.extend(at(lines(2, 2 * n, 2), |l| format!("{LIB}:{l}:super::m::a::b")));
        no_call(format!("{LIB}:{}:b", 2 * n + 3), vec![], refs)
    },
};

/// A `#[cfg]` pair of `#[path]` files that pass the name back through the pair. @param n: how often the lines are repeated.
const CFG_PATHS: Shape = Shape {
    files: |n| {
        let body = format!("{}use super::imp::a::b;\npub fn f() {{ b(); }}\n", "use super::imp::a;\n".repeat(n));
        vec![
            (
                LIB.into(),
                "#[cfg(unix)]\n#[path = \"u.rs\"]\nmod imp;\n#[cfg(not(unix))]\n#[path = \"w.rs\"]\nmod imp;\n".into(),
            ),
            ("src/u.rs".into(), body.clone()),
            ("src/w.rs".into(), body),
            ("src/other.rs".into(), OTHER.into()),
        ]
    },
    graph: |n| {
        let mut refs = Vec::new();
        for file in ["src/u.rs", "src/w.rs"] {
            refs.extend(at(lines(1, n + 1, 1), |l| format!("{file}:{l}:super")));
            refs.extend(at(lines(1, n, 1), |l| format!("{file}:{l}:super::imp::a")));
            refs.push(format!("{file}:{}:super::imp::a::b", n + 1));
        }
        refs.push(format!("src/u.rs:{}:b", n + 2));
        no_call(format!("src/w.rs:{}:b", n + 2), vec![], refs)
    },
};

/// A `#[cfg]` pair of `use a::a;`. @param n: how often the lines are repeated.
const CFG_USES: Shape = Shape {
    files: |n| {
        lib(format!(
            "{}\npub fn f() {{ a(); }}\n",
            "#[cfg(unix)]\nuse a::a;\n#[cfg(not(unix))]\nuse a::a;\n".repeat(n)
        ))
    },
    graph: |n| {
        no_call(
            format!("{LIB}:{}:a", 4 * n + 2),
            at(lines(2, 4 * n, 2), |l| format!("{LIB}:{l} -> src/other.rs:a")),
            at(lines(2, 4 * n, 2), |l| format!("{LIB}:{l}:a::a")),
        )
    },
};

/// A ring of renames: `pub use x as y; pub use y as x;`. @param n: how often the lines are repeated.
const RING: Shape = Shape {
    files: |n| {
        lib(format!(
            "{}use x::a;\npub fn f() {{ a(); }}\n",
            "pub use x as y;\npub use y as x;\n".repeat(n)
        ))
    },
    graph: |n| {
        let last = 2 * n + 1;
        no_call(format!("{LIB}:{}:a", last + 1), vec![], vec![format!("{LIB}:{last}:x"), format!("{LIB}:{last}:x::a")])
    },
};

/// n = 1, 2, 3 build the graph pinned for them. @param shape: the shape.
fn small(shape: &Shape) {
    for n in 1..=3 {
        let built = index(&(shape.files)(n), true, LARGE_LIMIT);
        assert_eq!(built, (shape.graph)(n), "n = {n}");
    }
}

/// `LARGE` lines index, and build the same graph, one line at a time.
fn large(shape: &Shape) {
    let built = index(&(shape.files)(LARGE), true, LARGE_LIMIT);
    assert_eq!(built, (shape.graph)(LARGE));
}

macro_rules! shape_tests {
    ($($small:ident, $large:ident: $shape:expr;)+) => {
        $(
            #[test]
            fn $small() {
                small(&$shape);
            }

            #[test]
            fn $large() {
                large(&$shape);
            }
        )+
    };
}

shape_tests! {
    use_a_a_small, use_a_a_large: USE_A_A;
    passing_small, passing_large: PASSING;
    glob_small, glob_large: GLOB;
    pub_glob_small, pub_glob_large: PUB_GLOB;
    inline_small, inline_large: INLINE;
    self_small, self_large: SELF;
    crate_small, crate_large: CRATE;
    super_small, super_large: SUPER;
    cfg_paths_small, cfg_paths_large: CFG_PATHS;
    cfg_uses_small, cfg_uses_large: CFG_USES;
    ring_small, ring_large: RING;
}

#[test]
fn rustfmts_imports_granularity_crate_file_on_its_own_indexes() {
    // The `use`s of that file that name `a`, `b`, `g`, `h`, `k`, `l` through paths that start
    // with them.
    let file = [
        "use a::{c,d,b};",
        "use a::{d, e, b, a, f};",
        "use a::{f, g, c};",
        "#[doc(hidden)]",
        "use a::b;",
        "use a::c;",
        "use a::d;",
        "use a::{c, d, e};",
        "use foo::{a, b, c};",
        "use a::{b::{c::*}};",
        "use a::{b::{c::d}};",
        "use f::{self, b};",
        "use g::a;",
        "use g::{self, b};",
        "use h::{a};",
        "use i::a::{self};",
        "use {k::{a, b}, l::{a, b}};",
        "use b::{f::g, h::{i, j}};",
        "use b::u::{a, b};",
        "use b::t::{a, b};",
        "",
    ]
    .join("\n");
    let built = index(&[("imports_granularity_crate.rs".into(), file)], false, LARGE_LIMIT);
    // No item in the project is named by any of them: every one stays unresolved, nothing links.
    assert_eq!(built.calls, Vec::<String>::new());
    assert_eq!(built.imports, Vec::<String>::new());
    for expected in [
        "imports_granularity_crate.rs:2:a",
        "imports_granularity_crate.rs:13:g::a",
        "imports_granularity_crate.rs:15:h::a",
    ] {
        assert!(built.refs.iter().any(|r| r == expected), "{expected} in {:?}", built.refs);
    }
}
