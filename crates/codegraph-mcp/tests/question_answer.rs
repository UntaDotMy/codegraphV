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
fn the_call_chain_is_followed_two_calls_down() {
    let (_dir, cg) = indexed(
        "/// Takes the lock: waits while another holder holds the lock.\n\
         pub fn lock_value() -> u32 { lock_inner() }\n\n\
         fn lock_inner() -> u32 { acquire_permit() }\n\n\
         fn acquire_permit() -> u32 { let wait = 1; wait }\n\n\
         pub fn wait_lock_count() -> u32 { 3 }\n",
    );
    let ranked = answer(&cg, &words(&["lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    let at = |name: &str| names.iter().position(|n| *n == name).unwrap_or_else(|| panic!("{name} missing: {names:?}"));
    assert_eq!((at("lock_value"), at("lock_inner"), at("acquire_permit")), (0, 1, 2), "{names:?}");
}

#[test]
fn a_definition_the_question_names_brings_the_code_it_calls() {
    let (_dir, cg) = indexed(
        "/// Guard lock, wait, holder: guard lock wait holder guard lock wait.\npub fn holder_wait_lock_a() -> u32 { 1 }\n\n\
         /// Guard lock, wait, holder: guard lock wait holder guard lock wait.\npub fn holder_wait_lock_b() -> u32 { 2 }\n\n\
         /// Guard lock, wait, holder: guard lock wait holder guard lock wait.\npub fn holder_wait_lock_c() -> u32 { 3 }\n\n\
         pub fn guard() -> u32 { acquire_permit() }\n\n\
         pub fn wait_once() -> u32 { 5 }\n\n\
         fn acquire_permit() -> u32 { let wait = 1; wait }\n",
    );
    let ranked = answer(&cg, &words(&["guard", "lock", "wait", "holder"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    let at = |name: &str| names.iter().position(|n| *n == name).unwrap_or_else(|| panic!("{name} missing: {names:?}"));
    assert!(at("guard") >= 2, "precondition: guard is not among the first two: {names:?}");
    assert!(at("wait_once") > at("guard"), "precondition: a definition that is not called ranks between them: {names:?}");
    assert_eq!(at("acquire_permit"), at("guard") + 1, "{names:?}");
}
