"""Five paired fresh-index timings for serde_json and tokio, base vs head.

Temporary PR #201 evaluation harness. Copying is excluded; only `init .` wall
time is measured. Order alternates by pair: head/base, base/head, and so on.
"""
import argparse
import json
import shutil
import statistics
import subprocess
import time
from pathlib import Path

CORPORA = ("serde_json-1.0.145", "tokio-1.53.1")
SKIP = {".codegraphV", ".git", "node_modules"}


def fresh_copy(source: Path, dest: Path) -> None:
    if dest.exists():
        shutil.rmtree(dest)
    shutil.copytree(
        source,
        dest,
        ignore=lambda _dir, names: [name for name in names if name in SKIP],
    )


def time_index(binary: Path, source: Path, dest: Path) -> float:
    fresh_copy(source, dest)
    start = time.perf_counter()
    result = subprocess.run(
        [str(binary), "init", "."],
        cwd=dest,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        timeout=900,
    )
    elapsed = time.perf_counter() - start
    if result.returncode != 0:
        raise SystemExit(
            f"index failed binary={binary} corpus={source.name} exit={result.returncode}: "
            f"{result.stderr[-2000:]}"
        )
    return elapsed


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--base-bin", required=True)
    parser.add_argument("--head-bin", required=True)
    parser.add_argument("--corpus-root", required=True)
    parser.add_argument("--work", required=True)
    parser.add_argument("--out", required=True)
    args = parser.parse_args()

    binaries = {"base": Path(args.base_bin).resolve(), "head": Path(args.head_bin).resolve()}
    corpus_root = Path(args.corpus_root)
    work = Path(args.work)
    pairs = []
    for pair in range(1, 6):
        order = ("head", "base") if pair % 2 == 1 else ("base", "head")
        record = {"pair": pair, "order": list(order), "base": {}, "head": {}}
        for side in order:
            total = 0.0
            for corpus in CORPORA:
                dest = work / f"pair-{pair}" / side / corpus
                elapsed = time_index(binaries[side], corpus_root / corpus, dest)
                record[side][corpus] = elapsed
                total += elapsed
                print(f"pair={pair} side={side} corpus={corpus} wall_s={elapsed!r}", flush=True)
            record[side]["total_s"] = total
            print(f"pair={pair} side={side} total_s={total!r}", flush=True)
        pairs.append(record)

    base_totals = [p["base"]["total_s"] for p in pairs]
    head_totals = [p["head"]["total_s"] for p in pairs]
    base_median = statistics.median(base_totals)
    head_median = statistics.median(head_totals)
    ratio = head_median / base_median
    per_corpus = {}
    for corpus in CORPORA:
        b = statistics.median([p["base"][corpus] for p in pairs])
        h = statistics.median([p["head"][corpus] for p in pairs])
        per_corpus[corpus] = {"base_median_s": b, "head_median_s": h, "ratio": h / b}
    report = {
        "pairs": pairs,
        "base_totals_s": base_totals,
        "head_totals_s": head_totals,
        "base_median_total_s": base_median,
        "head_median_total_s": head_median,
        "ratio": ratio,
        "gate_ratio_le_1_05": "PASS" if ratio <= 1.05 else "FAIL",
        "per_corpus": per_corpus,
    }
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"base_median_total_s={base_median!r}")
    print(f"head_median_total_s={head_median!r}")
    print(f"index_ratio={ratio!r}")
    print(f"index_gate_ratio_le_1_05={report['gate_ratio_le_1_05']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
