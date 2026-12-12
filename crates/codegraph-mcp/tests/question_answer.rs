//! `explore::question::answer` on small real indexes: what a question in words brings forward.

use codegraph_mcp::explore::question::answer;

fn indexed(source: &str) -> (tempfile::TempDir, codegraph_core::CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), source).unwrap();
    let mut cg = codegraph_core::CodeGraph::init(dir.path().to_str().unwrap()).unwrap();
    cg.index_all(&Default::default(), None, None).unwrap();
    (dir, cg)
}

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|w| (*w).to_owned()).collect()
}

#[test]
fn one_file_s_implementations_of_one_name_take_one_place() {
    let (_dir, cg) = indexed(
        "pub struct A;\npub struct B;\npub trait Escape { fn escape_text(&self) -> u32; }\n\
         impl Escape for A { fn escape_text(&self) -> u32 { 1 } }\n\
         impl Escape for B { fn escape_text(&self) -> u32 { 2 } }\n",
    );
    let ranked = answer(&cg, &words(&["escape", "text"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert_eq!(names.iter().filter(|n| **n == "escape_text").count(), 1, "{names:?}");
}

#[test]
fn the_code_a_leading_answer_calls_follows_it() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holder holds the lock.\n\
         pub fn lock_value() -> u32 { acquire_permit() }\n\n\
         fn acquire_permit() -> u32 { let wait = 1; wait }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    let at = |name: &str| names.iter().position(|n| *n == name).unwrap_or_else(|| panic!("{name} missing: {names:?}"));
    assert_eq!(at("lock_value"), 0, "{names:?}");
    assert_eq!(at("acquire_permit"), 1, "{names:?}");
}

#[test]
fn a_body_calling_the_compound_name_outranks_matching_only_its_parts() {
    // The question names one compound symbol. Its parts (`validate`, `user`) are
    // everywhere, so on parts alone the caller loses to definitions named after
    // one part each; the whole compound in its body is the rare term that puts
    // it first (hand-computed BM25F: old 0.25 vs 0.42, new 1.15 vs 0.42).
    let (_dir, cg) = indexed(
        "pub fn run_check() -> u32 { validate_user() }\n\n\
         pub fn validate() -> u32 { let user = 1; user }\n\n\
         pub fn user() -> u32 { let validate = 1; validate }\n",
    );
    let ranked = answer(&cg, &words(&["validate_user"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert_eq!(names.first().copied(), Some("run_check"), "{names:?}");
}
