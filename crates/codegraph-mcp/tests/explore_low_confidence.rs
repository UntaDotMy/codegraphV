//! An explore query's plain words (`plan`, `stats`, `mcp`) name functions all over a project.
//! When the query names a file, or the word's only other definition is in a bench or test file,
//! such a definition is listed in one line with its range, not printed: its source is not what the
//! query asks for, and every printed line stays in the agent's context for the rest of a long
//! session. A word the query ties to the named code (a flow step, a qualified or
//! identifier-shaped name) keeps its source. A declaration keyword in a comment declares nothing.
use codegraph_core::CodeGraph;
use codegraph_mcp::render;
use serde_json::json;
use std::collections::HashMap;
use std::fs;

fn write(root: &std::path::Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn explore(cg: &CodeGraph, query: &str) -> String {
    render::explore(cg, &json!({ "query": query }), &mut HashMap::new()).unwrap().message()
}

/// A long body, so printing it would be unmistakable.
fn body(marker: &str) -> String {
    (0..30).map(|i| format!("    let _{marker}_{i} = {i};\n")).collect()
}

fn project() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write(
        dir.path(),
        "src/lib.rs",
        "pub mod cache;\npub mod tr;\n",
    );
    write(
        dir.path(),
        "src/cache.rs",
        &format!(
            "use crate::tr::normalize;\n\npub struct Cache {{\n    hits: u32,\n}}\n\nimpl Cache {{\n    pub fn plan(&self, cmd: &str) -> bool {{\n        self.answer(cmd)\n    }}\n\n    pub fn answer(&self, cmd: &str) -> bool {{\n        !normalize(cmd).is_empty() && self.hits > 0\n    }}\n}}\n\n{}\n/// glibc's blank class in a UTF-8 locale, PROSE_COMMENT_MARKER.\npub fn spare() -> u32 {{\n{}    0\n}}\n",
            "\n".repeat(40),
            body("spare")
        ),
    );
    write(
        dir.path(),
        "src/tr.rs",
        &format!(
            "pub fn normalize(cmd: &str) -> String {{\n    cmd.trim().to_string()\n}}\n\npub fn plan(spec: &str) -> usize {{\n{}    spec.len()\n}}\n\npub fn plan_tr_helper(n: usize) -> usize {{\n    n + 1\n}}\n\npub struct Tr;\n\nimpl Tr {{\n    pub fn stats(&self) -> usize {{\n        TR_STATS_BODY\n    }}\n}}\n\nconst TR_STATS_BODY: usize = 3;\n",
            body("tr_plan")
        ),
    );
    write(dir.path(), "benches/calls.rs", &format!("pub fn mcp() -> usize {{\n{}    1\n}}\n", body("bench_mcp")));
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

#[test]
/// Regression pin (already true on v0.0.13): a word the named file defines keeps the search to that
/// file, so another file's definition of it appears only as a listing line.
fn another_files_definition_of_a_word_the_named_file_defines_is_not_printed() {
    let (_dir, cg) = project();
    let text = explore(&cg, "Cache answer plan in src/cache.rs, which function decides a command is cacheable");
    assert!(text.contains("self.answer(cmd)"), "the named file's plan is printed:\n{text}");
    assert!(!text.contains("_tr_plan_"), "tr.rs's plan is not printed:\n{text}");
    assert!(text.contains("- plan (function) :5–37"), "tr.rs's plan is listed:\n{text}");
    cg.close();
}

/// B-01 Pilihan C: a prose question that names at least one symbol is still answered, even with
/// no file pinned — the named symbol anchors it, so the prose words (`decides`, `command`,
/// `cacheable`, none of which the code uses) are not gated. This is the same question as the
/// pin above, minus the file pin.
#[test]
fn a_prose_question_naming_a_symbol_is_still_answered() {
    let (_dir, cg) = project();
    let text = explore(
        &cg,
        "Cache answer plan, which function decides a command is cacheable",
    );
    assert!(
        text.contains("self.answer(cmd)"),
        "the named symbols' plan is printed:\n{text}"
    );
    assert!(
        !text.contains("No indexed definition uses the word(s)"),
        "an anchored question must not be vetoed:\n{text}"
    );
    cg.close();
}

/// B-01 Pilihan C: a query that pins a file names something, so its prose is not gated either —
/// even when no symbol is named at all. A pure path query strips to no words, so it is not
/// gated either.
#[test]
fn a_query_pinning_a_file_is_not_gated() {
    let (_dir, cg) = project();
    let text = explore(
        &cg,
        "in src/cache.rs, which function decides a command is cacheable",
    );
    assert!(
        text.contains("self.answer(cmd)"),
        "the pinned file is printed:\n{text}"
    );
    assert!(
        !text.contains("No indexed definition uses the word(s)"),
        "a file-pinned question must not be vetoed:\n{text}"
    );
    let pure = explore(&cg, "src/cache.rs");
    assert!(pure.contains("self.answer(cmd)"), "a pure path query is printed:\n{pure}");
    assert!(
        !pure.contains("No indexed definition uses the word(s)"),
        "a pure path query must not be vetoed:\n{pure}"
    );
    cg.close();
}

/// B-01 Pilihan C: a bare path word is a scope, not a missing definition — `benches` matches
/// the `benches/` path, so it anchors the query and the prose word beside it is not gated
/// (the miss is still named, just not vetoed as a no-posting word).
#[test]
fn a_bare_path_word_anchors_the_query() {
    let (_dir, cg) = project();
    let text = explore(&cg, "benches zzzxqqq");
    assert!(
        !text.contains("No indexed definition uses the word(s)"),
        "a path word anchors the query, so prose is not gated:\n{text}"
    );
    assert!(
        text.contains("No indexed symbol is named `zzzxqqq`"),
        "the miss is still named:\n{text}"
    );
    cg.close();
}

#[test]
fn a_plain_word_the_named_file_does_not_define_is_listed_in_one_line() {
    let (_dir, cg) = project();
    let text = explore(&cg, "Cache answer stats in src/cache.rs");
    assert!(text.contains("!normalize(cmd).is_empty()"), "{text}");
    assert!(!text.contains("        TR_STATS_BODY"), "Tr::stats is not printed:\n{text}");
    let listing = text
        .lines()
        .find(|l| l.contains("stats (method) — src/tr.rs:46-48"))
        .unwrap_or_else(|| panic!("Tr::stats is listed with its range:\n{text}"));
    assert!(text.contains("source not shown") && text.contains("codegraphV_explore"), "{text}");
    assert!(!listing.contains("Read"), "steers to explore, never to Read:\n{text}");
    // The listed range is a query that returns the body, not the same listing again.
    let follow_up = explore(&cg, "src/tr.rs:46-48");
    assert!(follow_up.contains("        TR_STATS_BODY"), "{follow_up}");
    cg.close();
}

#[test]
fn a_doc_comment_is_no_declaration_of_a_query_word() {
    let (_dir, cg) = project();
    // `in` names nothing; the comment "blank class in a UTF-8 locale" is not its declaration.
    let text = explore(&cg, "Cache plan in src/cache.rs");
    assert!(text.contains("self.answer(cmd)"), "{text}");
    assert!(!text.contains("PROSE_COMMENT_MARKER"), "the doc comment is not printed:\n{text}");
    cg.close();
}

#[test]
fn a_name_the_query_spells_as_code_keeps_its_source_outside_the_named_file() {
    let (_dir, cg) = project();
    let text = explore(&cg, "Cache plan_tr_helper in src/cache.rs");
    assert!(text.contains("n + 1"), "an identifier-shaped name is printed:\n{text}");
    let text = explore(&cg, "Cache answer in src/cache.rs Tr::stats");
    assert!(text.contains("TR_STATS_BODY\n") || text.contains("        TR_STATS_BODY"), "a qualified name is printed:\n{text}");
    cg.close();
}

#[test]
fn a_plain_word_on_the_flow_from_the_named_code_keeps_its_source() {
    let (_dir, cg) = project();
    let text = explore(&cg, "Cache answer normalize in src/cache.rs");
    assert!(text.contains("cmd.trim().to_string()"), "normalize is a step of answer's flow:\n{text}");
    cg.close();
}

#[test]
fn a_plain_word_whose_definition_is_only_in_a_bench_is_listed_beside_production_code() {
    let (_dir, cg) = project();
    let text = explore(&cg, "Cache answer mcp");
    assert!(text.contains("!normalize(cmd).is_empty()"), "{text}");
    assert!(!text.contains("_bench_mcp_"), "the bench's mcp is not printed:\n{text}");
    assert!(text.contains("mcp (function) — benches/calls.rs:1"), "it is listed:\n{text}");
    // Asked for alone, or by a query about benches, it is printed.
    assert!(explore(&cg, "mcp").contains("_bench_mcp_"));
    assert!(explore(&cg, "Cache answer mcp bench").contains("_bench_mcp_"));
    cg.close();
}
