//! Rust items declared inside a declarative or function-like macro.
//!
//! `pin_project! { pub struct Timeout<T> { .. } }` and tokio's `cfg_rt! { .. }` wrappers are
//! `macro_invocation` nodes whose body tree-sitter reports as an opaque `token_tree`
//! (verified with `tree_probe`: `(macro_invocation macro: (identifier) (token_tree ..))`).
//! The walker only recognised `struct_item`, so every item a macro wraps was invisible: 69 of the
//! 76 type declarations missing from tokio's index sat inside one. An attribute macro and a
//! `macro_rules!` definition are not items to recover, so they stay untouched.
use codegraph_extract::extract_source;
use codegraph_types::Language;

fn names_in(source: &str, kind: &str) -> Vec<String> {
    let result = extract_source("src/pin.rs", source, Language::Rust).expect("extract");
    result
        .nodes
        .into_iter()
        .filter(|n| n.kind.as_str() == kind)
        .map(|n| n.name)
        .collect()
}

/// `(name, start line)` of every node of `kind`, sorted.
fn lines_of(source: &str, kind: &str) -> Vec<(String, u32)> {
    let result = extract_source("src/pin.rs", source, Language::Rust).expect("extract");
    let mut out: Vec<(String, u32)> = result
        .nodes
        .into_iter()
        .filter(|n| n.kind.as_str() == kind)
        .map(|n| (n.name, n.start_line))
        .collect();
    out.sort();
    out
}

fn named(rows: &[(&str, u32)]) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = rows.iter().map(|(n, l)| (n.to_string(), *l)).collect();
    out.sort();
    out
}

#[test]
fn a_struct_inside_pin_project_is_indexed() {
    let source = "pin_project! {\n\
                  \x20   /// A future.\n\
                  \x20   pub struct Timeout<T> {\n\
                  \x20       #[pin] value: T,\n\
                  \x20   }\n\
                  }\n";
    let structs = names_in(source, "struct");
    assert_eq!(structs, vec!["Timeout".to_string()], "structs: {structs:?}");
}

#[test]
fn items_inside_a_cfg_macro_are_indexed() {
    let source = "cfg_rt! {\n\
                  \x20   pub struct Runtime {\n\
                  \x20       handle: Handle,\n\
                  \x20   }\n\
                  \x20   pub fn runtime() -> Runtime { Runtime { handle: Handle } }\n\
                  }\n";
    assert_eq!(names_in(source, "struct"), vec!["Runtime".to_string()]);
    let fns = names_in(source, "function");
    assert!(fns.contains(&"runtime".to_string()), "functions: {fns:?}");
}

#[test]
fn an_enum_inside_a_macro_is_indexed() {
    let source = "cfg_io_util! {\n\
                  \x20   pub enum Interest {\n\
                  \x20       Readable,\n\
                  \x20       Writable,\n\
                  \x20   }\n\
                  }\n";
    assert_eq!(names_in(source, "enum"), vec!["Interest".to_string()]);
}

#[test]
fn an_attribute_macro_on_an_item_does_not_hide_it() {
    let source = "#[derive(Debug)]\npub struct Visible {\n    a: u8,\n}\n";
    assert_eq!(names_in(source, "struct"), vec!["Visible".to_string()]);
}

#[test]
fn a_macro_rules_definition_declares_no_item() {
    // The body is a definition, not a use: nothing inside it is a real symbol.
    let source = "macro_rules! make {\n    ($name:ident) => { pub struct $name; };\n}\n";
    let structs = names_in(source, "struct");
    assert!(structs.is_empty(), "invented structs: {structs:?}");
}

#[test]
fn methods_inside_a_macro_in_an_impl_body_are_indexed() {
    // tokio 1.53.1 `src/net/tcp/listener.rs`: `impl TcpListener { cfg_not_wasip1! { pub async fn
    // bind .. } .. }`. An impl body holds items, so a macro there is in item position too.
    let source = "pub struct TcpListener;\n\
                  impl TcpListener {\n\
                  \x20   cfg_not_wasip1! {\n\
                  \x20       pub async fn bind(addr: u16) -> TcpListener { TcpListener }\n\
                  \x20       pub fn local_port(&self) -> u16 { 0 }\n\
                  \x20   }\n\
                  \x20   pub async fn accept(&self) -> u8 { 0 }\n\
                  }\n";
    assert_eq!(lines_of(source, "method"), named(&[("bind", 4), ("local_port", 5), ("accept", 7)]));
}

#[test]
fn a_method_in_a_macro_in_an_impl_in_a_macro_keeps_its_line() {
    // The impl is itself inside a file-level macro: the inner body's offsets are relative to the
    // outer body's slice.
    let source = "cfg_net! {\n\
                  \x20   pub struct TcpStream;\n\
                  \x20   impl TcpStream {\n\
                  \x20       cfg_not_wasip1! {\n\
                  \x20           pub async fn connect(addr: u16) -> TcpStream { TcpStream }\n\
                  \x20       }\n\
                  \x20   }\n\
                  }\n";
    assert_eq!(lines_of(source, "method"), named(&[("connect", 5)]));
    assert_eq!(names_in(source, "struct"), vec!["TcpStream".to_string()]);
}

#[test]
fn a_macro_in_an_impl_body_that_is_not_items_leaves_the_rest_recovered() {
    // `paste!`-style: the body begins with an item word but does not parse as items. Blanking it
    // would leave a file that no longer parses, which is then walked as written, and the
    // file-level `Runtime` recovered from `cfg_rt!` would be lost with it.
    let source = "cfg_rt! {\n\
                  \x20   pub struct Runtime;\n\
                  }\n\
                  impl Runtime {\n\
                  \x20   paste! {\n\
                  \x20       pub fn [<get_ value>](&self) -> u8 { 0 }\n\
                  \x20   }\n\
                  \x20   pub fn enter(&self) {}\n\
                  }\n";
    assert_eq!(names_in(source, "struct"), vec!["Runtime".to_string()]);
    assert_eq!(lines_of(source, "method"), named(&[("enter", 8)]));
}

#[test]
fn a_macro_inside_a_method_body_is_left_alone() {
    // Only item position: a function body is statements, so its macro is not unwrapped.
    let source = "pub struct Runtime;\n\
                  impl Runtime {\n\
                  \x20   pub fn enter(&self) {\n\
                  \x20       cfg_rt! {\n\
                  \x20           fn hidden() {}\n\
                  \x20       }\n\
                  \x20   }\n\
                  }\n";
    assert_eq!(lines_of(source, "method"), named(&[("enter", 3)]));
    let fns = names_in(source, "function");
    assert!(!fns.contains(&"hidden".to_string()), "functions: {fns:?}");
}

/// The nodes that name something a program can call or use, in the order of the file, as `kind name line`. @param source: the text of the file.
fn declared(source: &str) -> Vec<String> {
    let result = extract_source("src/pin.rs", source, Language::Rust).expect("extract");
    // @param kind: the kind of a node.
    let is_shown = |kind: &str| matches!(kind, "function" | "method" | "struct" | "enum" | "trait");
    let mut nodes: Vec<_> = result.nodes.into_iter().filter(|n| is_shown(n.kind.as_str())).collect();
    nodes.sort_by_key(|n| (n.start_line, n.start_column));
    nodes.iter().map(|n| format!("{} {} {}", n.kind.as_str(), n.name, n.start_line)).collect()
}

/// Items stand in a macro's braces in more ways than one after the other: in a trait, before what is no item, and in groups behind conditions or labels.
#[test]
fn items_are_found_wherever_a_macro_holds_them() {
    for (source, expected) in [
        ("pub trait Io {\n    cfg_net! {\n        fn local(&self) -> u8;\n    }\n}\n", vec!["trait Io 1", "method local 3"]),
        ("feature! {\n    pub fn on() {}\n    , rest\n}\n", vec!["function on 2"]),
        (
            "cfg_if::cfg_if! {\n    if #[cfg(unix)] {\n        pub fn open() {}\n    } else {\n        pub fn open() {}\n        pub struct Handle;\n    }\n}\n",
            vec!["function open 3", "function open 5", "struct Handle 6"],
        ),
        ("cfg_select! {\n    unix => {\n        pub fn open() {}\n    }\n    _ => {\n        pub fn close() {}\n    }\n}\n", vec!["function open 3", "function close 6"]),
    ] {
        assert_eq!(declared(source), expected, "{source}");
    }
}

/// A macro of the same file that names an item after a word in its call declares it there; what it names itself and what a macro of another file makes have no place to stand.
#[test]
fn what_a_files_own_macro_declares_stands_at_its_call() {
    let handler = "macro_rules! handler {\n    ($name:ident, $kind:ident) => {\n        pub fn $name() -> $crate::Route {\n            $crate::on($kind)\n        }\n    };\n}\n\nhandler!(get, GET);\nhandler!(post, POST);\n";
    assert_eq!(declared(handler), ["function get 9", "function post 10"]);
    let within = "pub struct Route;\nmacro_rules! chained {\n    ($name:ident) => {\n        pub fn $name(self) -> Self { self }\n    };\n}\nimpl Route {\n    chained!(get);\n}\n";
    assert_eq!(declared(within), ["struct Route 1", "method get 8"]);
    let own_words = "macro_rules! make {\n    () => {\n        pub fn made() {}\n    };\n}\nmake!();\n";
    assert_eq!(declared(own_words), Vec::<String>::new());
    assert_eq!(declared("elsewhere!(get, GET);\n"), Vec::<String>::new());
}

/// Every file of the library that comes with the program is read to its end, also where it is written as only the library may be (`final fn`, `pub impl(self) trait`).
#[test]
fn the_packed_library_is_read_whole() {
    use codegraph_extract::rust::{lex, library, parse};
    let files = library::files();
    assert!(files.len() > 500, "{} files", files.len());
    for (_, root) in library::ROOTS {
        assert!(files.iter().any(|(path, _)| path == root), "{root}");
    }
    // @param text: the text of a file.
    let is_cut = |text: &std::sync::Arc<str>| {
        let tokens = std::sync::Arc::new(lex::mended(text, 0));
        parse::parse(&tokens, tokens.run(), parse::Read::Items, true).fault != lex::NONE
    };
    let cut: Vec<&str> = files.iter().filter(|(_, text)| is_cut(text)).map(|(path, _)| path.as_str()).collect();
    assert!(cut.is_empty(), "{cut:?}");
}
