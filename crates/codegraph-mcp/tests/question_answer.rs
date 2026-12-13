//! `explore::question::answer` on small real indexes: what a question in words brings forward.

use codegraph_mcp::explore::question::{
    answer, answer_capped, missing_words, missing_words_capped, split_identifier, stem,
};
use std::collections::{HashMap, HashSet};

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

/// Scores keyed by definition name, so two runs compare independent of order.
fn scores_by_name(ranked: &[(codegraph_types::Node, f64)]) -> Vec<(String, f64)> {
    let mut out: Vec<(String, f64)> = ranked.iter().map(|(n, s)| (n.name.clone(), *s)).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

const MOVIE_SRC: &str = "/// movie plays a video track for the viewer.\n\
     pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}\n";
const QUANTUM_SRC: &str = "/// quantum state.\n\
     pub fn quantum() -> u32 {\n    1\n}\n";
const WAKE_SRC: &str = "/// wake plays a chime for the sleeper.\n\
     pub fn wake() -> bool {\n    true\n}\n";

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

// --- R1: stem-space pre-filter (held-out drop fix) ---------------------------------
//
// R1 admits a file iff a query stem occurs in the stemmed tokens of a definition's
// name, path, docstring or body — the same tokenizer/stemmer/fields the BM25F score
// uses. A dropped file never joins the `n`/`df`/average population and spends none
// of the read budget. Tests marked FAIL-BEFORE fail on the pre-R1 code (no filter);
// tests marked PIN pass before and after and guard the semantics R1 must keep.

// R1, FAIL-BEFORE: a file with no query stem anywhere in its scored fields must
// leave every score exactly as if it were not there. Before R1 its definitions
// inflated the IDF population (`n`, average length) and moved every score —
// the M1 rescoring that dropped the held-out question.
#[test]
fn r1_files_without_a_query_stem_do_not_move_scores() {
    let (_dir_a, cg_a) = indexed_many(&[("movie.rs", MOVIE_SRC), ("quantum.rs", QUANTUM_SRC)]);
    let ranked_a = answer(&cg_a, &words(&["movies", "quantum"]), 10);
    let mut noise_src = String::new();
    for i in 0..24 {
        noise_src.push_str(&format!("pub fn zebra_{i}() -> u32 {{ {i} }}\n"));
    }
    let files: Vec<(&str, &str)> = vec![
        ("movie.rs", MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        ("noise.rs", &noise_src),
    ];
    let (_dir_b, cg_b) = indexed_many(&files);
    let ranked_b = answer(&cg_b, &words(&["movies", "quantum"]), 10);
    assert_eq!(scores_by_name(&ranked_a), scores_by_name(&ranked_b));
}

// R1, FAIL-BEFORE: a stem that occurs only as unscored text — a plain comment after
// a definition, never in its name/path/docstring/body — must not admit the file.
// This is what separates R1 (stem space, scored fields) from a raw-substring filter:
// the comment literally contains `movie`, yet the file must not move any score.
// (The comment trails the definition on purpose: a comment *above* a definition is
// that definition's docstring in this codebase, hence a scored field.)
#[test]
fn r1_a_stem_in_unscored_text_does_not_admit_the_file() {
    let (_dir_a, cg_a) = indexed_many(&[("movie.rs", MOVIE_SRC), ("quantum.rs", QUANTUM_SRC)]);
    let ranked_a = answer(&cg_a, &words(&["movies", "quantum"]), 10);
    let (_dir_b, cg_b) = indexed_many(&[
        ("movie.rs", MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        (
            "comment.rs",
            "pub fn unrelated() -> u32 {\n    1\n}\n// movie night, nothing to score here.\n",
        ),
    ]);
    let ranked_b = answer(&cg_b, &words(&["movies", "quantum"]), 10);
    assert_eq!(scores_by_name(&ranked_a), scores_by_name(&ranked_b));
}

// R1, FAIL-BEFORE: a raw substring that is not a token stem must not admit the
// file — even inside a scored field. The body token `awaken` literally contains
// `wake`, and `awakes` too, but neither stems to the query stem `wak`
// (`stem("wake") = "wak"`, `stem("awaken") = "awaken"`, `stem("awakes") = "awak"`),
// so under R1 the file is dropped and no score moves. Under the loose
// raw-substring reading the file would be admitted, its definitions would join
// `n` and the average length, and every score would move — this is the one case
// that separates official R1 from that reading (audit G1 / S2).
#[test]
fn r1_raw_substring_that_is_not_a_token_stem_does_not_admit_the_file() {
    let (_dir_a, cg_a) = indexed_many(&[("wake.rs", WAKE_SRC), ("quantum.rs", QUANTUM_SRC)]);
    let ranked_a = answer(&cg_a, &words(&["wake", "quantum"]), 10);
    let mut noise_src = String::new();
    for i in 0..8 {
        let token = if i % 2 == 0 { "awaken" } else { "awakes" };
        noise_src.push_str(&format!(
            "pub fn sleeper_{i}() -> String {{\n    let label = \"{token}\";\n    label.to_string()\n}}\n"
        ));
    }
    let files: Vec<(&str, &str)> = vec![
        ("wake.rs", WAKE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        ("noise.rs", &noise_src),
    ];
    let (_dir_b, cg_b) = indexed_many(&files);
    let ranked_b = answer(&cg_b, &words(&["wake", "quantum"]), 10);
    // The parity assertion is the discriminator: under the loose reading the
    // admitted noise definitions move `wake`/`quantum` scores via `n`/average.
    assert_eq!(scores_by_name(&ranked_a), scores_by_name(&ranked_b));
    let names_b: Vec<&str> = ranked_b.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(
        !names_b.iter().any(|n| n.starts_with("sleeper_")),
        "raw-substring file must not rank: {names_b:?}"
    );
}

// R1, parity PIN: a stem-variant match that lives only in a body (`movie` for query
// stem `movy`, name and docstring silent) is admitted — the B-05-R1 fix R1 keeps.
#[test]
fn r1_body_only_stem_variant_is_admitted() {
    let (_dir, cg) = indexed_many(&[
        (
            "show.rs",
            "pub fn play(path: &str) -> String {\n    let label = \"movie\";\n    let _ = path;\n    label.to_string()\n}\n",
        ),
        ("quantum.rs", QUANTUM_SRC),
    ]);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"play"), "body-only `movie` must admit the file: {names:?}");
}

// R1, PIN: a file that matches only through its path is admitted (path is a scored
// field, so a path-only match can score). This pins R1 against the R1b variant,
// where a path-only match would never admit a file.
#[test]
fn r1_path_only_match_is_admitted() {
    let (_dir, cg) = indexed_many(&[
        ("movie/notes.rs", "pub fn notes() -> u32 {\n    1\n}\n"),
        ("quantum.rs", QUANTUM_SRC),
    ]);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"notes"), "path-only `movie` must admit the file: {names:?}");
}

// R1, PIN: a query with no usable stem is answered with nothing, without panicking.
// `answer()` needs at least two stems of 3+ chars before any file is read, so a
// stem-less query has nothing to match on and nothing to filter — R1 does not
// change this floor, it is documented here so the behaviour stays deliberate.
#[test]
fn r1_a_query_with_no_usable_stem_returns_nothing() {
    let (_dir, cg) = indexed_many(&[("movie.rs", MOVIE_SRC), ("quantum.rs", QUANTUM_SRC)]);
    assert!(answer(&cg, &words(&["the", "a"]), 10).is_empty());
    assert!(answer(&cg, &words(&["is", "an"]), 10).is_empty());
    assert!(answer(&cg, &words(&["movies"]), 10).is_empty());
    assert!(answer(&cg, &Vec::<String>::new(), 10).is_empty());
}

// R1 + M2, FAIL-BEFORE: a dropped file spends none of the read budget. The noise
// file sorts first by path and is far larger than the cap, so if it consumed budget
// the scan would stop before the matching files; with R1 both matching definitions
// still rank. Uses the `answer_capped` seam (same pattern as `missing_words_capped`).
#[test]
fn r1_dropped_files_do_not_consume_the_read_budget() {
    let mut noise_src = String::new();
    for i in 0..150 {
        noise_src.push_str(&format!("pub fn zebra_{i}() -> u32 {{ {i} }}\n"));
    }
    let files: Vec<(&str, &str)> = vec![
        ("0_noise.rs", &noise_src),
        ("a_movie.rs", MOVIE_SRC),
        ("b_quantum.rs", QUANTUM_SRC),
    ];
    let (_dir, cg) = indexed_many(&files);
    // Room for exactly the two matching files, far less than the noise file.
    let cap = (MOVIE_SRC.len() + QUANTUM_SRC.len() - 1) as u64;
    assert!(noise_src.len() as u64 > cap);
    let ranked = answer_capped(&cg, &words(&["movies", "quantum"]), 10, cap);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"movie"), "dropped noise must not eat the budget: {names:?}");
    assert!(names.contains(&"quantum"), "dropped noise must not eat the budget: {names:?}");
}

// R1 + M2, PIN: the cap is cumulative over admitted files, not per file, and the
// scan visits files in deterministic path order (`ORDER BY path`). With room for
// exactly the first two matching files, the third — later by path — is never read,
// even though each file alone fits the cap.
#[test]
fn r1_read_budget_stops_at_the_deterministic_path_boundary() {
    let a_src = "/// quantum state.\n\
         pub fn alpha_answer() -> u32 {\n    let quantum = 1;\n    quantum\n}\n";
    let b_src = "/// quantum state.\n\
         pub fn beta_answer() -> u32 {\n    let quantum = 1;\n    quantum\n}\n";
    let c_src = "/// quantum state.\n\
         pub fn gamma_answer() -> u32 {\n    let quantum = 1;\n    quantum\n}\n";
    let files: Vec<(&str, &str)> = vec![
        ("a_first.rs", a_src),
        ("b_second.rs", b_src),
        ("c_third.rs", c_src),
    ];
    let (_dir, cg) = indexed_many(&files);
    let cap = (a_src.len() + b_src.len() - 1) as u64;
    let ranked = answer_capped(&cg, &words(&["movies", "quantum"]), 10, cap);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"alpha_answer"), "first by path must be read: {names:?}");
    assert!(names.contains(&"beta_answer"), "second by path must be read: {names:?}");
    assert!(!names.contains(&"gamma_answer"), "third by path is past the cap: {names:?}");
    // Same order, same cap, same answers: the boundary is deterministic.
    let again = answer_capped(&cg, &words(&["movies", "quantum"]), 10, cap);
    assert_eq!(scores_by_name(&ranked), scores_by_name(&again));
}

// R1, PIN: punctuation splits tokens exactly as scoring tokenizes them, so a body
// that says `foo-bar` / `foo.bar` admits the file for query stem `foo`.
#[test]
fn r1_punctuation_splits_tokens_like_scoring_does() {
    let (_dir, cg) = indexed_many(&[
        (
            "punct.rs",
            "pub fn dash() -> String {\n    let label = \"foo-bar foo.bar\";\n    label.to_string()\n}\n",
        ),
        ("quantum.rs", QUANTUM_SRC),
    ]);
    let ranked = answer(&cg, &words(&["foo", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"dash"), "punctuation-split `foo` must admit the file: {names:?}");
}

// R1, PIN: non-ASCII words match after the same lower-casing scoring uses, so a
// body that says `café` admits the file for the query word `café`.
#[test]
fn r1_unicode_words_match_after_the_same_lowercasing_as_scoring() {
    let (_dir, cg) = indexed_many(&[
        (
            "cafe.rs",
            "pub fn order() -> String {\n    let label = \"café\";\n    label.to_string()\n}\n",
        ),
        ("quantum.rs", QUANTUM_SRC),
    ]);
    let ranked = answer(&cg, &words(&["café", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"order"), "unicode `café` must admit the file: {names:?}");
}

// --- F1: staged (chunked) admission scan (RSS fix) ---------------------------
//
// F1 replaces the whole-file read in the admission decision with a staged
// scan of the file's bytes in fixed-size chunks, keeping the R1 stem-space
// predicate exactly: the same tokenizer/stemmer/fields, the same admit/drop
// decision for every file. These tests are PINs: they pass on the pre-F1 (R1)
// code too, and fail if the staged scan loses a match (chunk edge, line edge,
// long token) or admits a file R1 drops (unscored text, budget). The staged
// scan itself is pinned directly by unit tests in `question.rs`, which need
// the implementation to compile — like the R1 budget tests needed the
// `answer_capped` seam.

// F1, PIN: a stem near the end of a big file — past the first 64 KiB chunk,
// inside the body's 400-line window — is still admitted. A scan that only
// reads a prefix, or that stops at a chunk edge, would drop the file.
#[test]
fn f1_big_file_with_a_stem_at_the_end_is_admitted() {
    let mut src = String::from("pub fn play() -> String {\n");
    for _ in 0..350 {
        src.push_str("// ");
        src.push_str(&"x".repeat(197));
        src.push('\n');
    }
    src.push_str("    let label = \"movie\";\n    label.to_string()\n}\n");
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"play"), "stem at the end of a big file must admit it: {names:?}");
}

// F1, PIN: the `movies` token straddles the 64 KiB chunk edge (`mov` in the
// first chunk, `ies` in the next). A staged scan without carry-over across the
// edge sees `mov` and `ies`, neither of which stems to `movy`, and drops the
// file. The byte offset is asserted so the fixture really straddles the edge.
#[test]
fn f1_stem_split_across_a_chunk_boundary_is_admitted() {
    let head = "pub fn play() -> String {\n    let label = \"";
    let mut src = String::from(head);
    src.push_str(&"x".repeat(65_532 - head.len()));
    src.push_str(" movies\";\n    label.to_string()\n}\n");
    assert_eq!(src.find("movies").unwrap(), 65_533, "fixture must straddle the chunk edge");
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"play"), "token split across the chunk edge must admit the file: {names:?}");
}

// F1, PIN: the `café` token straddles the chunk edge in the middle of its
// two-byte `é` (0xC3 in the first chunk, 0xA9 in the next). A scan that
// decodes each chunk on its own either rejects the file as invalid UTF-8 or
// loses the token; the staged scan must carry the incomplete character over.
#[test]
fn f1_unicode_stem_split_across_a_chunk_boundary_is_admitted() {
    let head = "pub fn play() -> String {\n    let label = \"";
    let mut src = String::from(head);
    src.push_str(&"x".repeat(65_531 - head.len()));
    src.push_str(" café\";\n    label.to_string()\n}\n");
    assert_eq!(src.find("café").unwrap(), 65_532, "fixture must straddle the chunk edge");
    assert_eq!(src.as_bytes()[65_535], 0xC3, "é must split across the chunk edge");
    assert_eq!(src.as_bytes()[65_536], 0xA9, "é must split across the chunk edge");
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    let ranked = answer(&cg, &words(&["café", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"play"), "unicode token split across the chunk edge must admit the file: {names:?}");
}

// F1, PIN: a token split across a line is two tokens, not one. The body says
// `mov` at the end of one line and `ie` at the start of the next, so no
// `movie` token exists — the staged scan must not merge tokens across lines
// (the join in scoring puts a newline between lines, which is a separator).
#[test]
fn f1_token_split_across_a_line_is_not_a_match() {
    let (_dir_a, cg_a) = indexed_many(&[("movie.rs", MOVIE_SRC), ("quantum.rs", QUANTUM_SRC)]);
    let ranked_a = answer(&cg_a, &words(&["movies", "quantum"]), 10);
    let (_dir_b, cg_b) = indexed_many(&[
        ("movie.rs", MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        (
            "split.rs",
            "pub fn check() -> String {\n    let a = \"mov\";\n    let b = \"ie\";\n    format!(\"{a}{b}\")\n}\n",
        ),
    ]);
    let ranked_b = answer(&cg_b, &words(&["movies", "quantum"]), 10);
    assert_eq!(scores_by_name(&ranked_a), scores_by_name(&ranked_b));
}

// F1, PIN: a stem that occurs only as unscored text in a big file — a comment
// after the definition, past the first 64 KiB chunk — must not admit the
// file. A staged scan that greps the whole file for stems would admit it and
// move every score; the scan may only tokenize body lines.
#[test]
fn f1_big_unscored_text_does_not_admit_the_file() {
    let (_dir_a, cg_a) = indexed_many(&[("movie.rs", MOVIE_SRC), ("quantum.rs", QUANTUM_SRC)]);
    let ranked_a = answer(&cg_a, &words(&["movies", "quantum"]), 10);
    let mut src = String::from("pub fn unrelated() -> u32 {\n    1\n}\n");
    for _ in 0..700 {
        src.push_str("// movie night, nothing to score here. ");
        src.push_str(&"x".repeat(60));
        src.push('\n');
    }
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![
        ("movie.rs", MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        ("comment.rs", &src),
    ];
    let (_dir_b, cg_b) = indexed_many(&files);
    let ranked_b = answer(&cg_b, &words(&["movies", "quantum"]), 10);
    assert_eq!(scores_by_name(&ranked_a), scores_by_name(&ranked_b));
}

// F1, PIN: a file whose only match is in a definition's name is admitted even
// when its (big, multi-chunk) body holds no query stem. The name comes from
// the index, so the staged scan must check it without needing a body match.
#[test]
fn f1_name_only_match_in_a_big_file_is_admitted() {
    let mut src = String::from("/// Plays a track.\npub fn movie_player() -> String {\n");
    for _ in 0..350 {
        src.push_str("// ");
        src.push_str(&"x".repeat(197));
        src.push('\n');
    }
    src.push_str("    let label = \"track\";\n    label.to_string()\n}\n");
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"movie_player"), "name-only `movie` must admit the big file: {names:?}");
}

// F1, PIN: a file whose only match is in a definition's docstring is admitted
// even when its (big, multi-chunk) body holds no query stem.
#[test]
fn f1_doc_only_match_in_a_big_file_is_admitted() {
    let mut src = String::from("/// movie night, every Friday.\npub fn play() -> String {\n");
    for _ in 0..350 {
        src.push_str("// ");
        src.push_str(&"x".repeat(197));
        src.push('\n');
    }
    src.push_str("    let label = \"track\";\n    label.to_string()\n}\n");
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"play"), "doc-only `movie` must admit the big file: {names:?}");
}

// F1 + M2, PIN: a dropped file spends none of the read budget, however big it
// is. The noise file sorts first by path and spans several chunks; with room
// for exactly the two matching files, both matching definitions still rank.
#[test]
fn f1_big_dropped_file_does_not_consume_the_read_budget() {
    let mut noise_src = String::new();
    for i in 0..3000 {
        noise_src.push_str(&format!("pub fn zebra_{i}() -> u32 {{ {i} }}\n"));
    }
    assert!(noise_src.len() > 64 * 1024, "fixture must span chunks: {}", noise_src.len());
    let files: Vec<(&str, &str)> = vec![
        ("0_noise.rs", &noise_src),
        ("a_movie.rs", MOVIE_SRC),
        ("b_quantum.rs", QUANTUM_SRC),
    ];
    let (_dir, cg) = indexed_many(&files);
    let cap = (MOVIE_SRC.len() + QUANTUM_SRC.len() - 1) as u64;
    assert!(noise_src.len() as u64 > cap);
    let ranked = answer_capped(&cg, &words(&["movies", "quantum"]), 10, cap);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert!(names.contains(&"movie"), "dropped big noise must not eat the budget: {names:?}");
    assert!(names.contains(&"quantum"), "dropped big noise must not eat the budget: {names:?}");
}

// --- GATE: staged (chunked) missing-words scan (RSS fix) --------------------
//
// The gate (`missing_words_capped`) replaces the whole-file `read_to_string`
// with a staged scan of the file's bytes in fixed-size chunks, keeping the
// B-01 predicate exactly: the same tokenizer/stemmer/fields, the same
// missing/not-missing decision for every query, the same cap and early-stop
// semantics. These tests are PINs: they pass on the pre-gate code too, and
// fail if the staged scan loses a stem (chunk edge, line edge, long token),
// reports a stem the old gate would have found, or charges the read budget
// differently (cap, invalid files). The staged scan itself is pinned directly
// by unit tests in `question.rs`, which need the implementation to compile —
// like the R1 budget tests needed the `answer_capped` seam.

// GATE, PIN: a stem near the end of a big file — past the first 64 KiB chunk,
// inside the body's 400-line window — is still found, so the word is not
// missing. A scan that only reads a prefix, or that stops at a chunk edge,
// would report it missing.
#[test]
fn gate_big_file_with_a_stem_at_the_end_is_found() {
    let mut src = String::from("pub fn play() -> String {\n");
    for _ in 0..350 {
        src.push_str("// ");
        src.push_str(&"x".repeat(197));
        src.push('\n');
    }
    src.push_str("    let label = \"movie\";\n    label.to_string()\n}\n");
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    assert!(missing_words(&cg, &words(&["movies", "quantum"])).is_empty());
}

// GATE, PIN: the `movies` token straddles the 64 KiB chunk edge (`mov` in the
// first chunk, `ies` in the next). A staged scan without carry-over across the
// edge sees `mov` and `ies`, neither of which stems to `movy`, and reports
// `movies` missing. The byte offset is asserted so the fixture really
// straddles the edge.
#[test]
fn gate_stem_split_across_a_chunk_boundary_is_found() {
    let head = "pub fn play() -> String {\n    let label = \"";
    let mut src = String::from(head);
    src.push_str(&"x".repeat(65_532 - head.len()));
    src.push_str(" movies\";\n    label.to_string()\n}\n");
    assert_eq!(src.find("movies").unwrap(), 65_533, "fixture must straddle the chunk edge");
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    assert!(missing_words(&cg, &words(&["movies", "quantum"])).is_empty());
}

// GATE, PIN: the `café` token straddles the chunk edge in the middle of its
// two-byte `é` (0xC3 in the first chunk, 0xA9 in the next). A scan that
// decodes each chunk on its own either rejects the file as invalid UTF-8 or
// loses the token; the staged scan must carry the incomplete character over.
#[test]
fn gate_unicode_stem_split_across_a_chunk_boundary_is_found() {
    let head = "pub fn play() -> String {\n    let label = \"";
    let mut src = String::from(head);
    src.push_str(&"x".repeat(65_531 - head.len()));
    src.push_str(" café\";\n    label.to_string()\n}\n");
    assert_eq!(src.find("café").unwrap(), 65_532, "fixture must straddle the chunk edge");
    assert_eq!(src.as_bytes()[65_535], 0xC3, "é must split across the chunk edge");
    assert_eq!(src.as_bytes()[65_536], 0xA9, "é must split across the chunk edge");
    let files: Vec<(&str, &str)> = vec![("big.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    assert!(missing_words(&cg, &words(&["café", "quantum"])).is_empty());
}

// GATE, PIN: a token split across a line is two tokens, not one. The body says
// `mov` at the end of one line and `ie` at the start of the next, so no
// `movie` token exists — the staged scan must not merge tokens across lines
// (the join in the old gate puts a newline between lines, which is a separator).
// `quantum` is found in its own file, so only `movies` is reported.
#[test]
fn gate_token_split_across_a_line_is_still_missing() {
    let (_dir, cg) = indexed_many(&[
        ("quantum.rs", QUANTUM_SRC),
        (
            "split.rs",
            "pub fn check() -> String {\n    let a = \"mov\";\n    let b = \"ie\";\n    format!(\"{a}{b}\")\n}\n",
        ),
    ]);
    assert_eq!(missing_words(&cg, &words(&["movies", "quantum"])), ["movies"]);
}

// GATE, PIN: a big file that cannot be read as UTF-8 charges nothing to the
// read budget. The old gate's `read_to_string` fails on it, so `read` does not
// grow — with room for exactly the two matching files, the scan still
// completes and reports the nonsense word instead of abstaining. The file is
// indexed valid and then overwritten with invalid bytes, so the index still
// lists it and its (stem-free) name; only its on-disk bytes are unreadable.
#[test]
fn gate_big_unreadable_file_does_not_consume_the_read_budget() {
    let files: Vec<(&str, &str)> = vec![
        ("0_invalid.rs", "pub fn unrelated() -> u32 {\n    1\n}\n"),
        ("a_movie.rs", MOVIE_SRC),
        ("b_quantum.rs", QUANTUM_SRC),
    ];
    let (dir, cg) = indexed_many(&files);
    // Same length class as the duel's `parser.c`: far larger than the cap.
    let mut invalid = vec![b'x'; 70_000];
    invalid.push(0xff);
    std::fs::write(dir.path().join("0_invalid.rs"), &invalid).unwrap();
    let cap = (MOVIE_SRC.len() + QUANTUM_SRC.len()) as u64;
    assert!(invalid.len() as u64 > cap);
    assert_eq!(missing_words_capped(&cg, &words(&["zzzxqqq"]), cap), ["zzzxqqq"]);
}

// GATE, PIN: the read cap is consulted at file boundaries, and the file that
// crosses it is still fully scanned and charged. `0_big.rs` holds `movie` in
// its body and is one byte over the cap; the old gate reads it whole (its stem
// counts) and only abstains at the next file, so the scan reports nothing. A
// scan that skipped the crossing file, or that did not charge it, would read
// `a_quantum.rs`, find `quantum`, and report `movies` instead.
#[test]
fn gate_cap_is_checked_at_file_boundaries_after_a_full_scan() {
    let mut src = String::from("pub fn play() -> String {\n");
    for _ in 0..10 {
        src.push_str("// ");
        src.push_str(&"x".repeat(197));
        src.push('\n');
    }
    src.push_str("    let label = \"movie\";\n    label.to_string()\n}\n");
    let files: Vec<(&str, &str)> = vec![("0_big.rs", &src), ("a_quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    let cap = (src.len() - 1) as u64;
    assert!(missing_words_capped(&cg, &words(&["movies", "quantum"]), cap).is_empty());
    // Control: with room for both files the same query completes.
    assert!(missing_words(&cg, &words(&["movies", "quantum"])).is_empty());
}

// GATE, PIN: a file that crosses the cap mid-read is still read whole — the cap
// is consulted only at file boundaries, never inside a file. The `movie` stem
// sits near the end of `0_big.rs`, far past the tiny cap; the old gate reads
// the file whole anyway (its stem counts). A scan that stopped reading at the
// cap would never reach the stem and would report `movies` instead.
#[test]
fn gate_file_crossing_the_cap_is_still_read_whole() {
    let mut src = String::from("pub fn play() -> String {\n");
    for _ in 0..10 {
        src.push_str("// ");
        src.push_str(&"x".repeat(197));
        src.push('\n');
    }
    src.push_str("    let label = \"movie\";\n    label.to_string()\n}\n");
    assert!(src.len() > 100, "fixture must cross the tiny cap: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("0_big.rs", &src)];
    let (_dir, cg) = indexed_many(&files);
    assert!(missing_words_capped(&cg, &words(&["movies"]), 100).is_empty());
}

// GATE, PIN: a file whose tail is not valid UTF-8 contributes no body stem at
// all — not even one in its head. The old gate's `read_to_string` fails on the
// whole file, so `movie` in the head is lost with the invalid tail. A staged
// scan that stopped reading once `movie` was found would report nothing
// instead. The file is indexed valid and then given an invalid tail, so the
// index still lists it and its body window.
#[test]
fn gate_invalid_tail_discards_a_body_stem_found_in_the_head() {
    let src = "pub fn show() -> String {\n    let label = \"movie\";\n    label.to_string()\n}\n";
    let files: Vec<(&str, &str)> = vec![("body.rs", src)];
    let (dir, cg) = indexed_many(&files);
    // Control: the valid file answers the word.
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    let mut bytes = src.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\n");
    std::fs::write(dir.path().join("body.rs"), &bytes).unwrap();
    assert_eq!(missing_words(&cg, &words(&["movies"])), ["movies"]);
}

// GATE, PIN: a file that cannot be read as UTF-8 loses only its body — its
// path, names and docstrings come from the index and still count. Each case is
// indexed valid (control: the word is found) and then given an invalid tail;
// the word must stay found through its index field alone.
#[test]
fn gate_invalid_file_keeps_its_index_fields() {
    // Name-only: the stem lives in the definition's name.
    let name_src = "pub fn movie_player() -> String {\n    let label = \"track\";\n    label.to_string()\n}\n";
    let (dir, cg) = indexed_many(&[("plain.rs", name_src)]);
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    let mut bytes = name_src.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\n");
    std::fs::write(dir.path().join("plain.rs"), &bytes).unwrap();
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    // Doc-only: the stem lives in the definition's docstring.
    let doc_src = "/// movie night, every Friday.\npub fn play() -> String {\n    let label = \"track\";\n    label.to_string()\n}\n";
    let (dir, cg) = indexed_many(&[("plain.rs", doc_src)]);
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    let mut bytes = doc_src.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\n");
    std::fs::write(dir.path().join("plain.rs"), &bytes).unwrap();
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    // Path-only: the stem lives in the file's path.
    let path_src = "pub fn notes() -> u32 {\n    1\n}\n";
    let (dir, cg) = indexed_many(&[("movie/notes.rs", path_src)]);
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
    let mut bytes = path_src.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\n");
    std::fs::write(dir.path().join("movie/notes.rs"), &bytes).unwrap();
    assert!(missing_words(&cg, &words(&["movies"])).is_empty());
}

// GATE, PIN: a stem that occurs only as unscored text in a big file — a comment
// after the definition, past the first 64 KiB chunk — does not clear the word.
// A staged scan that greps the whole file for stems would find `movie` in the
// comment and report nothing; the scan may only tokenize body lines.
// `quantum` is found in its own file, so only `movies` is reported.
#[test]
fn gate_big_unscored_text_does_not_clear_the_word() {
    let mut src = String::from("pub fn unrelated() -> u32 {\n    1\n}\n");
    for _ in 0..700 {
        src.push_str("// movie night, nothing to score here. ");
        src.push_str(&"x".repeat(60));
        src.push('\n');
    }
    assert!(src.len() > 64 * 1024, "fixture must span chunks: {}", src.len());
    let files: Vec<(&str, &str)> = vec![("comment.rs", &src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    assert_eq!(missing_words(&cg, &words(&["movies", "quantum"])), ["movies"]);
}

// GATE, PIN: a file whose only match is in a definition's name (or docstring)
// is found even when its (big, multi-chunk) body holds no query stem. The name
// and docstring come from the index, so the staged scan must check them without
// needing a body match.
#[test]
fn gate_name_only_and_doc_only_matches_in_big_files_are_found() {
    let mut name_src = String::from("/// Plays a track.\npub fn movie_player() -> String {\n");
    for _ in 0..350 {
        name_src.push_str("// ");
        name_src.push_str(&"x".repeat(197));
        name_src.push('\n');
    }
    name_src.push_str("    let label = \"track\";\n    label.to_string()\n}\n");
    assert!(name_src.len() > 64 * 1024, "fixture must span chunks: {}", name_src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &name_src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    assert!(missing_words(&cg, &words(&["movies", "quantum"])).is_empty());
    let mut doc_src = String::from("/// movie night, every Friday.\npub fn play() -> String {\n");
    for _ in 0..350 {
        doc_src.push_str("// ");
        doc_src.push_str(&"x".repeat(197));
        doc_src.push('\n');
    }
    doc_src.push_str("    let label = \"track\";\n    label.to_string()\n}\n");
    assert!(doc_src.len() > 64 * 1024, "fixture must span chunks: {}", doc_src.len());
    let files: Vec<(&str, &str)> = vec![("big.rs", &doc_src), ("quantum.rs", QUANTUM_SRC)];
    let (_dir, cg) = indexed_many(&files);
    assert!(missing_words(&cg, &words(&["movies", "quantum"])).is_empty());
}

// --- F3: compact per-definition stats (RSS fix) ---------------------------
//
// F3 replaces the retained full `Document`s — four stem maps per definition,
// the body map holding every distinct stem of up to 400 lines — with compact
// per-definition statistics: per-field total stem counts (for `length`),
// per-query-stem counts per field (for tf and df), node, factor, bonus.
// These tests are PINs: they assert the exact (Node, score) output of
// `answer()` — file, name and id, in rank order, with the score bit-for-bit —
// recomputed by an independent oracle in this file from the fixture sources
// alone. They pass on the pre-F3 code and fail if F3's compact stats lose or
// move a single count. Discrimination was shown before implementation with a
// replica of the scorer: length-from-query-stems-only, dropped path tf,
// dropped doc tf, dropped bonus, dropped test factor, df = n, and stem-less
// definitions dropped from the population each move at least one pinned
// score (see the F3 report). Edge cases pinned: a query stem missing from
// some fields (path-only, doc-only, body-only), a stem-less definition in an
// admitted file (it still joins n and the average length), the test factor
// (0.2, lifted when tests are asked), the name bonus, and a big file with
// many definitions whose longest body is capped at 400 lines.

// One definition of an F3 fixture: its indexed position, docstring, and id
// (the id is `function:` + the first 16 bytes of SHA-256 over
// "path:function:name:start_line", as `NodeIdAllocator` builds it).
struct F3Def {
    name: &'static str,
    start: u32,
    end: u32,
    doc: Option<&'static str>,
    id: &'static str,
}

struct F3File<'a> {
    path: &'a str,
    source: &'a str,
    defs: &'a [F3Def],
    in_tests: bool,
}

/// The stems of a text's words, identifiers split — the same tokenization
/// `answer()` scores, via its public helpers.
fn f3_stems(text: &str) -> Vec<String> {
    split_identifier(text)
        .into_iter()
        .filter(|p| p.chars().count() >= 2)
        .map(|p| stem(&p))
        .collect()
}

fn f3_counts(stems: Vec<String>) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for s in stems {
        *map.entry(s).or_default() += 1;
    }
    map
}

/// Independent BM25F oracle for the F3 pins: recomputes every (Node, score)
/// from the fixture sources alone — its own counting, its own formula — so
/// the test fails bit-for-bit if the compact stats lose a count. Field order
/// is [name, path, doc, body]; weights 3/2/2/1, K1 1.2, B 0.75, test factor
/// 0.2, body window capped at start + 400 lines — all as `answer_capped`
/// has them. Fixtures hold no calls between definitions, so the callee
/// follow-on is a no-op and the oracle does not model it.
fn f3_oracle(files: &[F3File], words: &[&str]) -> Vec<(String, String, String, u64)> {
    let mut seen = HashSet::new();
    let mut query: Vec<String> = Vec::new();
    for w in words {
        for s in f3_stems(w) {
            if s.chars().count() >= 3 && seen.insert(s.clone()) {
                query.push(s);
            }
        }
    }
    assert!(query.len() >= 2, "answer() needs at least two usable stems");
    let named: HashSet<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let tests_asked = named.iter().any(|w| {
        matches!(
            w.as_str(),
            "test"
                | "tests"
                | "tested"
                | "testing"
                | "bench"
                | "benchmark"
                | "example"
                | "examples"
                | "fixture"
                | "spec"
        )
    });
    // (file, name, id, fields [name, path, doc, body], length, factor, bonus)
    let mut docs: Vec<(String, String, String, [HashMap<String, usize>; 4], f64, f64, bool)> =
        Vec::new();
    for file in files {
        let lines: Vec<&str> = file.source.lines().collect();
        let path_stems =
            f3_stems(file.path.rsplit_once('.').map_or(file.path, |(p, _)| p));
        let mut file_docs = Vec::new();
        let mut admitted = false;
        for def in file.defs {
            let start = def.start.max(1) as usize;
            let end = (def.end.min(def.start.saturating_add(400)) as usize).min(lines.len());
            let body_text =
                if start <= end { lines[start - 1..end].join("\n") } else { String::new() };
            let fields = [
                f3_counts(f3_stems(def.name)),
                f3_counts(path_stems.clone()),
                f3_counts(def.doc.map(f3_stems).unwrap_or_default()),
                f3_counts(f3_stems(&body_text)),
            ];
            if query.iter().any(|t| fields.iter().any(|m| m.contains_key(t))) {
                admitted = true;
            }
            let length = 3.0 * fields[0].values().sum::<usize>() as f64
                + 2.0 * fields[1].values().sum::<usize>() as f64
                + 2.0 * fields[2].values().sum::<usize>() as f64
                + fields[3].values().sum::<usize>() as f64;
            let factor = if file.in_tests && !tests_asked { 0.2 } else { 1.0 };
            let bonus = named.contains(&def.name.to_lowercase());
            file_docs.push((
                file.path.to_string(),
                def.name.to_string(),
                def.id.to_string(),
                fields,
                length,
                factor,
                bonus,
            ));
        }
        // Admission is per file: every definition of an admitted file joins
        // the population, even one with no query stem at all.
        if admitted {
            docs.extend(file_docs);
        }
    }
    assert!(!docs.is_empty(), "fixture admits nothing");
    let n = docs.len() as f64;
    let average = docs.iter().map(|d| d.4).sum::<f64>() / n;
    let df: HashMap<&String, f64> = query
        .iter()
        .map(|t| (t, docs.iter().filter(|d| d.3.iter().any(|m| m.contains_key(t))).count() as f64))
        .collect();
    let mut scored: Vec<(String, String, String, f64)> = docs
        .iter()
        .map(|d| {
            let norm = 1.0 - 0.75 + 0.75 * d.4 / average.max(1.0);
            let mut score: f64 = query
                .iter()
                .map(|t| {
                    let tf = 3.0 * *d.3[0].get(t).unwrap_or(&0) as f64
                        + 2.0 * *d.3[1].get(t).unwrap_or(&0) as f64
                        + 2.0 * *d.3[2].get(t).unwrap_or(&0) as f64
                        + *d.3[3].get(t).unwrap_or(&0) as f64;
                    if tf == 0.0 {
                        return 0.0;
                    }
                    let idf = (1.0 + (n - df[t] + 0.5) / (df[t] + 0.5)).ln();
                    idf * tf * (1.2 + 1.0) / (tf + 1.2 * norm)
                })
                .sum();
            score *= d.5;
            if d.6 {
                score += score.max(1.0);
            }
            (d.0.clone(), d.1.clone(), d.2.clone(), score)
        })
        .filter(|(_, _, _, s)| *s > 0.0)
        .collect();
    scored.sort_by(|a, b| b.3.total_cmp(&a.3).then_with(|| a.2.cmp(&b.2)));
    let mut names = HashSet::new();
    scored.retain(|(f, n, _, _)| names.insert((f.clone(), n.clone())));
    scored.into_iter().map(|(f, n, id, s)| (f, n, id, s.to_bits())).collect()
}

/// `answer()` output as (file, name, id, score bits), in rank order.
fn f3_ranked(ranked: &[(codegraph_types::Node, f64)]) -> Vec<(String, String, String, u64)> {
    ranked
        .iter()
        .map(|(n, s)| (n.file_path.clone(), n.name.clone(), n.id.clone(), s.to_bits()))
        .collect()
}

const F3_MOVIE_SRC: &str = "/// movie plays a video track for the viewer.\n\
     pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}\n\
     pub fn unrelated() -> u32 {\n    1\n}\n";
const F3_NOTES_SRC: &str = "pub fn notes() -> u32 {\n    1\n}\n";

const F3_DEFS_MOVIE: &[F3Def] = &[
    F3Def {
        name: "movie",
        start: 2,
        end: 6,
        doc: Some("movie plays a video track for the viewer."),
        id: "function:79afef69830c436a976a4f3d872e3494",
    },
    F3Def {
        name: "unrelated",
        start: 7,
        end: 9,
        doc: None,
        id: "function:ff038d9f322ad80d927b60d8fc542e10",
    },
];
const F3_DEFS_QUANTUM: &[F3Def] = &[F3Def {
    name: "quantum",
    start: 2,
    end: 4,
    doc: Some("quantum state."),
    id: "function:e173f92868bffe2ac7a6ff666b12a2b1",
}];
const F3_DEFS_NOTES: &[F3Def] = &[F3Def {
    name: "notes",
    start: 1,
    end: 3,
    doc: None,
    id: "function:a96c28e82c22fd117dfa7a85295f0258",
}];
const F3_DEFS_MOVIE_TESTS: &[F3Def] = &[
    F3Def {
        name: "movie",
        start: 2,
        end: 6,
        doc: Some("movie plays a video track for the viewer."),
        id: "function:80a4fb6aa13f6f409de9f0c7b514e80b",
    },
    F3Def {
        name: "unrelated",
        start: 7,
        end: 9,
        doc: None,
        id: "function:6a2257485dd45fe588935d4a7aabb09b",
    },
];

// F3, PIN: every field contributes, and a stem-less definition in an admitted
// file still joins the population. `movie` holds `movy` in name, path, doc
// and body; `unrelated` holds it only through the file path; `notes` holds
// it only through the directory path; `quantum` holds `quantum` in every
// field. A compact-stats bug that drops any field, or that drops stem-less
// definitions from n and the average length, moves a pinned score.
#[test]
fn f3_exact_scores_cover_every_field_and_a_stemless_definition() {
    let (_dir, cg) = indexed_many(&[
        ("movie.rs", F3_MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        ("movie/notes.rs", F3_NOTES_SRC),
    ]);
    let files = [
        F3File { path: "movie.rs", source: F3_MOVIE_SRC, defs: F3_DEFS_MOVIE, in_tests: false },
        F3File { path: "quantum.rs", source: QUANTUM_SRC, defs: F3_DEFS_QUANTUM, in_tests: false },
        F3File {
            path: "movie/notes.rs",
            source: F3_NOTES_SRC,
            defs: F3_DEFS_NOTES,
            in_tests: false,
        },
    ];
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    assert_eq!(f3_ranked(&ranked), f3_oracle(&files, &["movies", "quantum"]));
}

// F3, PIN: the name bonus survives. Same corpus and same stems as the
// previous test — only the words as written change (`movie` for `movies`) —
// so the bonus is the only thing that may move, and it moves `movie` by
// exactly max(score, 1.0).
#[test]
fn f3_name_bonus_is_kept() {
    let (_dir, cg) = indexed_many(&[
        ("movie.rs", F3_MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
        ("movie/notes.rs", F3_NOTES_SRC),
    ]);
    let files = [
        F3File { path: "movie.rs", source: F3_MOVIE_SRC, defs: F3_DEFS_MOVIE, in_tests: false },
        F3File { path: "quantum.rs", source: QUANTUM_SRC, defs: F3_DEFS_QUANTUM, in_tests: false },
        F3File {
            path: "movie/notes.rs",
            source: F3_NOTES_SRC,
            defs: F3_DEFS_NOTES,
            in_tests: false,
        },
    ];
    let ranked = answer(&cg, &words(&["movie", "quantum"]), 10);
    assert_eq!(f3_ranked(&ranked), f3_oracle(&files, &["movie", "quantum"]));
    let plain = answer(&cg, &words(&["movies", "quantum"]), 10);
    let movie_plain = plain.iter().find(|(n, _)| n.name == "movie").unwrap().1;
    let movie_bonus = ranked.iter().find(|(n, _)| n.name == "movie").unwrap().1;
    assert_eq!(movie_bonus.to_bits(), (movie_plain + movie_plain.max(1.0)).to_bits());
}

// F3, PIN: the test factor survives both ways. In `tests/` the definitions
// keep a fifth of their score — unless the question asks about tests, when
// the factor lifts to 1.0 and `tests` joins the query as a third stem.
#[test]
fn f3_test_factor_is_kept_and_lifted_when_tests_are_asked() {
    let (_dir, cg) = indexed_many(&[
        ("tests/movie_check.rs", F3_MOVIE_SRC),
        ("quantum.rs", QUANTUM_SRC),
    ]);
    let files = [
        F3File {
            path: "tests/movie_check.rs",
            source: F3_MOVIE_SRC,
            defs: F3_DEFS_MOVIE_TESTS,
            in_tests: true,
        },
        F3File { path: "quantum.rs", source: QUANTUM_SRC, defs: F3_DEFS_QUANTUM, in_tests: false },
    ];
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    assert_eq!(f3_ranked(&ranked), f3_oracle(&files, &["movies", "quantum"]));
    let ranked_asked = answer(&cg, &words(&["movies", "quantum", "tests"]), 10);
    assert_eq!(f3_ranked(&ranked_asked), f3_oracle(&files, &["movies", "quantum", "tests"]));
}

/// The big-file fixture, built exactly as the oracle's fixture is built:
/// `alpha` (quantum in its docstring), `beta` (movie in its body, among
/// filler), one 450-line body (its window is capped at start + 400 lines),
/// and seven stem-less filler definitions that still join the population.
fn f3_big_source() -> String {
    let mut src = String::from("/// quantum state.\npub fn alpha() -> u32 {\n    1\n}\n");
    src.push_str("pub fn beta() -> u32 {\n");
    for _ in 0..30 {
        src.push_str("// zebra zebra zebra zebra zebra zebra zebra zebra zebra zebra\n");
    }
    src.push_str("    let label = \"movie\";\n    3\n}\n");
    src.push_str("pub fn filler_big() -> u32 {\n");
    for _ in 0..450 {
        src.push_str("// zebra\n");
    }
    src.push_str("    0\n}\n");
    for i in 0..7 {
        src.push_str(&format!("pub fn filler_{i:02}() -> u32 {{\n"));
        for _ in 0..30 {
            src.push_str("// zebra zebra zebra zebra zebra zebra zebra zebra zebra zebra\n");
        }
        src.push_str("    0\n}\n");
    }
    src
}

const F3_DEFS_BIG: &[F3Def] = &[
    F3Def {
        name: "alpha",
        start: 2,
        end: 4,
        doc: Some("quantum state."),
        id: "function:4e9073a1dff1dc0aeca428ca34c8d33a",
    },
    F3Def {
        name: "beta",
        start: 5,
        end: 38,
        doc: None,
        id: "function:82a097abacb94a0f2207ca1f47e5a2ab",
    },
    F3Def {
        name: "filler_big",
        start: 39,
        end: 491,
        doc: None,
        id: "function:9d14a86c4fddf54441982d075c9e4ec6",
    },
    F3Def {
        name: "filler_00",
        start: 492,
        end: 524,
        doc: None,
        id: "function:2c43a7c9c877d8bca998f4fbd09d1ad0",
    },
    F3Def {
        name: "filler_01",
        start: 525,
        end: 557,
        doc: None,
        id: "function:d847419e0c42798efa773043663fd22a",
    },
    F3Def {
        name: "filler_02",
        start: 558,
        end: 590,
        doc: None,
        id: "function:70175a8b42d965805430763d2a99e009",
    },
    F3Def {
        name: "filler_03",
        start: 591,
        end: 623,
        doc: None,
        id: "function:604a40a54ca1e3204a9d51830a65b71b",
    },
    F3Def {
        name: "filler_04",
        start: 624,
        end: 656,
        doc: None,
        id: "function:150e9caa19c1309907e4b48d2e9dda09",
    },
    F3Def {
        name: "filler_05",
        start: 657,
        end: 689,
        doc: None,
        id: "function:12afee67d0247d1efe5edce4b20d02c9",
    },
    F3Def {
        name: "filler_06",
        start: 690,
        end: 722,
        doc: None,
        id: "function:fda508ed641e681806897498fd9f4953",
    },
];

// F3, PIN: a big file is scored exactly. Ten definitions share one path;
// eight hold no query stem at all, yet they join n and the average length;
// the longest body (450 lines) is scored on its capped 400-line window, so
// its length counts the window's stems only. A stats bug that counts only
// query stems for `length`, or that drops stem-less definitions, moves a
// pinned score.
#[test]
fn f3_big_file_with_many_definitions_and_a_capped_body_is_exact() {
    let src = f3_big_source();
    // The fixture really is big, and the filler_big body really is capped.
    assert_eq!(src.lines().count(), 722);
    assert_eq!(src.len(), 19_566);
    assert_eq!(src.lines().nth(38).unwrap(), "pub fn filler_big() -> u32 {");
    assert_eq!(src.lines().nth(490).unwrap(), "}");
    let files: Vec<(&str, &str)> = vec![("big.rs", &src)];
    let (_dir, cg) = indexed_many(&files);
    let oracle_files =
        [F3File { path: "big.rs", source: &src, defs: F3_DEFS_BIG, in_tests: false }];
    let ranked = answer(&cg, &words(&["movies", "quantum"]), 10);
    assert_eq!(f3_ranked(&ranked), f3_oracle(&oracle_files, &["movies", "quantum"]));
    assert_eq!(ranked.len(), 2, "only alpha and beta hold a query stem: {ranked:?}");
}

#[test]
fn a_body_calling_the_compound_name_outranks_matching_only_its_parts() {
    // The question names one compound symbol. Its parts (`validate`, `user`) are
    // everywhere, so on parts alone the caller loses to definitions named after
    // one part each; the whole compound in its body is the rare term that puts
    // it first.
    let (_dir, cg) = indexed(
        "pub fn run_check() -> u32 { validate_user() }\n\n\
         pub fn validate() -> u32 { let user = 1; user }\n\n\
         pub fn user() -> u32 { let validate = 1; validate }\n",
    );
    let ranked = answer(&cg, &words(&["validate_user"]), 10);
    let names: Vec<&str> = ranked.iter().map(|(n, _)| n.name.as_str()).collect();
    assert_eq!(names.first().copied(), Some("run_check"), "{names:?}");
}

#[test]
fn a_compound_word_is_gated_on_its_parts_not_the_whole() {
    // B-01 with the whole-identifier term: `validate` and `user` apart are
    // postings enough for `validate_user` — the whole compound is a ranking
    // term, not a posting the gate may demand. A missing component is still
    // reported by its own part.
    let (_dir, cg) = indexed(
        "pub fn validate() -> u32 { 1 }\n\npub fn user() -> u32 { 2 }\n",
    );
    assert!(missing_words(&cg, &words(&["validate_user"])).is_empty());
    assert_eq!(missing_words(&cg, &words(&["zzzxqqq_user"])), ["zzzxqqq"]);
}

#[test]
fn a_compound_of_short_parts_is_gated_on_the_whole() {
    // Every sub-part of `db_id` falls under the gate's three-character
    // floor, so the whole term is the only stem scoring can use — the gate
    // must demand it, or `db_id` naming nothing would pass beside `quantum`.
    let (_dir, cg) = indexed("pub fn quantum() -> u32 { 1 }\n");
    assert_eq!(missing_words(&cg, &words(&["db_id", "quantum"])), ["db_id"]);
    // The parts apart are not the compound: still missing.
    let (_dir, cg) = indexed(
        "pub fn db() -> u32 { 1 }\n\npub fn id() -> u32 { 2 }\n\npub fn quantum() -> u32 { 3 }\n",
    );
    assert_eq!(missing_words(&cg, &words(&["db_id", "quantum"])), ["db_id"]);
    // The compound itself present: nothing missing.
    let (_dir, cg) = indexed(
        "pub fn db_id() -> u32 { 1 }\n\npub fn quantum() -> u32 { 2 }\n",
    );
    assert!(missing_words(&cg, &words(&["db_id", "quantum"])).is_empty());
}
