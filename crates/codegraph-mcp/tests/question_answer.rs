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
         /// Holds while waiting for the permit.\n\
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
         /// Waits for the lock.\n\
         pub fn lock_guard() -> u32 { lock_value() }\n\n\
         /// Counts the lock for a holder holding the lock.\n\
         pub fn lock_count() -> u32 { 3 }\n",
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

/// The quarter-seed gate (Dora retune): a neighbor that shares only one stem with the
/// question, weakly, is not brought forward, even though it has some lexical overlap of
/// its own. Its own score is well under a quarter of its seed's, so the gate keeps it at
/// its natural place behind the other answers.
#[test]
fn a_weak_single_stem_neighbor_is_not_brought_forward() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holder holds the lock.\n\
         pub fn lock_value() -> u32 { wait_tick() }\n\n\
         fn wait_tick() -> u32 { 1 }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    let at = |name: &str| {
        names
            .iter()
            .position(|n| *n == name)
            .unwrap_or_else(|| panic!("{name} missing: {names:?}"))
    };
    assert_eq!(at("lock_value"), 0, "{names:?}");
    assert_eq!(at("wait_lock_count"), 1, "{names:?}");
    assert_eq!(at("wait_tick"), 2, "{names:?}");
}

/// The one-neighbor cap (Dora retune): two seeds each have an eligible neighbor, but only
/// the first seed's neighbor is brought forward. The second neighbor stays at its natural
/// place, behind an unrelated answer that outranks it. The asserted order needs the first
/// seed to outrank the second: wait_lock_count's doc carries the extra hold stems (own
/// 1.544 vs lock_value 1.268, +22%), and its neighbor clears the gate at 0.37x. Do not
/// trim either doc without recomputing the scores (see the retune verify brief).
#[test]
fn only_one_neighbor_is_brought_forward_per_question() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holds the lock.\n\
         pub fn lock_value() -> u32 { 1 }\n\n\
         /// Waits for the lock.\n\
         pub fn lock_guard() -> u32 { lock_value() }\n\n\
         /// Counts the lock waits and waits for a holder holding the lock.\n\
         pub fn wait_lock_count() -> u32 { 1 }\n\n\
         /// Counts while waiting.\n\
         pub fn tally_counter() -> u32 { wait_lock_count() }\n\n\
         /// Holds the lock, holds the lock.\n\
         pub fn lock_total() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "wait_lock_count",
            "tally_counter",
            "lock_value",
            "lock_total",
            "lock_guard"
        ],
        "{names:?}"
    );
}

/// A brought-forward neighbor inherits part of its seed's score, so a lexically weak but
/// well-connected definition is not left below the answers it belongs with. Retune: the
/// share is a quarter of the seed's score, down from a half, and the neighbor's own score
/// must itself clear that quarter (the gate), so its shown score sits between a quarter
/// and a half of the seed's.
#[test]
fn a_brought_forward_neighbor_inherits_a_quarter_of_its_seed_s_score() {
    let (_dir, cg) = indexed(
        "/// Takes the lock while a holder waits.\n\
         pub fn lock_value() -> u32 { 1 }\n\n\
         /// Waits and waits for the lock.\n\
         pub fn lock_guard() -> u32 { lock_value() }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let by_name = |name: &str| {
        ranked.iter().find(|(n, _)| n.name == name).map(|(_, s)| *s).unwrap_or_else(|| panic!("{name} missing"))
    };
    let seed = by_name("lock_value");
    let neighbor = by_name("lock_guard");
    assert!(
        neighbor >= seed * 0.25,
        "neighbor {neighbor} should inherit a quarter of the seed {seed}"
    );
    assert!(
        neighbor < seed * 0.5,
        "neighbor {neighbor} should stay below half of the seed {seed}"
    );
}
