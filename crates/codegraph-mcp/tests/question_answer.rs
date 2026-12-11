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

/// Dora (Hill, Pollock & Vijay-Shanker, ASE 2007): a seed's neighborhood is explored in
/// both directions along the call graph. A caller of a leading answer is brought forward
/// right after it, when it shares a word with the question (the lexical gate).
#[test]
fn the_code_that_calls_a_leading_answer_follows_it() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holder holds the lock.\n\
         pub fn lock_value() -> u32 { 1 }\n\n\
         pub fn lock_guard() -> u32 { lock_value() }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    let at = |name: &str| names.iter().position(|n| *n == name).unwrap_or_else(|| panic!("{name} missing: {names:?}"));
    assert_eq!(at("lock_value"), 0, "{names:?}");
    assert_eq!(at("lock_guard"), 1, "{names:?}");
}

/// The lexical gate: a neighbor that shares no word with the question is not brought
/// forward, even though it calls a leading answer. Silent beats wrong.
#[test]
fn a_neighbor_with_no_shared_word_is_not_brought_forward() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holder holds the lock.\n\
         pub fn open_session() -> u32 { 1 }\n\n\
         pub fn fetch_data() -> u32 { open_session() }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert_eq!(names.first().copied(), Some("open_session"), "{names:?}");
    assert!(!names.contains(&"fetch_data"), "{names:?}");
}

/// A brought-forward neighbor inherits part of its seed's score, so a lexically weak but
/// well-connected definition is not left below the answers it belongs with.
#[test]
fn a_brought_forward_neighbor_inherits_half_its_seed_s_score() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holder holds the lock.\n\
         pub fn lock_value() -> u32 { 1 }\n\n\
         pub fn lock_guard() -> u32 { lock_value() }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let by_name = |name: &str| {
        ranked.iter().find(|(n, _)| n.name == name).map(|(_, s)| *s).unwrap_or_else(|| panic!("{name} missing"))
    };
    let seed = by_name("lock_value");
    let neighbor = by_name("lock_guard");
    assert!(neighbor >= seed * 0.5, "neighbor {neighbor} should inherit half the seed {seed}");
}
