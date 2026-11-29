# Baseline: codegraphV v0.0.13 before the upstream 1.6.4–1.6.5 port

These are the numbers later changes are compared against. They were taken on 2026-11-29 and
2026-11-30 (+08:00) on `main` at `e9dca5dc` (v0.0.13), before any of upstream
`e2af4146..a60b4120` was ported.

## How it was taken

- **Binary:** `cargo build --release --locked -p codegraph-cli` at `e9dca5dc`, rustc 1.99.0, with
  the workspace `Cargo.toml` profile unchanged.
- **Machine:** Windows 11 Pro, 12 logical CPUs, 16 GB RAM. 8.7 GB was free before the release
  build and 8.9 GB after the first benchmark.
- **Commands:**
  - `bench-v0.0.13-run1.json`: `CODEGRAPH_RUST_BIN=<that binary> python scripts/bench/bench.py
    --arms rust,rg --repos serde_json,tokio,codegraph --runs 3`, with `bench-v0.0.13-run1.md` as
    its printed tables.
  - `-run2.json` and `-run3.json`: the same command with `--arms rust`, run back to back.
- **What `bench.py` measures:**
  - The index once per repository per invocation (`bench.py:575-578`), so the three files give
    three index runs.
  - Each query in 3 runs after one warm-up. The `rust` arm runs `codegraphV explore "<query>"`
    (`bench.py:389-390`); answer tokens are the output's characters divided by 4.
  - CPU and commit for the whole process tree. Peak RSS is the largest working set of any one
    process in it.
- **Sources:**
  - `serde_json-1.0.145` and `tokio-1.53.1`, from the cargo registry.
  - `codegraph`, which is this repository at `592b255e`. `bench.py` extracts it with
    `git archive` from the `rev` that `scripts/bench/queries.json` pins, so the corpus does not
    change as the engine does. It is mostly TypeScript (1,173 `.ts`), then Rust (424 `.rs`), with
    some Svelte, Go, Dart, Python and C. The benchmark queries target only Rust and TypeScript
    symbols: each has 2–4 target symbols and names up to six names in its text.

## Numbers

### Index, three runs (lowest–highest)

| repo | files | nodes | edges | wall | CPU | peak RSS | peak commit |
|---|---|---|---|---|---|---|---|
| serde_json | 69 | 2,100 | 6,373 | 1.25–1.41 s | 1.77–1.94 s | 61–65 MB | 131–157 MB |
| tokio | 555 | 10,537 | 31,251 | 5.97–6.37 s | 10.73–10.84 s | 173–174 MB | 313–337 MB |
| codegraph | 1,878 | 52,331 | 192,959 | 40.5–43.9 s | 119.4–125.4 s | 1,416–1,432 MB | 1,590–1,611 MB |

Files, nodes and edges were identical in all three runs. Indexing `codegraph` uses about 2.9 of
the 12 cores on average.

### Explore queries

Recall and answer tokens were identical for every query in all three runs. Query wall time
varies, as shown.

| repo | queries | recall | median query wall | median answer tokens (chars/4) |
|---|---|---|---|---|
| serde_json | 11 | 1.00 | 48–51 ms | 795 |
| tokio | 11 | 0.95 | 55–61 ms | 1,932 |
| codegraph | 12 | 1.00 | 69–71 ms | 2,931 |

tokio's one miss is present at this baseline: `tk-06` (`TcpListener bind accept TcpStream
connect`) has recall 0.5. A later run that misses it again is not a regression.

## How later changes are judged against it (proposed)

These rules are a proposal for the owner. They reuse the gates that
`audit/2026-11-03-overall/production-plan.md` already proposes, applied to these numbers, and
add no new thresholds.

- **Comparator.** A later claim rebuilds `e9dca5dc` and the candidate on the same machine and runs
  both interleaved, as `audit/2026-11-03-overall/bench-before-after.md` did. Comparing against
  these numbers alone is not enough.
- **Samples.** At least seven interleaved samples per binary for the deterministic index and
  query timings, with raw variance reported (production-plan P01).
- **Latency and speed.** A regression is a reproducible slowdown of more than 10%; an improvement
  has to exceed the run-to-run variance (production-plan release gates). Across identical runs
  here the spread was about ±4% for `codegraph` and up to about ±6% for serde_json's 1.3 s index,
  so a single run cannot show either.
- **Memory.** Peak RSS for the same corpora is recorded with each comparison. The production-plan
  memory gate covers growth over a long session, not peak RSS, so a peak-RSS threshold is for the
  owner to set.
- **Recall and tokens.** Recall on any repository must not fall below this table. A token saving
  is accepted only at equal or higher recall and, for agent token claims, only after repeated
  paired agent runs (production-plan P06 and the Tokens gate).
- **CPU budget.** `python scripts/bench/gate_index.py <report> --cpu-budget tokio=13141
  --cpu-budget codegraph=138406` passes here, with only about 11% headroom for `codegraph`.
- **Open question for the owner.** Using more cores lowers wall time but can raise CPU time past
  that budget. Which of the two wins has not been decided.

## Limits

- **Coverage.** One machine and three repositories. The queries ask about Rust and TypeScript
  only, so they cannot show changes in how Python, PHP, Java, C#, Kotlin, Pascal or other
  languages resolve. Those ports are judged by their own fixtures and the parity tools.
- **One-symbol queries.** No query names a single symbol, so this benchmark cannot show the
  one-symbol explore answer.
- **Gate status.** The parity and explore gates were not run for this baseline, so nothing here
  says they were green at `e9dca5dc`.
- **Not measured here:** an agent's Read/Grep counts (measured by an agent A/B when explore
  changes are ported), sync time, and prompt-hook and daemon latency.
- **Ripgrep arm.** Not a valid comparison. `bench.py` rejects a query whose output differs between
  runs, and 29 of 34 ripgrep queries ended with "2 or 3 different outputs over 3 runs": all 12
  `codegraph` queries, 9 of 11 for tokio and 8 of 11 for serde_json. The likely cause is that
  ripgrep's multithreaded output order changes between runs; this was not confirmed. The rows are
  kept in `-run1.json`.
