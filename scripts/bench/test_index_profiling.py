"""Unit tests for scripts/bench/index_profiling.py: python3 scripts/bench/test_index_profiling.py

Synthetic numbers only; no binary is built or run.
"""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import index_profiling as ip  # noqa: E402


class AlternatingOrder(unittest.TestCase):
    def test_nine_pairs_alternate_starting_with_base(self):
        orders = [ip.order_for_pair(i) for i in range(9)]
        self.assertEqual(
            orders,
            [("base", "head"), ("head", "base")] * 4 + [("base", "head")],
        )


class Aggregate(unittest.TestCase):
    def test_medians_ratio_and_spread(self):
        # Base totals 1..9 (median 5), head totals all 10% above base.
        pairs = [(float(b), b * 1.1) for b in range(1, 10)]
        result = ip.aggregate(pairs)
        self.assertEqual(result["pairs"], 9)
        self.assertAlmostEqual(result["median_base_s"], 5.0)
        self.assertAlmostEqual(result["median_head_s"], 5.5)
        self.assertAlmostEqual(result["ratio_of_medians"], 1.1)
        self.assertAlmostEqual(result["median_pair_ratio"], 1.1)
        self.assertAlmostEqual(result["pair_ratio_min"], 1.1)
        self.assertAlmostEqual(result["pair_ratio_max"], 1.1)

    def test_ratio_of_medians_is_not_median_of_ratios(self):
        pairs = [(1.0, 2.0)] + [(10.0, 10.0)] * 7 + [(100.0, 50.0)]
        result = ip.aggregate(pairs)
        self.assertAlmostEqual(result["median_base_s"], 10.0)
        self.assertAlmostEqual(result["median_head_s"], 10.0)
        self.assertAlmostEqual(result["ratio_of_medians"], 1.0)
        self.assertAlmostEqual(result["pair_ratio_min"], 0.5)
        self.assertAlmostEqual(result["pair_ratio_max"], 2.0)

    def test_even_pair_count_median_averages_middle_two(self):
        pairs = [(float(b), float(b)) for b in range(1, 11)]
        result = ip.aggregate(pairs)
        self.assertAlmostEqual(result["median_base_s"], 5.5)
        self.assertAlmostEqual(result["ratio_of_medians"], 1.0)

    def test_quartiles_inclusive(self):
        # Pair ratios 1.00, 1.01, ..., 1.08: Q1 1.02, median 1.04, Q3 1.06.
        pairs = [(100.0, 100.0 + i) for i in range(9)]
        result = ip.aggregate(pairs)
        self.assertAlmostEqual(result["pair_ratio_q1"], 1.02)
        self.assertAlmostEqual(result["median_pair_ratio"], 1.04)
        self.assertAlmostEqual(result["pair_ratio_q3"], 1.06)

    def test_too_few_pairs_rejected(self):
        with self.assertRaises(ValueError):
            ip.aggregate([(1.0, 1.0)] * 8)

    def test_non_positive_total_rejected(self):
        with self.assertRaises(ValueError):
            ip.aggregate([(1.0, 1.0)] * 8 + [(0.0, 1.0)])


class Report(unittest.TestCase):
    def test_gate_and_target_wording(self):
        result = ip.aggregate([(100.0, 103.0)] * 9)
        text = "\n".join(ip.report_lines(result, ["serde_json", "tokio"]))
        self.assertIn("9 alternating pairs", text)
        self.assertIn("ratio of medians (head/base): 1.0300", text)
        self.assertIn("gate <= 1.05: PASS", text)
        self.assertIn("internal target <= 1.02: not met", text)

    def test_above_gate_reports_fail(self):
        result = ip.aggregate([(100.0, 106.0)] * 9)
        text = "\n".join(ip.report_lines(result, ["serde_json", "tokio"]))
        self.assertIn("gate <= 1.05: FAIL", text)


if __name__ == "__main__":
    unittest.main()
