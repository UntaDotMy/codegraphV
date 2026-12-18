//! A Java text block is one `String` argument when an overload is picked, whatever
//! quotes, commas or parentheses its body holds.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("src/b/Sink.java", r#"package b;

public class Sink {
    public void show(Object value) {}
    public void show(int value) {}
    public void show(String value) {}
    public void pair(String first, int second) {}
    public void pair(String first, String second) {}
    public void pair(int first, String second) {}
    public void either(CharSequence value) {}
    public void either(java.io.Serializable value) {}
    private void hidden(String value) {}
    public void hidden(Object value) {}
}
"#),
    ("src/b/Caller.java", r#"package b;

public class Caller {
    private final Sink sink = new Sink();

    void plain() {
        sink.show("""
            hello
            """);
    }

    void quoted() {
        sink.show("""
            say "hi", there (now)
            """);
    }

    void joined() {
        sink.show("""
            body, (here)
            """ + "!");
    }

    void second() {
        sink.pair("key", """
            a, "b" (c)
            """);
    }

    void first() {
        sink.pair("""
            a, "b" (c)
            """, 7);
    }

    void longblock() {
        sink.show("""
            line 0 "q", (p)
            line 1 "q", (p)
            line 2 "q", (p)
            line 3 "q", (p)
            line 4 "q", (p)
            line 5 "q", (p)
            line 6 "q", (p)
            line 7 "q", (p)
            line 8 "q", (p)
            line 9 "q", (p)
            line 10 "q", (p)
            line 11 "q", (p)
            line 12 "q", (p)
            line 13 "q", (p)
            line 14 "q", (p)
            line 15 "q", (p)
            line 16 "q", (p)
            line 17 "q", (p)
            line 18 "q", (p)
            line 19 "q", (p)
            """);
    }

    void length() {
        sink.pair("""
            body
            """.length(), "key");
    }

    void supertypes() {
        sink.either("""
            body
            """);
    }

    void hidden() {
        sink.hidden("""
            body
            """);
    }

    void unknown(Library library) {
        library.show("""
            body
            """);
    }
}
"#),
];

/// @param cg — the indexed fixture; @param name — the calling method; @param only — the callee name.
/// @returns the parameter lists of the calls `name` makes to `only`, sorted.
fn called(cg: &CodeGraph, name: &str, only: &str) -> Vec<String> {
    let methods = cg.get_nodes_by_kind(NodeKind::Method).unwrap();
    let mut from = None;
    for n in &methods {
        if n.name == name && n.file_path == "src/b/Caller.java" {
            from = Some(n);
            break;
        }
    }
    let from = match from {
        Some(n) => n,
        None => panic!("no method {name}"),
    };
    let mut out: Vec<String> = Vec::new();
    for e in cg.get_outgoing_edges(&from.id).unwrap() {
        if e.kind != EdgeKind::Calls {
            continue;
        }
        if let Some(n) = cg.get_node(&e.target).unwrap() {
            if n.name == only {
                let sig = n.signature.unwrap_or_default();
                out.push(sig[sig.find('(').unwrap_or(0)..].to_string());
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_java_text_block_picks_the_string_overload() {
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in FILES {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    assert_eq!(called(&cg, "plain", "show"), ["(String value)"]);
    assert_eq!(called(&cg, "quoted", "show"), ["(String value)"]);
    assert_eq!(called(&cg, "joined", "show"), ["(String value)"]);
    assert_eq!(called(&cg, "longblock", "show"), ["(String value)"]);
    assert_eq!(called(&cg, "second", "pair"), ["(String first, String second)"]);
    assert_eq!(called(&cg, "first", "pair"), ["(String first, int second)"]);
    assert_eq!(called(&cg, "hidden", "hidden"), ["(Object value)"]);
    assert_eq!(called(&cg, "unknown", "show"), Vec::<String>::new());
    let length = called(&cg, "length", "pair");
    assert_eq!(length.len(), 1, "length: {length:?}");
    assert_ne!(length[0], "(String first, int second)", "length: {length:?}");
    let either = called(&cg, "supertypes", "either");
    assert_eq!(either.len(), 1, "either: {either:?}");
    assert!(either[0].contains("CharSequence") || either[0].contains("Serializable"), "either: {either:?}");
    cg.close();
}
