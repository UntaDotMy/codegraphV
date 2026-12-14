//! DIAGNOSTIC ONLY — sequential counters + ablation harness for PR #201
//! (never-merge branch, `index-diagnostics` feature required).
//!
//!   macro_diag --mode <current|without-memo|without-prefilter|fresh-parser-per-call>
//!              --corpus DIR [--corpus DIR ...] [--capture]
//!
//! One invocation is one complete sequential traversal of the pinned public
//! corpora in a fresh process, mode set once before extraction, files in
//! sorted order with the index gates' exclusions (`.git`, `.codegraphV`,
//! `node_modules`). Files are pre-read; the timed section is extraction
//! (plus the harness's own per-file snapshot/digest bookkeeping, common to
//! every mode). Output is one JSON line of aggregates only: counters,
//! per-file histograms, elapsed time and one global SHA-256 digest over the
//! refs stream (kind, name, line, column, emission order, files in sorted
//! order). No source text, file name, path or snippet is printed; captured
//! post-memo texts (`--capture`, current mode only) stay in memory for the
//! grouped re-parse ceiling and are dropped on exit.
//!
//! This harness does not decide anything: the driver
//! (`diagnostics/index_diagnostics.py`) owns the pinned protocol, the
//! equivalence checks and the margin, and it refuses to run while the
//! benchmark is locked in `diagnostics/protocol.json`.
use codegraph_extract::macro_diag::{self, Counters, Mode};
use codegraph_types::Language;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SKIP_DIRS: [&str; 3] = [".git", ".codegraphV", "node_modules"];
const GROUPED_MIN: Duration = Duration::from_millis(200);
const GROUPED_MAX_PASSES: usize = 20;

struct Args {
    mode: Mode,
    corpora: Vec<PathBuf>,
    capture: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut mode = None;
    let mut corpora = Vec::new();
    let mut capture = false;
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--mode" => {
                let value = iter.next().ok_or("invalid arguments")?;
                mode = Some(Mode::parse(&value).ok_or("invalid arguments")?);
            }
            "--corpus" => corpora.push(PathBuf::from(iter.next().ok_or("invalid arguments")?)),
            "--capture" => capture = true,
            _ => return Err("invalid arguments".to_string()),
        }
    }
    let mode = mode.ok_or("invalid arguments")?;
    if corpora.is_empty() || (capture && mode != Mode::Current) {
        return Err("invalid arguments".to_string());
    }
    Ok(Args { mode, corpora, capture })
}

/// Every `.rs` file under `root`, as (corpus-relative display path, path),
/// sorted by relative path. The display path is extraction input only and
/// is never printed.
fn corpus_files(root: &Path) -> Result<Vec<(String, PathBuf)>, String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|_| "corpus unreadable".to_string())?;
        for entry in entries {
            let entry = entry.map_err(|_| "corpus unreadable".to_string())?;
            let path = entry.path();
            let file_type = entry.file_type().map_err(|_| "corpus unreadable".to_string())?;
            if file_type.is_dir() {
                let name = entry.file_name();
                if !SKIP_DIRS.iter().any(|skip| name == *skip) {
                    stack.push(path);
                }
            } else if file_type.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
                let rel = path
                    .strip_prefix(root)
                    .map_err(|_| "corpus unreadable".to_string())?
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, path));
            }
        }
    }
    out.sort();
    Ok(out)
}

fn parse_calls_bucket(calls: u64) -> usize {
    match calls {
        0 => 0,
        1 => 1,
        2..=3 => 2,
        4..=7 => 3,
        8..=15 => 4,
        16..=31 => 5,
        32..=63 => 6,
        _ => 7,
    }
}

fn parse_bytes_bucket(bytes: u64) -> usize {
    match bytes {
        0 => 0,
        1..=255 => 1,
        256..=1023 => 2,
        1024..=4095 => 3,
        4096..=16383 => 4,
        _ => 5,
    }
}

fn counters_json(c: &Counters) -> serde_json::Value {
    serde_json::json!({
        "invocations_total": c.invocations_total,
        "class_standard": c.class_standard,
        "class_declared_code": c.class_declared_code,
        "class_declared_other": c.class_declared_other,
        "class_non_evaluating": c.class_non_evaluating,
        "class_not_own": c.class_not_own,
        "class_fallback": c.class_fallback,
        "candidates_total": c.candidates_total,
        "delim_rejected": c.delim_rejected,
        "prefilter_rejected": c.prefilter_rejected,
        "prefilter_passed": c.prefilter_passed,
        "prefilter_passed_bytes": c.prefilter_passed_bytes,
        "prefilter_passed_bytes_hist": c.prefilter_passed_bytes_hist,
        "memo_lookups": c.memo_lookups,
        "memo_hits": c.memo_hits,
        "memo_misses": c.memo_misses,
        "memo_lookup_bytes": c.memo_lookup_bytes,
        "memo_hit_bytes": c.memo_hit_bytes,
        "memo_miss_bytes": c.memo_miss_bytes,
        "memo_insertions": c.memo_insertions,
        "memo_insert_skipped_oversize": c.memo_insert_skipped_oversize,
        "memo_clears": c.memo_clears,
        "memo_entries_dropped": c.memo_entries_dropped,
        "memo_key_bytes_dropped": c.memo_key_bytes_dropped,
        "grammar_unavailable": c.grammar_unavailable,
        "parse_calls": c.parse_calls,
        "parse_accepted": c.parse_accepted,
        "parse_rejected": c.parse_rejected,
        "parse_no_verdict": c.parse_no_verdict,
        "parse_text_bytes": c.parse_text_bytes,
        "parse_wasm_path": c.parse_wasm_path,
        "scans_run": c.scans_run,
        "refs_emitted": c.refs_emitted,
    })
}

/// Median per-pass re-parse time of the captured texts under `mode`'s parser
/// lifecycle, verifying every verdict on every pass. Passes repeat until
/// 200 ms cumulative or 20 passes, as pinned.
fn grouped_median(texts: &[(String, bool)], mode: Mode) -> Result<(f64, usize), String> {
    if texts.is_empty() {
        return Ok((0.0, 0));
    }
    macro_diag::reset();
    macro_diag::set_mode(mode);
    let mut passes_ms: Vec<f64> = Vec::new();
    let mut cumulative = Duration::ZERO;
    while passes_ms.len() < GROUPED_MAX_PASSES && cumulative < GROUPED_MIN {
        let started = Instant::now();
        for (text, verdict) in texts {
            if macro_diag::parse_wrapped_verdict(text) != Some(*verdict) {
                return Err("grouped verdict mismatch".to_string());
            }
        }
        let elapsed = started.elapsed();
        cumulative += elapsed;
        passes_ms.push(elapsed.as_secs_f64() * 1000.0);
    }
    passes_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = passes_ms.len() / 2;
    let median = if passes_ms.len() % 2 == 1 {
        passes_ms[mid]
    } else {
        (passes_ms[mid - 1] + passes_ms[mid]) / 2.0
    };
    Ok((median, passes_ms.len()))
}

fn run(args: Args) -> Result<String, String> {
    // Pre-read every file, corpus order as given, sorted within each corpus.
    let mut files: Vec<(String, String)> = Vec::new();
    for (index, root) in args.corpora.iter().enumerate() {
        for (rel, path) in corpus_files(root)? {
            let bytes = std::fs::read(&path).map_err(|_| "corpus unreadable".to_string())?;
            let source = String::from_utf8_lossy(&bytes).into_owned();
            files.push((format!("corpus{index}/{rel}"), source));
        }
    }
    if files.is_empty() {
        return Err("no corpus files".to_string());
    }

    macro_diag::reset();
    macro_diag::set_mode(args.mode);
    if args.capture {
        macro_diag::enable_capture();
    }

    let mut hasher = Sha256::new();
    let mut files_with_candidates = 0u64;
    let mut files_with_parse_calls = 0u64;
    let mut parse_calls_hist = [0u64; 8];
    let mut parse_bytes_hist = [0u64; 6];
    let mut extraction_errors = 0u64;

    let started = Instant::now();
    for (rel, source) in &files {
        let before = macro_diag::snapshot();
        let result = codegraph_extract::with_error_tolerance(true, || {
            codegraph_extract::extract_source(rel, source, Language::Rust)
        });
        let delta = macro_diag::snapshot().delta(&before);
        if delta.candidates_total > 0 {
            files_with_candidates += 1;
        }
        if delta.parse_calls > 0 {
            files_with_parse_calls += 1;
        }
        parse_calls_hist[parse_calls_bucket(delta.parse_calls)] += 1;
        parse_bytes_hist[parse_bytes_bucket(delta.parse_text_bytes)] += 1;
        match result {
            Ok(result) => {
                hasher.update((result.unresolved_references.len() as u64).to_le_bytes());
                for r in &result.unresolved_references {
                    hasher.update(r.reference_kind.as_str().as_bytes());
                    hasher.update([0u8]);
                    hasher.update(r.reference_name.as_bytes());
                    hasher.update([0u8]);
                    hasher.update(r.line.to_le_bytes());
                    hasher.update(r.column.to_le_bytes());
                    hasher.update([0xffu8]);
                }
            }
            Err(_) => extraction_errors += 1,
        }
    }
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    if extraction_errors > 0 {
        return Err(format!("extraction failed for {extraction_errors} files"));
    }

    let counters = macro_diag::snapshot();
    counters.check_invariants(args.mode)?;
    let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();

    let grouped = if args.capture {
        if counters.parse_wasm_path > 0 {
            return Err("wasm parse path taken; grouped fresh-parser measurement does not apply".to_string());
        }
        let capture = macro_diag::take_capture();
        if capture.overflow {
            serde_json::json!({
                "captured_texts": capture.texts.len(),
                "captured_bytes": capture.bytes,
                "overflow": true,
                "reuse_median_ms": null,
                "fresh_median_ms": null,
                "reuse_passes": 0,
                "fresh_passes": 0,
                "verdicts_verified": false,
            })
        } else {
            let (reuse_median_ms, reuse_passes) = grouped_median(&capture.texts, Mode::Current)?;
            let (fresh_median_ms, fresh_passes) =
                grouped_median(&capture.texts, Mode::FreshParserPerCall)?;
            serde_json::json!({
                "captured_texts": capture.texts.len(),
                "captured_bytes": capture.bytes,
                "overflow": false,
                "reuse_median_ms": reuse_median_ms,
                "fresh_median_ms": fresh_median_ms,
                "reuse_passes": reuse_passes,
                "fresh_passes": fresh_passes,
                "verdicts_verified": true,
            })
        }
    } else {
        serde_json::Value::Null
    };

    Ok(serde_json::json!({
        "schema": 1,
        "mode": args.mode.as_str(),
        "elapsed_ms": elapsed_ms,
        "files_total": files.len(),
        "files_with_candidates": files_with_candidates,
        "files_with_parse_calls": files_with_parse_calls,
        "parse_calls_hist": parse_calls_hist,
        "parse_bytes_hist": parse_bytes_hist,
        "counters": counters_json(&counters),
        "digest": digest,
        "grouped": grouped,
    })
    .to_string())
}

fn main() {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            eprintln!("macro_diag: {message}");
            std::process::exit(2);
        }
    };
    // Walkers recurse per AST level; run on a big stack like the engine's
    // workers do. Counters and mode are thread-local and set inside.
    let handle = std::thread::Builder::new()
        .stack_size(256 * 1024 * 1024)
        .spawn(move || run(args))
        .expect("spawn harness thread");
    match handle.join() {
        Ok(Ok(json)) => println!("{json}"),
        Ok(Err(message)) => {
            eprintln!("macro_diag: {message}");
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!("macro_diag: harness thread panicked");
            std::process::exit(1);
        }
    }
}
