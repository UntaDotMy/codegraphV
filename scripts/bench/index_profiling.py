"""Paired index-time profiling: base build vs head build on pinned public corpora.

    python3 scripts/bench/index_profiling.py --base-bin BIN --head-bin BIN \
        --corpus serde_json=DIR --corpus tokio=DIR --pairs 9 [--summary FILE]

Protocol (the G6 index-time protocol, widened from 5 to >=9 pairs): each pair
indexes every corpus once with the base binary and once with the head binary.
Pair order alternates (base/head, head/base, ...) so thermal and cache drift
hit both arms. Every execution gets a fresh copy of the corpus (copy time
excluded) and therefore a fresh index; the copy is deleted afterwards. One
execution's time is the wall time of `init .` summed over all corpora.

Every pair counts: no selective rerun, no outlier removal, and a failed index
fails the whole run instead of producing a partial aggregate. Output is
aggregate only -- pair count, median totals, the ratio of medians, the median
per-pair ratio and the per-pair ratio spread (min, quartiles, max). Raw
per-pair times are never printed. Exit 1 when the ratio of medians exceeds
the 1.05 gate; 1.02 is reported as the internal target, not a second gate.
"""
import argparse
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

GATE = 1.05
TARGET = 1.02
MIN_PAIRS = 9
INDEX_DIR = ".codegraphV"
# Same exclusions as the xtask index gates (crates/xtask/src/corpus.rs GATE_SKIP).
SKIP = shutil.ignore_patterns(".git", INDEX_DIR, "node_modules")
# Same environment as xtask measure::ENV: no update check, no telemetry, so the
# network never enters a timing.
ENV = {"DO_NOT_TRACK": "1", "CODEGRAPHV_NO_UPDATE_CHECK": "1"}
TIMEOUT_S = 1800


def order_for_pair(pair_index):
    """Alternating arm order: even pairs base first, odd pairs head first."""
    return ("base", "head") if pair_index % 2 == 0 else ("head", "base")


def aggregate(pairs):
    """Aggregate [(base_total_s, head_total_s), ...] into the reported numbers."""
    if len(pairs) < MIN_PAIRS:
        raise ValueError(f"need at least {MIN_PAIRS} pairs, got {len(pairs)}")
    if any(base <= 0 or head <= 0 for base, head in pairs):
        raise ValueError("pair totals must be positive")
    median_base = statistics.median(base for base, _ in pairs)
    median_head = statistics.median(head for _, head in pairs)
    ratios = sorted(head / base for base, head in pairs)
    q1, _, q3 = statistics.quantiles(ratios, n=4, method="inclusive")
    return {
        "pairs": len(pairs),
        "median_base_s": median_base,
        "median_head_s": median_head,
        "ratio_of_medians": median_head / median_base,
        "median_pair_ratio": statistics.median(ratios),
        "pair_ratio_min": ratios[0],
        "pair_ratio_q1": q1,
        "pair_ratio_q3": q3,
        "pair_ratio_max": ratios[-1],
    }


def index_once(binary, corpus_dir, work_root):
    """Wall seconds for one fresh-copy, fresh-index `init .` of one corpus."""
    dest = Path(tempfile.mkdtemp(prefix="index-profiling-", dir=work_root)) / "tree"
    try:
        shutil.copytree(corpus_dir, dest, ignore=SKIP)
        start = time.perf_counter()
        proc = subprocess.run(
            [str(binary), "init", "."],
            cwd=dest,
            env={**os.environ, **ENV},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=TIMEOUT_S,
        )
        elapsed = time.perf_counter() - start
        if proc.returncode != 0:
            raise RuntimeError(f"index failed (exit {proc.returncode})")
        if not (dest / INDEX_DIR).is_dir():
            raise RuntimeError("index finished without creating the index directory")
        return elapsed
    finally:
        shutil.rmtree(dest.parent, ignore_errors=True)


def run_pairs(bins, corpora, pair_count, work_root):
    """All pairs, in alternating order; returns [(base_total, head_total), ...]."""
    pairs = []
    for i in range(pair_count):
        totals = {}
        for arm in order_for_pair(i):
            totals[arm] = sum(
                index_once(bins[arm], corpus_dir, work_root)
                for _, corpus_dir in corpora
            )
        pairs.append((totals["base"], totals["head"]))
    return pairs


def report_lines(result, corpus_names):
    ratio = result["ratio_of_medians"]
    gate = "PASS" if ratio <= GATE else "FAIL"
    target = "met" if ratio <= TARGET else "not met"
    return [
        f"Index profiling: {result['pairs']} alternating pairs over "
        f"{' + '.join(corpus_names)}, fresh copy and fresh index per execution, "
        "all pairs counted.",
        f"median base total: {result['median_base_s']:.3f} s",
        f"median head total: {result['median_head_s']:.3f} s",
        f"ratio of medians (head/base): {ratio:.4f} "
        f"(gate <= {GATE}: {gate}; internal target <= {TARGET}: {target})",
        f"median per-pair ratio: {result['median_pair_ratio']:.4f}",
        f"per-pair ratio spread: min {result['pair_ratio_min']:.4f}, "
        f"Q1 {result['pair_ratio_q1']:.4f}, Q3 {result['pair_ratio_q3']:.4f}, "
        f"max {result['pair_ratio_max']:.4f}",
    ]


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--base-bin", required=True)
    ap.add_argument("--head-bin", required=True)
    ap.add_argument("--corpus", action="append", required=True, metavar="NAME=DIR")
    ap.add_argument("--pairs", type=int, default=MIN_PAIRS)
    ap.add_argument("--summary", default="", help="append the report to this file too")
    args = ap.parse_args()

    if args.pairs < MIN_PAIRS:
        ap.error(f"--pairs must be at least {MIN_PAIRS}")
    bins = {"base": Path(args.base_bin), "head": Path(args.head_bin)}
    corpora = []
    for spec in args.corpus:
        name, _, path = spec.partition("=")
        if not name or not Path(path).is_dir():
            ap.error(f"--corpus {spec}: expected NAME=existing-directory")
        corpora.append((name, Path(path)))
    for arm, binary in bins.items():
        if not binary.is_file():
            ap.error(f"--{arm}-bin {binary}: not a file")

    with tempfile.TemporaryDirectory(prefix="index-profiling-") as work_root:
        pairs = run_pairs(bins, corpora, args.pairs, work_root)
    result = aggregate(pairs)
    lines = report_lines(result, [name for name, _ in corpora])
    print("\n".join(lines))
    if args.summary:
        with open(args.summary, "a", encoding="utf-8") as fh:
            fh.write("\n".join(lines) + "\n")
    return 0 if result["ratio_of_medians"] <= GATE else 1


if __name__ == "__main__":
    sys.exit(main())
