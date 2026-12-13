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

/// Every unresolved reference from `function`'s node — its body and its
/// signature's type annotations alike — as `kind name`, sorted: a multiset,
/// so duplicates count.
fn refs_from(source: &str, function: &str) -> Vec<String> {
    let result = extract_source("src/de.rs", source, Language::Rust).expect("extract");
    let ids: Vec<String> = result.nodes.iter().filter(|n| n.name == function).map(|n| n.id.clone()).collect();
    assert!(!ids.is_empty(), "no `{function}` in {:?}", result.nodes.iter().map(|n| &n.name).collect::<Vec<_>>());
    let mut out: Vec<String> = result
        .unresolved_references
        .iter()
        .filter(|r| ids.contains(&r.from_node_id))
        .map(|r| format!("{} {}", r.reference_kind.as_str(), r.reference_name))
        .collect();
    out.sort();
    out
}

#[test]
fn bare_imported_macros_that_evaluate_their_arguments_are_read() {
    // tokio_test's assert_* macros, std's ready! re-exported, and rusqlite's
    // params! are all imported bare: none is declared in the file, and each
    // argument list parses as expressions.
    let source = "fn run(tx: T, x: X) {\n    assert_ok!(tx.send(x));\n    ready!(poll_it());\n    params![crate::now_ms()];\n}\n";
    let calls = calls_from(source, "run");
    assert!(calls.contains(&"tx.send".to_string()), "calls: {calls:?}");
    assert!(calls.contains(&"poll_it".to_string()), "calls: {calls:?}");
    assert!(calls.contains(&"crate::now_ms".to_string()), "calls: {calls:?}");
}

#[test]
fn nested_macros_do_not_duplicate_calls() {
    let source = "fn run() {\n    assert_eq!(tri!(f()), 1);\n    tri!(assert_eq!(g(), 1));\n}\n";
    let calls = calls_from(source, "run");
    assert_eq!(calls.iter().filter(|c| *c == "f").count(), 1, "calls: {calls:?}");
    assert_eq!(calls.iter().filter(|c| *c == "g").count(), 1, "calls: {calls:?}");
}

#[test]
fn function_values_and_variant_paths_in_arguments_are_read() {
    let source = "fn run(x: X) {\n    tri!(x.map_err(Error::io));\n    tri!(x == State::First);\n}\n";
    let refs = refs_from(source, "run");
    assert!(refs.contains(&"calls x.map_err".to_string()), "refs: {refs:?}");
    assert!(refs.contains(&"function_ref Error::io".to_string()), "refs: {refs:?}");
    assert!(refs.contains(&"references State".to_string()), "refs: {refs:?}");
}

#[test]
fn a_closure_in_macro_arguments_is_read() {
    let source = "fn run(v: V) {\n    params![v.map(|e| f(e))];\n}\n";
    let calls = calls_from(source, "run");
    assert!(calls.contains(&"v.map".to_string()), "calls: {calls:?}");
    assert!(calls.contains(&"f".to_string()), "calls: {calls:?}");
}

#[test]
fn delimiter_and_path_asymmetry_is_pinned() {
    // A `{..}` body is never read on the parse, a bare `join!` is (its tuple
    // parses) though `tokio::join!` is not, and a DSL body does not parse.
    let braced = "fn run() {\n    tri!{f()}\n}\n";
    assert!(!calls_from(braced, "run").contains(&"f".to_string()));
    let joined = "fn run() {\n    join!(f(), g());\n}\n";
    let calls = calls_from(joined, "run");
    assert!(calls.contains(&"f".to_string()) && calls.contains(&"g".to_string()), "calls: {calls:?}");
    let selected = "fn run() {\n    select!(v = rx.recv() => handle(v));\n}\n";
    let calls = calls_from(selected, "run");
    assert!(!calls.iter().any(|c| c.ends_with("handle") || c.ends_with("recv")), "calls: {calls:?}");
}

#[test]
fn standard_macros_that_never_evaluate_are_not_read() {
    let source = "fn run() {\n    concat!(f());\n    env!(g());\n    include_str!(h());\n}\n";
    let calls = calls_from(source, "run");
    assert!(calls.is_empty(), "calls: {calls:?}");
}

#[test]
fn declared_macro_path_rules_hold() {
    // Declared to take code: read bare and through crate::/self::, never
    // through another crate's path. Declared to drop its arguments: not read
    // even through crate::.
    let source = "macro_rules! wrap {\n    ($e:expr) => { $e };\n}\nmacro_rules! keep {\n    ($t:tt) => {};\n}\nfn go() {\n    other::wrap!(f());\n    crate::wrap!(g());\n    self::wrap!(h());\n    crate::keep!(run_it());\n}\n";
    let calls = calls_from(source, "go");
    assert!(!calls.contains(&"f".to_string()), "calls: {calls:?}");
    assert!(calls.contains(&"g".to_string()), "calls: {calls:?}");
    assert!(calls.contains(&"h".to_string()), "calls: {calls:?}");
    assert!(!calls.contains(&"run_it".to_string()), "calls: {calls:?}");
}

#[test]
fn known_limits_of_the_parse_fallback_are_pinned() {
    // A macro declared in another file to drop its arguments is invisible
    // here, so its parseable arguments are read. Pinned so a future fix is a
    // deliberate change, not a silent one.
    let dropping = "fn go() {\n    keep!(run_it());\n}\n";
    assert!(calls_from(dropping, "go").contains(&"run_it".to_string()));
    // A pattern argument reads as a call of the variant: only matches! is
    // known to take a pattern.
    let pattern = "fn go(v: V) {\n    check!(v, Some(x));\n}\n";
    assert!(calls_from(pattern, "go").contains(&"Some".to_string()));
    // A logging macro's arguments may not evaluate in a release build; they
    // are read, as debug_assert!'s already were.
    let logging = "fn go() {\n    debug!(f());\n}\n";
    assert!(calls_from(logging, "go").contains(&"f".to_string()));
}

#[test]
fn arguments_that_cannot_yield_a_reference_yield_none() {
    // No nested (..)/{..} group, no ::, no nested [..] holding a name: the
    // scan can emit nothing, so the parse is skipped. The references must
    // stay exactly what the full scan produced: none. The parameters carry
    // builtin types so the signature contributes no type references of its
    // own to the empty assertion.
    for snippet in ["foo!(x)", "foo!(x.y)", "foo!(123)", "foo!(\"s\")", "pin!(fut)", "params![handler]", "foo!(handler)"] {
        let source = format!("fn handler() {{}}\nfn run(x: i32, fut: bool) {{\n    {snippet};\n}}\n");
        assert_eq!(refs_from(&source, "run"), Vec::<String>::new(), "{snippet}");
    }
}

#[test]
fn trigger_arguments_still_yield_their_references() {
    let array = "fn handler() {}\nfn run() {\n    foo!([handler]);\n}\n";
    assert!(refs_from(array, "run").contains(&"function_ref handler".to_string()));
    let grouped = "fn handler() {}\nfn run() {\n    foo!(([handler]));\n}\n";
    assert!(refs_from(grouped, "run").contains(&"function_ref handler".to_string()));
    let method = "fn run(x: X) {\n    foo!(x.run());\n}\n";
    assert!(calls_from(method, "run").contains(&"x.run".to_string()));
}

#[test]
fn the_fallback_scan_matches_the_standard_scan() {
    // Differential: for arguments that parse as expressions, reading them
    // through the fallback (foo!, prefilter and memo included) must yield
    // the same multiset of references as reading them through a standard
    // expression macro (assert!), which always scans.
    let snippets = [
        "f()",
        "f(handler)",
        "x.y()",
        "x",
        "x.y",
        "123",
        "[handler]",
        "([handler])",
        "handler",
        "(handler)",
        "crate::now_ms()",
        "x.map_err(Error::io)",
        "x == State::First",
        "State::First",
        "a::b::handler",
        "v.map(|e| f(e))",
        "|e| f(e)",
        "Foo { field: handler }",
        "x[0]",
        "x[handler]",
        "vec![handler]",
        "x.await",
    ];
    for snippet in snippets {
        let wrapped = |mac: &str| {
            format!("fn handler() {{}}\nfn run(x: X, v: V) {{\n    {mac}!({snippet});\n}}\n")
        };
        assert_eq!(refs_from(&wrapped("foo"), "run"), refs_from(&wrapped("assert"), "run"), "{snippet}");
    }
}

#[test]
fn the_memo_verdict_follows_the_argument_text_not_the_macro_name() {
    // One macro, code then DSL: the DSL call stays unread. The same code
    // text under another name is read again.
    let source = "fn run() {\n    foo!(f());\n    foo!(v = rx.recv() => handle(v));\n    bar!(f());\n}\n";
    let calls = calls_from(source, "run");
    assert_eq!(calls.iter().filter(|c| *c == "f").count(), 2, "calls: {calls:?}");
    assert!(!calls.contains(&"handle".to_string()), "calls: {calls:?}");
    // And DSL then code, so the first verdict cannot poison the second.
    let reversed = "fn run() {\n    foo!(v = rx.recv() => handle(v));\n    foo!(f());\n}\n";
    let calls = calls_from(reversed, "run");
    assert_eq!(calls.iter().filter(|c| *c == "f").count(), 1, "calls: {calls:?}");
    assert!(!calls.contains(&"handle".to_string()), "calls: {calls:?}");
    // A memoized verdict never deduplicates the references themselves.
    let mut repeated = String::from("fn run() {\n");
    for _ in 0..100 {
        repeated.push_str("    foo!(f());\n");
    }
    repeated.push_str("}\n");
    assert_eq!(calls_from(&repeated, "run").iter().filter(|c| *c == "f").count(), 100);
}

#[test]
fn the_memo_bound_clearing_changes_no_output() {
    // More distinct argument texts than the memo holds: it clears whole and
    // recomputes, and every call is still read exactly once. The names are
    // `call{i}`, never `f{i}`: `f32` and `f64` are primitive types, not
    // identifiers, so the scan reads no call from `foo!(f32())` or
    // `foo!(f64())` with or without the memo — naming them `f{i}` counts
    // 4,098, and the two missing are the test's miscount, not lost output.
    let mut source = String::from("fn run() {\n");
    for i in 0..4100 {
        source.push_str(&format!("    foo!(call{i}());\n"));
    }
    source.push_str("}\n");
    let calls = calls_from(&source, "run");
    assert_eq!(calls.len(), 4100);
    assert!(calls.contains(&"call0".to_string()) && calls.contains(&"call4099".to_string()));
}

#[test]
fn a_failed_parse_leaves_the_parser_ready_for_the_next_macro() {
    let source = "fn run() {\n    foo!(v = rx.recv() => handle(v));\n    tri!(f());\n    foo!(w = ry.recv() => handle(w));\n    bar!(g());\n}\n";
    let calls = calls_from(source, "run");
    assert!(calls.contains(&"f".to_string()) && calls.contains(&"g".to_string()), "calls: {calls:?}");
    assert!(!calls.contains(&"handle".to_string()), "calls: {calls:?}");
}

#[test]
fn extraction_is_the_same_cold_and_memo_warm() {
    let source = "fn handler() {}\nfn run(x: X) {\n    zzz_unique_macro!(x.map_err(Error::io));\n    zzz_unique_macro!(x.map_err(Error::io));\n    foo!([handler]);\n}\n";
    assert_eq!(refs_from(source, "run"), refs_from(source, "run"));
}
