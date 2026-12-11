//! The language batch of the upstream wave: Python, PHP, Swift/Objective-C, C#, Kotlin, Java, Go,
//! Ruby, C++ and Dart. One module per upstream commit, ported from that commit's own vitest file
//! (`__tests__/<name>.test.ts` as the commit leaves it), one file per language under
//! `tests/lang_wave/`, so the batch is one test binary.
//!
//! Upstream runs some files on two parser backends (native kernel, wasm); Rust has one, so each
//! such case runs once. Upstream's kernel-parity files (`kernel-<lang>-parity.test.ts`) compare
//! those two backends and have no Rust counterpart.
#![allow(clippy::needless_raw_string_hashes)]

use codegraph_core::CodeGraph;
use codegraph_types::{Edge, EdgeKind, Node, NodeKind};
use std::fs;
use std::path::Path;

#[path = "lang_wave/python.rs"]
mod python;
#[path = "lang_wave/php.rs"]
mod php;
#[path = "lang_wave/swift.rs"]
mod swift;
#[path = "lang_wave/csharp.rs"]
mod csharp;
#[path = "lang_wave/kotlin.rs"]
mod kotlin;
#[path = "lang_wave/java.rs"]
mod java;
#[path = "lang_wave/go.rs"]
mod go;
#[path = "lang_wave/ruby.rs"]
mod ruby;
#[path = "lang_wave/cpp.rs"]
mod cpp;

/// An indexed temporary project.
pub struct Project {
    pub cg: CodeGraph,
    pub root: tempfile::TempDir,
}

pub fn write(dir: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

pub fn index(files: &[(&str, &str)]) -> Project {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), files);
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    Project { cg, root }
}

/// Lines joined with `\n`, as upstream's `[...].join('\n')`.
pub fn lines(v: &[&str]) -> String {
    v.join("\n")
}

pub fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

impl Project {
    pub fn node_of(&self, id: &str) -> Node {
        self.cg.get_node(id).unwrap().expect("edge end")
    }

    pub fn out(&self, id: &str, kinds: &[EdgeKind]) -> Vec<Edge> {
        self.cg.get_outgoing_edges(id).unwrap().into_iter().filter(|e| kinds.contains(&e.kind)).collect()
    }

    pub fn incoming(&self, id: &str, kinds: &[EdgeKind]) -> Vec<Edge> {
        self.cg.get_incoming_edges(id).unwrap().into_iter().filter(|e| kinds.contains(&e.kind)).collect()
    }

    pub fn by_kinds(&self, kinds: &[NodeKind]) -> Vec<Node> {
        kinds.iter().flat_map(|k| self.cg.get_nodes_by_kind(*k).unwrap()).collect()
    }

    pub fn in_file(&self, file: &str) -> Vec<Node> {
        self.cg.get_nodes_by_file(file).unwrap()
    }

    /// The one function or method with this qualified name.
    pub fn routine(&self, qualified: &str) -> Node {
        let found: Vec<Node> =
            self.by_kinds(&[NodeKind::Function, NodeKind::Method]).into_iter().filter(|n| n.qualified_name == qualified).collect();
        assert_eq!(found.len(), 1, "{qualified} should be indexed once: {found:?}");
        found.into_iter().next().unwrap()
    }

    /// `qualifiedName@file` at the other end of a node's edges of `kind`, sorted.
    pub fn ends(&self, id: &str, kind: EdgeKind, incoming: bool) -> Vec<String> {
        let edges = if incoming { self.incoming(id, &[kind]) } else { self.out(id, &[kind]) };
        let mut out: Vec<String> = edges
            .into_iter()
            .map(|e| self.node_of(if incoming { &e.source } else { &e.target }))
            .map(|n| format!("{}@{}", n.qualified_name, n.file_path))
            .collect();
        out.sort();
        out
    }

    /// The `calls` edges out of the function or method with this qualified name, as `name@file`.
    pub fn callees(&self, qualified: &str) -> Vec<String> {
        self.ends(&self.routine(qualified).id, EdgeKind::Calls, false)
    }

    /// `caller -> file:qualifiedName` for every `calls` edge out of `file`, sorted.
    pub fn calls_from_file(&self, file: &str) -> Vec<String> {
        let mut out = Vec::new();
        for n in self.in_file(file) {
            for e in self.out(&n.id, &[EdgeKind::Calls]) {
                let t = self.node_of(&e.target);
                out.push(format!("{} -> {}:{}", n.name, t.file_path, t.qualified_name));
            }
        }
        out.sort();
        out
    }
}
