//! A question in words ("how are control characters escaped when serializing a string"):
//! the definitions whose code answers it, ranked by BM25F over three fields, after the
//! keyword rankers that beat early neural code search (Zhang et al., NLP4Prog 2021) and
//! Sourcegraph's field-weighted BM25 (2025):
//!
//! - the name, split at `_` and case changes, the whole identifier kept beside
//!   its parts (`format_escaped_str` is format_escaped_str, format, escaped, str;
//!   `XMLHttpRequest` is xmlhttprequest, xml, http, request);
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
//!
//! Retention (F3): only compact per-definition statistics are kept across the admitted
//! files — per-field total stem counts (folded into the length) and per-query-stem
//! counts per field (for tf and df), plus the node, factor and bonus. The full stem
//! maps are dropped after extraction, and the path is stemmed once per file into a
//! template of counts that each definition clones — no path stem list is built or
//! cloned per definition. The file's text is still read whole per admitted file
//! (transient); the saving is peak retention, not I/O volume.
//!
//! Counting is allocation-light: `StemCounter` streams each field through the same
//! split/stem semantics as `stems()` into reusable scratch buffers, so building the
//! statistics materialises no `Vec<String>` of stems per definition and no joined
//! body text. The semantics are pinned by differential tests against `stems()` and
//! `DefinitionStats::from_stems`.
//!
//! Retention is narrower than the scoring population: a definition with no query
//! stem in any field and no name bonus scores exactly 0 and is filtered out after
//! scoring, so only its contribution to the population (`n` and the length sum
//! behind the average) is kept, in `CorpusStats`; its `DefinitionStats` is dropped
//! instead of retained across the admitted files. Every bonus definition is
//! retained, however empty its fields, because the bonus alone scores it.
//!
//! Freed pages are handed back during accumulation, not after it: the allocator
//! otherwise retains the transient churn (whole file texts, node lists, scan
//! chunks) and the peak is set while accumulating, so a release after the loop
//! would be too late to lower it. `answer_capped` therefore calls the binary's
//! `release_memory` hook at file boundaries once enough admitted bytes have been
//! read since the last release (see `RELEASE_EVERY_ADMITTED_BYTES`). Correctness
//! never depends on the hook: it is unset in library and test processes, and
//! where set it only returns memory no allocation still holds.

use codegraph_core::CodeGraph;
use codegraph_types::{Node, NodeKind};
use std::collections::{HashMap, HashSet};
use std::io::Read;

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
/// Admitted bytes read between allocator releases during accumulation. The
/// sjq-01 profile (14 Dec 2026) read 41,162,158 admitted bytes and showed
/// freed-page retention worth roughly 35-43 MB of peak RSS (a purge-delay-0
/// diagnostic, same stdout and wall time) — retention the global allocator
/// option must not be changed to chase. A release fires at a file boundary
/// once at least this many admitted bytes have been read since the last one;
/// the counter then resets to zero, discarding the overshoot, so the gap
/// between releases is at least 8 MiB and can approach 8 MiB plus the largest
/// admitted file — at most about five forced collects on that workload, and
/// none at all on a question whose admitted read stays under the threshold.
/// The threshold is a starting point for the A/B/C attribution duel, not a
/// tuned constant: if the duel shows the hook immaterial after the
/// allocation-light counter, this call site should be removed rather than
/// kept on faith.
const RELEASE_EVERY_ADMITTED_BYTES: u64 = 8 * 1024 * 1024;

/// Walk one word's sub-parts as byte ranges: split at `_`, at a
/// lower-case/digit to upper-case boundary, and before the capital that
/// starts a word after an acronym run (`XMLHttp` is xml, http, not xmlhttp).
/// Empty underscore pieces contribute nothing. This is the one boundary rule
/// every tokenizer path in this file shares — the allocating
/// `split_identifier`, the allocation-light `StemCounter`, and the streaming
/// admission/gate scanners (which mirror it character by character, with
/// one character of lookahead for the acronym boundary). The sink returns
/// whether to keep walking; nothing is stored, so a pathological word of
/// many parts costs no transient range list — callers that must know the
/// part count before emitting (the whole term goes first) walk twice.
fn scan_subparts(word: &str, sink: &mut impl FnMut(usize, usize) -> bool) {
    let mut piece_start = 0;
    for piece in word.split('_') {
        if !piece.is_empty() {
            let mut start = piece_start;
            let mut prev: Option<char> = None;
            let mut chars = piece.char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                if c.is_uppercase() && start < piece_start + i {
                    let split = match prev {
                        Some(p) if p.is_lowercase() || p.is_ascii_digit() => true,
                        Some(p) if p.is_uppercase() => {
                            chars.peek().is_some_and(|(_, next)| next.is_lowercase())
                        }
                        _ => false,
                    };
                    if split {
                        if !sink(start, piece_start + i) {
                            return;
                        }
                        start = piece_start + i;
                    }
                }
                prev = Some(c);
            }
            if !sink(start, piece_start + piece.len()) {
                return;
            }
        }
        piece_start += piece.len() + 1;
    }
}

/// How many sub-parts one word splits into (see `scan_subparts`).
fn subpart_count(word: &str) -> usize {
    let mut count = 0;
    scan_subparts(word, &mut |_, _| {
        count += 1;
        true
    });
    count
}

/// Lower-case parts of an identifier or word, plus the whole identifier when it
/// splits into more than one part: `format_escaped_str` is format_escaped_str,
/// format, escaped, str; `XMLHttpRequest` is xmlhttprequest, xml, http, request.
/// The whole compound is the rare term that tells one function from another
/// (Radha & Goktas, arXiv 2605.18561: emit the whole identifier and its
/// sub-tokens); the parts keep prose words matching.
pub fn split_identifier(text: &str) -> Vec<String> {
    identifier_parts(text, true)
}

/// The sub-parts only, without the whole-identifier term: the B-01 gate asks
/// whether each component of a compound word has a posting, and the whole
/// compound is a ranking term, not a posting a query must find — a body that
/// says `validate` and `user` apart must not veto `validate_user`.
fn split_identifier_subparts(text: &str) -> Vec<String> {
    identifier_parts(text, false)
}

fn identifier_parts(text: &str, include_whole: bool) -> Vec<String> {
    let mut parts = Vec::new();
    for word in text.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if word.is_empty() {
            continue;
        }
        if include_whole && subpart_count(word) > 1 {
            parts.push(word.to_lowercase());
        }
        scan_subparts(word, &mut |a, b| {
            parts.push(word[a..b].to_lowercase());
            true
        });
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

/// Scratch capacity `StemCounter` retains between pieces. A single huge token may
/// grow a buffer far past this; the buffer is dropped back to empty after such a
/// piece instead of being retained for the rest of the question.
const STEM_SCRATCH_CAP: usize = 4096;

/// Where `stem(w)` lands inside `w`, without building it: the stem is always a
/// prefix of the lower-cased word, optionally with a `y` appended (the -ies/-ie
/// rules). Returns the prefix byte length and whether to append `y`.
///
/// This mirrors `stem` rule for rule on an already lower-cased `w` (`stem`
/// lower-cases its input again, which changes nothing: lower-casing is
/// idempotent, final sigma included — the differential tests pin this). Every
/// suffix `stem` strips is ASCII, so a rest's character count is `w_chars`
/// minus the suffix length, and slicing at `w.len() - suffix.len()` stays on a
/// char boundary exactly as in `stem`.
fn stem_bounds(w: &str, w_chars: usize) -> (usize, bool) {
    if w.ends_with("ies") && w_chars > 4 {
        return (w.len() - 3, true);
    }
    if w.ends_with("ie") && w_chars > 3 {
        return (w.len() - 2, true);
    }
    let mut end = w.len();
    let mut chars = w_chars;
    if !w.ends_with("ss") {
        for suffix in ["es", "s"] {
            // `ends_with` first: a present ASCII suffix means `chars` covers it.
            if w[..end].ends_with(suffix) && chars - suffix.len() >= 3 {
                end -= suffix.len();
                chars -= suffix.len();
                break;
            }
        }
    }
    for suffix in ["ing", "ed", "er", "e"] {
        if w[..end].ends_with(suffix) && chars - suffix.len() >= 3 {
            end -= suffix.len();
            break;
        }
    }
    (end, false)
}

/// Streams text through exactly the token stream `stems()` builds — the same
/// separators (anything not alphanumeric or `_`), the same sub-part splits
/// (`scan_subparts`: `_`, camelCase, and acronym runs), the whole identifier
/// emitted before its parts when it splits, the same Unicode lower-casing,
/// the same two-character floor and the same `stem` rules — but hands each
/// stem to a sink as a borrowed slice of reusable scratch instead of
/// allocating a `String` per occurrence. One counter is reused across every
/// field of every definition of a question, so counting an ASCII part
/// allocates only when it outgrows the scratch; a non-ASCII part still
/// allocates its `to_lowercase()` result, which then becomes the scratch
/// buffer. Oversized scratch is dropped either way (see `STEM_SCRATCH_CAP`).
///
/// The sink returns whether to keep scanning: counting always does, the
/// admission match check stops at the first hit. Stopping never changes the
/// decision — it only skips tokenizing text whose stems cannot un-match it.
struct StemCounter {
    /// The part being emitted, lower-cased, as `split_identifier` lower-cases
    /// each part.
    lowered: String,
    /// The stemmed part, only built when `stem` appends `y` (see
    /// `stem_bounds`); otherwise the stem is a slice of `lowered`.
    stemmed: String,
}

impl StemCounter {
    fn new() -> Self {
        StemCounter { lowered: String::new(), stemmed: String::new() }
    }

    /// Drop any scratch buffer a huge part grew past the retained cap.
    fn trim_scratch(&mut self) {
        for buf in [&mut self.lowered, &mut self.stemmed] {
            if buf.capacity() > STEM_SCRATCH_CAP {
                *buf = String::new();
            }
        }
    }

    /// Hand one part's stem to `sink` when it survives the two-character
    /// floor `stems()` applies to the lower-cased part. Returns the sink's
    /// keep-scanning verdict (`true` when there was nothing to hand over).
    fn emit_part(&mut self, part: &str, sink: &mut impl FnMut(&str) -> bool) -> bool {
        if part.is_ascii() {
            // ASCII lower-casing is A-Z to a-z, in place, exactly what
            // `to_lowercase` does to an ASCII part.
            self.lowered.clear();
            self.lowered.push_str(part);
            self.lowered.make_ascii_lowercase();
        } else {
            // Full Unicode lower-casing, final sigma and expansions included:
            // the allocating `to_lowercase` is kept for non-ASCII parts, and
            // its allocation becomes the scratch buffer.
            self.lowered = part.to_lowercase();
        }
        let w_chars = if self.lowered.is_ascii() {
            self.lowered.len()
        } else {
            self.lowered.chars().count()
        };
        if w_chars < 2 {
            self.trim_scratch();
            return true;
        }
        let (end, append_y) = stem_bounds(&self.lowered, w_chars);
        let keep = if append_y {
            self.stemmed.clear();
            self.stemmed.push_str(&self.lowered[..end]);
            self.stemmed.push('y');
            sink(&self.stemmed)
        } else {
            sink(&self.lowered[..end])
        };
        self.trim_scratch();
        keep
    }

    /// Hand every stem of one word to `sink`, in `split_identifier` order:
    /// the whole identifier first when it splits into more than one part,
    /// then the parts. Returns the sink's keep-scanning verdict.
    fn emit_word(&mut self, word: &str, sink: &mut impl FnMut(&str) -> bool) -> bool {
        // Two walks over the boundaries, storing nothing: the first counts
        // the parts (the whole term is emitted first, and only when the word
        // splits), the second emits them.
        if subpart_count(word) > 1 && !self.emit_part(word, sink) {
            return false;
        }
        let mut keep = true;
        scan_subparts(word, &mut |a, b| {
            keep = self.emit_part(&word[a..b], sink);
            keep
        });
        keep
    }

    /// Scan one text, handing every stem `stems(text)` would build to `sink`,
    /// in order. The end of the text ends the word in progress, exactly as a
    /// separator would — so scanning body lines one by one yields the stems of
    /// the lines joined with `"\n"`, whose newline is itself a separator.
    fn scan_text(&mut self, text: &str, sink: &mut impl FnMut(&str) -> bool) {
        let mut start: Option<usize> = None;
        for (i, c) in text.char_indices() {
            if c.is_alphanumeric() || c == '_' {
                start.get_or_insert(i);
            } else if let Some(s) = start.take() {
                if !self.emit_word(&text[s..i], sink) {
                    return;
                }
            }
        }
        if let Some(s) = start {
            let _ = self.emit_word(&text[s..], sink);
        }
    }

    /// Count one field's stems into `totals[field]` (every stem) and
    /// `tf[j][field]` (the occurrences of `query_index`'s stem `j`), exactly
    /// the counts `DefinitionStats::from_stems` extracts from `stems(text)`.
    fn count_text(
        &mut self,
        text: &str,
        field: usize,
        query_index: &HashMap<&str, usize>,
        totals: &mut [usize; 4],
        tf: &mut [[usize; 4]],
    ) {
        self.scan_text(text, &mut |s| {
            totals[field] += 1;
            if let Some(&j) = query_index.get(s) {
                tf[j][field] += 1;
            }
            true
        });
    }

    /// Count a body window line by line: the same stems as the joined body
    /// text, without building it (see `scan_text`).
    fn count_lines(
        &mut self,
        lines: &[&str],
        field: usize,
        query_index: &HashMap<&str, usize>,
        totals: &mut [usize; 4],
        tf: &mut [[usize; 4]],
    ) {
        for line in lines {
            self.count_text(line, field, query_index, totals, tf);
        }
    }

    /// Whether any stem of `text` is in `query` — the admission test
    /// `stems(text).iter().any(|s| query.contains(s))`, stopping at the first
    /// hit.
    fn any_match(&mut self, text: &str, query: &HashSet<String>) -> bool {
        let mut matched = false;
        self.scan_text(text, &mut |s| {
            if query.contains(s) {
                matched = true;
                false
            } else {
                true
            }
        });
        matched
    }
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

/// A candidate's scoring facts, compact (F3): only what scoring downstream
/// needs — the per-field total stem counts are folded into `length`, and the
/// per-query-stem counts per field into `tf`. The full stem maps are dropped
/// after extraction, so retaining every admitted definition no longer retains
/// every distinct stem of every 400-line body: per definition the retained
/// facts are one `Node`, `query.len()` × 4 counts, and three scalars.
///
/// Field order in `tf` is [name, path, doc, body], matching the
/// NAME/PATH/DOC/BODY weights. `Node` holds no source text — id, kind, names,
/// file path, lines, and the index's docstring/signature — and it is kept
/// whole because scoring returns it (`follow_callees`, rendering).
struct DefinitionStats {
    node: Node,
    /// Per-query-stem counts per field, aligned with the `query` order:
    /// `tf[i]` is the [name, path, doc, body] counts of `query[i]`.
    tf: Vec<[usize; 4]>,
    /// The weighted length: every stem of every field counts, not only the
    /// query stems — a body of filler still lengthens its definition.
    length: f64,
    /// What the score is multiplied by (a test file's definition keeps a fifth).
    factor: f64,
    /// The question names this definition.
    bonus: bool,
}

impl DefinitionStats {
    /// Build from counts `StemCounter` extracted field by field: `tf` aligned
    /// with the query order and the per-field stem totals the length folds in,
    /// weighted exactly as `from_stems` weights them.
    fn from_counts(
        node: Node,
        tf: Vec<[usize; 4]>,
        totals: [usize; 4],
        factor: f64,
        bonus: bool,
    ) -> Self {
        let length = NAME_WEIGHT * totals[0] as f64
            + PATH_WEIGHT * totals[1] as f64
            + DOC_WEIGHT * totals[2] as f64
            + BODY_WEIGHT * totals[3] as f64;
        DefinitionStats { node, tf, length, factor, bonus }
    }

    /// Whether any query stem occurs in any field — the definitions that can
    /// score above zero without a bonus, and the per-definition half of the
    /// R1 admission predicate.
    fn has_nonzero_tf(&self) -> bool {
        self.tf.iter().any(|counts| counts.iter().any(|c| *c > 0))
    }

    /// Build from the four fields' stem lists, already tokenized exactly as
    /// scoring tokenizes them, and the query-stem index (`query[i]` -> `i`).
    /// The stem lists are transient: only the counts above are retained.
    /// The path stems are computed once per file by the caller and shared by
    /// every definition in it — the same counts the old per-definition clone
    /// of the path map held.
    ///
    /// Test-only reference oracle: production counting goes through
    /// `StemCounter`, and the differential tests pin the two to identical
    /// `tf` and `length`.
    #[cfg(test)]
    fn from_stems(
        node: Node,
        fields: [&[String]; 4],
        query_index: &HashMap<&str, usize>,
        factor: f64,
        bonus: bool,
    ) -> Self {
        let mut tf = vec![[0usize; 4]; query_index.len()];
        let mut totals = [0usize; 4];
        for (i, field) in fields.iter().enumerate() {
            totals[i] = field.len();
            for s in field.iter() {
                if let Some(&j) = query_index.get(s.as_str()) {
                    tf[j][i] += 1;
                }
            }
        }
        let length = NAME_WEIGHT * totals[0] as f64
            + PATH_WEIGHT * totals[1] as f64
            + DOC_WEIGHT * totals[2] as f64
            + BODY_WEIGHT * totals[3] as f64;
        DefinitionStats { node, tf, length, factor, bonus }
    }
}

/// The BM25 population aggregates, kept separately from the retained
/// candidates: every answerable definition of every admitted file counts
/// toward `n` and `length_sum` (hence the average length and every IDF),
/// whether or not its statistics are retained for scoring.
///
/// A definition is retained only when it can reach the answers: a query stem
/// in some field (`has_nonzero_tf`), or the name bonus, which scores a
/// definition whose fields match nothing. A zero-tf non-bonus definition
/// scores exactly 0 — every tf term is 0, the factor multiplies 0, and there
/// is no bonus to add — and the post-scoring filter drops it, so dropping it
/// here changes neither the scored set nor its order: retained definitions
/// keep their relative order, and df counts only nonzero tf, which the
/// dropped definitions do not have.
///
/// `length_sum` accumulates in the order definitions are visited — file
/// order, then node order within the file — the same order the retained-all
/// baseline summed `stats.iter().map(|d| d.length)`, so the average is
/// bit-identical, not merely close.
struct CorpusStats {
    n: usize,
    length_sum: f64,
}

impl CorpusStats {
    fn new() -> Self {
        CorpusStats { n: 0, length_sum: 0.0 }
    }

    /// Fold one definition into the population; returns whether its
    /// statistics must be retained for scoring.
    fn observe(&mut self, stats: &DefinitionStats) -> bool {
        self.n += 1;
        self.length_sum += stats.length;
        stats.bonus || stats.has_nonzero_tf()
    }

    /// The population's average weighted length. Callers check `n > 0` first,
    /// as the baseline returned early on an empty population.
    fn average(&self) -> f64 {
        self.length_sum / self.n as f64
    }
}

/// The streaming form of `split_identifier` + `stems()`, shared by the
/// admission and gate scanners: characters are fed one at a time (across
/// chunk boundaries), and every stem the batch token stream would build is
/// handed to a sink — each sub-part as it ends, and the whole identifier at
/// the end of its word when it split into more than one part. Order between
/// the whole and its parts does not matter to either scanner (a boolean
/// match and a found set), so the whole is emitted last, when the split
/// count is known, instead of first as `split_identifier` lists it.
///
/// Only stems that could match are materialised: a sub-part or whole word
/// longer than `max_piece_len` (the longest sought stem plus the longest
/// suffix `stem` can strip in total, a plural `es` followed by a verbal
/// `ing`: 5 characters) can never stem to a sought stem — lower-casing never
/// shrinks a piece in characters — so its characters are discarded and only
/// the split state is kept, letting a later part after a case split still
/// match. The acronym boundary (`XMLHttp` is xml, http) needs the character
/// after an upper-case run, so an upper-case letter that follows another is
/// held pending until the next character decides which part it belongs to.
struct StreamingTokenizer {
    /// The sub-part in progress (original case), unless it overflowed.
    current: String,
    /// `current`'s length in characters, counted as pushed.
    current_len: usize,
    /// The sub-part in progress holds at least one character (kept through
    /// overflow, when `current` itself is discarded).
    current_has: bool,
    /// The sub-part in progress exceeds every matchable length.
    overflow: bool,
    /// An upper-case letter after an upper-case letter, held until the next
    /// character decides whether a part boundary falls before it (next is
    /// lower-case) or it stays in the current part.
    pending_upper: Option<char>,
    /// The previous character of the current underscore piece.
    prev: Option<char>,
    /// The whole word in progress (original case, underscores included),
    /// unless it overflowed the matchable length.
    whole: String,
    /// The whole word's length in characters, counted as pushed.
    whole_len: usize,
    /// The whole word exceeds every matchable length.
    whole_overflow: bool,
    /// Sub-parts finished in the word in progress.
    subparts: usize,
    /// A word (alphanumeric or `_` run) is in progress.
    in_word: bool,
    /// The longest a part or whole word may be and still stem to a sought
    /// stem (see the struct docs).
    max_piece_len: usize,
}

impl StreamingTokenizer {
    fn new(max_piece_len: usize) -> Self {
        StreamingTokenizer {
            current: String::new(),
            current_len: 0,
            current_has: false,
            overflow: false,
            pending_upper: None,
            prev: None,
            whole: String::new(),
            whole_len: 0,
            whole_overflow: false,
            subparts: 0,
            in_word: false,
            max_piece_len,
        }
    }

    fn push_current(&mut self, c: char) {
        self.current_has = true;
        if self.overflow {
            return;
        }
        self.current.push(c);
        self.current_len += 1;
        if self.current_len > self.max_piece_len {
            self.overflow = true;
            self.current.clear();
            self.current_len = 0;
        }
    }

    fn push_whole(&mut self, c: char) {
        self.in_word = true;
        self.whole_len += 1;
        if self.whole_overflow {
            return;
        }
        if self.whole_len > self.max_piece_len {
            self.whole_overflow = true;
            self.whole.clear();
        } else {
            self.whole.push(c);
        }
    }

    /// Finish the sub-part in progress: count it, and hand its stem to the
    /// sink when it could match (not overflowed, at least two characters
    /// lower-cased, as `stems()` floors it).
    fn flush_subpart(&mut self, sink: &mut impl FnMut(&str)) {
        if !self.current_has {
            return;
        }
        self.subparts += 1;
        if !self.overflow {
            let lowered = std::mem::take(&mut self.current).to_lowercase();
            if lowered.chars().count() >= 2 {
                sink(&stem(&lowered));
            }
        }
        self.current.clear();
        self.current_len = 0;
        self.current_has = false;
        self.overflow = false;
    }

    /// Settle a held upper-case letter: a lower-case next character puts the
    /// boundary before it (it starts the next part); anything else keeps it
    /// in the current part.
    fn resolve_pending(&mut self, next_lower: bool, sink: &mut impl FnMut(&str)) {
        if let Some(p) = self.pending_upper.take() {
            if next_lower {
                self.flush_subpart(sink);
            }
            self.push_current(p);
        }
    }

    /// End the word in progress: settle any pending letter, finish the last
    /// sub-part, and hand over the whole identifier's stem when the word
    /// split into more than one part and the whole could still match.
    fn finish_word(&mut self, sink: &mut impl FnMut(&str)) {
        if !self.in_word {
            return;
        }
        self.resolve_pending(false, sink);
        self.flush_subpart(sink);
        if self.subparts > 1 && !self.whole_overflow {
            let lowered = std::mem::take(&mut self.whole).to_lowercase();
            if lowered.chars().count() >= 2 {
                sink(&stem(&lowered));
            }
        }
        self.whole.clear();
        self.whole_len = 0;
        self.whole_overflow = false;
        self.subparts = 0;
        self.in_word = false;
        self.prev = None;
    }

    /// Feed one character, replicating `split_identifier`: separators end
    /// the word, `_` ends a sub-part, an upper-case letter after a
    /// lower-case letter or digit starts a new part, and an upper-case
    /// letter after an upper-case letter is held pending (see the struct
    /// docs).
    fn feed_char(&mut self, c: char, sink: &mut impl FnMut(&str)) {
        if !(c.is_alphanumeric() || c == '_') {
            self.finish_word(sink);
            return;
        }
        self.push_whole(c);
        if c == '_' {
            self.resolve_pending(false, sink);
            self.flush_subpart(sink);
            self.prev = None;
            return;
        }
        if self.pending_upper.is_some() {
            self.resolve_pending(c.is_lowercase(), sink);
        }
        if c.is_uppercase() && self.current_has {
            match self.prev {
                Some(p) if p.is_lowercase() || p.is_ascii_digit() => {
                    self.flush_subpart(sink);
                    self.push_current(c);
                    self.prev = Some(c);
                    return;
                }
                Some(p) if p.is_uppercase() => {
                    self.pending_upper = Some(c);
                    self.prev = Some(c);
                    return;
                }
                _ => {}
            }
        }
        self.push_current(c);
        self.prev = Some(c);
    }
}

/// The gate scanner: decides, over a file's bytes in fixed-size chunks,
/// which of the still-missing query stems occur in the stemmed tokens of one
/// file's scored body windows — the same tokens `missing_words_capped` used
/// to find by joining those windows and calling `stems()`, without ever
/// holding the file's text.
///
/// The scanner only tokenizes the lines of a definition's body window (see
/// `missing_words_capped`); every other line is skipped, so a stem in
/// unscored text cannot clear a word. Tokens are carried across chunk
/// boundaries and split at line boundaries exactly as `stems()` tokenizes
/// the joined body text, so the token stream is the same one the old gate saw.
///
/// What it does NOT do: it decides nothing on its own. The stems it finds
/// are provisional until the whole file is validated — the old gate read the
/// file with `read_to_string`, so a file whose tail is not valid UTF-8
/// contributes no body stem at all, not even one in its head. The scanner
/// therefore keeps reading after every stem is found, in validate-only mode,
/// and the caller merges `found()` only when `scan()` reports the file valid
/// to the end. A file the scan rejects charges nothing and loses only its
/// body: its path, names and docstrings were already checked from the index.
/// The tokenizing is the shared `StreamingTokenizer`, the same one the
/// admission scanner (F1) feeds; only the match is per-stem (`found`)
/// instead of boolean (`matched`).
struct MissingWordsScanner {
    /// The stems still missing when this file's scan starts (owned: the
    /// caller merges the found stems into its own set afterwards).
    sought: HashSet<String>,
    /// The sought stems found in this file's body so far (provisional until
    /// the scan reports the file valid to the end).
    found: HashSet<String>,
    /// Merged, sorted [start, end] body-line intervals (1-based, inclusive).
    intervals: Vec<(usize, usize)>,
    interval_idx: usize,
    /// The 1-based line of the character being fed.
    line: usize,
    /// The shared streaming tokenizer, carried across chunk boundaries.
    tokenizer: StreamingTokenizer,
    /// Bytes of an incomplete UTF-8 sequence carried from the previous chunk
    /// (at most three).
    pending: Vec<u8>,
    /// Bytes read from the file so far (charged to the read budget only when
    /// the scan reports the file valid to the end).
    read: u64,
}

impl MissingWordsScanner {
    /// `intervals` are the merged, sorted [start, end] body-line intervals
    /// (1-based, inclusive) over the file's answerable definitions, each
    /// already capped at `start_line + BODY_LINES` exactly as
    /// `missing_words_capped` caps a body.
    fn new(sought: HashSet<String>, intervals: Vec<(usize, usize)>) -> Self {
        let max_piece_len = sought.iter().map(|s| s.chars().count()).max().unwrap_or(0) + 5;
        MissingWordsScanner {
            sought,
            found: HashSet::new(),
            intervals,
            interval_idx: 0,
            line: 1,
            tokenizer: StreamingTokenizer::new(max_piece_len),
            pending: Vec::new(),
            read: 0,
        }
    }

    /// The sought stems found in this file's body so far. Provisional until
    /// `scan()` reports the file valid to the end: merge them only then.
    fn found(&self) -> &HashSet<String> {
        &self.found
    }

    /// Bytes read from the file so far. Charged to the read budget only when
    /// the scan reports the file valid to the end.
    fn bytes_read(&self) -> u64 {
        self.read
    }

    /// Every sought stem has been found in the body: tokenizing may stop, but
    /// the scan must keep reading to the end — a bad byte in the tail still
    /// invalidates the file (see the struct docs). This is a tokenizing stop,
    /// not a read stop.
    fn can_stop(&self) -> bool {
        self.found.len() == self.sought.len()
    }

    /// Whether the current line is inside a body window.
    fn on_body_line(&self) -> bool {
        self.interval_idx < self.intervals.len()
            && self.intervals[self.interval_idx].0 <= self.line
            && self.line <= self.intervals[self.interval_idx].1
    }

    /// Feed one decoded string slice, tokenizing its body-line characters.
    /// A newline ends the piece in progress: tokens never span lines, as in
    /// the joined body text the old gate tokenized.
    fn feed_str(&mut self, text: &str) {
        for c in text.chars() {
            // Every stem found: the rest of the scan is validate-only, so
            // tokenizing stops here, not at the next chunk boundary.
            if self.can_stop() {
                return;
            }
            if c == '\n' {
                self.finish_word();
                self.line += 1;
                while self.interval_idx < self.intervals.len()
                    && self.line > self.intervals[self.interval_idx].1
                {
                    self.interval_idx += 1;
                }
                continue;
            }
            if !self.on_body_line() {
                continue;
            }
            self.feed_char(c);
        }
    }

    /// Feed one character of a body line through the shared tokenizer,
    /// recording every sought stem it hands over.
    fn feed_char(&mut self, c: char) {
        let Self { tokenizer, sought, found, .. } = self;
        tokenizer.feed_char(c, &mut |s| {
            if sought.contains(s) {
                found.insert(s.to_owned());
            }
        });
    }

    /// End the word in progress at a line boundary (tokens never span
    /// lines, as in the joined body text the old gate tokenized).
    fn finish_word(&mut self) {
        let Self { tokenizer, sought, found, .. } = self;
        tokenizer.finish_word(&mut |s| {
            if sought.contains(s) {
                found.insert(s.to_owned());
            }
        });
    }

    /// Feed one byte chunk; returns false when the bytes are not valid UTF-8.
    /// A trailing incomplete sequence is carried in `pending` for the next
    /// chunk. Once every stem is found only validity is checked, never tokens.
    fn feed_bytes(&mut self, bytes: &[u8]) -> bool {
        let mut start = 0;
        loop {
            match std::str::from_utf8(&bytes[start..]) {
                Ok(text) => {
                    if !self.can_stop() {
                        self.feed_str(text);
                    }
                    return true;
                }
                Err(e) => {
                    let valid_up_to = e.valid_up_to();
                    if valid_up_to > 0 {
                        if !self.can_stop() {
                            // `valid_up_to` is a char boundary, so this
                            // prefix is valid UTF-8.
                            let text = std::str::from_utf8(&bytes[start..start + valid_up_to])
                                .unwrap_or("");
                            self.feed_str(text);
                        }
                        start += valid_up_to;
                    }
                    match e.error_len() {
                        Some(_) => return false,
                        None => {
                            // The input ends in the middle of a character:
                            // carry those bytes to the next chunk.
                            self.pending.extend_from_slice(&bytes[start..]);
                            return true;
                        }
                    }
                }
            }
        }
    }

    /// Scan `reader` to the end in fixed-size chunks. Returns false when the
    /// bytes are not valid UTF-8 (or cannot be read) — the old gate's
    /// `read_to_string` fails on such a file, so none of its body stems
    /// count — and true when the whole file is valid UTF-8, in which case
    /// `found()` holds the sought stems its body windows contain. The scan
    /// always reads to the end: finding every stem early only stops the
    /// tokenizing, not the validity check, because a file whose tail is not
    /// valid UTF-8 contributes no body stem even when its head matches.
    fn scan(&mut self, reader: &mut impl Read) -> bool {
        let mut chunk = vec![0u8; ADMISSION_CHUNK_BYTES];
        // Only allocated when a chunk actually ends mid-character.
        let mut combined = Vec::new();
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    self.read += n as u64;
                    if self.pending.is_empty() {
                        if !self.feed_bytes(&chunk[..n]) {
                            return false;
                        }
                    } else {
                        combined.clear();
                        combined.extend_from_slice(&self.pending);
                        self.pending.clear();
                        combined.extend_from_slice(&chunk[..n]);
                        if !self.feed_bytes(&combined) {
                            return false;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        self.finish()
    }

    /// Call after the last chunk: flushes the trailing piece and reports
    /// whether the file is complete valid UTF-8. A carried incomplete
    /// sequence means the file ends mid-character, so it is not valid UTF-8.
    /// `found()` is meaningful only when this returns true.
    fn finish(&mut self) -> bool {
        self.finish_word();
        self.pending.is_empty()
    }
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
/// fixes, including a word that lives only in a docstring or a body. Tokenizing stops
/// as soon as every stem is found, but each opened file is still read to the end
/// (validate-only), and the scan reads at most `MAX_BYTES_READ`, like `answer()`.
/// Each file is scanned in fixed-size chunks (`MissingWordsScanner`), never held whole:
/// the scan stops tokenizing once every stem is found but keeps reading to the end,
/// because a file whose tail is not valid UTF-8 contributes no body stem at all
/// (see `missing_words_capped`).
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
///
/// Each file's body is scanned in fixed-size chunks by `MissingWordsScanner`,
/// never held whole: the path, names and docstrings are checked from the index
/// without touching the file, and only the body windows are tokenized, in the
/// same token stream the whole-file read produced. The read budget is charged
/// exactly as before — the full length of every file read as valid UTF-8 to the
/// end, nothing for a file that cannot be read or is not valid UTF-8 — and the
/// cap is consulted at file boundaries, so a file that crosses it is still
/// fully scanned.
pub fn missing_words_capped(cg: &CodeGraph, words: &[String], max_bytes: u64) -> Vec<String> {
    // (part as written, stem), one entry per stem — the same construction `answer()`
    // uses, without its two-word floor: a one-word question still has to name something.
    // Sub-parts only: the whole-identifier term is a ranking term, not a posting
    // the gate may demand (see `split_identifier_subparts`) — unless every
    // sub-part falls under the three-character floor (`db_id`), when the whole
    // is the only stem `answer()` can score and the gate must demand it, or a
    // word naming nothing would pass beside an anchored one.
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for w in words {
        let mut demanded = false;
        for part in split_identifier_subparts(w) {
            let s = stem(&part);
            if s.chars().count() >= 3 {
                demanded = true;
                if seen.insert(s.clone()) {
                    parts.push((part, s));
                }
            }
        }
        if !demanded {
            let whole = split_identifier(w);
            if whole.len() > split_identifier_subparts(w).len() {
                let part = whole[0].clone();
                let s = stem(&part);
                if s.chars().count() >= 3 && seen.insert(s.clone()) {
                    parts.push((part, s));
                }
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
        // The body windows are the same line ranges the whole-file read joined
        // into each definition's body text, merged here so the scan tokenizes
        // each line once. (The old code also capped each window at the file's
        // line count; the scan needs no such cap — lines past the end of file
        // simply never occur.)
        let nodes = cg.get_nodes_by_file(&file.path).unwrap_or_default();
        let mut intervals: Vec<(usize, usize)> = Vec::new();
        for node in &nodes {
            if !answers_questions(node.kind) {
                continue;
            }
            for s in stems(&node.name)
                .into_iter()
                .chain(node.docstring.as_deref().map(stems).unwrap_or_default())
            {
                missing.remove(&s);
            }
            let start = node.start_line.max(1) as usize;
            let end = node.end_line.min(node.start_line.saturating_add(BODY_LINES)) as usize;
            if start <= end {
                intervals.push((start, end));
            }
        }
        if missing.is_empty() {
            break;
        }
        intervals.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for interval in intervals {
            if let Some(last) = merged.last_mut() {
                if interval.0 <= last.1 + 1 {
                    last.1 = last.1.max(interval.1);
                    continue;
                }
            }
            merged.push(interval);
        }
        // The body, scanned in fixed-size chunks: the scan never holds the
        // file's text. Its stems are provisional until the whole file is
        // validated — a file whose tail is not valid UTF-8 contributes no
        // body stem at all, exactly as the whole-file `read_to_string`
        // failed on it — so they are merged only when the scan reports the
        // file valid to the end. A file that cannot be opened loses only its
        // body, as before, and charges nothing.
        let mut scanner = MissingWordsScanner::new(missing.clone(), merged);
        if let Ok(mut f) = std::fs::File::open(root.join(&file.path)) {
            if scanner.scan(&mut f) {
                read += scanner.bytes_read();
                for s in scanner.found() {
                    missing.remove(s);
                }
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
/// files consume it. The decision is made by a staged scan of the file in
/// fixed-size chunks (F1), which never holds the file's text: only an admitted
/// file is read whole, to build its candidates. Files are visited in deterministic
/// path order (`get_files()` is `ORDER BY path`), and the budget is cumulative over
/// the admitted files: the scan stops at the first file past the cap, so which files
/// are scored depends only on path order, not on how many files were skipped.
/// With fewer than two usable stems the question has nothing to match on, so the
/// answer is empty before any file is read (unchanged by R1).
///
/// A definition whose name is one of the words gets its score again
/// (the question named it); one in a test, bench or example file keeps a fifth of it, unless
/// the question asks about tests.
pub fn answer(cg: &CodeGraph, words: &[String], limit: usize) -> Vec<(Node, f64)> {
    answer_capped(cg, words, limit, MAX_BYTES_READ)
}

/// Whether any query stem occurs in any scored field of any candidate from one file
/// — the R1 admission test. `tf` counts query stems only, so any positive count is
/// a match in that field; this is the same predicate the `df` count below uses per
/// definition, lifted to the file, so admission and scoring agree on what a match is:
/// every definition that can score comes from an admitted file. (One way only: a
/// stem-less definition in an admitted file still joins `n` and the average length,
/// scoring 0.)
fn file_matches_query(stats: &[DefinitionStats]) -> bool {
    stats.iter().any(|d| d.has_nonzero_tf())
}

/// The answer order: best score first, ties by node id — a total order over
/// distinct ids, so dropping zero-score definitions before scoring cannot
/// move the survivors.
fn compare_scored(a: &(Node, f64), b: &(Node, f64)) -> std::cmp::Ordering {
    b.1.total_cmp(&a.1).then_with(|| a.0.id.cmp(&b.0.id))
}

/// Fixed-size chunk for the F1 staged admission scan: the scan's live buffers
/// stay O(chunk) however large the file under it is — one chunk being read,
/// plus a second chunk-sized buffer only while a chunk ends mid-character
/// (the carried bytes are re-fed with the next chunk), a carried identifier
/// piece, and at most three bytes of an incomplete UTF-8 sequence.
const ADMISSION_CHUNK_BYTES: usize = 64 * 1024;

/// The F1 admission scanner: decides, over a file's bytes in fixed-size chunks,
/// whether any query stem occurs in the stemmed tokens of the scored fields of
/// one file — the same decision `file_matches_query` makes over built
/// `DefinitionStats`, without ever holding the file's text.
///
/// The scanner only tokenizes the lines of a definition's body window (see
/// `file_admitted_streamed`); every other line is skipped, so a stem in
/// unscored text cannot admit the file. Tokens are carried across chunk
/// boundaries and split at line boundaries exactly as `stems()` tokenizes the
/// joined body text, so the token stream is the same one scoring sees.
///
/// What it does NOT do: it builds no stats. An admitted file is read a
/// second time by `answer_capped` to build them, so an admitted file's bytes
/// cross the reader twice (no claim is made here about how cheap that second read is); a
/// dropped file is read once, in chunks, and never materialised. It also does
/// not change what is scored: the second read builds the same scoring facts
/// R1's `Document`s held, and a debug assertion there cross-checks the
/// admission against the R1 predicate.
struct AdmissionScanner<'q> {
    query: &'q HashSet<String>,
    /// Merged, sorted [start, end] body-line intervals (1-based, inclusive).
    intervals: Vec<(usize, usize)>,
    interval_idx: usize,
    /// The 1-based line of the character being fed.
    line: usize,
    /// The shared streaming tokenizer, carried across chunk boundaries.
    tokenizer: StreamingTokenizer,
    /// A match was found; tokenizing stops, but the scan continues in
    /// validate-only mode — `answer()` drops a file whose bytes are not
    /// valid UTF-8 even when a scored field matches, so the tail must still
    /// be checked before the file may be admitted.
    matched: bool,
    /// Bytes of an incomplete UTF-8 sequence carried from the previous chunk
    /// (at most three).
    pending: Vec<u8>,
}

impl<'q> AdmissionScanner<'q> {
    /// `intervals` are the merged, sorted [start, end] body-line intervals
    /// (1-based, inclusive) over the file's answerable definitions, each
    /// already capped at `start_line + BODY_LINES` exactly as
    /// `answer_capped` caps a body.
    fn new(query: &'q HashSet<String>, intervals: Vec<(usize, usize)>) -> Self {
        let max_piece_len = query.iter().map(|s| s.chars().count()).max().unwrap_or(0) + 5;
        AdmissionScanner {
            query,
            intervals,
            interval_idx: 0,
            line: 1,
            tokenizer: StreamingTokenizer::new(max_piece_len),
            matched: false,
            pending: Vec::new(),
        }
    }

    /// Record a match found outside the body (path, name, docstring): the
    /// body scan then only has to check the file is valid UTF-8, because
    /// `answer()` drops an unreadable file even when its path matches.
    fn set_matched(&mut self) {
        self.matched = true;
    }

    /// Whether the current line is inside a body window.
    fn on_body_line(&self) -> bool {
        self.interval_idx < self.intervals.len()
            && self.intervals[self.interval_idx].0 <= self.line
            && self.line <= self.intervals[self.interval_idx].1
    }

    /// Feed one decoded string slice, tokenizing its body-line characters.
    /// A newline ends the piece in progress: tokens never span lines, as in
    /// the joined body text scoring tokenizes.
    fn feed_str(&mut self, text: &str) {
        for c in text.chars() {
            // Matched: the rest of the scan is validate-only, so tokenizing
            // stops here, not at the next chunk boundary.
            if self.matched {
                return;
            }
            if c == '\n' {
                self.finish_word();
                self.line += 1;
                while self.interval_idx < self.intervals.len()
                    && self.line > self.intervals[self.interval_idx].1
                {
                    self.interval_idx += 1;
                }
                continue;
            }
            if !self.on_body_line() {
                continue;
            }
            self.feed_char(c);
        }
    }

    /// Feed one character of a body line through the shared tokenizer,
    /// recording a match when a stem it hands over is a query stem.
    fn feed_char(&mut self, c: char) {
        let Self { tokenizer, query, matched, .. } = self;
        tokenizer.feed_char(c, &mut |s| {
            if query.contains(s) {
                *matched = true;
            }
        });
    }

    /// End the word in progress at a line boundary (tokens never span
    /// lines, as in the joined body text scoring tokenizes).
    fn finish_word(&mut self) {
        let Self { tokenizer, query, matched, .. } = self;
        tokenizer.finish_word(&mut |s| {
            if query.contains(s) {
                *matched = true;
            }
        });
    }

    /// Feed one byte chunk; returns false when the bytes are not valid UTF-8.
    /// A trailing incomplete sequence is carried in `pending` for the next
    /// chunk. Once a match is found only validity is checked, never tokens.
    fn feed_bytes(&mut self, bytes: &[u8]) -> bool {
        let mut start = 0;
        loop {
            match std::str::from_utf8(&bytes[start..]) {
                Ok(text) => {
                    if !self.matched {
                        self.feed_str(text);
                    }
                    return true;
                }
                Err(e) => {
                    let valid_up_to = e.valid_up_to();
                    if valid_up_to > 0 {
                        if !self.matched {
                            // `valid_up_to` is a char boundary, so this
                            // prefix is valid UTF-8.
                            let text = std::str::from_utf8(&bytes[start..start + valid_up_to])
                                .unwrap_or("");
                            self.feed_str(text);
                        }
                        start += valid_up_to;
                    }
                    match e.error_len() {
                        Some(_) => return false,
                        None => {
                            // The input ends in the middle of a character:
                            // carry those bytes to the next chunk.
                            self.pending.extend_from_slice(&bytes[start..]);
                            return true;
                        }
                    }
                }
            }
        }
    }

    /// Scan `reader` to the end in fixed-size chunks. Returns false when the
    /// bytes are not valid UTF-8 (or cannot be read) — `answer()` drops such
    /// a file — and true when a query stem was found in a scored field of a
    /// valid file. The scan always reads to the end: a match found early only
    /// stops the tokenizing, not the validity check, because a file whose
    /// tail is not valid UTF-8 is dropped by `answer()` even when its head
    /// matches.
    fn scan(&mut self, reader: &mut impl Read) -> bool {
        let mut chunk = vec![0u8; ADMISSION_CHUNK_BYTES];
        // Only allocated when a chunk actually ends mid-character.
        let mut combined = Vec::new();
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if self.pending.is_empty() {
                        if !self.feed_bytes(&chunk[..n]) {
                            return false;
                        }
                    } else {
                        combined.clear();
                        combined.extend_from_slice(&self.pending);
                        self.pending.clear();
                        combined.extend_from_slice(&chunk[..n]);
                        if !self.feed_bytes(&combined) {
                            return false;
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
        self.finish()
    }

    /// Call after the last chunk: flushes the trailing piece and reports
    /// whether the file is admitted — a match in a scored field, in a file
    /// that is complete valid UTF-8. A carried incomplete sequence means the
    /// file ends mid-character, so it is not valid UTF-8 and is not admitted.
    fn finish(&mut self) -> bool {
        self.finish_word();
        self.pending.is_empty() && self.matched
    }
}

/// Whether one file is admitted by the R1 stem-space predicate, decided by a
/// staged scan of its bytes (F1) instead of by building its stats.
///
/// Admission needs three things, exactly as `answer_capped` needs them: the
/// file reads as UTF-8 (otherwise R1's `read_to_string` drops it before any
/// field is looked at), it holds at least one answerable definition (the
/// caller only passes those — with none there is no candidate for the
/// predicate to see), and a query stem occurs in the stemmed tokens of its
/// path, a name, a docstring, or a body window. The path, names and
/// docstrings come from the index, so they are checked without touching the
/// file; the body is scanned in fixed-size chunks, and once a match is found
/// the scan only validates the remaining bytes.
fn file_admitted_streamed(
    root: &std::path::Path,
    file_path: &str,
    nodes: &[&Node],
    query: &HashSet<String>,
    counter: &mut StemCounter,
) -> bool {
    // The path is scored per definition from the index, so it is checked
    // without touching the file — the same stemmed path `answer_capped`
    // puts in every candidate's stats. The index-field checks run through
    // the allocation-light counter; the decision is the same `any` over the
    // same stems (stopping at the first hit cannot un-match a file, and the
    // body intervals below are still built for every node).
    let path_match =
        counter.any_match(file_path.rsplit_once('.').map_or(file_path, |(p, _)| p), query);
    // Names and docstrings come from the index too; only the body needs the
    // file. The body windows are the same line ranges `answer_capped` counts
    // into each definition's body field.
    let mut name_or_doc_match = false;
    let mut intervals: Vec<(usize, usize)> = Vec::new();
    for node in nodes {
        if !name_or_doc_match {
            if counter.any_match(&node.name, query) {
                name_or_doc_match = true;
            } else if let Some(doc) = node.docstring.as_deref() {
                if counter.any_match(doc, query) {
                    name_or_doc_match = true;
                }
            }
        }
        let start = node.start_line.max(1) as usize;
        let end = node.end_line.min(node.start_line.saturating_add(BODY_LINES)) as usize;
        if start <= end {
            intervals.push((start, end));
        }
    }
    intervals.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for interval in intervals {
        if let Some(last) = merged.last_mut() {
            if interval.0 <= last.1 + 1 {
                last.1 = last.1.max(interval.1);
                continue;
            }
        }
        merged.push(interval);
    }
    let mut scanner = AdmissionScanner::new(query, merged);
    if path_match || name_or_doc_match {
        scanner.set_matched();
    }
    // The file still has to be read: `answer()` drops a file whose text is
    // not valid UTF-8 (or cannot be read) even when its path matches, so the
    // scan must run to the end and validate every byte before admitting.
    let mut file = match std::fs::File::open(root.join(file_path)) {
        Ok(file) => file,
        Err(_) => return false,
    };
    scanner.scan(&mut file)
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
    let query_set: HashSet<String> = query.iter().cloned().collect();
    // The query-stem index for the compact stats: `query[i]` -> `i`.
    let query_index: HashMap<&str, usize> =
        query.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
    // F3: only the compact stats are retained across admitted files — the
    // file's text is still read whole per admitted file (transient), but the
    // full stem maps are dropped after extraction. Counting streams through
    // one reusable `StemCounter`: no stem list per definition, no joined
    // body text.
    let mut counter = StemCounter::new();
    // The path counts template, refilled per admitted file and cloned into
    // each of its definitions (field 1), so the path is counted once per
    // file, not once per definition.
    let mut path_tf = vec![[0usize; 4]; query.len()];
    // The population aggregates every answerable definition of an admitted
    // file; only definitions that can score (nonzero tf, or the name bonus)
    // are retained. See `CorpusStats`.
    let mut corpus = CorpusStats::new();
    let mut retained: Vec<DefinitionStats> = Vec::new();
    let mut read = 0u64;
    let mut bytes_since_release = 0u64;
    for file in cg.get_files().unwrap_or_default() {
        if read > max_bytes {
            break;
        }
        let nodes = cg.get_nodes_by_file(&file.path).unwrap_or_default();
        // F1: decide admission with the staged scan, which never holds the
        // file's text — the whole-file read below runs only for admitted
        // files, so a dropped file costs one chunked pass and no retained
        // candidates.
        // A file with no answerable definition has no candidate for the R1
        // predicate to see, so it is dropped here, as before, and (as
        // before) it spends none of the read budget.
        let admitted = {
            let answerable: Vec<&Node> =
                nodes.iter().filter(|n| answers_questions(n.kind)).collect();
            !answerable.is_empty()
                && file_admitted_streamed(root, &file.path, &answerable, &query_set, &mut counter)
        };
        if !admitted {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(root.join(&file.path)) else { continue };
        let lines: Vec<&str> = text.lines().collect();
        let in_tests = is_non_production(&file.path);
        // The path is stemmed once per file into this template, and every
        // definition in the file clones the template counts (`path_tf`
        // below). What is gone is stemming the path — and cloning its stem
        // list — per definition; the counts clone itself remains.
        let mut path_totals = [0usize; 4];
        for counts in &mut path_tf {
            *counts = [0; 4];
        }
        counter.count_text(
            file.path.rsplit_once('.').map_or(file.path.as_str(), |(p, _)| p),
            1,
            &query_index,
            &mut path_totals,
            &mut path_tf,
        );
        // Candidates are built exactly as R1 built them; only admitted files
        // reach this point, and only admitted files consume the read budget
        // (the M2 fix R1 made — a dropped file never reaches `read +=`).
        // A file whose text cannot be read contributes no candidates and is
        // dropped the same way.
        let mut file_retained: Vec<DefinitionStats> = Vec::new();
        for node in nodes {
            if !answers_questions(node.kind) {
                continue;
            }
            let start = node.start_line.max(1) as usize;
            let end = (node.end_line.min(node.start_line.saturating_add(BODY_LINES)) as usize).min(lines.len());
            let mut totals = [0, path_totals[1], 0, 0];
            let mut tf = path_tf.clone();
            counter.count_text(&node.name, 0, &query_index, &mut totals, &mut tf);
            if let Some(doc) = node.docstring.as_deref() {
                counter.count_text(doc, 2, &query_index, &mut totals, &mut tf);
            }
            if start <= end {
                // Line by line, the stems of the joined body text without
                // building it: the joining newline is a separator, and each
                // line scan ends its piece the same way.
                counter.count_lines(&lines[start - 1..end], 3, &query_index, &mut totals, &mut tf);
            }
            let factor = if in_tests && !tests_asked { TEST_FACTOR } else { 1.0 };
            let bonus = named.contains(&node.name.to_lowercase());
            let stats = DefinitionStats::from_counts(node, tf, totals, factor, bonus);
            if corpus.observe(&stats) {
                file_retained.push(stats);
            }
        }
        // The staged scan admitted this file, so some definition in it has a
        // nonzero tf — and every such definition is retained — so the R1
        // predicate over the retained candidates must agree: this
        // cross-checks the scan against `file_matches_query` on every
        // admitted file in debug builds.
        debug_assert!(
            file_matches_query(&file_retained),
            "F1 admitted a file its R1 predicate rejects: {}",
            file.path
        );
        let text_len = text.len() as u64;
        read += text_len;
        retained.extend(file_retained);
        // The file's transient text is done: drop it before any release so
        // its pages are the allocator's to hand back, then release at this
        // file boundary once at least the threshold of admitted read has
        // accumulated since the last release. Resetting to zero discards
        // the overshoot, so gaps between releases are at least the
        // threshold, not exactly it. One call site, never per definition
        // or per file, and a question under the threshold never pays it.
        // The hook is the binary's; unset, this is a no-op.
        drop(lines);
        drop(text);
        bytes_since_release += text_len;
        if bytes_since_release >= RELEASE_EVERY_ADMITTED_BYTES {
            bytes_since_release = 0;
            let _ = codegraph_types::memory::release_memory();
        }
    }
    if corpus.n == 0 {
        return Vec::new();
    }
    let n = corpus.n as f64;
    let average = corpus.average();
    // df over the retained candidates equals df over the whole population:
    // a dropped definition has no nonzero tf to count.
    let df: HashMap<&String, f64> = query
        .iter()
        .enumerate()
        .map(|(i, t)| {
            (t, retained.iter().filter(|d| d.tf[i].iter().any(|c| *c > 0)).count() as f64)
        })
        .collect();
    let mut scored: Vec<(Node, f64)> = retained
        .into_iter()
        .map(|d| {
            let norm = 1.0 - B + B * d.length / average.max(1.0);
            let mut score: f64 = query
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    // `tf[i]` is [name, path, doc, body].
                    let tf = NAME_WEIGHT * d.tf[i][0] as f64
                        + PATH_WEIGHT * d.tf[i][1] as f64
                        + DOC_WEIGHT * d.tf[i][2] as f64
                        + BODY_WEIGHT * d.tf[i][3] as f64;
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
    scored.sort_by(compare_scored);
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
        assert_eq!(
            split_identifier("format_escaped_str"),
            ["format_escaped_str", "format", "escaped", "str"]
        );
        assert_eq!(
            split_identifier("formatEscapedStr"),
            ["formatescapedstr", "format", "escaped", "str"]
        );
        assert_eq!(
            split_identifier("b.fail_fast && failed"),
            ["b", "fail_fast", "fail", "fast", "failed"]
        );
        assert_eq!(split_identifier("spawn"), ["spawn"]);
        // The whole term is exact, not canonicalised: edge/double underscores
        // and camel humps make different whole terms (the parts still match).
        assert_eq!(
            split_identifier("_validate_user_"),
            ["_validate_user_", "validate", "user"]
        );
        assert_eq!(
            split_identifier("validate__user"),
            ["validate__user", "validate", "user"]
        );
        // The gate's view: sub-parts only, no whole-identifier term.
        assert_eq!(
            split_identifier_subparts("format_escaped_str"),
            ["format", "escaped", "str"]
        );
    }

    #[test]
    fn acronym_runs_split_before_the_capital_that_starts_a_word() {
        assert_eq!(
            split_identifier("XMLHttpRequest"),
            ["xmlhttprequest", "xml", "http", "request"]
        );
        assert_eq!(split_identifier("IOError"), ["ioerror", "io", "error"]);
        assert_eq!(
            split_identifier("EofWhileParsingValue"),
            ["eofwhileparsingvalue", "eof", "while", "parsing", "value"]
        );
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
        assert_eq!(stem("applies"), stem("apply"));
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
        assert_eq!(
            split_identifier("foo-bar.baz_qux"),
            ["foo", "bar", "baz_qux", "baz", "qux"]
        );
        assert_eq!(split_identifier("a--b..c"), ["a", "b", "c"]);
    }

    #[test]
    fn unicode_words_lowercase_like_ascii() {
        // R1: the same lower-casing scoring uses, so a non-ASCII word meets its
        // own case variants and splits at Unicode case changes like ASCII does.
        assert_eq!(split_identifier("café"), ["café"]);
        assert_eq!(split_identifier("CAFÉ"), ["café"]);
        assert_eq!(split_identifier("caféBar"), ["cafébar", "café", "bar"]);
        assert_eq!(stem("CAFÉ"), "café");
        assert_eq!(stem("café"), "café");
    }

    // --- F1: staged admission scan -----------------------------------------
    //
    // The scanner must agree with the R1 predicate over the candidates'
    // stats on every input: the same token stream, the same stems, the same
    // fields. The oracle below builds one `DefinitionStats` from the same
    // text and asks `file_matches_query`; the scan must give the same answer
    // at every read size, including one byte per read.

    /// A reader that returns at most `cap` bytes per `read`, however large its
    /// input is: chunk boundaries fall at arbitrary positions, so a scan that
    /// mishandles carry-over fails here whatever the chunk size is.
    struct CappedReader<'a> {
        inner: std::io::Cursor<&'a [u8]>,
        cap: usize,
    }

    impl<'a> Read for CappedReader<'a> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = buf.len().min(self.cap);
            self.inner.read(&mut buf[..n])
        }
    }

    /// The query stems `answer_capped` builds from words, as both the list
    /// the R1 predicate takes and the set the staged scan takes.
    fn query_stems(words: &[&str]) -> (Vec<String>, HashSet<String>) {
        let mut seen = HashSet::new();
        let query: Vec<String> = words
            .iter()
            .flat_map(|w| stems(w))
            .filter(|s| s.chars().count() >= 3 && seen.insert(s.clone()))
            .collect();
        let set: HashSet<String> = query.iter().cloned().collect();
        (query, set)
    }

    /// The R1 predicate over a `DefinitionStats` built from the same text:
    /// the oracle the staged scan must agree with. `body_text` is the joined
    /// body-window lines, as `answer_capped` builds them.
    fn reference_matches(
        body_text: &str,
        name: &str,
        path: &str,
        doc: Option<&str>,
        query: &[String],
    ) -> bool {
        let query_index: HashMap<&str, usize> =
            query.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
        let name_stems = stems(name);
        let path_stems = stems(path);
        let doc_stems = doc.map(stems).unwrap_or_default();
        let body_stems = stems(body_text);
        let stats = DefinitionStats::from_stems(
            Node::new(
                "test",
                NodeKind::Function,
                name,
                name,
                path,
                codegraph_types::Language::Rust,
                1,
                1,
                0,
                0,
                0,
            ),
            [&name_stems, &path_stems, &doc_stems, &body_stems],
            &query_index,
            1.0,
            false,
        );
        file_matches_query(&[stats])
    }

    /// Run the staged scan over `bytes`, with each `read` returning at most
    /// `cap` bytes.
    fn scan_bytes(
        bytes: &[u8],
        intervals: Vec<(usize, usize)>,
        query: &HashSet<String>,
        cap: usize,
    ) -> bool {
        let mut scanner = AdmissionScanner::new(query, intervals);
        let mut reader = CappedReader { inner: std::io::Cursor::new(bytes), cap };
        scanner.scan(&mut reader)
    }

    #[test]
    fn f1_streamed_scan_agrees_with_the_r1_predicate() {
        // (body text, query words, expected): the staged scan and the R1
        // predicate over built stats must give the same answer, at
        // every read size — including one byte per read, which puts a chunk
        // boundary inside every token and every multi-byte character.
        let long_token = "x".repeat(5000);
        let cases: Vec<(String, Vec<&str>, bool)> = vec![
            ("let viewer_sees_movie = true;".to_owned(), vec!["movies", "quantum"], true),
            ("let label = \"movie\";".to_owned(), vec!["movies", "quantum"], true),
            ("let label = \"awaken\";".to_owned(), vec!["wake", "quantum"], false),
            ("let label = \"awakes\";".to_owned(), vec!["wake", "quantum"], false),
            ("let label = \"wake\";".to_owned(), vec!["wake", "quantum"], true),
            ("foo-bar foo.bar".to_owned(), vec!["foo", "quantum"], true),
            ("café".to_owned(), vec!["café", "quantum"], true),
            ("CAFÉ".to_owned(), vec!["café", "quantum"], true),
            ("caféBar".to_owned(), vec!["café", "quantum"], true),
            ("viewerSeesMovie".to_owned(), vec!["movies", "quantum"], true),
            ("format_escaped_str".to_owned(), vec!["escaped", "quantum"], true),
            // Whole-identifier and acronym terms: the body compound meets
            // the query compound whole and part by part; parts apart still
            // admit on the parts alone.
            ("XMLHttpRequest".to_owned(), vec!["XMLHttpRequest", "quantum"], true),
            ("validate user".to_owned(), vec!["validate_user", "quantum"], true),
            ("IOError".to_owned(), vec!["error", "quantum"], true),
            ("_validate_user_ __validate__user__".to_owned(), vec!["validate_user", "quantum"], true),
            ("XML_HttpRequest".to_owned(), vec!["XMLHttpRequest", "quantum"], true),
            ("ÄÖÜbel".to_owned(), vec!["ÄÖÜbel", "quantum"], true),
            (format!("{}Bcd", "X".repeat(5000)), vec!["bcd", "quantum"], true),
            ("hello world".to_owned(), vec!["movies", "quantum"], false),
            ("".to_owned(), vec!["movies", "quantum"], false),
            ("a b".to_owned(), vec!["movies", "quantum"], false),
            ("mov\nie".to_owned(), vec!["movies", "quantum"], false),
            // A double strip must still meet its stem: `abcinges` stems to
            // `abc` (plural `es`, then verbal `ing`).
            ("abcinges".to_owned(), vec!["abc", "quantum"], true),
            // The overflow bound, pinned exactly: `quantuminges` is 12
            // characters — the longest query stem (`quantum`, 7) plus the
            // longest combined strip (5) — and still stems to `quantum`.
            ("quantuminges".to_owned(), vec!["quantum", "movies"], true),
            // One giant token that merely contains the stem is no match, and
            // a camelCase split after it still is: the overflow discard must
            // keep the case-split state.
            (format!("{long_token}movie"), vec!["movies", "quantum"], false),
            (format!("{long_token}Movie"), vec!["movies", "quantum"], true),
            (format!("{long_token} movie"), vec!["movies", "quantum"], true),
        ];
        for (text, words, expected) in cases {
            let (query, query_set) = query_stems(&words);
            let intervals = if text.is_empty() {
                Vec::new()
            } else {
                vec![(1, text.lines().count())]
            };
            assert_eq!(
                reference_matches(&text, "plain", "plain.rs", None, &query),
                expected,
                "oracle disagrees with the case: {text:?} for {words:?}"
            );
            for cap in [1usize, 7, 64, 65_536] {
                assert_eq!(
                    scan_bytes(text.as_bytes(), intervals.clone(), &query_set, cap),
                    expected,
                    "scan disagrees at cap {cap}: {text:?} for {words:?}"
                );
            }
        }
    }

    #[test]
    fn f1_streamed_scan_rejects_invalid_utf8_even_after_a_match() {
        // `answer()` drops a file its `read_to_string` cannot read, even when
        // a scored field matches — so an invalid byte anywhere in the file
        // vetoes admission, including after a match and on a line the scan
        // never tokenizes.
        let (_, query_set) = query_stems(&["movies", "quantum"]);
        let intervals = vec![(1, 1)];
        for cap in [1usize, 7, 64] {
            assert!(!scan_bytes(b"movie \xff garbage", intervals.clone(), &query_set, cap));
            assert!(!scan_bytes(b"\xff movie", intervals.clone(), &query_set, cap));
            assert!(!scan_bytes(b"movie \xc3", intervals.clone(), &query_set, cap));
            assert!(!scan_bytes(b"movie\n\xff\n", vec![(1, 1)], &query_set, cap));
            assert!(scan_bytes(b"movie", intervals.clone(), &query_set, cap));
        }
    }

    #[test]
    fn f1_streamed_scan_only_tokenizes_body_lines() {
        // The token sits on line 4 in every case; only the interval covering
        // line 4 may see it. The oracle is the R1 predicate over the joined
        // window lines.
        let text = "pub fn unrelated() -> u32 {\n    1\n}\n// movie night.\n";
        let (query, query_set) = query_stems(&["movies", "quantum"]);
        let window_1_3 = "pub fn unrelated() -> u32 {\n    1\n}";
        assert!(!reference_matches(window_1_3, "unrelated", "plain.rs", None, &query));
        assert!(!scan_bytes(text.as_bytes(), vec![(1, 3)], &query_set, 7));
        let window_4 = "// movie night.";
        assert!(reference_matches(window_4, "unrelated", "plain.rs", None, &query));
        assert!(scan_bytes(text.as_bytes(), vec![(4, 4)], &query_set, 7));
        assert!(!scan_bytes(text.as_bytes(), Vec::new(), &query_set, 7));
    }

    #[test]
    fn f1_file_admitted_streamed_checks_index_fields_and_validity() {
        let dir = tempfile::tempdir().unwrap();
        let (_, query_set) = query_stems(&["movies", "quantum"]);
        let mut counter = StemCounter::new();
        let node = |name: &str, doc: Option<&str>, start: u32, end: u32| {
            let mut node = Node::new(
                "test",
                NodeKind::Function,
                name,
                name,
                "plain.rs",
                codegraph_types::Language::Rust,
                start,
                end,
                0,
                0,
                0,
            );
            node.docstring = doc.map(|d| d.to_owned());
            node
        };
        // Path-only match: the body holds no stem, but the path does.
        let path_dir = dir.path().join("movie");
        std::fs::create_dir_all(&path_dir).unwrap();
        std::fs::write(path_dir.join("notes.rs"), "pub fn notes() -> u32 {\n    1\n}\n").unwrap();
        let notes = node("notes", None, 1, 3);
        assert!(file_admitted_streamed(dir.path(), "movie/notes.rs", &[&notes], &query_set, &mut counter));
        // The same path match is vetoed when the file is not valid UTF-8:
        // `answer()` drops it before any field is looked at.
        std::fs::write(path_dir.join("notes.rs"), b"pub fn notes() -> u32 {\n    1\n}\n\xff\n").unwrap();
        assert!(!file_admitted_streamed(dir.path(), "movie/notes.rs", &[&notes], &query_set, &mut counter));
        // ... and when the file cannot be read at all.
        assert!(!file_admitted_streamed(dir.path(), "movie/gone.rs", &[&notes], &query_set, &mut counter));
        // Name-only and doc-only matches, with a body that holds no stem.
        std::fs::write(
            dir.path().join("plain.rs"),
            "pub fn play() -> String {\n    let label = \"track\";\n    label.to_string()\n}\n",
        )
        .unwrap();
        let player = node("movie_player", None, 1, 4);
        assert!(file_admitted_streamed(dir.path(), "plain.rs", &[&player], &query_set, &mut counter));
        let play = node("play", Some("movie night, every Friday."), 1, 4);
        assert!(file_admitted_streamed(dir.path(), "plain.rs", &[&play], &query_set, &mut counter));
        // Nothing anywhere: not admitted.
        let plain = node("play", None, 1, 4);
        assert!(!file_admitted_streamed(dir.path(), "plain.rs", &[&plain], &query_set, &mut counter));
    }

    // --- GATE: staged missing-words scan -----------------------------------
    //
    // The scanner must report, for one file's body windows, exactly the stems
    // `stems()` finds in the joined window text — the same token stream the
    // old gate's `read_to_string` + `lines().join("\n")` + `stems()` sees —
    // at every read size, including one byte per read. The oracle below
    // tokenizes the joined text in one batch; the scan must agree with it,
    // and must report the whole file invalid when any byte is not valid
    // UTF-8, even after every stem was found (the old gate's `read_to_string`
    // fails on the whole file then, so no body stem counts).

    /// The batch oracle: the sought stems `stems()` finds in the joined
    /// body-window text.
    fn reference_body_found(body_text: &str, sought: &HashSet<String>) -> HashSet<String> {
        stems(body_text).into_iter().filter(|s| sought.contains(s)).collect()
    }

    /// Run the staged gate scan over `bytes`, with each `read` returning at
    /// most `cap` bytes. Returns whether the bytes are valid UTF-8 to the end
    /// and the stems found in the body windows.
    fn scan_gate_bytes(
        bytes: &[u8],
        intervals: Vec<(usize, usize)>,
        sought: &HashSet<String>,
        cap: usize,
    ) -> (bool, HashSet<String>) {
        let mut scanner = MissingWordsScanner::new(sought.clone(), intervals);
        let mut reader = CappedReader { inner: std::io::Cursor::new(bytes), cap };
        let valid = scanner.scan(&mut reader);
        (valid, scanner.found().clone())
    }

    #[test]
    fn gate_streamed_scan_agrees_with_the_batch_oracle() {
        // (body text, query words, expected found): the staged scan and the
        // batch `stems()` oracle over the same joined text must agree, at
        // every read size — including one byte per read, which puts a chunk
        // boundary inside every token and every multi-byte character.
        let long_token = "x".repeat(5000);
        let cases: Vec<(String, Vec<&str>, Vec<&str>)> = vec![
            ("let viewer_sees_movie = true;".to_owned(), vec!["movies", "quantum"], vec!["movy"]),
            ("let label = \"movie\";".to_owned(), vec!["movies", "quantum"], vec!["movy"]),
            ("let label = \"awaken\";".to_owned(), vec!["wake", "quantum"], vec![]),
            ("let label = \"awakes\";".to_owned(), vec!["wake", "quantum"], vec![]),
            ("let label = \"wake\";".to_owned(), vec!["wake", "quantum"], vec!["wak"]),
            ("foo-bar foo.bar".to_owned(), vec!["foo", "quantum"], vec!["foo"]),
            ("café".to_owned(), vec!["café", "quantum"], vec!["café"]),
            ("CAFÉ".to_owned(), vec!["café", "quantum"], vec!["café"]),
            ("caféBar".to_owned(), vec!["café", "quantum"], vec!["café"]),
            ("viewerSeesMovie".to_owned(), vec!["movies", "quantum"], vec!["movy"]),
            ("format_escaped_str".to_owned(), vec!["escaped", "quantum"], vec!["escap"]),
            (
                "XMLHttpRequest".to_owned(),
                vec!["XMLHttpRequest", "quantum"],
                vec!["xmlhttprequest", "xml", "http", "request"],
            ),
            (
                "validate user".to_owned(),
                vec!["validate_user", "quantum"],
                vec!["validat", "user"],
            ),
            ("IOError".to_owned(), vec!["error", "quantum"], vec!["error"]),
            (
                "_validate_user_ __validate__user__".to_owned(),
                vec!["validate_user", "quantum"],
                vec!["validat", "user"],
            ),
            (
                "XML_HttpRequest".to_owned(),
                vec!["XMLHttpRequest", "quantum"],
                vec!["xml", "http", "request"],
            ),
            (
                "ÄÖÜbel".to_owned(),
                vec!["ÄÖÜbel", "quantum"],
                vec!["äöübel", "übel"],
            ),
            (format!("{}Bcd", "X".repeat(5000)), vec!["bcd", "quantum"], vec!["bcd"]),
            ("hello world".to_owned(), vec!["movies", "quantum"], vec![]),
            ("".to_owned(), vec!["movies", "quantum"], vec![]),
            ("a b".to_owned(), vec!["movies", "quantum"], vec![]),
            ("mov\nie".to_owned(), vec!["movies", "quantum"], vec![]),
            ("abcinges".to_owned(), vec!["abc", "quantum"], vec!["abc"]),
            ("quantuminges".to_owned(), vec!["quantum", "movies"], vec!["quantum"]),
            (format!("{long_token}movie"), vec!["movies", "quantum"], vec![]),
            (format!("{long_token}Movie"), vec!["movies", "quantum"], vec!["movy"]),
            (format!("{long_token} movie"), vec!["movies", "quantum"], vec!["movy"]),
            // Only one of two sought stems is present: the scan reports the
            // partial set, not just a boolean.
            ("movie".to_owned(), vec!["movies", "quantum"], vec!["movy"]),
            ("quantum".to_owned(), vec!["movies", "quantum"], vec!["quantum"]),
            ("movie quantum".to_owned(), vec!["movies", "quantum"], vec!["movy", "quantum"]),
            // CRLF line endings: `lines()` strips the `\r`, and the scanner
            // treats it as a separator — the same tokens either way.
            ("movie\r\nquantum\r\n".to_owned(), vec!["movies", "quantum"], vec!["movy", "quantum"]),
            ("mov\r\nie".to_owned(), vec!["movies", "quantum"], vec![]),
            ("foo\rbar".to_owned(), vec!["foo", "quantum"], vec!["foo"]),
            // Three- and four-byte characters, split across reads at cap 1:
            // they decode cleanly and never corrupt the token stream.
            ("€ movie 😀 quantum".to_owned(), vec!["movies", "quantum"], vec!["movy", "quantum"]),
            ("movi€e".to_owned(), vec!["movies", "quantum"], vec![]),
        ];
        for (text, words, expected) in cases {
            let (_, query_set) = query_stems(&words);
            let intervals = if text.is_empty() {
                Vec::new()
            } else {
                vec![(1, text.lines().count())]
            };
            let expected_set: HashSet<String> =
                expected.iter().map(|s| (*s).to_owned()).collect();
            assert_eq!(
                reference_body_found(&text, &query_set),
                expected_set,
                "oracle disagrees with the case: {text:?} for {words:?}"
            );
            for cap in [1usize, 7, 64, 65_536] {
                let (valid, found) =
                    scan_gate_bytes(text.as_bytes(), intervals.clone(), &query_set, cap);
                assert!(valid, "scan rejects valid UTF-8 at cap {cap}: {text:?}");
                assert_eq!(
                    found, expected_set,
                    "scan disagrees at cap {cap}: {text:?} for {words:?}"
                );
            }
        }
    }

    #[test]
    fn gate_streamed_scan_rejects_invalid_utf8_even_after_a_match() {
        // The old gate's `read_to_string` fails on the whole file when any
        // byte is not valid UTF-8, so no body stem counts — including one
        // found before the bad byte, and one on a line the scan never
        // tokenizes. The caller merges the found stems only when the scan
        // reports the file valid, so the scan must report invalid here.
        let (_, query_set) = query_stems(&["movies", "quantum"]);
        let intervals = vec![(1, 1)];
        for cap in [1usize, 7, 64] {
            assert!(!scan_gate_bytes(b"movie \xff garbage", intervals.clone(), &query_set, cap).0);
            assert!(!scan_gate_bytes(b"\xff movie", intervals.clone(), &query_set, cap).0);
            assert!(!scan_gate_bytes(b"movie \xc3", intervals.clone(), &query_set, cap).0);
            assert!(!scan_gate_bytes(b"movie\n\xff\n", intervals.clone(), &query_set, cap).0);
            assert!(scan_gate_bytes(b"movie", intervals.clone(), &query_set, cap).0);
        }
    }

    #[test]
    fn gate_streamed_scan_only_tokenizes_body_lines() {
        // The token sits on line 4 in every case; only the interval covering
        // line 4 may see it. The oracle is the batch `stems()` over the
        // joined window lines.
        let text = "pub fn unrelated() -> u32 {\n    1\n}\n// movie night.\n";
        let (_, query_set) = query_stems(&["movies", "quantum"]);
        let window_1_3 = "pub fn unrelated() -> u32 {\n    1\n}";
        assert!(reference_body_found(window_1_3, &query_set).is_empty());
        let (valid, found) = scan_gate_bytes(text.as_bytes(), vec![(1, 3)], &query_set, 7);
        assert!(valid);
        assert!(found.is_empty());
        let window_4 = "// movie night.";
        let expected: HashSet<String> = HashSet::from(["movy".to_owned()]);
        assert_eq!(reference_body_found(window_4, &query_set), expected);
        let (valid, found) = scan_gate_bytes(text.as_bytes(), vec![(4, 4)], &query_set, 7);
        assert!(valid);
        assert_eq!(found, expected);
        let (valid, found) = scan_gate_bytes(text.as_bytes(), Vec::new(), &query_set, 7);
        assert!(valid);
        assert!(found.is_empty());
    }

    #[test]
    fn gate_scanner_stops_tokenizing_but_still_validates_after_all_stems_found() {
        // Once every sought stem is found the scan stops tokenizing — but it
        // must keep reading to the end, because the old gate's `read_to_string`
        // fails on a file whose tail is not valid UTF-8, and then no body stem
        // from that file counts. `can_stop` is the tokenizing stop, not a
        // read stop: a bad byte after completion still invalidates the file.
        let (_, query_set) = query_stems(&["movies", "quantum"]);
        let intervals = vec![(1, 1)];
        // All stems found, valid tail: the scan is valid and complete.
        let bytes: &[u8] = b"movie quantum";
        let mut scanner = MissingWordsScanner::new(query_set.clone(), intervals.clone());
        let mut reader = CappedReader { inner: std::io::Cursor::new(bytes), cap: 7 };
        assert!(scanner.scan(&mut reader));
        assert!(scanner.can_stop());
        assert_eq!(
            scanner.found(),
            &HashSet::from(["movy".to_owned(), "quantum".to_owned()])
        );
        // All stems found, invalid tail: the scan is invalid — so the caller
        // discards the found stems, exactly as the old gate discards the whole
        // body when `read_to_string` fails. The found set itself is
        // provisional and still holds what was tokenized before the bad byte;
        // only the validity verdict gates the merge.
        let bytes: &[u8] = b"movie quantum \xff garbage";
        let mut scanner = MissingWordsScanner::new(query_set.clone(), intervals.clone());
        let mut reader = CappedReader { inner: std::io::Cursor::new(bytes), cap: 7 };
        assert!(!scanner.scan(&mut reader));
        assert!(scanner.found().contains("movy"));
        // A valid tail that only repeats the stems: still valid and complete.
        let bytes: &[u8] = b"movie quantum movie quantum";
        let mut scanner = MissingWordsScanner::new(query_set, intervals);
        let mut reader = CappedReader { inner: std::io::Cursor::new(bytes), cap: 1 };
        assert!(scanner.scan(&mut reader));
        assert!(scanner.can_stop());
    }

    // --- F3: compact per-definition stats --------------------------------
    //
    // `DefinitionStats::from_stems` must keep exactly what scoring needs:
    // the length counts EVERY stem of every field, while `tf` counts only
    // the query stems. A length built from query stems alone, or a `tf`
    // that drops a field, moves the pinned integration scores (see the F3
    // tests in `tests/question_answer.rs`); these unit tests pin the
    // extractor itself.

    fn f3_stats_for(
        name: &str,
        path: &str,
        doc: Option<&str>,
        body: &str,
        query: &[String],
    ) -> DefinitionStats {
        let query_index: HashMap<&str, usize> =
            query.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
        let name_stems = stems(name);
        let path_stems = stems(path);
        let doc_stems = doc.map(stems).unwrap_or_default();
        let body_stems = stems(body);
        DefinitionStats::from_stems(
            Node::new(
                "test",
                NodeKind::Function,
                name,
                name,
                path,
                codegraph_types::Language::Rust,
                1,
                1,
                0,
                0,
                0,
            ),
            [&name_stems, &path_stems, &doc_stems, &body_stems],
            &query_index,
            1.0,
            false,
        )
    }

    #[test]
    fn f3_stats_keep_every_stem_in_the_length_but_only_query_stems_in_tf() {
        // `movie` in every field, `quantum` nowhere: the length counts the
        // doc and body filler too, while `tf` holds only the query stems.
        // Field totals: name 1, path 1, doc 7, body 18 (each
        // `viewer_sees_movie` counts whole plus its three parts) — the same
        // totals the old `counts` maps summed to.
        let (query, _) = query_stems(&["movies", "quantum"]);
        let stats = f3_stats_for(
            "movie",
            "movie",
            Some("movie plays a video track for the viewer."),
            "pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}",
            &query,
        );
        assert_eq!(stats.length, 3.0 * 1.0 + 2.0 * 1.0 + 2.0 * 7.0 + 1.0 * 18.0);
        // `tf`, aligned with query [movy, quantum]: movy in every field
        // (name 1, path 1, doc 1, body 3), quantum in none.
        assert_eq!(stats.tf, vec![[1, 1, 1, 3], [0, 0, 0, 0]]);
        assert!(file_matches_query(&[stats]));
    }

    #[test]
    fn f3_stats_keep_a_stemless_definition_and_share_one_path() {
        // No query stem anywhere except the path: the definition still joins
        // the population (its length counts every stem), and `tf` shows the
        // path-only match — the same path counts every definition in the
        // file shares.
        let (query, _) = query_stems(&["movies", "quantum"]);
        let stats = f3_stats_for(
            "unrelated",
            "movie",
            None,
            "pub fn unrelated() -> u32 {\n    1\n}",
            &query,
        );
        // Totals: name 1, path 1, doc 0, body 4.
        assert_eq!(stats.length, 3.0 * 1.0 + 2.0 * 1.0 + 2.0 * 0.0 + 1.0 * 4.0);
        assert_eq!(stats.tf, vec![[0, 1, 0, 0], [0, 0, 0, 0]]);
        assert!(file_matches_query(&[stats]));
        // Nothing anywhere, not even the path: no match, but the length is
        // still every stem — the definition still joins n and the average.
        let stats = f3_stats_for(
            "unrelated",
            "plain",
            None,
            "pub fn unrelated() -> u32 {\n    1\n}",
            &query,
        );
        assert_eq!(stats.length, 3.0 * 1.0 + 2.0 * 1.0 + 2.0 * 0.0 + 1.0 * 4.0);
        assert_eq!(stats.tf, vec![[0, 0, 0, 0], [0, 0, 0, 0]]);
        assert!(!file_matches_query(&[stats]));
    }
    // --- A: allocation-light exact counter -------------------------------
    //
    // `StemCounter` must reproduce `stems()` / `from_stems` exactly — same
    // totals, same tf at the same query positions, same length, zero
    // tolerance — on every shape of input the old allocating path saw. The
    // reference below is the old path itself, kept as a test oracle.

    /// Count one field's text with the counter; returns (total, per-query tf).
    fn counted_field(
        counter: &mut StemCounter,
        text: &str,
        query: &[String],
    ) -> (usize, Vec<usize>) {
        let query_index: HashMap<&str, usize> =
            query.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
        let mut totals = [0usize; 4];
        let mut tf = vec![[0usize; 4]; query.len()];
        counter.count_text(text, 2, &query_index, &mut totals, &mut tf);
        (totals[2], tf.iter().map(|counts| counts[2]).collect())
    }

    /// Every stem the counter hands its sink, in order — the full stem
    /// sequence, so stem identity itself is pinned, not only the total and
    /// the tf of whatever stems happen to be in a test query.
    fn scanned_stems(counter: &mut StemCounter, text: &str) -> Vec<String> {
        let mut scanned = Vec::new();
        counter.scan_text(text, &mut |s| {
            scanned.push(s.to_owned());
            true
        });
        scanned
    }

    /// The same counts from the allocating reference.
    fn reference_field(text: &str, query: &[String]) -> (usize, Vec<usize>) {
        let reference = stems(text);
        let tf = query
            .iter()
            .map(|q| reference.iter().filter(|s| *s == q).count())
            .collect();
        (reference.len(), tf)
    }

    #[test]
    fn a_counter_matches_stems_reference_exactly() {
        // Query positions matter: tf is aligned with this order, and the
        // counter must not reorder, deduplicate or drop a position.
        let query: Vec<String> =
            ["quantum", "movy", "cooky", "abc", "escap", "the", "café"]
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
        let long_token = "x".repeat(100_000);
        let cases: Vec<String> = vec![
            "".to_owned(),
            " ".to_owned(),
            "\n\n\t\r\n".to_owned(),
            "---___...///\\\\".to_owned(),
            "a b c 1 2".to_owned(),
            "format_escaped_str formatEscapedStr".to_owned(),
            "snake_case__double__underscore _leading trailing_".to_owned(),
            "camelCase PascalCase ABCDef ABc aBc".to_owned(),
            "XMLHttpRequest IOError validate_user _validate_user_ EofWhileParsingValue".to_owned(),
            "abc1Def a1B2c3 x9Y version2Point0 utf8Encoder".to_owned(),
            "foo-bar foo.bar foo/bar foo::bar (movie) [quantum]".to_owned(),
            "movie movie movies Movie MOVIES movy".to_owned(),
            "cookie cookies cooky zombie zombies".to_owned(),
            "abcinges quantuminges escapes escaping escaped escape".to_owned(),
            "classes class indexes sender send characters character".to_owned(),
            "senders walkers readers glass glasses boss bosses".to_owned(),
            "running walked bigger escapesEscaping senderQuantum".to_owned(),
            "okies okie dies die ties tie notifies notify tries try".to_owned(),
            "the The THE theatre them".to_owned(),
            "café CAFÉ caféBar naïve façade".to_owned(),
            "cafe\u{301} cafe\u{301}Bar e\u{301}lan".to_owned(),
            "ΟΣ οσ ΟΣΑ ΣΣ σς İ i\u{307} İstanbul ß ﬁle".to_owned(),
            "ΣΣΣ ΟΔΟΣ İSTANBUL ﬁles straße CAFÉΣ".to_owned(),
            "€ movie 😀 quantum movi€e".to_owned(),
            "abcingesing abceses es s ing ed er e ies ie".to_owned(),
            format!("{long_token} movie {long_token}Movie"),
            format!("movie{}quantum", " ".repeat(10_000)),
        ];
        // One counter reused across every case, as production reuses it
        // across definitions: state must never leak between texts.
        let mut counter = StemCounter::new();
        for (case, text) in cases.iter().enumerate() {
            // The exact stem sequence first: a stem with the wrong identity
            // but the right total (a final sigma, an -er strip, an İ
            // expansion) must fail here even when no query stem covers it.
            assert_eq!(
                scanned_stems(&mut counter, text),
                stems(text),
                "stem sequence disagrees with stems() in case {case}"
            );
            assert_eq!(
                counted_field(&mut counter, text, &query),
                reference_field(text, &query),
                "counter disagrees with stems() in case {case}"
            );
        }
        // An empty query still counts every stem in the total.
        assert_eq!(counted_field(&mut counter, "movie quantum", &[]), (2, Vec::new()));
        assert_eq!(counted_field(&mut counter, "", &query), (0, vec![0; query.len()]));
    }

    #[test]
    fn a_counter_scratch_does_not_retain_a_huge_token() {
        let (query, _) = query_stems(&["movies", "quantum"]);
        let mut counter = StemCounter::new();
        let huge = format!("{} movie", "x".repeat(200_000));
        assert_eq!(counted_field(&mut counter, &huge, &query), reference_field(&huge, &query));
        // After the huge piece the scratch is back under the retained cap,
        // and a following small text still counts exactly.
        assert!(counter.lowered.capacity() <= STEM_SCRATCH_CAP);
        assert!(counter.stemmed.capacity() <= STEM_SCRATCH_CAP);
        assert_eq!(
            counted_field(&mut counter, "movie quantum", &query),
            reference_field("movie quantum", &query)
        );
    }

    #[test]
    fn a_counted_stats_match_from_stems_including_body_boundaries() {
        // Whole-definition differential: counter + path template + line-wise
        // body against `from_stems` over `stems()` of the joined body text.
        let (query, _) = query_stems(&["movies", "quantum", "cookies"]);
        let query_index: HashMap<&str, usize> =
            query.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
        let node = |name: &str, path: &str| {
            Node::new(
                "test",
                NodeKind::Function,
                name,
                name,
                path,
                codegraph_types::Language::Rust,
                1,
                1,
                0,
                0,
                0,
            )
        };
        // (name, path, doc, body lines)
        let cases: Vec<(&str, &str, Option<&str>, Vec<&str>)> = vec![
            ("movie_player", "src/movie/quantum.rs", Some("Plays movies."), vec!["let movie = quantum();", "cookie()"]),
            ("plain", "plain.rs", None, vec![]),
            ("plain", "plain.rs", Some(""), vec![""]),
            ("plain", "plain.rs", None, vec!["mov", "ie"]),
            ("plain", "plain.rs", None, vec!["movie", "", "quantum", ""]),
            ("camelCase", "a/b.rs", Some("café CAFÉ"), vec!["foo-", "bar_baz", "viewerSeesMovie"]),
            ("plain", "movie.rs", None, vec!["movie\r", "quantum"]),
            ("okies", "okies.rs", Some("okies okie"), vec!["abcinges quantuminges"]),
        ];
        let mut counter = StemCounter::new();
        for (name, path, doc, body_lines) in cases {
            // Production shape: path counted once into a template, cloned.
            let mut path_totals = [0usize; 4];
            let mut path_tf = vec![[0usize; 4]; query.len()];
            counter.count_text(path, 1, &query_index, &mut path_totals, &mut path_tf);
            let mut totals = [0, path_totals[1], 0, 0];
            let mut tf = path_tf.clone();
            counter.count_text(name, 0, &query_index, &mut totals, &mut tf);
            if let Some(doc) = doc {
                counter.count_text(doc, 2, &query_index, &mut totals, &mut tf);
            }
            counter.count_lines(&body_lines, 3, &query_index, &mut totals, &mut tf);
            let counted =
                DefinitionStats::from_counts(node(name, path), tf, totals, 1.0, false);

            let name_stems = stems(name);
            let path_stems = stems(path);
            let doc_stems = doc.map(stems).unwrap_or_default();
            let body_stems = stems(&body_lines.join("\n"));
            // Totals are pinned directly, not only through the weighted
            // length: a compensating error across fields must fail here.
            assert_eq!(
                totals,
                [name_stems.len(), path_stems.len(), doc_stems.len(), body_stems.len()],
                "totals disagree for {name:?} {path:?} {body_lines:?}"
            );
            let reference = DefinitionStats::from_stems(
                node(name, path),
                [&name_stems, &path_stems, &doc_stems, &body_stems],
                &query_index,
                1.0,
                false,
            );
            assert_eq!(counted.tf, reference.tf, "tf disagrees for {name:?}");
            assert_eq!(counted.length, reference.length, "length disagrees for {name:?}");
        }
    }

    #[test]
    fn a_path_template_serves_every_definition_in_the_file() {
        // The path is counted once; every definition clones the same counts,
        // and refilling the template for the next file leaves no residue.
        let (query, _) = query_stems(&["movies", "quantum"]);
        let query_index: HashMap<&str, usize> =
            query.iter().enumerate().map(|(i, t)| (t.as_str(), i)).collect();
        let mut counter = StemCounter::new();
        let mut path_tf = vec![[0usize; 4]; query.len()];
        for path in ["src/movie/quantum.rs", "plain.rs", "movie/movie.rs"] {
            let mut path_totals = [0usize; 4];
            for counts in &mut path_tf {
                *counts = [0; 4];
            }
            counter.count_text(path, 1, &query_index, &mut path_totals, &mut path_tf);
            let (total, tf) = reference_field(path, &query);
            assert_eq!(path_totals[1], total, "path total disagrees for {path:?}");
            for _ in 0..3 {
                let cloned = path_tf.clone();
                assert_eq!(
                    cloned.iter().map(|counts| counts[1]).collect::<Vec<_>>(),
                    tf,
                    "path tf disagrees for {path:?}"
                );
            }
        }
    }

    #[test]
    fn a_any_match_matches_stems_any_and_reuses_cleanly() {
        let (query, query_set) = query_stems(&["movies", "quantum"]);
        let mut counter = StemCounter::new();
        for text in [
            "",
            "plain words only",
            "movie",
            "a movie here",
            "viewerSeesMovie",
            "mov ie",
            "quantum!",
            "café",
            "movies movies movies",
        ] {
            let expected = stems(text).iter().any(|s| query_set.contains(s));
            assert_eq!(counter.any_match(text, &query_set), expected, "any_match: {text:?}");
            // A stopped scan must leave the counter clean for the next text.
            assert_eq!(counter.any_match("plain", &query_set), false);
        }
        // Stopping on a camel-split flush: the matching piece ends at the
        // upper-case letter that starts the next piece, so the scan stops
        // with that letter not yet pushed. The same counter must then count
        // exactly — admission hands it straight to counting in production.
        for text in ["movieQuantumLeap", "plainQuantumLeap", "movieQuantum"] {
            assert!(counter.any_match(text, &query_set), "any_match camel flush: {text:?}");
            assert_eq!(
                counted_field(&mut counter, "quantum movie quantum", &query),
                reference_field("quantum movie quantum", &query),
                "counting after camel-flush stop: {text:?}"
            );
            assert_eq!(
                counted_field(&mut counter, "quantum movie quantum", &query),
                (3, vec![1, 2]),
                "counting after camel-flush stop: {text:?}"
            );
            assert_eq!(scanned_stems(&mut counter, text), stems(text), "rescan: {text:?}");
        }
    }

    #[test]
    fn a_repeated_query_words_keep_first_position_and_multiplicity_counts() {
        // Production deduplicates query stems keeping the first position;
        // repeated occurrences in the text still count with multiplicity.
        let (query, _) = query_stems(&["movies", "movie", "quantum", "movies"]);
        assert_eq!(query, ["movy", "quantum"]);
        let mut counter = StemCounter::new();
        assert_eq!(
            counted_field(&mut counter, "movie movies movie quantum quantum", &query),
            (5, vec![3, 2])
        );
    }
    // --- B: drop zero-tf non-bonus definitions ---------------------------
    //
    // The population aggregates must stay bit-identical to retaining every
    // definition, while only definitions that can score are retained.

    fn b_stats(id: &str, tf: Vec<[usize; 4]>, totals: [usize; 4], bonus: bool) -> DefinitionStats {
        DefinitionStats::from_counts(
            Node::new(
                id,
                NodeKind::Function,
                id,
                id,
                "plain.rs",
                codegraph_types::Language::Rust,
                1,
                1,
                0,
                0,
                0,
            ),
            tf,
            totals,
            1.0,
            bonus,
        )
    }

    /// Run a population through `CorpusStats` as `answer_capped` does.
    fn b_observe_all(all: Vec<DefinitionStats>) -> (CorpusStats, Vec<DefinitionStats>) {
        let mut corpus = CorpusStats::new();
        let mut retained = Vec::new();
        for stats in all {
            if corpus.observe(&stats) {
                retained.push(stats);
            }
        }
        (corpus, retained)
    }

    #[test]
    fn b_population_aggregates_match_retaining_everything() {
        // Mixed population, in visit order: scored, zero-tf non-bonus (the
        // dropped shape), zero-tf bonus, scored in another field, dropped.
        let all = vec![
            b_stats("a", vec![[1, 0, 0, 2], [0, 0, 0, 0]], [1, 1, 3, 10], false),
            b_stats("b", vec![[0, 0, 0, 0], [0, 0, 0, 0]], [2, 1, 0, 40], false),
            b_stats("c", vec![[0, 0, 0, 0], [0, 0, 0, 0]], [1, 1, 5, 7], true),
            b_stats("d", vec![[0, 0, 0, 0], [0, 1, 0, 0]], [1, 2, 0, 3], false),
            b_stats("e", vec![[0, 0, 0, 0], [0, 0, 0, 0]], [3, 1, 9, 100], false),
        ];
        // Baseline aggregates over the whole population, summed in visit
        // order exactly as the retained-all code summed them.
        let baseline_n = all.len();
        let baseline_sum: f64 = all.iter().map(|d| d.length).sum();
        let baseline_average = baseline_sum / baseline_n as f64;
        let baseline_df: Vec<usize> = (0..2)
            .map(|i| all.iter().filter(|d| d.tf[i].iter().any(|c| *c > 0)).count())
            .collect();

        let (corpus, retained) = b_observe_all(all);
        assert_eq!(corpus.n, baseline_n);
        // Bit-identical, not epsilon-close: same additions, same order.
        assert_eq!(corpus.length_sum.to_bits(), baseline_sum.to_bits());
        assert_eq!(corpus.average().to_bits(), baseline_average.to_bits());
        // df over the retained equals df over the population.
        let retained_df: Vec<usize> = (0..2)
            .map(|i| retained.iter().filter(|d| d.tf[i].iter().any(|c| *c > 0)).count())
            .collect();
        assert_eq!(retained_df, baseline_df);
        // Only the dropped shape is gone; relative order is untouched.
        let ids: Vec<&str> = retained.iter().map(|d| d.node.id.as_str()).collect();
        assert_eq!(ids, ["a", "c", "d"]);
    }

    #[test]
    fn b_zero_tf_bonus_is_retained_and_all_zero_population_is_safe() {
        // Every bonus definition is retained, however empty its fields: the
        // bonus alone scores it above the post-scoring filter.
        let (corpus, retained) = b_observe_all(vec![
            b_stats("named", vec![[0, 0, 0, 0]], [1, 1, 0, 2], true),
            b_stats("plain", vec![[0, 0, 0, 0]], [1, 1, 0, 2], false),
        ]);
        assert_eq!(corpus.n, 2);
        assert_eq!(retained.len(), 1);
        assert_eq!(retained[0].node.id, "named");
        assert!(retained[0].bonus && !retained[0].has_nonzero_tf());

        // All zero-tf, no bonus: nothing retained, but the population still
        // exists — `answer_capped` scores an empty candidate list against a
        // finite average and answers empty, as the baseline's zero scores
        // were all filtered out.
        let (corpus, retained) = b_observe_all(vec![
            b_stats("x", vec![[0, 0, 0, 0]], [1, 1, 0, 4], false),
            b_stats("y", vec![[0, 0, 0, 0]], [2, 1, 3, 9], false),
        ]);
        assert_eq!(corpus.n, 2);
        assert!(retained.is_empty());
        assert!(corpus.average().is_finite() && corpus.average() > 0.0);

        // Empty population: `n == 0` is the early-return signal, as the
        // baseline's empty stats vec was.
        let (corpus, retained) = b_observe_all(Vec::new());
        assert_eq!(corpus.n, 0);
        assert!(retained.is_empty());
    }

    #[test]
    fn b_dropping_zero_scores_preserves_order_and_ties() {
        // Scores as scoring assigns them: zero-tf non-bonus exactly 0 (the
        // filtered shape), zero-tf bonus 1, the rest positive — with an
        // equal-score pair whose tie the id order must break the same way
        // whether or not the zero-score definitions were dropped first.
        let population: Vec<(&str, f64, bool)> = vec![
            ("zeta", 2.5, false),
            ("gone1", 0.0, false),
            ("alpha", 2.5, false),
            ("named", 1.0, true),
            ("gone2", 0.0, false),
            ("mid", 3.0, false),
        ];
        let scored = |keep_zero: bool| -> Vec<(String, u64)> {
            let mut rows: Vec<(Node, f64)> = population
                .iter()
                .filter(|(_, score, bonus)| keep_zero || *score > 0.0 || *bonus)
                .map(|(id, score, _)| (b_stats(id, vec![[0, 0, 0, 0]], [1, 1, 0, 1], false).node, *score))
                .collect();
            rows.retain(|(_, score)| *score > 0.0);
            rows.sort_by(compare_scored);
            rows.into_iter().map(|(node, score)| (node.id, score.to_bits())).collect()
        };
        // Baseline keeps everything through scoring; B drops the zero shape
        // before it. The answers — order, ties, fewer than any top-k — are
        // the same list.
        assert_eq!(scored(true), scored(false));
        let ids: Vec<String> = scored(false).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["mid", "alpha", "zeta", "named"]);
    }
}
