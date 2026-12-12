//! Calls written inside a function-like macro's arguments.
//!
//! serde_json writes `tri!(self.ignore_value())` where other code writes
//! `self.ignore_value()?`, and declares `tri!` in `src/lib.rs`, away from the files that use it.
//! A macro's arguments are read as code when the macro is a standard expression macro, when the
//! file declares it to take code, or when they parse as Rust expressions and the macro is
//! written bare or through `crate::`/`self::`, so it could be this crate's own; a body only a
//! DSL reads (`select!`'s `=>` arms) does not parse, a macro from another crate (`other::tri!`)
//! is left alone even when its arguments parse, and the standard macros that never evaluate
//! their arguments (`stringify!`) are left alone.
use codegraph_extract::extract_source;
use codegraph_types::Language;

/// The names of the calls `function`'s body makes, sorted.
fn calls_from(source: &str, function: &str) -> Vec<String> {
    let result = extract_source("src/de.rs", source, Language::Rust).expect("extract");
    let ids: Vec<String> = result.nodes.iter().filter(|n| n.name == function).map(|n| n.id.clone()).collect();
    assert!(!ids.is_empty(), "no `{function}` in {:?}", result.nodes.iter().map(|n| &n.name).collect::<Vec<_>>());
    let mut out: Vec<String> = result
        .unresolved_references
        .iter()
        .filter(|r| ids.contains(&r.from_node_id) && r.reference_kind.as_str() == "calls")
        .map(|r| r.reference_name.clone())
        .collect();
    out.sort();
    out
}

#[test]
fn a_call_inside_a_macro_declared_in_another_file_is_a_call() {
    let plain = "struct De;\nimpl De {\n    fn deserialize_ignored_any(&mut self) -> Result<(), E> {\n        self.ignore_value()?;\n        Ok(())\n    }\n}\n";
    let wrapped = "struct De;\nimpl De {\n    fn deserialize_ignored_any(&mut self) -> Result<(), E> {\n        tri!(self.ignore_value());\n        Ok(())\n    }\n}\n";
    let expected = calls_from(plain, "deserialize_ignored_any");
    assert!(expected.iter().any(|c| c.ends_with("ignore_value")), "plain form: {expected:?}");
    assert_eq!(calls_from(wrapped, "deserialize_ignored_any"), expected);
}

#[test]
fn a_body_that_does_not_parse_as_expressions_is_not_read() {
    let source = "fn run() {\n    select!(v = rx.recv() => handle(v));\n}\n";
    let calls = calls_from(source, "run");
    assert!(!calls.iter().any(|c| c.ends_with("handle") || c.ends_with("recv")), "calls: {calls:?}");
}

#[test]
fn a_macro_that_never_evaluates_its_arguments_is_not_read() {
    let source = "fn name() -> &'static str {\n    stringify!(build())\n}\n";
    let calls = calls_from(source, "name");
    assert!(!calls.iter().any(|c| c.ends_with("build")), "calls: {calls:?}");
}

#[test]
fn a_macro_the_file_declares_to_drop_its_arguments_is_not_read() {
    let source = "macro_rules! keep {\n    ($t:tt) => {};\n}\nfn go() {\n    keep!(run());\n}\n";
    let calls = calls_from(source, "go");
    assert!(!calls.iter().any(|c| c.ends_with("run")), "calls: {calls:?}");
}

#[test]
fn a_macro_from_another_crate_is_not_read_even_when_its_arguments_parse() {
    let source = "struct De;\nimpl De {\n    fn deserialize_ignored_any(&mut self) -> Result<(), E> {\n        other::tri!(self.ignore_value());\n        Ok(())\n    }\n}\n";
    let calls = calls_from(source, "deserialize_ignored_any");
    assert!(!calls.iter().any(|c| c.ends_with("ignore_value")), "calls: {calls:?}");
}

#[test]
fn a_macro_of_this_crate_written_through_crate_is_read() {
    let plain = "struct De;\nimpl De {\n    fn deserialize_ignored_any(&mut self) -> Result<(), E> {\n        self.ignore_value()?;\n        Ok(())\n    }\n}\n";
    let wrapped = "struct De;\nimpl De {\n    fn deserialize_ignored_any(&mut self) -> Result<(), E> {\n        crate::tri!(self.ignore_value());\n        Ok(())\n    }\n}\n";
    let expected = calls_from(plain, "deserialize_ignored_any");
    assert!(expected.iter().any(|c| c.ends_with("ignore_value")), "plain form: {expected:?}");
    assert_eq!(calls_from(wrapped, "deserialize_ignored_any"), expected);
}
