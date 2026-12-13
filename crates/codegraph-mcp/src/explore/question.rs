//! A question in words ("how are control characters escaped when serializing a string"):
//! the definitions whose code answers it, ranked by BM25F over three fields, after the
//! keyword rankers that beat early neural code search (Zhang et al., NLP4Prog 2021) and
//! Sourcegraph's field-weighted BM25 (2025):
//!
//! - the name, split at `_` and case changes (`format_escaped_str` is format, escaped, str);
//! - the docstring;
//! - the body, read from the file, its identifiers split the same way.
//!
//! Candidates are the definitions of the indexed files that share a stem with the
//! question (R1): a file is admitted when any query stem occurs in the stemmed tokens
//! of a definition's name, path, docstring or body — the same tokenizer, stemmer and
//! fields the BM25F score uses, so a stem that never occurs literally (`movy` for
//! `movie`) still meets the code that uses it, while a file with no query stem at all
//! never joins the IDF population. Inverse document frequency is taken over the
//! admitted definitions only, so a word most code uses ("string") counts for little
//! and a rare one ("escaped") for much.
//! Nothing here knows any query or repository: it is the same scoring for every question.

use codegraph_core::CodeGraph;
use codegraph_types::{Node, NodeKind};
use std::collections::{HashMap, HashSet};

/// Field weights: a word in the name says more than one in the docs, which says more than one
/// somewhere in the body.
const NAME_WEIGHT: f64 = 3.0;
/// The file's path (`src/sync/oneshot.rs`): "a oneshot sender" names the module.
const PATH_WEIGHT: f64 = 2.0;
const DOC_WEIGHT: f64 = 2.0;
const BODY_WEIGHT: f64 = 1.0;
/// BM25 saturation and length normalisation (the usual defaults).
const K1: f64 = 1.2;
const B: f64 = 0.75;
/// Body lines read per definition: a type's body is read through the definitions it holds.
const BODY_LINES: u32 = 400;

/// Lower-case parts of an identifier or word: `format_escaped_str` and `formatEscapedStr`
/// both give format, escaped, str.
pub fn split_identifier(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        for piece in word.split('_').filter(|p| !p.is_empty()) {
            let mut current = String::new();
            let mut prev_lower = false;
            for c in piece.chars() {
                if c.is_uppercase() && prev_lower && !current.is_empty() {
                    parts.push(std::mem::take(&mut current).to_lowercase());
                }
                prev_lower = c.is_lowercase() || c.is_ascii_digit();
                current.push(c);
            }
            if !current.is_empty() {
                parts.push(current.to_lowercase());
            }
        }
    }
    parts
}

/// A light stem: `escaped`, `escapes`, `escaping` and `escape` meet at `escap`; `characters`
/// and `character` at `charact`; `sender` and `send` at `send`; `notifies` and `notify` at
/// `notify`. An -ies or -ie ending goes to -y first, then a plural ending, then one of -ing, -ed, -er, -e.
pub fn stem(word: &str) -> String {
    let mut w = word.to_lowercase();
    let long_enough = |rest: &str| rest.chars().count() >= 3;
    // -ies -> -y, as in the search stemmer (query_utils::get_stem_variants): before the
    // plural strip below, which would otherwise leave "notifi" for "notifies".
    // Companion -ie -> -y rule (B-05-R1), >3 guard (one lower than the -ies
    // rule's >4), before the plural strip: the singular side ("movie") must
    // normalise too, or -ie nouns split from their -ies plural ("movies" ->
    // "movy" vs "movie" -> "movi"). The >3 (not >4) is what lets a 4-char
    // singular meet its 5-char plural ("okie"/"okies" -> "oky"); 3-char -ie
    // verbs ("die", "tie") stay guarded. The cut is at the ASCII "ie",
    // so byte slicing stays on a char boundary. Residual false conflation, negligible:
    // "cookie" now meets "cooky" and "birdie" meets "birdy".
    if w.ends_with("ies") && w.chars().count() > 4 {
        return format!("{}y", &w[..w.len() - 3]);
    }
    if w.ends_with("ie") && w.chars().count() > 3 {
        return format!("{}y", &w[..w.len() - 2]);
    }
    if !w.ends_with("ss") {
        for suffix in ["es", "s"] {
            if let Some(rest) = w.strip_suffix(suffix).filter(|r| long_enough(r)) {
                w = rest.to_owned();
                break;
            }
        }
    }
    for suffix in ["ing", "ed", "er", "e"] {
        if let Some(rest) = w.strip_suffix(suffix).filter(|r| long_enough(r)) {
            return rest.to_owned();
        }
    }
    w
}

/// The stems of a text's words, identifiers split.
fn stems(text: &str) -> Vec<String> {
    split_identifier(text).iter().filter(|p| p.chars().count() >= 2).map(|p| stem(p)).collect()
}

fn answers_questions(kind: NodeKind) -> bool {
    !matches!(
        kind,
        NodeKind::File
            | NodeKind::Import
            | NodeKind::Export
            | NodeKind::Parameter
            | NodeKind::Variable
            | NodeKind::Module
            | NodeKind::Namespace
            | NodeKind::Field
            | NodeKind::Property
            | NodeKind::EnumMember
    )
}

/// A candidate's three fields, as stem counts.
struct Document {
    node: Node,
    name: HashMap<String, usize>,
    path: HashMap<String, usize>,
    doc: HashMap<String, usize>,
    body: HashMap<String, usize>,
    length: f64,
    /// What the score is multiplied by (a test file's definition keeps a fifth).
    factor: f64,
    /// The question names this definition.
    bonus: bool,
}

fn counts(stems: Vec<String>) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for s in stems {
        *map.entry(s).or_default() += 1;
    }
    map
}

/// The query words (as written, split at identifier boundaries) whose stem has no
/// posting anywhere `answer()` can score: no definition's name, path, docstring or
/// body stems to it (B-01). A word with no posting names nothing in the index, so
/// explore must say so instead of answering with whatever shares another word.
/// Query order, one entry per stem.
///
/// The explore gate passes this identifier-shaped words always, and plain prose words too
/// when the query names nothing at all (Pilihan C, see render::explore): a prose question
/// anchored on a symbol or file legitimately describes code it never names, so e.g.
/// "decides" is gated only beside an anchorless query. This helper itself just reports
/// the words it is given.
///
/// The check runs in the same stem space `answer()` scores, not the FTS index: the
/// FTS terms are raw words, so `movies` has no raw posting when the code says
/// `movie` (its stem variant `movy` matches nothing there either), and bodies are
/// not in the FTS index at all — a lookup there would veto the very queries B-05-R1
/// fixes, including a word that lives only in a docstring or a body. The scan stops
/// as soon as every stem is found and reads at most `MAX_BYTES_READ`, like `answer()`.
///
/// A scan cut short by the cap proves nothing about the files it never reached, so
/// it reports nothing: an authoritative not-found needs the whole index behind it.
/// Likewise a file that cannot be read only loses its body — its path, names and
/// docstrings come from the index and are still checked, so an exact-name lookup is
/// never vetoed for an unreadable source file.
///
/// No score threshold: a threshold would be corpus-dependent and fragile (Astra Q3).
pub fn missing_words(cg: &CodeGraph, words: &[String]) -> Vec<String> {
    missing_words_capped(cg, words, MAX_BYTES_READ)
}

/// The B-01 posting check with an explicit read cap (tests force a small one to
/// prove the cut-short scan abstains instead of reporting).
pub fn missing_words_capped(cg: &CodeGraph, words: &[String], max_bytes: u64) -> Vec<String> {
    // (part as written, stem), one entry per stem — the same construction `answer()`
    // uses, without its two-word floor: a one-word question still has to name something.
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for w in words {
        for part in split_identifier(w) {
            let s = stem(&part);
            if s.chars().count() >= 3 && seen.insert(s.clone()) {
                parts.push((part, s));
            }
        }
    }
    if parts.is_empty() {
        return Vec::new();
    }
    let mut missing: HashSet<String> = parts.iter().map(|(_, s)| s.clone()).collect();
    let root = std::path::Path::new(cg.project_root());
    let mut read = 0u64;
    let mut complete = true;
    for file in cg.get_files().unwrap_or_default() {
        if missing.is_empty() {
            break;
        }
        if read > max_bytes {
            complete = false;
            break;
        }
        // The file's path, as `answer()` scores it per definition: from the index,
        // so it is checked even when the file itself cannot be read.
        for s in stems(file.path.rsplit_once('.').map_or(file.path.as_str(), |(p, _)| p)) {
            missing.remove(&s);
        }
        if missing.is_empty() {
            break;
        }
        // Names and docstrings come from the index too; only the body needs the file.
        let text = std::fs::read_to_string(root.join(&file.path)).ok();
        if let Some(t) = &text {
            read += t.len() as u64;
        }
        let lines: Vec<&str> = text.as_deref().map(|t| t.lines().collect()).unwrap_or_default();
        for node in cg.get_nodes_by_file(&file.path).unwrap_or_default() {
            if missing.is_empty() {
                break;
            }
            if !answers_questions(node.kind) {
                continue;
            }
            let start = node.start_line.max(1) as usize;
            let end = (node.end_line.min(node.start_line.saturating_add(BODY_LINES)) as usize).min(lines.len());
            let body_text = if start <= end { lines[start - 1..end].join("\n") } else { String::new() };
            for s in stems(&node.name)
                .into_iter()
                .chain(node.docstring.as_deref().map(stems).unwrap_or_default())
                .chain(stems(&body_text))
            {
                missing.remove(&s);
            }
        }
    }
    if !complete {
        // Cut short by the cap: the unscanned files may hold the stem.
        return Vec::new();
    }
    parts.into_iter().filter(|(_, s)| missing.contains(s)).map(|(p, _)| p).collect()
}

/// The definitions that best answer `words` (the question's words, stop words removed), best
/// first, each with its score; at most `limit`. Empty when fewer than two words remain.
///
/// A file joins the scoring population only when it shares a stem with the question
/// (R1, the stem-space pre-filter): at least one query stem must occur in the stemmed
/// tokens of a definition's name, path, docstring or body — the same tokenizer
/// (`split_identifier`), stemmer (`stem`) and fields the score itself uses, so a
/// stem-variant match in a body (`movie` for query stem `movy`) is admitted and a file
/// with no query stem at all is dropped before `n`, `df` and the average length are
/// computed. A dropped file also spends none of the read budget, so only matching
/// files consume it. Files are visited in deterministic path order (`get_files()` is
/// `ORDER BY path`), and the budget is cumulative over the admitted files: the scan
/// stops at the first file past the cap, so which files are scored depends only on
/// path order, not on how many files were skipped. With fewer than two usable stems
/// the question has nothing to match on, so the answer is empty before any file is
/// read (unchanged by R1).
///
/// A definition whose name is one of the words gets its score again
/// (the question named it); one in a test, bench or example file keeps a fifth of it, unless
/// the question asks about tests.
pub fn answer(cg: &CodeGraph, words: &[String], limit: usize) -> Vec<(Node, f64)> {
    answer_capped(cg, words, limit, MAX_BYTES_READ)
}

/// Whether any query stem occurs in any scored field of any candidate from one file
/// — the R1 admission test. This is the same predicate the `df` count below uses per
/// definition (`name`/`path`/`doc`/`body` contain the stem), lifted to the file, so
/// admission and scoring agree on what a match is: every definition that can score
/// comes from an admitted file. (One way only: a stem-less definition in an admitted
/// file still joins `n` and the average length, scoring 0.)
fn file_matches_query(query: &[String], documents: &[Document]) -> bool {
    documents.iter().any(|d| {
        query
            .iter()
            .any(|t| d.name.contains_key(t) || d.path.contains_key(t) || d.doc.contains_key(t) || d.body.contains_key(t))
    })
}

/// The question answerer with an explicit read cap (tests force a small one to prove
/// the pre-filter and the cap boundary; `answer()` uses `MAX_BYTES_READ`).
pub fn answer_capped(
    cg: &CodeGraph,
    words: &[String],
    limit: usize,
    max_bytes: u64,
) -> Vec<(Node, f64)> {
    let query: Vec<String> = {
        let mut seen = HashSet::new();
        words.iter().flat_map(|w| stems(w)).filter(|s| s.chars().count() >= 3 && seen.insert(s.clone())).collect()
    };
    if query.len() < 2 {
        return Vec::new();
    }
    let named: HashSet<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let tests_asked = named.iter().any(|w| TEST_WORDS.contains(&w.as_str()));
    let root = std::path::Path::new(cg.project_root());
    let mut documents: Vec<Document> = Vec::new();
    let mut read = 0u64;
    for file in cg.get_files().unwrap_or_default() {
        if read > max_bytes {
            break;
        }
        let Ok(text) = std::fs::read_to_string(root.join(&file.path)) else { continue };
        let lines: Vec<&str> = text.lines().collect();
        let in_tests = is_non_production(&file.path);
        let path = counts(stems(file.path.rsplit_once('.').map_or(file.path.as_str(), |(p, _)| p)));
        // R1: build this file's candidates first, then admit or drop the whole file
        // on the stem space the score itself uses. A dropped file never reaches
        // `n`/`df`/scoring and spends none of the read budget — only admitted files
        // consume it, as the raw-substring pre-filter did before B-05-R1 removed it
        // (and the simulation's R1, which charged every file read, is the one place
        // this implementation deliberately differs: charging dropped files is the M2
        // budget exhaustion itself). A file whose text cannot be read contributes no
        // candidates and is dropped the same way.
        let mut file_documents: Vec<Document> = Vec::new();
        for node in cg.get_nodes_by_file(&file.path).unwrap_or_default() {
            if !answers_questions(node.kind) {
                continue;
            }
            let start = node.start_line.max(1) as usize;
            let end = (node.end_line.min(node.start_line.saturating_add(BODY_LINES)) as usize).min(lines.len());
            let body_text = if start <= end { lines[start - 1..end].join("\n") } else { String::new() };
            let name = counts(stems(&node.name));
            let doc = counts(node.docstring.as_deref().map(stems).unwrap_or_default());
            let body = counts(stems(&body_text));
            let length = name.values().sum::<usize>() as f64 * NAME_WEIGHT
                + path.values().sum::<usize>() as f64 * PATH_WEIGHT
                + doc.values().sum::<usize>() as f64 * DOC_WEIGHT
                + body.values().sum::<usize>() as f64 * BODY_WEIGHT;
            let factor = if in_tests && !tests_asked { TEST_FACTOR } else { 1.0 };
            let bonus = named.contains(&node.name.to_lowercase());
            file_documents.push(Document { node, name, path: path.clone(), doc, body, length, factor, bonus });
        }
        if file_matches_query(&query, &file_documents) {
            read += text.len() as u64;
            documents.extend(file_documents);
        }
    }
    if documents.is_empty() {
        return Vec::new();
    }
    let n = documents.len() as f64;
    let average = documents.iter().map(|d| d.length).sum::<f64>() / n;
    let df: HashMap<&String, f64> = query
        .iter()
        .map(|t| (t, documents.iter().filter(|d| d.name.contains_key(t) || d.path.contains_key(t) || d.doc.contains_key(t) || d.body.contains_key(t)).count() as f64))
        .collect();
    let mut scored: Vec<(Node, f64)> = documents
        .into_iter()
        .map(|d| {
            let norm = 1.0 - B + B * d.length / average.max(1.0);
            let mut score: f64 = query
                .iter()
                .map(|t| {
                    let tf = NAME_WEIGHT * *d.name.get(t).unwrap_or(&0) as f64
                        + PATH_WEIGHT * *d.path.get(t).unwrap_or(&0) as f64
                        + DOC_WEIGHT * *d.doc.get(t).unwrap_or(&0) as f64
                        + BODY_WEIGHT * *d.body.get(t).unwrap_or(&0) as f64;
                    if tf == 0.0 {
                        return 0.0;
                    }
                    let df = df[t];
                    let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                    idf * tf * (K1 + 1.0) / (tf + K1 * norm)
                })
                .sum();
            score *= d.factor;
            if d.bonus {
                score += score.max(1.0);
            }
            (d.node, score)
        })
        .filter(|(_, score)| *score > 0.0)
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
    // One place per name in a file: the impls of one trait method there say the same thing
    // (explore-eval: five `decode_hex_escape` pushed `parse_escape` out of the answers).
    let mut names = HashSet::new();
    scored.retain(|(n, _)| names.insert((n.file_path.clone(), n.name.clone())));
    follow_callees(cg, scored, limit)
}

/// The answers, best first, each of the first [`CALLEE_PARENTS`] followed by the production
/// definition it calls that scores best on the question: the work a question asks about is
/// often done one call down from the code whose words match it (`lock` waits in `acquire`).
fn follow_callees(cg: &CodeGraph, scored: Vec<(Node, f64)>, limit: usize) -> Vec<(Node, f64)> {
    let own: HashMap<&str, f64> = scored.iter().map(|(n, s)| (n.id.as_str(), *s)).collect();
    let mut placed: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for (i, (node, score)) in scored.iter().enumerate() {
        if out.len() >= limit {
            break;
        }
        if !placed.insert(node.id.clone()) {
            continue;
        }
        out.push((node.clone(), *score));
        if i >= CALLEE_PARENTS || is_non_production(&node.file_path) || out.len() >= limit {
            continue;
        }
        let best = cg
            .get_callees(&node.id, 1)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| answers_questions(r.node.kind) && !is_non_production(&r.node.file_path) && !placed.contains(&r.node.id))
            .filter_map(|r| own.get(r.node.id.as_str()).map(|s| (r.node, *s)))
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.id.cmp(&a.0.id)));
        if let Some((callee, s)) = best {
            placed.insert(callee.id.clone());
            out.push((callee, s));
        }
    }
    out
}

/// How many leading answers bring the code they call along.
const CALLEE_PARENTS: usize = 2;

/// Tests, examples, fixtures and benchmarks.
fn is_non_production(path: &str) -> bool {
    codegraph_search::query_utils::is_test_file(path) || path.starts_with("benches/") || path.contains("/benches/") || path.starts_with("examples/") || path.contains("/examples/")
}

/// Words that ask about tests: their code then ranks like any other.
const TEST_WORDS: &[&str] = &["test", "tests", "tested", "testing", "bench", "benchmark", "example", "examples", "fixture", "spec"];
/// What a test file's definition keeps of its score.
const TEST_FACTOR: f64 = 0.2;
/// Source read per question, at most: a very large repository is scored on its first files.
const MAX_BYTES_READ: u64 = 64 * 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_split_at_underscores_and_case_changes() {
        assert_eq!(split_identifier("format_escaped_str"), ["format", "escaped", "str"]);
        assert_eq!(split_identifier("formatEscapedStr"), ["format", "escaped", "str"]);
        assert_eq!(split_identifier("b.fail_fast && failed"), ["b", "fail", "fast", "failed"]);
    }

    #[test]
    fn forms_of_a_word_share_a_stem() {
        assert_eq!(stem("escaped"), stem("escape"));
        assert_eq!(stem("escaping"), stem("escapes"));
        assert_eq!(stem("serializing"), stem("serialize"));
        assert_eq!(stem("characters"), stem("character"));
        assert_eq!(stem("sender"), stem("send"));
        assert_eq!(stem("indexes"), stem("index"));
        assert_eq!(stem("class"), "class");
        // B-05: -ies verbs meet their -y base (the search stemmer already does this).
        assert_eq!(stem("notifies"), stem("notify"));
        assert_eq!(stem("tries"), stem("try"));
        assert_eq!(stem("carries"), stem("carry"));
        assert_eq!(stem("entries"), stem("entry"));
    }

    #[test]
    fn ie_nouns_meet_their_ies_plural() {
        // B-05-R1: the -ies -> -y rule split -ie nouns from their plural
        // ("movies" -> "movy" vs "movie" -> "movi"); the -ie -> -y companion
        // rule normalises the singular side too, so all eleven meet again.
        assert_eq!(stem("movies"), stem("movie"));
        assert_eq!(stem("cookies"), stem("cookie"));
        assert_eq!(stem("zombies"), stem("zombie"));
        assert_eq!(stem("brownies"), stem("brownie"));
        assert_eq!(stem("calories"), stem("calorie"));
        assert_eq!(stem("selfies"), stem("selfie"));
        assert_eq!(stem("hoodies"), stem("hoodie"));
        assert_eq!(stem("doggies"), stem("doggie"));
        assert_eq!(stem("birdies"), stem("birdie"));
        assert_eq!(stem("eeries"), stem("eerie"));
        assert_eq!(stem("tootsies"), stem("tootsie"));
        // Short -ie verbs stay safe under the guards on both rules (>3 on
        // -ie, >4 on -ies).
        assert_eq!(stem("dies"), stem("die"));
        assert_eq!(stem("ties"), stem("tie"));
        assert_eq!(stem("lies"), stem("lie"));
        assert_eq!(stem("pies"), stem("pie"));
        assert_eq!(stem("unties"), stem("untie"));
    }

    #[test]
    fn okies_meets_okie_after_ie_guard_lowered() {
        // B-05-R1 follow-up (Afiq's residual edge): the >4 guard on the -ie rule
        // split a 4-char -ie singular from its 5-char -ies plural ("okie" ->
        // "oki" vs "okies" -> "oky"), a regression vs pre-B-05 where both met
        // at "oki". The -ie guard is >3, so this pair meets again.
        assert_eq!(stem("okies"), stem("okie"));
        // Guard pairs: 3-char -ie verbs stay safe under the >3 guard.
        assert_eq!(stem("dies"), stem("die"));
        assert_eq!(stem("ties"), stem("tie"));
        assert_eq!(stem("lies"), stem("lie"));
        assert_eq!(stem("pies"), stem("pie"));
        assert_eq!(stem("vies"), stem("vie"));
    }

    #[test]
    fn punctuation_splits_tokens() {
        // R1: the pre-filter tokenizes with the same splitter scoring uses, so
        // a hyphen or dot is a boundary, not part of a word.
        assert_eq!(split_identifier("foo-bar"), ["foo", "bar"]);
        assert_eq!(split_identifier("foo.bar"), ["foo", "bar"]);
        assert_eq!(split_identifier("foo-bar.baz_qux"), ["foo", "bar", "baz", "qux"]);
        assert_eq!(split_identifier("a--b..c"), ["a", "b", "c"]);
    }

    #[test]
    fn unicode_words_lowercase_like_ascii() {
        // R1: the same lower-casing scoring uses, so a non-ASCII word meets its
        // own case variants and splits at Unicode case changes like ASCII does.
        assert_eq!(split_identifier("café"), ["café"]);
        assert_eq!(split_identifier("CAFÉ"), ["café"]);
        assert_eq!(split_identifier("caféBar"), ["café", "bar"]);
        assert_eq!(stem("CAFÉ"), "café");
        assert_eq!(stem("café"), "café");
    }
}
