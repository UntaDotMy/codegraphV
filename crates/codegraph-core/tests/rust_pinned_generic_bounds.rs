//! A Rust call through a `Pin` onto a type parameter (`reader.as_mut().poll_read(…)` on a
//! `Pin<&mut R>`, pin-project's `me.inner.as_mut().start_seek(…)` on a `#[pin] inner: W`) is to
//! the method the parameter's bounds declare, as a call on the parameter's own path is: tokio's
//! `BufWriter` under `impl<W: AsyncWrite + AsyncSeek>` calls `AsyncSeek::start_seek` (upstream
//! 2b5adb3a, #3315). It linked nothing.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::collections::BTreeSet;
use std::fs;

const SEEK: &str = "use std::ops::DerefMut;
use std::pin::Pin;

pub trait AsyncSeek {
    fn start_seek(self: Pin<&mut Self>, pos: u64) -> u8;
    fn poll_complete(self: Pin<&mut Self>) -> u64;
}

impl<P> AsyncSeek for Pin<P>
where
    P: DerefMut + Unpin,
    P::Target: AsyncSeek,
{
    fn start_seek(self: Pin<&mut Self>, pos: u64) -> u8 {
        0
    }

    fn poll_complete(self: Pin<&mut Self>) -> u64 {
        0
    }
}
";

const WRITE: &str = "use std::pin::Pin;

pub trait AsyncWrite {
    fn poll_flush(self: Pin<&mut Self>) -> u8;
}

pub trait Flush {
    fn poll_flush(self: Pin<&mut Self>) -> u8;
}

pub struct Sink;

impl AsyncWrite for Sink {
    fn poll_flush(self: Pin<&mut Self>) -> u8 {
        1
    }
}
";

const BUF_WRITER: &str = "use std::pin::Pin;

use crate::seek::AsyncSeek;
use crate::write::AsyncWrite;

pin_project_lite::pin_project! {
    pub struct BufWriter<W> {
        #[pin]
        inner: W,
        buf: Vec<u8>,
    }
}

impl<W: AsyncWrite + AsyncSeek> AsyncSeek for BufWriter<W> {
    fn start_seek(self: Pin<&mut Self>, pos: u64) -> u8 {
        0
    }

    fn poll_complete(self: Pin<&mut Self>) -> u64 {
        let mut me = self.project();
        me.inner.as_mut().start_seek(1);
        me.inner.as_mut().poll_complete()
    }
}
";

const COPY: &str = "use std::pin::Pin;

use crate::write::{AsyncWrite, Flush};

pub fn flush_all<W: AsyncWrite + ?Sized>(mut writer: Pin<&mut W>) -> u8 {
    writer.as_mut().poll_flush()
}

pub fn flush_where<W>(mut writer: Pin<&mut W>) -> u8
where
    W: AsyncWrite + Unpin,
{
    writer.as_mut().poll_flush()
}

pub fn unbounded<W>(mut writer: Pin<&mut W>) -> u8 {
    writer.as_mut().poll_flush()
}

pub fn ambiguous<W: AsyncWrite + Flush>(mut writer: Pin<&mut W>) -> u8 {
    writer.as_mut().poll_flush()
}
";

fn index() -> (tempfile::TempDir, CodeGraph) {
    let root = tempfile::tempdir().unwrap();
    let files = [
        ("Cargo.toml", "[package]\nname = \"rt\"\nversion = \"0.1.0\"\n"),
        ("src/lib.rs", "pub mod buf_writer;\npub mod copy;\npub mod seek;\npub mod write;\n"),
        ("src/seek.rs", SEEK),
        ("src/write.rs", WRITE),
        ("src/buf_writer.rs", BUF_WRITER),
        ("src/copy.rs", COPY),
    ];
    for (relative, content) in files {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    (root, cg)
}

/// What the calls on `line` of `file` link to, as `qualified_name@file:line`, sorted.
fn calls_at(cg: &CodeGraph, file: &str, line: u32) -> Vec<String> {
    let mut out = BTreeSet::new();
    for node in cg.store().get_nodes_by_file(file).unwrap() {
        for edge in cg.get_outgoing_edges(&node.id).unwrap() {
            if edge.kind != EdgeKind::Calls || edge.line != Some(line) {
                continue;
            }
            let target = cg.get_node(&edge.target).unwrap().unwrap();
            out.insert(format!("{}@{}:{}", target.qualified_name, target.file_path, target.start_line));
        }
    }
    out.into_iter().collect()
}

#[test]
fn is_the_method_the_bound_of_the_impl_around_it_declares_not_a_namesake_of_the_type_being_implemented() {
    let (_root, cg) = index();
    assert_eq!(calls_at(&cg, "src/buf_writer.rs", 21), ["AsyncSeek::start_seek@src/seek.rs:5"]);
    assert_eq!(calls_at(&cg, "src/buf_writer.rs", 22), ["AsyncSeek::poll_complete@src/seek.rs:6"]);
    cg.close();
}

#[test]
fn is_the_method_its_function_s_bound_declares_inline_or_in_a_where_clause() {
    let (_root, cg) = index();
    assert_eq!(calls_at(&cg, "src/copy.rs", 6), ["AsyncWrite::poll_flush@src/write.rs:4"]);
    assert_eq!(calls_at(&cg, "src/copy.rs", 13), ["AsyncWrite::poll_flush@src/write.rs:4"]);
    cg.close();
}

#[test]
fn is_nothing_with_no_bound_declaring_it_or_two_that_both_do() {
    let (_root, cg) = index();
    assert_eq!(calls_at(&cg, "src/copy.rs", 17), Vec::<String>::new());
    assert_eq!(calls_at(&cg, "src/copy.rs", 21), Vec::<String>::new());
    cg.close();
}
