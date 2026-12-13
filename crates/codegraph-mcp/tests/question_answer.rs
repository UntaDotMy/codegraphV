//! `explore::question::answer` on small real indexes: what a question in words brings forward.

use codegraph_mcp::explore::question::{answer, missing_words, missing_words_capped};

fn indexed(source: &str) -> (tempfile::TempDir, codegraph_core::CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("lib.rs"), source).unwrap();
    let mut cg = codegraph_core::CodeGraph::init(dir.path().to_str().unwrap()).unwrap();
    cg.index_all(&Default::default(), None, None).unwrap();
    (dir, cg)
}

fn indexed_many(files: &[(&str, &str)]) -> (tempfile::TempDir, codegraph_core::CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (name, source) in files {
        let path = dir.path().join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, source).unwrap();
    }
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

/// B-05-R1 (Part 2 S2): `explore "movies quantum"` must bring the movie definition
/// forward with its source. The -ie stem (`movies` -> `movy`) never occurs literally
/// in a file that says `movie`, so a raw-substring pre-filter drops the file before
/// scoring and `movie` never ranks at all. `quantum` lives in its own file, so no
/// query stem occurs literally in movie.rs: the file only survives when the BM25F
/// score alone decides.
#[test]
fn movies_meets_movie_when_no_query_stem_occurs_literally() {
    let (_dir, cg) = indexed_many(&[
        (
            "movie.rs",
            "/// movie plays a video track for the viewer.\n\
             pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}\n",
        ),
        (
            "quantum.rs",
            "/// quantum state.\n\
             pub fn quantum() -> u32 {\n    1\n}\n",
        ),
    ]);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"movie"), "movies quantum must rank movie: {names:?}");
}

/// B-01: the helper reports the given words with no posting. (The explore gate
/// passes it identifier-shaped words always, and plain prose words too when the
/// query names nothing at all — Pilihan C; e.g. "decides" is gated only beside
/// an anchorless query — see render::explore and the explore_low_confidence pin.)
#[test]
fn every_query_word_needs_a_posting() {
    let (_dir, cg) = indexed_many(&[
        (
            "movie.rs",
            "/// movie plays a video track for the viewer.\n\
             pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}\n",
        ),
        (
            "quantum.rs",
            "/// quantum state.\n\
             pub fn quantum() -> u32 {\n    1\n}\n",
        ),
    ]);
    // Both stems have postings: `movies` -> `movy` meets `movie`, `quantum` meets itself.
    assert!(missing_words(&cg, &words(&["movies", "quantum"])).is_empty());
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    // One nonsense word vetoes even beside a real one, and a compound token is
    // checked per part: `zzzxqqq_movie` reports `zzzxqqq`, not `movie`.
    assert_eq!(missing_words(&cg, &words(&["zzzxqqq", "movie"])), ["zzzxqqq"]);
    assert_eq!(missing_words(&cg, &words(&["zzzxqqq_movie"])), ["zzzxqqq"]);
}

/// B-01, stem-space bar: `movies` must NOT veto when `movie` lives only in a
/// docstring or only in a body. The FTS index holds neither a stem nor body
/// text, so a lookup there would veto both; the check has to run in the same
/// stem space `answer()` scores.
#[test]
fn movies_is_not_missing_when_movie_lives_only_in_docs_or_bodies() {
    let (_dir, cg) = indexed_many(&[
        (
            "doc.rs",
            "/// Plays a movie file.\n\
             pub fn play(path: &str) -> String {\n    format!(\"playing {path}\")\n}\n",
        ),
        (
            "body.rs",
            "pub fn show() -> String {\n    let label = \"movie\";\n    label.to_string()\n}\n",
        ),
    ]);
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    assert_eq!(missing_words(&cg, &words(&["zzzxqqq"])), ["zzzxqqq"]);
}

/// B-01, cap exhaustion (Brian review): a scan cut short by the byte cap proves
/// nothing about the files it never reached, so it abstains instead of reporting.
/// The same word is reported missing by the complete scan.
#[test]
fn a_cut_short_scan_abstains_instead_of_reporting() {
    let (_dir, cg) = indexed_many(&[
        (
            "movie.rs",
            "/// movie plays a video track for the viewer.\n\
             pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}\n",
        ),
        (
            "quantum.rs",
            "/// quantum state.\n\
             pub fn quantum() -> u32 {\n    1\n}\n",
        ),
    ]);
    assert_eq!(missing_words(&cg, &words(&["zzzxqqq"])), ["zzzxqqq"]);
    assert!(missing_words_capped(&cg, &words(&["zzzxqqq"]), 0).is_empty());
}

/// B-01 + B-05-R1 together (Brian review): a code-shaped token whose first part is
/// a stem (`movies` -> `movy`) must NOT veto when that stem lives only in a body
/// and the second part is present — and a missing component is reported whichever
/// position it sits in.
#[test]
fn movies_format_passes_when_movie_is_body_only_and_format_is_present() {
    let (_dir, cg) = indexed_many(&[
        (
            "body.rs",
            "pub fn show() -> String {\n    let label = \"movie\";\n    label.to_string()\n}\n",
        ),
        (
            "format.rs",
            "/// Escape control characters when serializing a string.\n\
             pub fn format_escaped_str(input: &str) -> String {\n    input.replace('\\\\', \"\\\\\\\\\")\n}\n",
        ),
    ]);
    assert!(missing_words(&cg, &words(&["movies_format"])).is_empty());
    assert_eq!(missing_words(&cg, &words(&["zzzxqqq_format"])), ["zzzxqqq"]);
    assert_eq!(missing_words(&cg, &words(&["movie_zzzxqqq"])), ["zzzxqqq"]);
}
