"""Unit tests for the PR #201 diagnostic protocol pins and aggregation.

Run: python3 crates/codegraph-extract/diagnostics/test_index_diagnostics.py
Synthetic data only; no corpus, no harness binary, no benchmark.
"""
import copy
import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import index_diagnostics as diag

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]


def counters(mode):
    base = {
        "invocations_total": 10, "class_standard": 2, "class_declared_code": 1,
        "class_declared_other": 1, "class_non_evaluating": 1, "class_not_own": 1,
        "class_fallback": 4, "candidates_total": 4, "delim_rejected": 1,
        "prefilter_rejected": 1, "prefilter_passed": 2, "prefilter_passed_bytes": 100,
        "prefilter_passed_bytes_hist": [0, 2, 0, 0, 0],
        "memo_lookups": 2, "memo_hits": 1, "memo_misses": 1,
        "memo_lookup_bytes": 100, "memo_hit_bytes": 40, "memo_miss_bytes": 60,
        "memo_insertions": 1, "memo_insert_skipped_oversize": 0, "memo_clears": 0,
        "memo_entries_dropped": 0, "memo_key_bytes_dropped": 0,
        "grammar_unavailable": 0, "parse_calls": 1, "parse_accepted": 1,
        "parse_rejected": 0, "parse_no_verdict": 0, "parse_text_bytes": 60,
        "parse_wasm_path": 0, "scans_run": 3, "refs_emitted": 5,
    }
    if mode == "without-memo":
        base.update({
            "memo_lookups": 0, "memo_hits": 0, "memo_misses": 0,
            "memo_lookup_bytes": 0, "memo_hit_bytes": 0, "memo_miss_bytes": 0,
            "memo_insertions": 0, "parse_calls": 2, "parse_accepted": 2,
            "parse_text_bytes": 100,
        })
    if mode == "without-prefilter":
        base.update({
            "prefilter_rejected": 0, "prefilter_passed": 3,
            "prefilter_passed_bytes": 110, "prefilter_passed_bytes_hist": [1, 2, 0, 0, 0],
            "memo_lookups": 3, "memo_misses": 2, "memo_lookup_bytes": 110,
            "memo_miss_bytes": 70, "memo_insertions": 2, "parse_calls": 2,
            "parse_rejected": 1, "parse_text_bytes": 70,
        })
    return base


def invocation(mode, elapsed):
    return {
        "schema": 1, "mode": mode, "elapsed_ms": elapsed,
        "files_total": 10, "files_with_candidates": 6, "files_with_parse_calls": 5,
        "parse_calls_hist": [5, 3, 2, 0, 0, 0, 0, 0],
        "parse_bytes_hist": [5, 2, 2, 1, 0, 0],
        "counters": counters(mode), "digest": "a" * 64, "grouped": None,
    }


def rounds():
    out = []
    for i in range(diag.MEASURED_ROUNDS):
        current = 100.0 + i
        out.append({
            "current": invocation("current", current),
            "without-memo": invocation("without-memo", current + 30.0),
            "without-prefilter": invocation("without-prefilter", current + 10.0),
            "fresh-parser-per-call": invocation("fresh-parser-per-call", current + 5.0),
        })
    return out


def warmup(elapsed=9999.0):
    # Deliberately absurd elapsed: warmup timing must never enter a statistic.
    return {mode: invocation(mode, elapsed) for mode in diag.MODES}


class ProtocolPins(unittest.TestCase):
    def setUp(self):
        self.protocol = json.loads((HERE / "protocol.json").read_text())

    def test_pinned_protocol_validates(self):
        # benchmark_approved is deliberately not pinned to a value here: the
        # separate run approval flips that one field in protocol.json alone,
        # and that flip commit must pass this suite unchanged. The locked
        # behaviour is proven on a synthetic copy below.
        diag.validate_protocol(self.protocol)
        self.assertIsInstance(self.protocol["benchmark_approved"], bool)
        self.assertEqual(self.protocol["measured_rounds"], 12)
        self.assertEqual(self.protocol["margin_ms"], 25)
        self.assertEqual(self.protocol["allowlist"], diag.ALLOWLIST)
        self.assertEqual(len(diag.ALLOWLIST), 12)
        self.assertEqual([c["name"] for c in self.protocol["corpora"]], diag.CORPORA_ORDER)

    def test_protocol_drift_fails_closed(self):
        for key, value in [
            ("measured_rounds", 9),
            ("warmup_rounds", 0),
            ("margin_ms", 12),
            ("quartile", "nearest-rank"),
            ("fork_base_sha", "0" * 40),
            ("modes", ["current"]),
        ]:
            drifted = copy.deepcopy(self.protocol)
            drifted[key] = value
            with self.assertRaises(diag.Invalid, msg=key):
                diag.validate_protocol(drifted)
        drifted = copy.deepcopy(self.protocol)
        drifted["corpora"][0]["sha256"] = "0" * 64
        with self.assertRaises(diag.Invalid):
            diag.validate_protocol(drifted)
        # Corpus traversal order is pinned: swapping the two corpora fails.
        drifted = copy.deepcopy(self.protocol)
        drifted["corpora"] = list(reversed(drifted["corpora"]))
        with self.assertRaises(diag.Invalid):
            diag.validate_protocol(drifted)
        # Allowlist is exact: missing, extra and reordered all fail.
        for mutate in (
            lambda a: a.pop(),
            lambda a: a.append("crates/codegraph-extract/src/extra.rs"),
            lambda a: a.reverse(),
        ):
            drifted = copy.deepcopy(self.protocol)
            mutate(drifted["allowlist"])
            with self.assertRaises(diag.Invalid):
                diag.validate_protocol(drifted)

    def test_locked_benchmark_refuses_to_run_and_flip_is_protocol_only(self):
        # Synthetic copies only: the real protocol.json stays as committed,
        # and flipping benchmark_approved there alone must be reachable --
        # a locked copy refuses (exit 3), a flipped copy still validates.
        with tempfile.TemporaryDirectory() as tmp:
            locked = copy.deepcopy(self.protocol)
            locked["benchmark_approved"] = False
            locked_path = Path(tmp) / "protocol.json"
            locked_path.write_text(json.dumps(locked))
            code = diag.main([
                "--protocol", str(locked_path),
                "--harness", "/nonexistent/macro_diag",
                "--corpus-root", "/nonexistent",
            ])
            self.assertEqual(code, 3)
            flipped = copy.deepcopy(self.protocol)
            flipped["benchmark_approved"] = True
            diag.validate_protocol(flipped)

    def test_allowlist_files_exist(self):
        for rel in self.protocol["allowlist"]:
            self.assertTrue((REPO / rel).is_file(), rel)


class Aggregation(unittest.TestCase):
    def test_latin_square_balances_positions(self):
        orders = diag.round_orders()
        self.assertEqual(len(orders), 12)
        for mode in diag.MODES:
            for position in range(4):
                self.assertEqual(sum(1 for order in orders if order[position] == mode), 3)

    def test_type7_quartiles(self):
        values = [1, 2, 3, 4]
        self.assertEqual(diag.quantile_type7(values, 0.5), 2.5)
        self.assertEqual(diag.quantile_type7(values, 0.25), 1.75)
        self.assertEqual(diag.quantile_type7(values, 0.75), 3.25)
        self.assertEqual(diag.quantile_type7([7], 0.75), 7.0)
        self.assertEqual(diag.quantile_type7(list(range(1, 13)), 0.5), 6.5)

    def test_invariants_accept_each_mode_and_catch_mutations(self):
        for mode in diag.MODES:
            diag.check_invariants(counters(mode), mode)
        mutated = counters("current")
        mutated["memo_hits"] += 1
        with self.assertRaises(diag.Invalid):
            diag.check_invariants(mutated, "current")
        with self.assertRaises(diag.Invalid):
            diag.check_invariants(counters("current"), "without-memo")
        mutated = counters("without-prefilter")
        mutated["prefilter_rejected"] = 1
        with self.assertRaises(diag.Invalid):
            diag.check_invariants(mutated, "without-prefilter")

    def test_aggregate_margin_is_paired_and_sequential(self):
        capture = invocation("current", 105.0)
        capture["grouped"] = {
            "captured_texts": 1, "captured_bytes": 60, "overflow": False,
            "reuse_median_ms": 12.0, "fresh_median_ms": 20.0,
            "reuse_passes": 17, "fresh_passes": 10, "verdicts_verified": True,
        }
        report = diag.aggregate(rounds(), capture)
        self.assertEqual(report["digest"], "a" * 64)
        self.assertTrue(report["modes"]["without-memo"]["margin_met"])
        self.assertEqual(report["modes"]["without-memo"]["paired_delta_ms"]["median"], 30.0)
        self.assertFalse(report["modes"]["without-prefilter"]["margin_met"])
        self.assertFalse(report["modes"]["fresh-parser-per-call"]["margin_met"])
        text = diag.render(report)
        self.assertIn("not a decision run", text)
        self.assertIn("necessary", text)
        self.assertNotIn(str(REPO), text)

    def test_aggregate_rejects_inequivalence(self):
        bad = rounds()
        bad[3]["without-memo"]["digest"] = "b" * 64
        with self.assertRaises(diag.Invalid):
            diag.aggregate(bad)
        bad = rounds()
        bad[0]["current"]["counters"]["parse_no_verdict"] = 1
        bad[0]["current"]["counters"]["parse_calls"] = 2
        with self.assertRaises(diag.Invalid):
            diag.aggregate(bad)
        bad = rounds()
        bad[5]["fresh-parser-per-call"]["counters"]["scans_run"] += 1
        with self.assertRaises(diag.Invalid):
            diag.aggregate(bad)
        with self.assertRaises(diag.Invalid):
            diag.aggregate(rounds()[:11])

    def test_warmup_joins_equivalence_but_never_the_timing(self):
        # Absurd warmup elapsed changes no statistic...
        report = diag.aggregate(rounds(), None, warmup())
        self.assertEqual(report["modes"]["current"]["elapsed_ms"]["median"], 105.5)
        self.assertEqual(report["modes"]["without-memo"]["paired_delta_ms"]["median"], 30.0)
        # ...but every warmup mutation of digest / no-verdict / grammar /
        # counters / files is caught, exactly as in a measured round.
        def mutated(mutate):
            bad = warmup()
            mutate(bad)
            return bad

        cases = [
            lambda w: w["without-memo"].update(digest="b" * 64),
            lambda w: w["current"]["counters"].update(parse_no_verdict=1, parse_calls=2),
            lambda w: w["current"]["counters"].update(
                grammar_unavailable=1, parse_calls=0, parse_accepted=0, memo_insertions=0),
            lambda w: w["fresh-parser-per-call"]["counters"].update(
                scans_run=w["fresh-parser-per-call"]["counters"]["scans_run"] + 1),
            lambda w: w["without-prefilter"].update(files_with_parse_calls=6),
            lambda w: w["current"].update(
                files_total=11, parse_calls_hist=[6, 3, 2, 0, 0, 0, 0, 0],
                parse_bytes_hist=[6, 2, 2, 1, 0, 0]),
        ]
        for mutate in cases:
            with self.assertRaises(diag.Invalid):
                diag.aggregate(rounds(), None, mutated(mutate))
        incomplete = warmup()
        del incomplete["current"]
        with self.assertRaises(diag.Invalid):
            diag.aggregate(rounds(), None, incomplete)

    def test_grouped_overflow_cancels_only_the_ceiling(self):
        capture = invocation("current", 105.0)
        capture["grouped"] = {"captured_texts": 9, "captured_bytes": diag.CAPTURE_MAX_BYTES + 1,
                              "overflow": True}
        report = diag.aggregate(rounds(), capture)
        self.assertIn("CANCELLED", diag.render(report))


class WorkflowIsolation(unittest.TestCase):
    def test_diagnostic_workflow_is_push_only_read_only_no_artifact(self):
        text = (REPO / ".github/workflows/index-diagnostics.yml").read_text()
        self.assertIn("branches: [diag/index-counters-ablation-c]", text)
        self.assertIn("contents: read", text)
        self.assertNotIn("upload-artifact", text)
        self.assertNotIn("workflow_dispatch", text)
        self.assertNotIn("pull_request:", text)
        self.assertIn("benchmark_approved", text)
        self.assertIn("never run while locked", text)
        # Changed files vs the fork base must equal the allowlist exactly,
        # asserted in both identity steps (default and diagnostics jobs).
        self.assertEqual(text.count("changed_set != allow_set"), 2)
        # Diagnostic builds restore the cache but never save into it, so a
        # feature-on artifact cannot leak into a decision build's cache.
        self.assertEqual(text.count("Swatinem/rust-cache@v2"), 3)
        self.assertEqual(text.count("\n          save-if: false"), 3)

    def test_index_profiling_disabled_on_this_branch_only(self):
        text = (REPO / ".github/workflows/index-profiling.yml").read_text()
        self.assertIn("DIAGNOSTIC BRANCH ONLY", text)
        self.assertIn("if: false", text)

    def test_feature_is_default_off_and_owned_by_extract(self):
        manifest = (REPO / "crates/codegraph-extract/Cargo.toml").read_text()
        self.assertIn("index-diagnostics = []", manifest)
        self.assertIn('required-features = ["index-diagnostics"]', manifest)
        self.assertNotIn("default = [", manifest)
        for other in (REPO / "crates").glob("*/Cargo.toml"):
            if other.parent.name == "codegraph-extract":
                continue
            self.assertNotIn("index-diagnostics", other.read_text(), str(other))

    def test_stub_pins_and_no_production_instrumentation(self):
        module = (REPO / "crates/codegraph-extract/src/macro_diag.rs").read_text()
        self.assertIn("pub(crate) const fn prefilter_enabled() -> bool {\n    true\n}", module)
        self.assertIn("pub(crate) const fn memo_enabled() -> bool {\n    true\n}", module)
        self.assertIn("pub(crate) const fn fresh_parser() -> bool {\n    false\n}", module)
        for forbidden in ("Atomic", "Instant::now", "std::env", "eprintln!", "println!"):
            self.assertNotIn(forbidden, module)
        rustlang = (REPO / "crates/codegraph-extract/src/rustlang.rs").read_text()
        self.assertIn("crate::macro_diag::bump", rustlang)
        self.assertIn("crate::macro_diag::prefilter_enabled()", rustlang)
        self.assertIn("crate::macro_diag::memo_enabled()", rustlang)
        self.assertIn("crate::macro_diag::fresh_parser()", rustlang)

    def test_green_evidence_and_benchmark_gating(self):
        text = (REPO / ".github/workflows/index-diagnostics.yml").read_text()
        # Pinned corpora + checksums verified before any measurement.
        self.assertIn("serde_json-1.0.145.crate", text)
        self.assertIn("402a6f66d8c709116cf22f558eab210f5a50187f702eb4d7e5ef38d9a7f1c79c", text)
        self.assertIn("tokio-1.53.1.crate", text)
        self.assertIn("202caea871b69668250d242070849eb495be178ed697a3e98aebce5bc81a0bed", text)
        self.assertIn("sha256sum -c -", text)
        # Feature graph + symbol evidence in CI.
        self.assertIn("cargo metadata --locked", text)
        self.assertIn("cargo tree --locked --workspace -e features -i codegraph-extract", text)
        self.assertIn("CARGO_PROFILE_RELEASE_STRIP=false", text)
        self.assertIn("nm -C", text)
        # Example symbol evidence names the library module, not the
        # example's own main; metadata resolve nodes are asserted present
        # (non-vacuous) with codegraph-extract among them.
        self.assertIn('grep -q "codegraph_extract::macro_diag"', text)
        self.assertIn("metadata resolve nodes missing or empty", text)
        self.assertIn("codegraph-extract absent from metadata resolve nodes", text)
        # The macro_diag name is shared by the example and the test
        # target; the metadata check must filter kind == ["example"]
        # while keeping the exact required-features assertion.
        self.assertIn('t.get("kind") == ["example"]', text)
        self.assertIn('example[0].get("required-features") != ["index-diagnostics"]', text)
        # Benchmark steps gated on the separate approval flag, twice.
        self.assertEqual(text.count("steps.protocol.outputs.benchmark_approved == 'true'"), 2)
        self.assertIn("index_diagnostics.py", text)
        # Identity / merge-base / allowlist asserted before measuring.
        self.assertIn("db730b244d69cce41a1a1e39e3b94843fe8c8149", text)
        self.assertIn("merge-base", text)
        self.assertIn("allowlist", text)


if __name__ == "__main__":
    unittest.main()
