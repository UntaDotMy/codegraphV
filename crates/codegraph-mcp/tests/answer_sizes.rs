//! Every tool's answer fits one reply of a client and is enough to work with: whole bodies while they fit, and past that
//! what is there and how to ask for one part of it.
use codegraph_core::CodeGraph;
use codegraph_mcp::render;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Most characters a client is sent: Claude Code puts a longer answer in a file.
const ANSWER: usize = 37_500;

/// An indexed project. @param files: its files.
fn project(files: &[(String, String)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// @param cg: the project. @param args: the tool's arguments.
fn node(cg: &CodeGraph, args: Value) -> String {
    render::node(cg, &args).unwrap().message()
}

/// @param cg: the project. @param query: what to explore.
fn explore(cg: &CodeGraph, query: &str) -> String {
    render::explore(cg, &json!({ "query": query }), &mut HashMap::new()).unwrap().message()
}

/// A function of many lines. @param name: its name. @param lines: how many lines its body has.
fn long_function(name: &str, lines: usize) -> String {
    let body: String = (0..lines).map(|i| format!("    let {name}_{i} = {i} + 1;\n")).collect();
    format!("pub fn {name}() -> u32 {{\n{body}    7\n}}\n\n")
}

#[test]
fn a_body_past_a_files_share_is_shown_whole_when_the_answer_has_room() {
    let (_dir, cg) = project(&[("src/lib.rs".into(), long_function("parse_it", 180) + &long_function("other", 20))]);
    let text = explore(&cg, "parse_it");
    assert!(text.contains("let parse_it_0 = ") && text.contains("let parse_it_179 = "), "{text}");
    assert!(!text.contains("More source in"), "{text}");
    cg.close();
}

/// The head of a class too long for any answer does not take the room of the method asked for with it.
#[test]
fn a_named_method_is_whole_beside_a_class_too_long_to_show() {
    let filler: String = (0..900).map(|i| format!("  filler_{i}(value: number): number {{\n    return value + {i};\n  }}\n")).collect();
    let body: String = (0..70).map(|i| format!("    const step_{i} = {i} * 2;\n")).collect();
    let class = format!("export class Store {{\n{filler}  saveRow(): number {{\n{body}    return 1;\n  }}\n}}\n");
    let (_dir, cg) = project(&[("src/store.ts".into(), class)]);
    let text = explore(&cg, "Store saveRow");
    assert!(text.contains("export class Store {") && text.contains("const step_0 = ") && text.contains("const step_69 = "), "{text}");
    assert!(text.chars().count() <= 13_000, "{}", text.chars().count());
    cg.close();
}

/// Reading on from a cut takes answers as full as the first, not pages of one file's share.
#[test]
fn a_range_asked_for_fills_the_answer() {
    let (_dir, cg) = project(&[("src/lib.rs".into(), long_function("parse_it", 2000))]);
    let text = explore(&cg, "src/lib.rs:1-2002");
    let shown = text.lines().filter(|line| line.contains("let parse_it_")).count();
    assert!(text.chars().count() <= 13_000 && shown > 250, "{shown} lines in {} characters", text.chars().count());
    cg.close();
}

/// A program with many callers of one function. @param count: how many files call it.
fn many_callers(count: usize) -> Vec<(String, String)> {
    let mut files = vec![("src/hub.ts".to_owned(), "export function hub(value: number): number {\n  return value;\n}\n".to_owned())];
    for i in 0..count {
        files.push((
            format!("src/area{}/module_number_{i:04}.ts", i % 12),
            format!("import {{ hub }} from '../hub';\n\nexport function useHubNumber{i:04}(): number {{\n  return hub({i});\n}}\n"),
        ));
    }
    files
}

#[test]
fn an_impact_of_many_symbols_is_named_by_file_or_counted_by_folder() {
    let (_dir, cg) = project(&many_callers(900));
    let text = render::impact(&cg, &json!({"symbol": "hub"})).unwrap().message();
    assert!(text.chars().count() <= ANSWER, "{}", text.chars().count());
    assert!(text.contains("**Use it directly: ") && text.contains("- src/area3/ — 75 files, "), "{text}");
    assert!(text.contains("codegraphV_callers(symbol: \"hub\", limit: 100)"), "{text}");
    cg.close();

    let (_dir, cg) = project(&many_callers(200));
    let text = render::impact(&cg, &json!({"symbol": "hub"})).unwrap().message();
    assert!(text.contains("\n- src/area3/module_number_0123.ts: useHubNumber0123:3\n") && text.contains("200 symbols in 200 files"), "{text}");
    cg.close();

    let (_dir, cg) = project(&many_callers(20));
    let text = render::impact(&cg, &json!({"symbol": "hub"})).unwrap().message();
    assert!(text.contains("- useHubNumber0003 (function) — src/area3/module_number_0003.ts:3\n"), "{text}");
    cg.close();
}

/// The callers an answer names. @param text: the answer.
fn callers(text: &str) -> Vec<String> {
    text.split_whitespace().filter(|word| word.starts_with("useHubNumber")).map(str::to_owned).collect()
}

#[test]
fn a_symbol_with_many_callers_lists_a_page_and_names_the_next() {
    let (_dir, cg) = project(&many_callers(250));
    let text = node(&cg, json!({"symbol": "hub", "includeCode": true}));
    let first = callers(&text);
    let next = "codegraphV_callers(symbol: \"hub\", file: \"src/hub.ts\", limit: 100, offset: 100)";
    assert!(first.len() == 100 && text.contains(next), "{} callers in {text}", first.len());
    let args = json!({"symbol": "hub", "file": "src/hub.ts", "limit": 100, "offset": 100});
    let second = callers(&render::relations(&cg, &args, true).unwrap().message());
    assert!(second.len() == 100 && second.iter().all(|name| !first.contains(name)), "{second:?}");
    cg.close();
}

#[test]
fn a_body_too_long_for_an_answer_shows_its_start_or_its_members() {
    let class = format!(
        "export class Store {{\n{}}}\n",
        (0..700).map(|i| format!("  method_{i}(value: number): number {{\n    const doubled = value * {i};\n    return doubled;\n  }}\n")).collect::<String>()
    );
    let (_dir, cg) = project(&[("src/lib.rs".into(), long_function("endless", 2000)), ("src/store.ts".into(), class)]);
    let text = node(&cg, json!({"symbol": "endless", "includeCode": true}));
    assert!(text.chars().count() <= ANSWER && text.contains("let endless_0 = "), "{}", text.chars().count());
    let last = text.lines().filter(|line| line.contains("let endless_")).count();
    assert!(text.contains(&format!("The rest: codegraphV_node(file: \"src/lib.rs\", offset: {}).", last + 2)), "{text}");

    let text = node(&cg, json!({"symbol": "Store", "includeCode": true}));
    assert!(text.chars().count() <= ANSWER, "{}", text.chars().count());
    assert!(text.contains("- method_0 (method) — src/store.ts:2\n") && !text.contains("const doubled"), "{text}");
    assert!(text.contains("codegraphV_node(file: \"src/store.ts\", offset: 1)"), "{text}");
    cg.close();
}

/// Of several definitions no body is cut: those that do not fit are in the list, with the call that shows one.
#[test]
fn definitions_that_do_not_fit_are_listed_not_cut() {
    let files: Vec<_> = (0..6).map(|i| (format!("src/m{i}.rs"), long_function("run", 90))).collect();
    let (_dir, cg) = project(&files);
    let text = node(&cg, json!({"symbol": "run", "includeCode": true}));
    let (started, ended) = (text.matches("let run_0 = ").count(), text.matches("let run_89 = ").count());
    assert!(started == ended && started > 0 && started < 6, "{started} started, {ended} ended:\n{text}");
    assert!(text.contains(&format!("Returning {started} in full; {} more listed below", 6 - started)), "{text}");
    assert_eq!(text.lines().filter(|line| line.starts_with("- `run` (function) — ")).count(), 6 - started, "{text}");
    assert!(text.contains(&format!("codegraphV_node(symbol: \"run\", file: \"src/m{started}.rs\", line: 1)")), "{text}");
    cg.close();
}

#[test]
fn a_long_file_list_counts_folders_and_the_cli_gets_every_file() {
    let (_dir, cg) = project(&many_callers(900));
    let text = render::files(&cg, &json!({})).unwrap();
    assert!(text.chars().count() <= ANSWER, "{}", text.chars().count());
    assert!(text.contains("**Indexed Files (901 files)**") && text.contains("- src/area3/ — 75 files, "), "{text}");
    let folder = render::files(&cg, &json!({"path": "src/area3"})).unwrap();
    assert!(folder.contains("src/area3/module_number_0003.ts (typescript; "), "{folder}");
    let whole = render::files(&cg, &json!({"whole": true})).unwrap();
    assert_eq!(whole.matches("module_number_").count(), 900);
    cg.close();
}

/// The lines a file view says it shows are the ones it shows, and a line too long for any answer does not stop it.
#[test]
fn a_file_view_names_the_lines_it_shows() {
    let long = format!("pub const TABLE: &str = \"{}\";\n", "x".repeat(60_000));
    let source = format!("pub fn first() {{}}\n{long}{}", long_function("endless", 2500));
    let (_dir, cg) = project(&[("src/lib.rs".into(), source)]);
    let text = node(&cg, json!({"file": "src/lib.rs"}));
    let last = text.lines().filter_map(|line| line.split_once('\t')).filter_map(|(n, _)| n.trim().parse::<usize>().ok()).max().unwrap();
    assert!(text.contains(&format!("Lines 1–{last} of ")) && text.contains(&format!("offset: {})", last + 1)), "{last}");
    assert!(text.contains("1 line(s) too long to show: 2 (") && text.contains("codegraphV_explore(query: \"src/lib.rs:2-2\", column: 1)"), "{last}");
    cg.close();
}
