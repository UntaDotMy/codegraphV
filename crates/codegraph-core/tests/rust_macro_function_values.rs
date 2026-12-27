//! Upstream e0dc1758 (their #3484): a Rust function passed as a value inside a macro's arguments,
//! `json!({ "rows": items.iter().filter_map(row).collect::<Vec<_>>() })`, is referenced as it is
//! outside one. Tree-sitter leaves a macro's arguments as a flat token tree, so the walk that
//! captures function values never saw them. They are read at the places plain code has them: a
//! call's arguments, a struct literal's fields, an array's elements, and the elements of `vec!`
//! itself. A value is a name alone or a path alone. A macro the file declares with `macro_rules!`
//! is read as well when its own rules say its arguments are Rust code; one that drops its tokens,
//! hands them to another macro or matches an identifier is left alone, and so is one declared
//! elsewhere. Ported from `__tests__/rust-macro-function-values.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

const MAIN: &str = "// Text that is not ASCII, ahead of the declarations the reader looks up by offset: é ✓ 🚀\nuse serde_json::json;\n\nmod checks {\n    pub fn positive(v: &u64) -> bool {\n        *v > 0\n    }\n}\n\nstruct Graph {\n    nodes: Vec<u64>,\n}\n\nimpl Graph {\n    fn counts(&self) -> usize {\n        self.nodes.len()\n    }\n\n    fn total(graphs: &[Graph]) -> usize {\n        assert!(graphs.iter().map(Self::counts).sum::<usize>() < 100);\n        0\n    }\n}\n\nstruct Route {\n    path: &'static str,\n    handler: fn(),\n}\n\nstruct Item {\n    count: usize,\n    name: String,\n}\n\nstruct Marker;\n\nfn row(v: &u64) -> Option<String> {\n    Some(v.to_string())\n}\n\nfn pred(v: &u64) -> bool {\n    *v > 0\n}\n\nfn label(v: &u64) -> String {\n    v.to_string()\n}\n\nfn on_a() {}\n\nfn on_b() {}\n\nfn register(f: fn()) -> usize {\n    f();\n    1\n}\n\nfn takes(_m: Marker) -> usize {\n    1\n}\n\nfn shout(s: &str) -> String {\n    s.to_uppercase()\n}\n\nfn double(n: usize) -> usize {\n    n * 2\n}\n\n// Functions named as the locals, parameters and fields below are.\nfn name() -> String {\n    String::new()\n}\n\nfn count() -> usize {\n    0\n}\n\nmacro_rules! wrap {\n    ($($t:tt)*) => { $($t)* };\n}\n\nmacro_rules! check {\n    ($e:expr) => {\n        if !$e {\n            return false;\n        }\n    };\n    ($e:expr, $($arg:tt)+) => {\n        if !$e {\n            eprintln!($($arg)+);\n            return false;\n        }\n    };\n}\n\nmacro_rules! stringly {\n    ($($t:tt)*) => { stringify!($($t)*) };\n}\n\nmacro_rules! dropped {\n    ($($t:tt)*) => {};\n}\n\nmacro_rules! keyed {\n    ($key:ident => $($t:tt)*) => { $($t)* };\n}\n\nmacro_rules! count_tts {\n    () => { 0usize };\n    ($head:tt $($tail:tt)*) => { 1usize + count_tts!($($tail)*) };\n}\n\n// ---- the issue ----\n\nfn plain(items: Vec<u64>) -> Vec<String> {\n    items.iter().filter_map(row).collect()\n}\n\nfn in_macro(items: Vec<u64>) -> Vec<String> {\n    wrap!(items.iter().filter_map(row).collect())\n}\n\nfn in_json(items: Vec<u64>) -> serde_json::Value {\n    json!({ \"rows\": items.iter().filter_map(row).collect::<Vec<_>>() })\n}\n\n// ---- expression macros ----\n\nfn in_assert(items: &[u64]) {\n    assert!(items.iter().all(pred));\n}\n\nfn in_assert_eq(items: &[u64]) {\n    assert_eq!(items.iter().map(label).count(), 3, \"count of {}\", items.len());\n}\n\nfn in_format(items: &[u64]) -> String {\n    format!(\"{:?}\", items.iter().map(label).collect::<Vec<_>>())\n}\n\nfn in_vec() -> Vec<fn()> {\n    vec![on_a, on_b]\n}\n\nfn in_vec_repeat() -> Vec<fn()> {\n    vec![on_a; 3]\n}\n\nfn length_is_no_value() -> Vec<u8> {\n    #[allow(non_upper_case_globals)]\n    const count: usize = 3;\n    vec![0u8; count]\n}\n\nfn in_array() -> usize {\n    dbg!([on_a, on_b].len())\n}\n\nfn in_struct_literal() -> Vec<Route> {\n    vec![Route { path: \"/\", handler: on_a }, Route { path: \"/b\", handler: on_b }]\n}\n\nfn in_function_call() -> usize {\n    dbg!(register(on_a))\n}\n\nfn in_nested_macro(items: &[u64]) {\n    println!(\"{}\", format!(\"{:?}\", items.iter().map(label).collect::<Vec<_>>()));\n}\n\nfn through_path(items: &[u64]) -> bool {\n    assert!(items.iter().all(checks::positive));\n    true\n}\n\nfn through_path_plain(items: &[u64]) -> bool {\n    items.iter().all(checks::positive)\n}\n\nfn twice(items: &[u64]) -> bool {\n    assert!(items.iter().all(pred) && items.iter().any(pred));\n    true\n}\n\nfn called_not_passed(items: &[u64]) {\n    println!(\"{}\", items.iter().filter(|v| pred(v)).count());\n}\n\n// ---- no function value ----\n\nfn variable_in_format(name: &str) -> String {\n    format!(\"{} {name}\", name)\n}\n\nfn parameter_as_argument(name: &str) -> String {\n    format!(\"{}\", shout(name))\n}\n\nfn local_as_argument() -> String {\n    let count = 3;\n    format!(\"{}\", double(count))\n}\n\nfn field_in_format(item: &Item) -> String {\n    format!(\"{} {}\", item.name, item.count)\n}\n\nfn field_as_argument(item: &Item) -> String {\n    format!(\"{}\", double(item.count))\n}\n\nfn closure_parameter(items: &[usize]) -> Vec<usize> {\n    dbg!(items.iter().map(|count| double(*count)).collect::<Vec<_>>());\n    vec![items.iter().map(|&count| double(count)).sum()]\n}\n\nfn condition_binding(items: &[Option<usize>]) -> bool {\n    assert!(items.iter().all(|it| if let Some(count) = it { *count > 0 } else { true }));\n    true\n}\n\nfn arm_binding(v: Option<usize>) -> usize {\n    dbg!(match v { Some(count) => count, None => 0 })\n}\n\nfn struct_pattern(item: &Item) -> bool {\n    assert!({ let Item { count: name, .. } = item; *name > 0 });\n    true\n}\n\nfn slice_pattern(pair: [usize; 2]) -> usize {\n    dbg!({ let [count, _] = pair; count })\n}\n\nfn in_matches(v: Option<usize>) -> bool {\n    matches!(v, Some(count) if count > 0)\n}\n\nfn binding_then_value(items: &[Option<usize>]) -> usize {\n    assert!(items.iter().all(|it| if let Some(count) = it { *count > 0 } else { true }));\n    measure(count)\n}\n\nfn measure(f: fn() -> usize) -> usize {\n    f()\n}\n\nfn type_as_argument() -> usize {\n    dbg!(takes(Marker))\n}\n\n// ---- macros the file declares ----\n\nfn call_in_wrap() -> usize {\n    wrap!(count())\n}\n\nfn value_in_check(items: &[u64]) -> bool {\n    check!(items.iter().all(pred));\n    true\n}\n\nfn value_in_check_message(items: &[u64]) -> bool {\n    check!(!items.is_empty(), \"{}\", items.iter().map(label).count());\n    true\n}\n\nfn through_crate_path(items: &[u64]) -> bool {\n    crate::check!(items.iter().all(pred));\n    true\n}\n\nfn nested_in_declared(items: &[u64]) -> bool {\n    wrap!(assert!(items.iter().all(pred)));\n    true\n}\n\n// ---- macros left alone ----\n\nfn not_code(items: &[u64]) -> &'static str {\n    stringly!(items.iter().all(pred))\n}\n\nfn drops_its_tokens(items: &[u64]) {\n    dropped!(items.iter().all(pred));\n}\n\nfn names_an_identifier() -> usize {\n    keyed!(on_a => register(on_b))\n}\n\nfn muncher() -> usize {\n    count_tts!(pred label register(on_a))\n}\n\nfn another_crates_wrap(items: &[u64]) -> bool {\n    other::wrap!(items.iter().all(pred))\n}\n\nasync fn in_join(items: Vec<u64>) {\n    let _ = tokio::join!(async { register(on_a) }, async { items.iter().all(pred) });\n}\n\nasync fn in_select(rx: &mut Receiver) {\n    tokio::select! {\n        v = rx.recv() => { register(on_a); let _ = v.iter().all(pred); }\n    }\n}\n\nfn markup() -> Html {\n    html! { <button onclick={on_a} title={label}>{ register(on_b) }</button> }\n}\n\nfn nested_markup() {\n    println!(\"{:?}\", html! { <a href={label} onclick={register(on_a)} /> });\n}\n\nfn main() {}\n";

const CARGO: &str = "[package]\nname = \"repro_fnval\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nserde_json = \"1\"\ntokio = \"1\"\n";

fn graph() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("Cargo.toml"), CARGO).unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/main.rs"), MAIN).unwrap();
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// `kind target` for each call and reference out of the function or method `name`, sorted.
fn out_of(cg: &CodeGraph, name: &str) -> Result<Vec<String>, String> {
    let from = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| matches!(n.kind, NodeKind::Function | NodeKind::Method) && n.name == name)
        .ok_or_else(|| format!("{name}: no function or method"))?;
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|e| matches!(e.kind, EdgeKind::Calls | EdgeKind::References))
        .map(|e| format!("{} {}", e.kind.as_str(), cg.get_node(&e.target).unwrap().unwrap().qualified_name))
        .collect();
    out.sort();
    Ok(out)
}

/// The functions `name` refers to as values.
fn values(cg: &CodeGraph, name: &str) -> Result<Vec<String>, String> {
    Ok(out_of(cg, name)?.into_iter().filter_map(|e| e.strip_prefix("references ").map(String::from)).collect())
}

fn out_of_is(cg: &CodeGraph, name: &str, want: &[&str]) -> Option<String> {
    match out_of(cg, name) {
        Ok(got) if got == want => None,
        Ok(got) => Some(format!("out_of({name}): got {got:?}, want {want:?}")),
        Err(e) => Some(e),
    }
}

fn values_is(cg: &CodeGraph, name: &str, want: &[&str]) -> Option<String> {
    match values(cg, name) {
        Ok(got) if got == want => None,
        Ok(got) => Some(format!("values({name}): got {got:?}, want {want:?}")),
        Err(e) => Some(e),
    }
}

fn same(cg: &CodeGraph, a: &str, b: &str) -> Option<String> {
    let (x, y) = (values(cg, a), values(cg, b));
    (x != y).then(|| format!("values({a}) {x:?} != values({b}) {y:?}"))
}

fn check(misses: Vec<Option<String>>) {
    let misses: Vec<String> = misses.into_iter().flatten().collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

/// references the function in plain code, as before
#[test]
fn references_the_function_in_plain_code_as_before() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "plain", &["row"]),
    ]);
}

/// references it inside a macro the file declares to hand its tokens back
#[test]
fn references_it_inside_a_macro_the_file_declares_to_hand_its_tokens_back() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "in_macro", &["row"]),
    ]);
}

/// references it inside json!, the shape the report came from
#[test]
fn references_it_inside_json_the_shape_the_report_came_from() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "in_json", &["row"]),
    ]);
}

/// reads a method call's argument in assert!, assert_eq! and format!
#[test]
fn reads_a_method_call_s_argument_in_assert_assert_eq_and_format() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "in_assert", &["pred"]),
        values_is(&cg, "in_assert_eq", &["label"]),
        values_is(&cg, "in_format", &["label"]),
    ]);
}

/// reads the elements of vec!, repeated or listed, and of an array
#[test]
fn reads_the_elements_of_vec_repeated_or_listed_and_of_an_array() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "in_vec", &["on_a", "on_b"]),
        values_is(&cg, "in_vec_repeat", &["on_a"]),
        out_of_is(&cg, "length_is_no_value", &[]),
        values_is(&cg, "in_array", &["on_a", "on_b"]),
    ]);
}

/// reads a struct literal's fields
#[test]
fn reads_a_struct_literal_s_fields() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "in_struct_literal", &["Route", "on_a", "on_b"]),
    ]);
}

/// reads a function call's argument, beside the call itself
#[test]
fn reads_a_function_call_s_argument_beside_the_call_itself() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "in_function_call", &["calls register", "references on_a"]),
    ]);
}

/// reads an expression macro inside another
#[test]
fn reads_an_expression_macro_inside_another() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "in_nested_macro", &["label"]),
    ]);
}

/// reads a function passed through its path
#[test]
fn reads_a_function_passed_through_its_path() {
    let (_dir, cg) = graph();
    check(vec![
        same(&cg, "through_path", "through_path_plain"),
        values_is(&cg, "through_path", &["positive"]),
        values_is(&cg, "total", &["Graph", "Graph::counts"]),
    ]);
}

/// keeps one reference for a function passed twice
#[test]
fn keeps_one_reference_for_a_function_passed_twice() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "twice", &["pred"]),
    ]);
}

/// leaves a call a call
#[test]
fn leaves_a_call_a_call() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "called_not_passed", &["calls pred"]),
    ]);
}

/// a variable formatted, by position or by name
#[test]
fn a_variable_formatted_by_position_or_by_name() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "variable_in_format", &[]),
    ]);
}

/// a parameter or a local handed to a call
#[test]
fn a_parameter_or_a_local_handed_to_a_call() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "parameter_as_argument", &["calls shout"]),
        out_of_is(&cg, "local_as_argument", &["calls double"]),
    ]);
}

/// a field, formatted or handed to a call
#[test]
fn a_field_formatted_or_handed_to_a_call() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "field_in_format", &["references Item"]),
        out_of_is(&cg, "field_as_argument", &["calls double", "references Item"]),
    ]);
}

/// a closure's parameter
#[test]
fn a_closure_s_parameter() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "closure_parameter", &["calls double", "calls double"]),
    ]);
}

/// a name a pattern binds: in a condition, a match arm, a struct or a slice pattern
#[test]
fn a_name_a_pattern_binds_in_a_condition_a_match_arm_a_struct_or_a_slice_pattern() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "condition_binding", &[]),
        values_is(&cg, "arm_binding", &[]),
        values_is(&cg, "struct_pattern", &["Item"]),
        values_is(&cg, "slice_pattern", &[]),
    ]);
}

/// but a value plain code passes after such a binding is still found
#[test]
fn but_a_value_plain_code_passes_after_such_a_binding_is_still_found() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "binding_then_value", &["calls measure", "references count"]),
    ]);
}

/// a binding in the pattern of matches!
#[test]
fn a_binding_in_the_pattern_of_matches() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "in_matches", &[]),
    ]);
}

/// a type
#[test]
fn a_type() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "type_as_argument", &["calls takes"]),
    ]);
}

/// has its calls read when it hands its tokens back
#[test]
fn has_its_calls_read_when_it_hands_its_tokens_back() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "call_in_wrap", &["calls count"]),
    ]);
}

/// has an argument it matches as an expression read
#[test]
fn has_an_argument_it_matches_as_an_expression_read() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "value_in_check", &["pred"]),
    ]);
}

/// has the tokens it passes on to eprintln! read
#[test]
fn has_the_tokens_it_passes_on_to_eprintln_read() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "value_in_check_message", &["label"]),
    ]);
}

/// is read through crate::
#[test]
fn is_read_through_crate() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "through_crate_path", &["pred"]),
    ]);
}

/// has an expression macro in its arguments read
#[test]
fn has_an_expression_macro_in_its_arguments_read() {
    let (_dir, cg) = graph();
    check(vec![
        values_is(&cg, "nested_in_declared", &["pred"]),
    ]);
}

/// one that turns its tokens into text
#[test]
fn one_that_turns_its_tokens_into_text() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "not_code", &[]),
    ]);
}

/// one that drops its tokens, whatever they are
#[test]
fn one_that_drops_its_tokens_whatever_they_are() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "drops_its_tokens", &[]),
    ]);
}

/// one that matches an identifier, which may name anything, and gives the rest as it came: the call in that is one
#[test]
fn one_that_matches_an_identifier_which_may_name_anything() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "names_an_identifier", &["calls register"]),
    ]);
}

/// one that hands its tokens to itself
#[test]
fn one_that_hands_its_tokens_to_itself() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "muncher", &[]),
    ]);
}

/// another crate's macro of a declared macro's name
#[test]
fn another_crate_s_macro_of_a_declared_macro_s_name() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "another_crates_wrap", &[]),
    ]);
}

/// a macro declared elsewhere that takes expressions, join! and select!: the calls in them are calls
#[test]
fn a_macro_declared_elsewhere_that_takes_expressions() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "in_join", &["calls register"]),
        out_of_is(&cg, "in_select", &["calls register"]),
    ]);
}

/// markup, alone or inside an expression macro
#[test]
fn markup_alone_or_inside_an_expression_macro() {
    let (_dir, cg) = graph();
    check(vec![
        out_of_is(&cg, "markup", &[]),
        out_of_is(&cg, "nested_markup", &[]),
    ]);
}
