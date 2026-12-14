//! DIAGNOSTIC ONLY — index counters + ablation for PR #201 (never-merge
//! branch `diag/index-counters-ablation-c`, forked exactly at `db730b24`).
//!
//! Observation-only counters for the Rust macro-argument fallback path
//! (`macro_reads_code` -> prefilter -> bounded memo -> parser reuse in
//! `rustlang.rs`), plus four semantics-preserving ablation modes. This module
//! is not part of the product: the `index-diagnostics` feature is default-off,
//! owned by this crate alone, and no other crate may enable it. With the
//! feature off every hook is a no-op and the mode queries are pinned constants
//! (prefilter `true`, memo `true`, fresh parser `false`), so the production
//! path is one code flow with the hooks const-eliminated — there is no second
//! copy of the algorithm. With the feature on, counters are thread-local
//! `u64`s bumped through a lazy closure: the closure is never called with the
//! feature off, and with it on it only increments, never holding a borrow
//! across a parse, a scan, or the memo.
//!
//! The API is designed for the sequential diagnostics harness
//! (`examples/macro_diag.rs`) and its contract tests only. It must never be
//! enabled on the CLI/index path: counters are per-thread and are not
//! aggregated across index workers, and an ablation mode set on one thread
//! would not be consistent across a worker pool. Reports carry counts,
//! aggregate bytes, histograms and one global refs digest only — never source
//! text, symbol names, file names or paths. Captured post-memo texts live in
//! harness memory only and are dropped on exit.

/// One ablation mode. Each mode changes exactly the mechanism it names and
/// must keep references, output and the refs digest identical to
/// [`Mode::Current`]; a mode that cannot is not a performance variant at
/// all. Verdict counters are the one precise exception, for
/// [`Mode::WithoutPrefilter`] only: scan-empty candidates the prefilter
/// would have rejected reach the parse and may be accepted, so
/// `parse_accepted`/`scans_run` may rise while the scan emits nothing and
/// refs/output/digest stay identical. `parse_no_verdict` and
/// `grammar_unavailable` must still match `Current` exactly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Production behaviour: prefilter, bounded memo, parser reuse.
    #[default]
    Current,
    /// Skip the memo lookup and insert entirely (the memo is not touched).
    WithoutMemo,
    /// Skip the necessary-condition prefilter; every `(..)`/`[..]` candidate
    /// reaches the memo/parse. The memo population changes with it, so this
    /// mode's delta is prefilter + memo-population combined, not prefilter
    /// alone. Candidates admitted only by this mode are scan-empty by the
    /// prefilter's necessary condition: the parse may accept them, but the
    /// scan emits nothing, so refs/output/digest are identical to
    /// [`Mode::Current`] even though verdict counters may differ.
    WithoutPrefilter,
    /// A fresh `tree_sitter::Parser` (language set) per wrapped parse,
    /// native grammar only; slices, budget and reset semantics unchanged.
    FreshParserPerCall,
}

impl Mode {
    /// The pinned protocol name of this mode.
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Current => "current",
            Mode::WithoutMemo => "without-memo",
            Mode::WithoutPrefilter => "without-prefilter",
            Mode::FreshParserPerCall => "fresh-parser-per-call",
        }
    }

    /// Parse a pinned protocol mode name.
    pub fn parse(name: &str) -> Option<Mode> {
        match name {
            "current" => Some(Mode::Current),
            "without-memo" => Some(Mode::WithoutMemo),
            "without-prefilter" => Some(Mode::WithoutPrefilter),
            "fresh-parser-per-call" => Some(Mode::FreshParserPerCall),
            _ => None,
        }
    }
}

/// Aggregate counters for one thread's macro-argument fallback decisions.
///
/// A *candidate* is one call of `macro_args_parse_as_expressions`: an
/// invocation that reached the parse fallback after the early
/// `macro_reads_code` branches. A nested macro found while scanning is
/// counted when its own decision is made, so counting across nesting levels
/// is deliberate — each decision spends the cost being attributed. The memo
/// *clears* whole at its bound (4,096 entries / 4 MiB of keys); it does not
/// evict, and the counters name the behaviour that exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Every `macro_reads_code` decision.
    pub invocations_total: u64,
    /// Standard expression macros (always scanned).
    pub class_standard: u64,
    /// Declared in the file to take code, written own (always scanned).
    pub class_declared_code: u64,
    /// Declared in the file not to take code (never scanned).
    pub class_declared_other: u64,
    /// Standard macros that never evaluate their arguments.
    pub class_non_evaluating: u64,
    /// Refused for not being this crate's own: a path through another crate,
    /// including a declared-code macro written through another crate.
    pub class_not_own: u64,
    /// Reached the parse fallback; always equals `candidates_total`.
    pub class_fallback: u64,
    /// Fallback candidates (calls of `macro_args_parse_as_expressions`).
    pub candidates_total: u64,
    /// Candidates refused on delimiter alone (not `(..)`/`[..]`).
    pub delim_rejected: u64,
    /// Candidates the necessary-condition prefilter proved cannot yield a
    /// reference, so neither parse nor scan ran.
    pub prefilter_rejected: u64,
    /// Candidates that passed delimiter + prefilter and reached memo/parse.
    pub prefilter_passed: u64,
    /// Sum of token-tree text lengths of passed candidates.
    pub prefilter_passed_bytes: u64,
    /// Passed-candidate text lengths: `<64, 64-255, 256-1023, 1024-4095,
    /// >=4096` bytes.
    pub prefilter_passed_bytes_hist: [u64; 5],
    pub memo_lookups: u64,
    pub memo_hits: u64,
    pub memo_misses: u64,
    pub memo_lookup_bytes: u64,
    pub memo_hit_bytes: u64,
    pub memo_miss_bytes: u64,
    pub memo_insertions: u64,
    /// Verdicts reached but not stored because the text alone exceeds the
    /// memo's 4 MiB key bound.
    pub memo_insert_skipped_oversize: u64,
    /// Whole-memo clear events at the bound (not entries dropped).
    pub memo_clears: u64,
    pub memo_entries_dropped: u64,
    pub memo_key_bytes_dropped: u64,
    /// Misses that never reached a parse because no Rust grammar was
    /// available — a real branch of the implementation, recorded explicitly
    /// rather than forced into the parse counts.
    pub grammar_unavailable: u64,
    pub parse_calls: u64,
    pub parse_accepted: u64,
    pub parse_rejected: u64,
    /// Parses that reached no verdict (budget exhausted or parser setup
    /// failed). Never memoized, as before the diagnostics.
    pub parse_no_verdict: u64,
    /// Sum of token-tree text lengths parsed. Wrapped bytes fed to the
    /// parser are `parse_text_bytes + 21 * parse_calls` (18-byte prefix,
    /// 3-byte suffix).
    pub parse_text_bytes: u64,
    /// Parses that took the wasm-grammar path; above zero, the
    /// fresh-parser ablation does not apply and must not be interpreted.
    pub parse_wasm_path: u64,
    /// Top-level macro scans run (`rust_macro_arg_refs`).
    pub scans_run: u64,
    /// References those scans emitted, nested macros included.
    pub refs_emitted: u64,
}

impl Counters {
    /// `self - earlier`, field by field: one file's contribution when the
    /// harness snapshots before and after extracting it.
    pub fn delta(&self, earlier: &Counters) -> Counters {
        let mut hist = [0u64; 5];
        for (slot, (now, before)) in hist
            .iter_mut()
            .zip(self.prefilter_passed_bytes_hist.iter().zip(earlier.prefilter_passed_bytes_hist.iter()))
        {
            *slot = now.saturating_sub(*before);
        }
        Counters {
            invocations_total: self.invocations_total.saturating_sub(earlier.invocations_total),
            class_standard: self.class_standard.saturating_sub(earlier.class_standard),
            class_declared_code: self.class_declared_code.saturating_sub(earlier.class_declared_code),
            class_declared_other: self.class_declared_other.saturating_sub(earlier.class_declared_other),
            class_non_evaluating: self.class_non_evaluating.saturating_sub(earlier.class_non_evaluating),
            class_not_own: self.class_not_own.saturating_sub(earlier.class_not_own),
            class_fallback: self.class_fallback.saturating_sub(earlier.class_fallback),
            candidates_total: self.candidates_total.saturating_sub(earlier.candidates_total),
            delim_rejected: self.delim_rejected.saturating_sub(earlier.delim_rejected),
            prefilter_rejected: self.prefilter_rejected.saturating_sub(earlier.prefilter_rejected),
            prefilter_passed: self.prefilter_passed.saturating_sub(earlier.prefilter_passed),
            prefilter_passed_bytes: self.prefilter_passed_bytes.saturating_sub(earlier.prefilter_passed_bytes),
            prefilter_passed_bytes_hist: hist,
            memo_lookups: self.memo_lookups.saturating_sub(earlier.memo_lookups),
            memo_hits: self.memo_hits.saturating_sub(earlier.memo_hits),
            memo_misses: self.memo_misses.saturating_sub(earlier.memo_misses),
            memo_lookup_bytes: self.memo_lookup_bytes.saturating_sub(earlier.memo_lookup_bytes),
            memo_hit_bytes: self.memo_hit_bytes.saturating_sub(earlier.memo_hit_bytes),
            memo_miss_bytes: self.memo_miss_bytes.saturating_sub(earlier.memo_miss_bytes),
            memo_insertions: self.memo_insertions.saturating_sub(earlier.memo_insertions),
            memo_insert_skipped_oversize: self.memo_insert_skipped_oversize.saturating_sub(earlier.memo_insert_skipped_oversize),
            memo_clears: self.memo_clears.saturating_sub(earlier.memo_clears),
            memo_entries_dropped: self.memo_entries_dropped.saturating_sub(earlier.memo_entries_dropped),
            memo_key_bytes_dropped: self.memo_key_bytes_dropped.saturating_sub(earlier.memo_key_bytes_dropped),
            grammar_unavailable: self.grammar_unavailable.saturating_sub(earlier.grammar_unavailable),
            parse_calls: self.parse_calls.saturating_sub(earlier.parse_calls),
            parse_accepted: self.parse_accepted.saturating_sub(earlier.parse_accepted),
            parse_rejected: self.parse_rejected.saturating_sub(earlier.parse_rejected),
            parse_no_verdict: self.parse_no_verdict.saturating_sub(earlier.parse_no_verdict),
            parse_text_bytes: self.parse_text_bytes.saturating_sub(earlier.parse_text_bytes),
            parse_wasm_path: self.parse_wasm_path.saturating_sub(earlier.parse_wasm_path),
            scans_run: self.scans_run.saturating_sub(earlier.scans_run),
            refs_emitted: self.refs_emitted.saturating_sub(earlier.refs_emitted),
        }
    }
    /// The accounting invariants for `mode`. The algorithm is never bent to
    /// satisfy these: the real branches (`delim_rejected`,
    /// `grammar_unavailable`, `parse_no_verdict`, oversize inserts) are
    /// counted explicitly, and each mode changes the shape only where its
    /// mechanism says so. An equation the real path cannot support is a
    /// STOP-before-benchmark finding, not a reason to edit the algorithm.
    pub fn check_invariants(&self, mode: Mode) -> Result<(), String> {
        fn eq(name: &str, lhs: u64, rhs: u64) -> Result<(), String> {
            if lhs == rhs {
                Ok(())
            } else {
                Err(format!("invariant {name}: {lhs} != {rhs}"))
            }
        }
        eq(
            "invocations = classes",
            self.invocations_total,
            self.class_standard
                + self.class_declared_code
                + self.class_declared_other
                + self.class_non_evaluating
                + self.class_not_own
                + self.class_fallback,
        )?;
        eq("class_fallback = candidates", self.class_fallback, self.candidates_total)?;
        eq(
            "candidates = delim + prefilter_rejected + passed",
            self.candidates_total,
            self.delim_rejected + self.prefilter_rejected + self.prefilter_passed,
        )?;
        eq(
            "parse_calls = accepted + rejected + no_verdict",
            self.parse_calls,
            self.parse_accepted + self.parse_rejected + self.parse_no_verdict,
        )?;
        eq(
            "passed_bytes_hist sums to passed",
            self.prefilter_passed_bytes_hist.iter().sum(),
            self.prefilter_passed,
        )?;
        if mode == Mode::WithoutPrefilter {
            eq("without-prefilter rejects none", self.prefilter_rejected, 0)?;
        }
        if mode == Mode::WithoutMemo {
            // No synthetic lookups or misses: the memo is untouched.
            eq("without-memo lookups", self.memo_lookups, 0)?;
            eq("without-memo hits", self.memo_hits, 0)?;
            eq("without-memo misses", self.memo_misses, 0)?;
            eq("without-memo insertions", self.memo_insertions, 0)?;
            eq("without-memo oversize", self.memo_insert_skipped_oversize, 0)?;
            eq(
                "passed = grammar_unavailable + parse_calls",
                self.prefilter_passed,
                self.grammar_unavailable + self.parse_calls,
            )?;
        } else {
            eq("passed = memo_lookups", self.prefilter_passed, self.memo_lookups)?;
            eq("lookups = hits + misses", self.memo_lookups, self.memo_hits + self.memo_misses)?;
            eq(
                "misses = grammar_unavailable + parse_calls",
                self.memo_misses,
                self.grammar_unavailable + self.parse_calls,
            )?;
            eq(
                "insertions + oversize = accepted + rejected",
                self.memo_insertions + self.memo_insert_skipped_oversize,
                self.parse_accepted + self.parse_rejected,
            )?;
            eq(
                "lookup_bytes = hit_bytes + miss_bytes",
                self.memo_lookup_bytes,
                self.memo_hit_bytes + self.memo_miss_bytes,
            )?;
            eq("passed_bytes = lookup_bytes", self.prefilter_passed_bytes, self.memo_lookup_bytes)?;
        }
        Ok(())
    }
}

/// Bucket of a passed candidate's text length in
/// [`Counters::prefilter_passed_bytes_hist`].
#[inline(always)]
pub(crate) const fn passed_bytes_bucket(len: usize) -> usize {
    match len {
        0..=63 => 0,
        64..=255 => 1,
        256..=1023 => 2,
        1024..=4095 => 3,
        _ => 4,
    }
}

/// Cap on captured post-memo texts for the grouped parse measurement.
/// Exceeding it cancels that measurement (reported as overflow), never
/// truncates it silently.
pub const CAPTURE_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Post-memo texts captured during a [`Mode::Current`] traversal, with the
/// verdict each reached, for the grouped parse measurement. In-memory only.
#[derive(Debug, Default)]
pub struct Capture {
    pub texts: Vec<(String, bool)>,
    pub bytes: usize,
    pub overflow: bool,
}

#[cfg(feature = "index-diagnostics")]
mod state {
    use super::{Capture, Counters, Mode};
    use std::cell::{Cell, RefCell};

    thread_local! {
        pub static COUNTERS: RefCell<Counters> = const { RefCell::new(Counters {
            invocations_total: 0,
            class_standard: 0,
            class_declared_code: 0,
            class_declared_other: 0,
            class_non_evaluating: 0,
            class_not_own: 0,
            class_fallback: 0,
            candidates_total: 0,
            delim_rejected: 0,
            prefilter_rejected: 0,
            prefilter_passed: 0,
            prefilter_passed_bytes: 0,
            prefilter_passed_bytes_hist: [0; 5],
            memo_lookups: 0,
            memo_hits: 0,
            memo_misses: 0,
            memo_lookup_bytes: 0,
            memo_hit_bytes: 0,
            memo_miss_bytes: 0,
            memo_insertions: 0,
            memo_insert_skipped_oversize: 0,
            memo_clears: 0,
            memo_entries_dropped: 0,
            memo_key_bytes_dropped: 0,
            grammar_unavailable: 0,
            parse_calls: 0,
            parse_accepted: 0,
            parse_rejected: 0,
            parse_no_verdict: 0,
            parse_text_bytes: 0,
            parse_wasm_path: 0,
            scans_run: 0,
            refs_emitted: 0,
        }) };
        pub static MODE: Cell<Mode> = const { Cell::new(Mode::Current) };
        pub static CAPTURE: RefCell<Option<Capture>> = const { RefCell::new(None) };
    }
}

/// Bump counters through a lazy closure. Feature off the closure is dropped
/// uncalled, so nothing it captures is evaluated and the hook
/// const-eliminates; feature on it only increments.
#[cfg(not(feature = "index-diagnostics"))]
#[inline(always)]
pub(crate) fn bump<F: FnOnce(&mut Counters)>(_f: F) {}

#[cfg(feature = "index-diagnostics")]
#[inline]
pub(crate) fn bump<F: FnOnce(&mut Counters)>(f: F) {
    state::COUNTERS.with(|c| f(&mut c.borrow_mut()));
}

/// Whether the necessary-condition prefilter runs. Pinned `true` with the
/// feature off; only [`Mode::WithoutPrefilter`] turns it off.
#[cfg(not(feature = "index-diagnostics"))]
#[inline(always)]
pub(crate) const fn prefilter_enabled() -> bool {
    true
}

#[cfg(feature = "index-diagnostics")]
#[inline]
pub(crate) fn prefilter_enabled() -> bool {
    mode() != Mode::WithoutPrefilter
}

/// Whether the bounded memo is consulted and stored to. Pinned `true` with
/// the feature off; only [`Mode::WithoutMemo`] turns it off.
#[cfg(not(feature = "index-diagnostics"))]
#[inline(always)]
pub(crate) const fn memo_enabled() -> bool {
    true
}

#[cfg(feature = "index-diagnostics")]
#[inline]
pub(crate) fn memo_enabled() -> bool {
    mode() != Mode::WithoutMemo
}

/// Whether each wrapped parse builds a fresh parser. Pinned `false` with
/// the feature off; only [`Mode::FreshParserPerCall`] turns it on.
#[cfg(not(feature = "index-diagnostics"))]
#[inline(always)]
pub(crate) const fn fresh_parser() -> bool {
    false
}

#[cfg(feature = "index-diagnostics")]
#[inline]
pub(crate) fn fresh_parser() -> bool {
    mode() == Mode::FreshParserPerCall
}

/// Record one post-memo text that reached the parser, when capture is on.
/// Feature off or capture off: nothing is recorded or allocated. Past the
/// cap, overflow is latched and recording stops; the grouped measurement is
/// then cancelled, never truncated silently.
#[cfg(not(feature = "index-diagnostics"))]
#[inline(always)]
pub(crate) fn capture(_text: &str, _verdict: bool) {}

#[cfg(feature = "index-diagnostics")]
#[inline]
pub(crate) fn capture(text: &str, verdict: bool) {
    state::CAPTURE.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(capture) = slot.as_mut() {
            if capture.bytes + text.len() > CAPTURE_MAX_BYTES {
                capture.overflow = true;
            } else if !capture.overflow {
                capture.bytes += text.len();
                capture.texts.push((text.to_string(), verdict));
            }
        }
    });
}

/// The mode set for this thread ([`Mode::Current`] with the feature off).
pub fn mode() -> Mode {
    #[cfg(feature = "index-diagnostics")]
    {
        state::MODE.with(|m| m.get())
    }
    #[cfg(not(feature = "index-diagnostics"))]
    {
        Mode::Current
    }
}

/// Set this thread's ablation mode, once, before extraction. Panics if
/// counters have already moved: a mode switched mid-traversal would mix
/// mechanisms in one set of counters. [`reset`] first to run another mode
/// (the contract tests do; the harness is a fresh process per invocation).
pub fn set_mode(mode: Mode) {
    #[cfg(feature = "index-diagnostics")]
    {
        assert_eq!(
            snapshot(),
            Counters::default(),
            "macro_diag mode must be set before extraction (reset first)"
        );
        state::MODE.with(|m| m.set(mode));
    }
    #[cfg(not(feature = "index-diagnostics"))]
    {
        let _ = mode;
    }
}

/// This thread's counters so far (all zero with the feature off).
pub fn snapshot() -> Counters {
    #[cfg(feature = "index-diagnostics")]
    {
        state::COUNTERS.with(|c| *c.borrow())
    }
    #[cfg(not(feature = "index-diagnostics"))]
    {
        Counters::default()
    }
}

/// Clear counters, mode, capture and the verdict memo, so the next run on
/// this thread starts cold. Diagnostics only; never called on the
/// production path, and a no-op with the feature off.
pub fn reset() {
    #[cfg(feature = "index-diagnostics")]
    {
        state::COUNTERS.with(|c| *c.borrow_mut() = Counters::default());
        state::MODE.with(|m| m.set(Mode::Current));
        state::CAPTURE.with(|c| *c.borrow_mut() = None);
        crate::rustlang::macro_diag_reset_memo();
    }
}

/// Start capturing post-memo texts (grouped parse measurement). Capture is
/// a [`Mode::Current`] measurement; the harness enforces that.
pub fn enable_capture() {
    #[cfg(feature = "index-diagnostics")]
    {
        state::CAPTURE.with(|c| *c.borrow_mut() = Some(Capture::default()));
    }
}

/// Take the captured texts, turning capture off.
pub fn take_capture() -> Capture {
    #[cfg(feature = "index-diagnostics")]
    {
        state::CAPTURE.with(|c| c.borrow_mut().take().unwrap_or_default())
    }
    #[cfg(not(feature = "index-diagnostics"))]
    {
        Capture::default()
    }
}

/// The wrapped-parse verdict for one token-tree text, under the current
/// mode's parser lifecycle — the grouped measurement's re-parse. `None` is
/// no verdict reached, exactly as on the extraction path.
pub fn parse_wrapped_verdict(text: &str) -> Option<bool> {
    #[cfg(feature = "index-diagnostics")]
    {
        crate::rustlang::macro_diag_parse_wrapped(text)
    }
    #[cfg(not(feature = "index-diagnostics"))]
    {
        let _ = text;
        None
    }
}
