"""DIAGNOSTIC ONLY -- PR #201 index counters + ablation driver (never-merge).

    python3 index_diagnostics.py --protocol protocol.json \
        --harness PATH_TO_macro_diag --corpus-root DIR [--summary FILE]

The protocol is pinned in protocol.json and validated here before anything
runs: fork base, 1 warmup round + 12 measured rounds (48 invocations),
Latin-square rotation over the four modes (three complete cycles),
Hyndman-Fan Type 7 quartiles, pinned public corpora with checksums in pinned
traversal order (serde_json, then tokio), an exact 12-file diff allowlist,
and a 25 ms triage margin in sequential-extraction units (one complete
traversal of the pinned corpora; median paired delta, ablation mode minus
current in the same round). Every invocation is a fresh harness process with
the mode set once before extraction. The warmup round is discarded for
timing only: its invocations join the equivalence checks (refs digest,
no-verdict, grammar-unavailable, per-mode counters and file counts) but
their elapsed times never enter any statistic. Equivalence means identical
references, output and digest in every mode; without-prefilter may admit
scan-empty candidates to the parse and accept them (its parse/scan counters
may rise) as long as the scan emits nothing and the digest is unchanged,
while no-verdict and grammar-unavailable must still match exactly. No
outlier removal, no rerun, no subset: one failed invariant, one differing
refs digest, one differing no-verdict or grammar-unavailable count, or one
incomplete round makes the whole diagnostic INVALID and the driver exits
nonzero without a partial verdict.

This is not a decision run: it cannot pass or fail the index-time gate or
its internal target, and a margin met here is a necessary condition for
nominating a candidate, never a sufficient one. The benchmark is locked
unless protocol.json carries benchmark_approved=true, which is flipped only
by a separate approval after the GREEN evidence is reviewed; this driver
refuses to run while locked. Output is aggregate only: counters, histograms,
medians/spreads and one global refs digest. No source text, file names,
paths, snippets or per-file digests are printed.
"""
import argparse
import json
import math
import subprocess
import sys
from pathlib import Path

MODES = ["current", "without-memo", "without-prefilter", "fresh-parser-per-call"]
FORK_BASE_SHA = "db730b244d69cce41a1a1e39e3b94843fe8c8149"
WARMUP_ROUNDS = 1
MEASURED_ROUNDS = 12
MARGIN_MS = 25
CAPTURE_MAX_BYTES = 64 * 1024 * 1024
GROUPED_MIN_MS = 200
GROUPED_MAX_PASSES = 20
# Traversal order is part of the pin: the harness extracts corpora in this
# order, so reordering protocol.json changes the digest stream and the
# measured traversal and must fail closed, not silently re-pin.
CORPORA_ORDER = ["serde_json", "tokio"]
CORPORA = {
    "serde_json": ("1.0.145", "402a6f66d8c709116cf22f558eab210f5a50187f702eb4d7e5ef38d9a7f1c79c"),
    "tokio": ("1.53.1", "202caea871b69668250d242070849eb495be178ed697a3e98aebce5bc81a0bed"),
}
# The exact pre-committed diff allowlist: protocol.json must carry these 12
# paths in this order, and the workflow asserts the changed-file set against
# the fork base equals this set exactly -- no extra file, none missing.
ALLOWLIST = [
    ".github/workflows/index-diagnostics.yml",
    ".github/workflows/index-profiling.yml",
    "crates/codegraph-extract/Cargo.toml",
    "crates/codegraph-extract/diagnostics/README.md",
    "crates/codegraph-extract/diagnostics/index_diagnostics.py",
    "crates/codegraph-extract/diagnostics/protocol.json",
    "crates/codegraph-extract/diagnostics/test_index_diagnostics.py",
    "crates/codegraph-extract/examples/macro_diag.rs",
    "crates/codegraph-extract/src/lib.rs",
    "crates/codegraph-extract/src/macro_diag.rs",
    "crates/codegraph-extract/src/rustlang.rs",
    "crates/codegraph-extract/tests/macro_diag.rs",
]
TIMEOUT_S = 900

COUNTER_FIELDS = [
    "invocations_total", "class_standard", "class_declared_code",
    "class_declared_other", "class_non_evaluating", "class_not_own",
    "class_fallback", "candidates_total", "delim_rejected",
    "prefilter_rejected", "prefilter_passed", "prefilter_passed_bytes",
    "memo_lookups", "memo_hits", "memo_misses", "memo_lookup_bytes",
    "memo_hit_bytes", "memo_miss_bytes", "memo_insertions",
    "memo_insert_skipped_oversize", "memo_clears", "memo_entries_dropped",
    "memo_key_bytes_dropped", "grammar_unavailable", "parse_calls",
    "parse_accepted", "parse_rejected", "parse_no_verdict",
    "parse_text_bytes", "parse_wasm_path", "scans_run", "refs_emitted",
]


class Invalid(Exception):
    """The diagnostic is INVALID: stop, report, return to the gate."""


def validate_protocol(protocol):
    """Fail closed on any drift from the pinned protocol."""
    def pin(key, expected):
        if protocol.get(key) != expected:
            raise Invalid(f"protocol pin {key}: {protocol.get(key)!r} != {expected!r}")

    pin("schema", 1)
    pin("diagnostic_only_never_merge", True)
    pin("branch", "diag/index-counters-ablation-c")
    pin("fork_base_sha", FORK_BASE_SHA)
    pin("runner", "ubuntu-22.04")
    pin("build_profile", "release")
    pin("modes", MODES)
    pin("warmup_rounds", WARMUP_ROUNDS)
    pin("measured_rounds", MEASURED_ROUNDS)
    pin("quartile", "hyndman-fan-type-7")
    pin("margin_ms", MARGIN_MS)
    pin("capture_max_bytes", CAPTURE_MAX_BYTES)
    pin("grouped_min_ms", GROUPED_MIN_MS)
    pin("grouped_max_passes", GROUPED_MAX_PASSES)
    if not isinstance(protocol.get("benchmark_approved"), bool):
        raise Invalid("protocol benchmark_approved must be a boolean")
    corpora = protocol.get("corpora")
    if not isinstance(corpora, list) or [entry.get("name") for entry in corpora] != CORPORA_ORDER:
        raise Invalid(f"protocol corpora must pin exactly {CORPORA_ORDER} in that order")
    for entry in corpora:
        version, sha256 = CORPORA[entry["name"]]
        if entry.get("version") != version or entry.get("sha256") != sha256:
            raise Invalid(f"corpus pin drift for {entry.get('name')}")
        if entry.get("dir") != f"{entry['name']}-{version}":
            raise Invalid(f"corpus dir drift for {entry.get('name')}")
    if protocol.get("allowlist") != ALLOWLIST:
        raise Invalid("protocol allowlist must be the exact pinned 12 paths in order")
    return protocol


def round_orders(rounds=MEASURED_ROUNDS):
    """Latin-square rotation: round r starts at mode r mod 4, so over the 12
    measured rounds every mode occupies every position exactly three times."""
    return [[MODES[(r + i) % len(MODES)] for i in range(len(MODES))] for r in range(rounds)]


def quantile_type7(values, p):
    """Hyndman-Fan Type 7 quantile (linear interpolation of the empirical
    distribution function), pinned before any number exists."""
    if not values:
        raise Invalid("quantile of no values")
    xs = sorted(values)
    if len(xs) == 1:
        return float(xs[0])
    h = (len(xs) - 1) * p
    lo = math.floor(h)
    hi = math.ceil(h)
    if lo == hi:
        return float(xs[int(h)])
    return xs[lo] + (h - lo) * (xs[hi] - xs[lo])


def spread(values):
    return {
        "median": quantile_type7(values, 0.5),
        "q1": quantile_type7(values, 0.25),
        "q3": quantile_type7(values, 0.75),
        "min": float(min(values)),
        "max": float(max(values)),
    }


def check_invariants(counters, mode):
    """The same accounting equations as Counters::check_invariants in Rust,
    re-checked here so a harness bug cannot grade its own homework."""
    for field in COUNTER_FIELDS:
        value = counters.get(field)
        if not isinstance(value, int) or value < 0:
            raise Invalid(f"counter {field} missing or invalid: {value!r}")
    hist = counters.get("prefilter_passed_bytes_hist")
    if not isinstance(hist, list) or len(hist) != 5 or any(not isinstance(v, int) or v < 0 for v in hist):
        raise Invalid(f"prefilter_passed_bytes_hist invalid: {hist!r}")
    c = counters

    def eq(name, lhs, rhs):
        if lhs != rhs:
            raise Invalid(f"invariant {name} ({mode}): {lhs} != {rhs}")

    eq("invocations = classes", c["invocations_total"],
       c["class_standard"] + c["class_declared_code"] + c["class_declared_other"]
       + c["class_non_evaluating"] + c["class_not_own"] + c["class_fallback"])
    eq("class_fallback = candidates", c["class_fallback"], c["candidates_total"])
    eq("candidates = delim + prefilter_rejected + passed", c["candidates_total"],
       c["delim_rejected"] + c["prefilter_rejected"] + c["prefilter_passed"])
    eq("parse_calls = accepted + rejected + no_verdict", c["parse_calls"],
       c["parse_accepted"] + c["parse_rejected"] + c["parse_no_verdict"])
    eq("passed_bytes_hist sums to passed", sum(hist), c["prefilter_passed"])
    if mode == "without-prefilter":
        eq("without-prefilter rejects none", c["prefilter_rejected"], 0)
    if mode == "without-memo":
        for field in ("memo_lookups", "memo_hits", "memo_misses",
                      "memo_insertions", "memo_insert_skipped_oversize"):
            eq(f"without-memo {field}", c[field], 0)
        eq("passed = grammar_unavailable + parse_calls", c["prefilter_passed"],
           c["grammar_unavailable"] + c["parse_calls"])
    else:
        eq("passed = memo_lookups", c["prefilter_passed"], c["memo_lookups"])
        eq("lookups = hits + misses", c["memo_lookups"], c["memo_hits"] + c["memo_misses"])
        eq("misses = grammar_unavailable + parse_calls", c["memo_misses"],
           c["grammar_unavailable"] + c["parse_calls"])
        eq("insertions + oversize = accepted + rejected",
           c["memo_insertions"] + c["memo_insert_skipped_oversize"],
           c["parse_accepted"] + c["parse_rejected"])
        eq("lookup_bytes = hit_bytes + miss_bytes", c["memo_lookup_bytes"],
           c["memo_hit_bytes"] + c["memo_miss_bytes"])
        eq("passed_bytes = lookup_bytes", c["prefilter_passed_bytes"], c["memo_lookup_bytes"])


def validate_invocation(result, mode):
    if not isinstance(result, dict) or result.get("schema") != 1:
        raise Invalid(f"harness result schema invalid for {mode}")
    if result.get("mode") != mode:
        raise Invalid(f"harness ran {result.get('mode')!r}, expected {mode!r}")
    elapsed = result.get("elapsed_ms")
    if not isinstance(elapsed, (int, float)) or elapsed <= 0:
        raise Invalid(f"elapsed_ms invalid for {mode}: {elapsed!r}")
    digest = result.get("digest")
    if not isinstance(digest, str) or len(digest) != 64 or any(ch not in "0123456789abcdef" for ch in digest):
        raise Invalid(f"digest invalid for {mode}")
    for field in ("files_total", "files_with_candidates", "files_with_parse_calls"):
        if not isinstance(result.get(field), int) or result[field] < 0:
            raise Invalid(f"{field} invalid for {mode}")
    if result["files_total"] == 0:
        raise Invalid("no corpus files extracted")
    for field, buckets in (("parse_calls_hist", 8), ("parse_bytes_hist", 6)):
        hist = result.get(field)
        if not isinstance(hist, list) or len(hist) != buckets or sum(hist) != result["files_total"]:
            raise Invalid(f"{field} does not sum to files_total for {mode}")
    check_invariants(result.get("counters") or {}, mode)
    return result


def run_invocation(harness, corpus_dirs, mode, capture=False):
    cmd = [str(harness), "--mode", mode]
    for corpus_dir in corpus_dirs:
        cmd += ["--corpus", str(corpus_dir)]
    if capture:
        cmd.append("--capture")
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=TIMEOUT_S)
    if proc.returncode != 0:
        raise Invalid(f"harness invocation failed for {mode} (exit {proc.returncode})")
    try:
        result = json.loads(proc.stdout.strip().splitlines()[-1])
    except (ValueError, IndexError) as exc:
        raise Invalid(f"harness output unparseable for {mode}") from exc
    return validate_invocation(result, mode)


def _file_shape(result):
    """The per-mode file accounting that must repeat exactly across warmup,
    measured rounds and the capture invocation. files_total is mode-blind;
    the parse-dependent fields legitimately differ between modes (without-
    prefilter parses more), so the shape is compared within a mode only."""
    return (
        result["files_total"], result["files_with_candidates"],
        result["files_with_parse_calls"], tuple(result["parse_calls_hist"]),
        tuple(result["parse_bytes_hist"]),
    )


def aggregate(rounds, capture_result=None, warmup=None):
    """rounds: list of {mode: invocation} for the measured rounds, in order;
    warmup: the discarded warmup round as {mode: invocation}. Equivalence
    (digest, no-verdict, grammar, per-mode counters and file shape) is
    checked across warmup and measured invocations alike; warmup elapsed
    times are never aggregated into any statistic."""
    if len(rounds) != MEASURED_ROUNDS:
        raise Invalid(f"measured rounds {len(rounds)} != {MEASURED_ROUNDS}")
    if warmup is not None and set(warmup) != set(MODES):
        raise Invalid(f"warmup round incomplete: {sorted(warmup)}")
    digests = set()
    no_verdict = set()
    grammar = set()
    counters_by_mode = {}
    files_by_mode = {}
    elapsed_by_mode = {mode: [] for mode in MODES}

    def check_equivalence(result, mode, where):
        digests.add(result["digest"])
        no_verdict.add(result["counters"]["parse_no_verdict"])
        grammar.add(result["counters"]["grammar_unavailable"])
        # Fresh process, same corpus, same mode: counters and file shape are
        # a pure function of the traversal and must repeat exactly, warmup
        # included. A varying budget no-verdict would surface here as well
        # as in the cross-mode sets below.
        prior = counters_by_mode.setdefault(mode, result["counters"])
        if prior != result["counters"]:
            raise Invalid(f"counters for {mode} differ in {where}")
        shape = files_by_mode.setdefault(mode, _file_shape(result))
        if shape != _file_shape(result):
            raise Invalid(f"file counts for {mode} differ in {where}")

    if warmup is not None:
        for mode in MODES:
            check_equivalence(validate_invocation(warmup[mode], mode), mode, "warmup")
    for index, round_result in enumerate(rounds):
        if set(round_result) != set(MODES):
            raise Invalid(f"round {index} incomplete: {sorted(round_result)}")
        for mode in MODES:
            result = validate_invocation(round_result[mode], mode)
            check_equivalence(result, mode, f"round {index}")
            elapsed_by_mode[mode].append(float(result["elapsed_ms"]))
    if len({shape[0] for shape in files_by_mode.values()}) != 1:
        raise Invalid("files_total differs between modes")
    if len(digests) != 1:
        raise Invalid("refs digest differs between modes, warmup or rounds")
    if len(no_verdict) != 1:
        raise Invalid("parse_no_verdict differs between modes, warmup or rounds; verdicts are not a pure function of text")
    if len(grammar) != 1:
        raise Invalid("grammar_unavailable differs between modes, warmup or rounds")
    if counters_by_mode["fresh-parser-per-call"] != counters_by_mode["current"]:
        raise Invalid("fresh-parser counters differ from current; lifecycle is not the only change")
    if counters_by_mode["current"]["parse_wasm_path"] != 0:
        raise Invalid("wasm parse path taken; fresh-parser ablation does not apply")

    modes = {}
    for mode in MODES:
        entry = {"elapsed_ms": spread(elapsed_by_mode[mode]), "counters": counters_by_mode[mode]}
        if mode != "current":
            deltas = [elapsed_by_mode[mode][i] - elapsed_by_mode["current"][i]
                      for i in range(MEASURED_ROUNDS)]
            entry["paired_delta_ms"] = spread(deltas)
            entry["margin_met"] = entry["paired_delta_ms"]["median"] >= MARGIN_MS
        modes[mode] = entry

    grouped = None
    if capture_result is not None:
        validate_invocation(capture_result, "current")
        if capture_result["digest"] != next(iter(digests)):
            raise Invalid("capture invocation digest differs")
        if capture_result["counters"] != counters_by_mode["current"]:
            raise Invalid("capture invocation counters differ from current")
        if _file_shape(capture_result) != files_by_mode["current"]:
            raise Invalid("capture invocation file counts differ from current")
        grouped = capture_result.get("grouped")
        if not isinstance(grouped, dict):
            raise Invalid("capture invocation carries no grouped measurement")
        if not grouped.get("overflow"):
            for field in ("reuse_median_ms", "fresh_median_ms"):
                if not isinstance(grouped.get(field), (int, float)) or grouped[field] < 0:
                    raise Invalid(f"grouped {field} invalid")
            if grouped.get("verdicts_verified") is not True:
                raise Invalid("grouped verdicts were not verified")

    first = rounds[0]["current"]
    return {
        "digest": next(iter(digests)),
        "files_total": first["files_total"],
        "files_with_candidates": first["files_with_candidates"],
        "files_with_parse_calls": first["files_with_parse_calls"],
        "parse_calls_hist": first["parse_calls_hist"],
        "parse_bytes_hist": first["parse_bytes_hist"],
        "modes": modes,
        "grouped": grouped,
        "margin_ms": MARGIN_MS,
    }


def render(report):
    lines = [
        "### Index diagnostics (counters + ablation, diagnostic only -- not a decision run)",
        "",
        f"- files: {report['files_total']} total, {report['files_with_candidates']} with candidates, "
        f"{report['files_with_parse_calls']} with parse calls",
        f"- refs digest (all modes, warmup and all rounds): `{report['digest']}`",
        f"- parse calls per file hist [0,1,2-3,4-7,8-15,16-31,32-63,64+]: {report['parse_calls_hist']}",
        f"- parse bytes per file hist [0,<256,256-1023,1024-4095,4096-16383,16384+]: {report['parse_bytes_hist']}",
        "",
        "| mode | median ms | Q1 | Q3 | paired delta median ms | delta Q1 | delta Q3 | margin >=25ms |",
        "|---|---|---|---|---|---|---|---|",
    ]
    for mode in MODES:
        entry = report["modes"][mode]
        e = entry["elapsed_ms"]
        if mode == "current":
            lines.append(f"| {mode} | {e['median']:.1f} | {e['q1']:.1f} | {e['q3']:.1f} | - | - | - | - |")
        else:
            d = entry["paired_delta_ms"]
            lines.append(
                f"| {mode} | {e['median']:.1f} | {e['q1']:.1f} | {e['q3']:.1f} | "
                f"{d['median']:.1f} | {d['q1']:.1f} | {d['q3']:.1f} | "
                f"{'met (necessary only)' if entry['margin_met'] else 'not met'} |"
            )
    lines += ["", "Current counters:", "", "```json",
              json.dumps(report["modes"]["current"]["counters"], indent=2, sort_keys=True), "```", ""]
    for mode in MODES[1:]:
        c = report["modes"][mode]["counters"]
        lines.append(
            f"- {mode}: candidates {c['candidates_total']}, prefilter_rejected {c['prefilter_rejected']}, "
            f"passed {c['prefilter_passed']}, parse_calls {c['parse_calls']}, "
            f"parse_text_bytes {c['parse_text_bytes']}, memo_hits {c['memo_hits']}, "
            f"memo_misses {c['memo_misses']}, memo_clears {c['memo_clears']}"
        )
    grouped = report["grouped"]
    if grouped is None:
        lines.append("- grouped parse measurement: not run")
    elif grouped.get("overflow"):
        lines.append(
            f"- grouped parse measurement: CANCELLED, capture exceeded the "
            f"{CAPTURE_MAX_BYTES} byte cap ({grouped.get('captured_bytes')} bytes recorded before overflow); "
            "not truncated, no ceiling claimed"
        )
    else:
        lines.append(
            f"- grouped parse measurement: {grouped['captured_texts']} post-memo texts, "
            f"{grouped['captured_bytes']} bytes; re-parse median {grouped['reuse_median_ms']:.1f} ms "
            f"(parser reuse, {grouped['reuse_passes']} passes) vs {grouped['fresh_median_ms']:.1f} ms "
            f"(fresh parser, {grouped['fresh_passes']} passes); verdicts verified. "
            "The reuse figure is a ceiling on remaining parse cost, not a promised saving."
        )
    lines += [
        "",
        "Sequential extraction time only (resolve/store/commit excluded); one-context memo is hotter "
        "than per-worker index memo, so deltas are an upper estimate of wall effect. "
        "A margin met is a necessary condition for nominating a candidate, not a pass; "
        "any candidate still needs the full decision protocol under a separate gate.",
    ]
    return "\n".join(lines) + "\n"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--protocol", required=True)
    parser.add_argument("--harness", required=True)
    parser.add_argument("--corpus-root", required=True)
    parser.add_argument("--summary")
    args = parser.parse_args(argv)

    try:
        protocol = validate_protocol(json.loads(Path(args.protocol).read_text()))
        if not protocol["benchmark_approved"]:
            print("index diagnostics benchmark LOCKED: benchmark_approved is false; "
                  "a separate run approval is required (GREEN is not permission).")
            return 3
        corpus_dirs = [Path(args.corpus_root) / entry["dir"] for entry in protocol["corpora"]]
        for corpus_dir in corpus_dirs:
            if not corpus_dir.is_dir():
                raise Invalid("pinned corpus directory missing (checksum fetch step must run first)")
        # Warmup: one complete round, discarded for timing only; aggregate
        # still holds it to the full equivalence checks.
        warmup = {mode: run_invocation(args.harness, corpus_dirs, mode) for mode in MODES}
        rounds = []
        for order in round_orders():
            round_result = {}
            for mode in order:
                round_result[mode] = run_invocation(args.harness, corpus_dirs, mode)
            rounds.append(round_result)
        capture_result = run_invocation(args.harness, corpus_dirs, "current", capture=True)
        report = aggregate(rounds, capture_result, warmup)
    except Invalid as exc:
        print(f"index diagnostics INVALID: {exc}", file=sys.stderr)
        return 1
    text = render(report)
    print(text)
    if args.summary:
        with open(args.summary, "a", encoding="utf-8") as handle:
            handle.write(text)
    return 0


if __name__ == "__main__":
    sys.exit(main())
