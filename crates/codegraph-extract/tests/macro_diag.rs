//! DIAGNOSTIC ONLY — contract tests for the PR #201 index counters +
//! ablation modes (`index-diagnostics`, never-merge branch). The whole file
//! is feature-gated: the default build compiles it to nothing and must stay
//! green, while the feature build runs these against the counters. In the
//! RED commit the counters are a zero stub and these fail by assertion; the
//! GREEN commit must pass them without weakening any assertion.
//!
//! Fixtures are synthetic only. Every mode must produce identical references
//! in identical order; counters must satisfy the accounting invariants in
//! `Counters::check_invariants` for the mode they ran under.
#![cfg(feature = "index-diagnostics")]

use codegraph_extract::extract_source;
use codegraph_extract::macro_diag::{self, Counters, Mode};
use codegraph_types::Language;

const MODES: [Mode; 4] = [
    Mode::Current,
    Mode::WithoutMemo,
    Mode::WithoutPrefilter,
    Mode::FreshParserPerCall,
];

/// Extract `source` cold under `mode` (counters, memo and capture reset
/// first, mode set once before extraction): the unresolved references in
/// emission order as `kind name line:column`, and the counters.
fn run(mode: Mode, source: &str) -> (Vec<String>, Counters) {
    macro_diag::reset();
    macro_diag::set_mode(mode);
    let result = extract_source("src/de.rs", source, Language::Rust).expect("extract");
    let refs = result
        .unresolved_references
        .iter()
        .map(|r| format!("{} {} {}:{}", r.reference_kind.as_str(), r.reference_name, r.line, r.column))
        .collect();
    let counters = macro_diag::snapshot();
    counters
        .check_invariants(mode)
        .unwrap_or_else(|e| panic!("{mode:?} invariants: {e}; counters {counters:?}"));
    (refs, counters)
}

fn calls(refs: &[String]) -> Vec<&str> {
    refs.iter()
        .filter_map(|r| r.strip_prefix("calls "))
        .map(|rest| rest.rsplit_once(' ').map(|(name, _)| name).unwrap_or(rest))
        .collect()
}

/// A one-way digest of a refs stream, standing in for the harness's SHA-256
/// global digest: the mutation test below proves a digest of this shape is
/// sensitive to one changed reference before any corpus digest is trusted.
fn digest(refs: &[String]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for r in refs {
        for b in r.bytes().chain(std::iter::once(0xff)) {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

#[test]
fn empty_and_candidate_free_files_count_nothing() {
    for source in ["", "fn run() {}\n", "fn handler() {}\nfn run(x: i32) { let _ = x; }\n"] {
        let (refs, counters) = run(Mode::Current, source);
        assert!(refs.is_empty(), "{source:?}: {refs:?}");
        assert_eq!(counters, Counters::default(), "{source:?}");
    }
}

#[test]
fn invocation_classes_and_delimiter_rejection_are_counted() {
    let source = "fn run() {\n    assert!(f());\n    stringify!(g());\n    other::tri!(h());\n    tri!{i()}\n    foo!(j());\n}\n";
    let (refs, c) = run(Mode::Current, source);
    assert_eq!(calls(&refs), ["f", "j"], "refs: {refs:?}");
    assert_eq!(c.invocations_total, 5);
    assert_eq!(c.class_standard, 1);
    assert_eq!(c.class_non_evaluating, 1);
    assert_eq!(c.class_not_own, 1);
    assert_eq!(c.class_fallback, 2);
    assert_eq!(c.candidates_total, 2);
    assert_eq!(c.delim_rejected, 1, "the braced tri! body is refused on delimiter");
    assert_eq!(c.prefilter_rejected, 0);
    assert_eq!(c.prefilter_passed, 1);
    assert_eq!(c.memo_lookups, 1);
    assert_eq!(c.memo_misses, 1);
    assert_eq!(c.memo_hits, 0);
    assert_eq!(c.parse_calls, 1);
    assert_eq!(c.parse_accepted, 1);
    assert_eq!(c.memo_insertions, 1);
    assert_eq!(c.scans_run, 2, "assert! and foo! scan; the refused three do not");
    assert_eq!(c.refs_emitted, 2);
}

#[test]
fn prefilter_rejected_candidates_never_parse() {
    // No nested (..)/{..} group, no ::, no nested [..] holding a name: the
    // scan can emit nothing, so the parse is skipped entirely.
    let source = "fn handler() {}\nfn run(x: i32, fut: bool) {\n    foo!(x);\n    foo!(x.y);\n    pin!(fut);\n    params![handler];\n}\n";
    let (refs, c) = run(Mode::Current, source);
    assert!(calls(&refs).is_empty(), "refs: {refs:?}");
    assert_eq!(c.candidates_total, 4);
    assert_eq!(c.prefilter_rejected, 4);
    assert_eq!(c.prefilter_passed, 0);
    assert_eq!(c.memo_lookups, 0);
    assert_eq!(c.parse_calls, 0);
    assert_eq!(c.scans_run, 0);
    assert_eq!(c.refs_emitted, 0);
}

#[test]
fn a_memo_hit_avoids_the_parse_and_never_deduplicates_refs() {
    let mut source = String::from("fn run() {\n");
    for _ in 0..100 {
        source.push_str("    foo!(f());\n");
    }
    source.push_str("}\n");
    let (refs, c) = run(Mode::Current, &source);
    assert_eq!(calls(&refs).iter().filter(|name| **name == "f").count(), 100);
    assert_eq!(c.candidates_total, 100);
    assert_eq!(c.prefilter_passed, 100);
    assert_eq!(c.memo_lookups, 100);
    assert_eq!(c.memo_misses, 1);
    assert_eq!(c.memo_hits, 99);
    assert_eq!(c.parse_calls, 1);
    assert_eq!(c.parse_accepted, 1);
    assert_eq!(c.memo_insertions, 1);
    // The token-tree text is exactly "(f())".
    assert_eq!(c.prefilter_passed_bytes, 500);
    assert_eq!(c.memo_lookup_bytes, 500);
    assert_eq!(c.memo_miss_bytes, 5);
    assert_eq!(c.memo_hit_bytes, 495);
    assert_eq!(c.parse_text_bytes, 5);
    assert_eq!(c.prefilter_passed_bytes_hist, [100, 0, 0, 0, 0]);
    assert_eq!(c.scans_run, 100);
    assert_eq!(c.refs_emitted, 100);
}

#[test]
fn a_rejected_verdict_is_memoized_too() {
    // A DSL body fails the expression parse; the negative verdict is stored,
    // so repeats hit instead of re-parsing, and nothing is ever scanned.
    let source = "fn run() {\n    select!(v = rx.recv() => handle(v));\n    select!(v = rx.recv() => handle(v));\n    select!(v = rx.recv() => handle(v));\n}\n";
    let (refs, c) = run(Mode::Current, source);
    assert!(calls(&refs).is_empty(), "refs: {refs:?}");
    assert_eq!(c.candidates_total, 3);
    assert_eq!(c.prefilter_passed, 3);
    assert_eq!(c.memo_misses, 1);
    assert_eq!(c.memo_hits, 2);
    assert_eq!(c.parse_calls, 1);
    assert_eq!(c.parse_rejected, 1);
    assert_eq!(c.memo_insertions, 1);
    assert_eq!(c.scans_run, 0);
}

#[test]
fn the_memo_key_is_the_exact_text() {
    // Near-identical texts, a unicode name, a turbofish path and a nested
    // bracket group are five distinct keys: five misses, five parses.
    let source = "fn handler() {}\nfn run() {\n    foo!(f());\n    foo!(f( ));\n    foo!(café());\n    foo!(x::<T>());\n    foo!(([handler]));\n}\n";
    let (refs, c) = run(Mode::Current, source);
    assert_eq!(calls(&refs).iter().filter(|name| **name == "f").count(), 2, "refs: {refs:?}");
    assert!(calls(&refs).contains(&"café"), "refs: {refs:?}");
    assert!(refs.iter().any(|r| r.starts_with("function_ref handler ")), "refs: {refs:?}");
    assert_eq!(c.candidates_total, 5);
    assert_eq!(c.prefilter_passed, 5);
    assert_eq!(c.memo_misses, 5);
    assert_eq!(c.memo_hits, 0);
    assert_eq!(c.parse_calls, 5);
    assert_eq!(c.parse_accepted, 5);
}

#[test]
fn the_memo_bound_clear_is_counted_and_changes_no_output() {
    // 4,100 distinct texts against a 4,096-entry bound: one whole clear at
    // the 4,097th insert, dropping exactly the 4,096 stored entries.
    let mut source = String::from("fn run() {\n");
    for i in 0..4100 {
        source.push_str(&format!("    foo!(call{i}());\n"));
    }
    source.push_str("}\n");
    let (refs, c) = run(Mode::Current, &source);
    assert_eq!(calls(&refs).len(), 4100);
    assert_eq!(c.candidates_total, 4100);
    assert_eq!(c.memo_misses, 4100);
    assert_eq!(c.memo_hits, 0);
    assert_eq!(c.parse_calls, 4100);
    assert_eq!(c.parse_accepted, 4100);
    assert_eq!(c.memo_insertions, 4100);
    assert_eq!(c.memo_clears, 1);
    assert_eq!(c.memo_entries_dropped, 4096);
    let dropped_bytes: u64 = (0..4096).map(|i| format!("(call{i}())").len() as u64).sum();
    assert_eq!(c.memo_key_bytes_dropped, dropped_bytes);
    assert_eq!(c.scans_run, 4100);
    assert_eq!(c.refs_emitted, 4100);
}

#[test]
fn a_failed_parse_leaves_both_parser_lifecycles_ready() {
    let source = "fn run() {\n    foo!(v = rx.recv() => handle(v));\n    tri!(f());\n    foo!(w = ry.recv() => handle(w));\n    bar!(g());\n}\n";
    let (refs, c) = run(Mode::Current, source);
    assert_eq!(calls(&refs), ["f", "g"], "refs: {refs:?}");
    assert_eq!(c.candidates_total, 4);
    assert_eq!(c.parse_calls, 4);
    assert_eq!(c.parse_accepted, 2);
    assert_eq!(c.parse_rejected, 2);
    assert_eq!(c.parse_no_verdict, 0);
    assert_eq!(c.parse_wasm_path, 0);
    // Fresh parser per call: same verdicts, same references, same counters.
    let (fresh_refs, fresh) = run(Mode::FreshParserPerCall, source);
    assert_eq!(fresh_refs, refs);
    assert_eq!(fresh, c);
}

#[test]
fn declared_macro_classes_are_counted() {
    let source = "macro_rules! wrap {\n    ($e:expr) => { $e };\n}\nmacro_rules! keep {\n    ($t:tt) => {};\n}\nfn go() {\n    other::wrap!(f());\n    crate::wrap!(g());\n    self::wrap!(h());\n    crate::keep!(run_it());\n}\n";
    let (refs, c) = run(Mode::Current, source);
    assert!(calls(&refs).contains(&"g") && calls(&refs).contains(&"h"), "refs: {refs:?}");
    assert!(!calls(&refs).contains(&"f") && !calls(&refs).contains(&"run_it"), "refs: {refs:?}");
    assert_eq!(c.class_declared_code, 2, "crate::wrap! and self::wrap!");
    assert_eq!(c.class_declared_other, 1, "crate::keep!");
    assert!(c.class_not_own >= 1, "other::wrap! is refused as not own: {c:?}");
}

#[test]
fn per_file_deltas_sum_to_the_global_counters() {
    // The harness histograms come from snapshot deltas around each file.
    macro_diag::reset();
    macro_diag::set_mode(Mode::Current);
    let before = macro_diag::snapshot();
    let _ = extract_source("src/a.rs", "fn run() {\n    foo!(f());\n    foo!(f());\n}\n", Language::Rust).expect("extract a");
    let after_a = macro_diag::snapshot();
    let _ = extract_source("src/b.rs", "fn run() {}\n", Language::Rust).expect("extract b");
    let after_b = macro_diag::snapshot();
    let _ = extract_source("src/c.rs", "fn run(fut: bool) {\n    pin!(fut);\n}\n", Language::Rust).expect("extract c");
    let after_c = macro_diag::snapshot();

    let a = after_a.delta(&before);
    assert_eq!(a.candidates_total, 2);
    assert_eq!(a.parse_calls, 1);
    assert_eq!(a.memo_hits, 1);
    let b = after_b.delta(&after_a);
    assert_eq!(b, Counters::default(), "a candidate-free file contributes nothing");
    let c = after_c.delta(&after_b);
    assert_eq!(c.candidates_total, 1);
    assert_eq!(c.prefilter_rejected, 1);
    assert_eq!(c.parse_calls, 0);
    // Deltas compose: a + b + c is the whole traversal.
    assert_eq!(after_c.delta(&before).candidates_total, 3);
    assert_eq!(after_c.delta(&before).parse_calls, 1);
}

#[test]
fn the_four_modes_agree_on_a_mixed_fixture() {
    let source = "macro_rules! wrap {\n    ($e:expr) => { $e };\n}\nmacro_rules! keep {\n    ($t:tt) => {};\n}\nfn handler() {}\nfn run(x: X, v: V) {\n    assert!(f());\n    stringify!(g());\n    other::tri!(h());\n    crate::wrap!(i());\n    crate::keep!(j());\n    tri!{k()}\n    pin!(fut);\n    foo!(x.y);\n    foo!(f());\n    foo!(f());\n    foo!([handler]);\n    foo!(x.map_err(Error::io));\n    select!(v = rx.recv() => handle(v));\n    select!(v = rx.recv() => handle(v));\n    params![v.map(|e| f(e))];\n    vec![handler];\n    assert_eq!(tri!(m()), 1);\n}\n";
    let (current_refs, current) = run(Mode::Current, source);
    assert!(current.prefilter_rejected > 0, "fixture must exercise the prefilter: {current:?}");
    assert!(current.memo_hits > 0, "fixture must exercise memo hits: {current:?}");
    assert!(current.parse_rejected > 0, "fixture must exercise rejected verdicts: {current:?}");
    assert_eq!(current.parse_wasm_path, 0);
    assert_eq!(current.grammar_unavailable, 0);
    assert_eq!(current.parse_no_verdict, 0);

    for mode in MODES {
        let (refs, c) = run(mode, source);
        assert_eq!(refs, current_refs, "{mode:?} changed the references or their order");
        assert_eq!(c.candidates_total, current.candidates_total, "{mode:?}");
        assert_eq!(c.invocations_total, current.invocations_total, "{mode:?}");
        assert_eq!(c.refs_emitted, current.refs_emitted, "{mode:?}");
        match mode {
            Mode::Current => assert_eq!(c, current),
            Mode::WithoutMemo => {
                assert_eq!(c.memo_lookups, 0);
                assert_eq!(c.parse_calls, c.prefilter_passed, "every passed candidate parses");
                assert!(c.parse_calls > current.parse_calls, "the memo was saving parses");
            }
            Mode::WithoutPrefilter => {
                assert_eq!(c.prefilter_rejected, 0);
                assert!(c.prefilter_passed > current.prefilter_passed);
                assert!(c.parse_calls >= current.parse_calls);
            }
            Mode::FreshParserPerCall => assert_eq!(c, current, "parser lifecycle only"),
        }
    }
}

#[test]
fn the_four_modes_agree_on_every_differential_snippet() {
    // The fallback differential snippets, plus the shapes the prefilter
    // rejects: without the prefilter those reach parse + scan and must still
    // emit exactly what the current path emits (the necessary condition).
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
        "v = rx.recv() => handle(v)",
    ];
    for snippet in snippets {
        let source = format!("fn handler() {{}}\nfn run(x: X, v: V) {{\n    foo!({snippet});\n}}\n");
        let (current_refs, _) = run(Mode::Current, &source);
        for mode in MODES {
            let (refs, _) = run(mode, &source);
            assert_eq!(refs, current_refs, "{mode:?} on {snippet:?}");
        }
    }
}

#[test]
fn capture_collects_exactly_the_post_memo_texts() {
    // Grouped parse measurement input: texts that reached the parser, once
    // each — a memo hit and a prefilter rejection capture nothing.
    macro_diag::reset();
    macro_diag::set_mode(Mode::Current);
    macro_diag::enable_capture();
    let source = "fn run(fut: bool) {\n    foo!(f());\n    foo!(f());\n    select!(v = rx.recv() => handle(v));\n    pin!(fut);\n}\n";
    let _ = extract_source("src/de.rs", source, Language::Rust).expect("extract");
    let capture = macro_diag::take_capture();
    assert!(!capture.overflow);
    assert_eq!(capture.texts.len(), 2, "one accepted, one rejected: {:?}", capture.texts);
    assert_eq!(capture.bytes, capture.texts.iter().map(|(t, _)| t.len()).sum::<usize>());
    assert_eq!(capture.texts.iter().filter(|(_, verdict)| *verdict).count(), 1);
    // Re-parsing the captured texts reproduces their verdicts under both
    // parser lifecycles.
    for mode in [Mode::Current, Mode::FreshParserPerCall] {
        macro_diag::reset();
        macro_diag::set_mode(mode);
        for (text, verdict) in &capture.texts {
            assert_eq!(macro_diag::parse_wrapped_verdict(text), Some(*verdict), "{mode:?} {text:?}");
        }
    }
}

#[test]
fn one_mutated_reference_changes_the_digest() {
    // Negative control: a same-count refs stream with one name changed must
    // not digest the same — the property the corpus digest relies on, and
    // the one a bare sync row count cannot give.
    let (refs, _) = run(Mode::Current, "fn run() {\n    foo!(f());\n    foo!(g());\n}\n");
    assert_eq!(calls(&refs).len(), 2);
    let mut mutated = refs.clone();
    mutated[0] = mutated[0].replace("calls f ", "calls zzz ");
    assert_ne!(mutated, refs);
    assert_eq!(mutated.len(), refs.len());
    assert_ne!(digest(&mutated), digest(&refs));
    let mut reordered = refs.clone();
    reordered.reverse();
    assert_ne!(digest(&reordered), digest(&refs), "order is part of the stream");
}

#[test]
fn invariant_checker_catches_mutations_and_oversize_accounting() {
    // A synthetic valid accounting with an oversize insert (a >4 MiB text is
    // not an integration fixture): verdict reached, nothing stored.
    let mut c = Counters {
        invocations_total: 1,
        class_fallback: 1,
        candidates_total: 1,
        prefilter_passed: 1,
        prefilter_passed_bytes: 5_000_000,
        prefilter_passed_bytes_hist: [0, 0, 0, 0, 1],
        memo_lookups: 1,
        memo_misses: 1,
        memo_lookup_bytes: 5_000_000,
        memo_miss_bytes: 5_000_000,
        memo_insert_skipped_oversize: 1,
        parse_calls: 1,
        parse_accepted: 1,
        parse_text_bytes: 5_000_000,
        scans_run: 1,
        refs_emitted: 1,
        ..Counters::default()
    };
    c.check_invariants(Mode::Current).expect("valid accounting");
    // The same counters under the wrong mode are invalid.
    assert!(c.check_invariants(Mode::WithoutMemo).is_err());
    assert!(c.check_invariants(Mode::WithoutPrefilter).is_ok(), "no rejections to forbid");
    // One moved count breaks an equation.
    c.memo_hits = 1;
    assert!(c.check_invariants(Mode::Current).is_err());
    c.memo_hits = 0;
    c.parse_no_verdict = 1;
    assert!(c.check_invariants(Mode::Current).is_err());
}

#[test]
#[should_panic(expected = "mode must be set before extraction")]
fn the_mode_cannot_change_mid_traversal() {
    macro_diag::reset();
    macro_diag::set_mode(Mode::Current);
    let _ = extract_source("src/de.rs", "fn run() {\n    foo!(f());\n}\n", Language::Rust).expect("extract");
    macro_diag::set_mode(Mode::WithoutMemo);
}
