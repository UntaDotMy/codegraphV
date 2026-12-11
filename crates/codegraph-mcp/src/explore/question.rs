//! A question in words ("how are control characters escaped when serializing a string"):
//! the definitions whose code answers it, ranked by BM25F over three fields, after the
//! keyword rankers that beat early neural code search (Zhang et al., NLP4Prog 2021) and
//! Sourcegraph's field-weighted BM25 (2025):
//!
//! - the name, split at `_` and case changes (`format_escaped_str` is format, escaped, str);
//! - the docstring;
//! - the body, read from the file, its identifiers split the same way.
//!
//! Candidates come from the index's full-text search for each word (name, docstring and
//! signature, prefix-matched). Inverse document frequency is taken over the candidates, so a
//! word every candidate uses ("string") counts for little and a rare one ("escaped") for much.
//! Nothing here knows any query or repository: it is the same scoring for every question.

use codegraph_core::CodeGraph;
use codegraph_types::{Node, NodeKind, SearchOptions};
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
/// Full-text hits taken per question word.
const HITS_PER_WORD: usize = 40;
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
/// and `character` at `charact`; `sender` and `send` at `send`. A plural ending goes first,
/// then one of -ing, -ed, -er, -e.
pub fn stem(word: &str) -> String {
    let mut w = word.to_lowercase();
    let long_enough = |rest: &str| rest.chars().count() >= 3;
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
}

fn counts(stems: Vec<String>) -> HashMap<String, usize> {
    let mut map = HashMap::new();
    for s in stems {
        *map.entry(s).or_default() += 1;
    }
    map
}

/// The definitions that best answer `words` (the question's words without stop words), best
/// first, each with its score; at most `limit`. `named` (definitions the words name) compete
/// with the full-text hits on the same scores. Empty when fewer than two words remain.
pub fn answer(cg: &CodeGraph, words: &[String], named: &[Node], limit: usize) -> Vec<(Node, f64)> {
    let query: Vec<String> = {
        let mut seen = HashSet::new();
        words.iter().flat_map(|w| stems(w)).filter(|s| s.chars().count() >= 3 && seen.insert(s.clone())).collect()
    };
    if query.len() < 2 {
        return Vec::new();
    }
    // Candidates: the full-text hits of each word.
    let mut pool: HashMap<String, Node> = HashMap::new();
    for n in named.iter().filter(|n| answers_questions(n.kind)) {
        pool.entry(n.id.clone()).or_insert_with(|| n.clone());
    }
    for word in &query {
        let options = SearchOptions { limit: Some(HITS_PER_WORD), ..Default::default() };
        for hit in cg.search_nodes(word, &options).unwrap_or_default() {
            if answers_questions(hit.node.kind) {
                pool.entry(hit.node.id.clone()).or_insert(hit.node);
            }
        }
    }
    if pool.is_empty() {
        return Vec::new();
    }
    // Fields, the body read once per file.
    let mut files: HashMap<String, Vec<String>> = HashMap::new();
    let mut documents: Vec<Document> = Vec::new();
    for node in pool.into_values() {
        let lines = files.entry(node.file_path.clone()).or_insert_with(|| {
            std::fs::read_to_string(std::path::Path::new(cg.project_root()).join(&node.file_path))
                .map(|t| t.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        });
        let start = node.start_line.max(1) as usize;
        let end = (node.end_line.min(node.start_line.saturating_add(BODY_LINES)) as usize).min(lines.len());
        let body_text = if start <= end { lines[start - 1..end].join("\n") } else { String::new() };
        let name = counts(stems(&node.name));
        let path = counts(stems(node.file_path.rsplit_once('.').map_or(node.file_path.as_str(), |(p, _)| p)));
        let doc = counts(node.docstring.as_deref().map(stems).unwrap_or_default());
        let body = counts(stems(&body_text));
        let length = name.values().sum::<usize>() as f64 * NAME_WEIGHT
            + path.values().sum::<usize>() as f64 * PATH_WEIGHT
            + doc.values().sum::<usize>() as f64 * DOC_WEIGHT
            + body.values().sum::<usize>() as f64 * BODY_WEIGHT;
        documents.push(Document { node, name, path, doc, body, length });
    }
    let n = documents.len() as f64;
    let average = documents.iter().map(|d| d.length).sum::<f64>() / n.max(1.0);
    let df: HashMap<&String, f64> = query
        .iter()
        .map(|t| (t, documents.iter().filter(|d| d.name.contains_key(t) || d.path.contains_key(t) || d.doc.contains_key(t) || d.body.contains_key(t)).count() as f64))
        .collect();
    let mut scored: Vec<(Node, f64)> = documents
        .into_iter()
        .map(|d| {
            let norm = 1.0 - B + B * d.length / average.max(1.0);
            let score: f64 = query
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
            (d.node, score)
        })
        .filter(|(_, score)| *score > 0.0)
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id)));
    scored.truncate(limit);
    scored
}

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
    }
}
