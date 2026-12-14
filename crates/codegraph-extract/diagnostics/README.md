# Index diagnostics — PR #201 counters + ablation (DIAGNOSTIC ONLY, NEVER MERGE)

Branch `diag/index-counters-ablation-c`, forked exactly at
`db730b244d69cce41a1a1e39e3b94843fe8c8149` (the PR #201 head). This branch is
never merged, squashed or cherry-picked into #201; it is closed without merge
after the diagnostic. The #201 head and base must not move under it — if they
do, STOP, no silent rebase. `index-profiling` is disabled on this branch only
(job-level `if: false`), so no decision profiling run can fire from a
diagnostic head.

## What this measures

Where the remaining index cost of the macro-argument fallback sits after the
output-identical optimisation (prefilter, bounded memo, parser reuse), so the
next change — if any — is chosen from evidence. Counters are observation-only
thread-local `u64`s behind the default-off `index-diagnostics` feature of
`codegraph-extract` alone. Feature-off, every hook is a no-op and the mode
queries are pinned constants (prefilter `true`, memo `true`, fresh parser
`false`): one code flow, hooks const-eliminated, no atomics, no per-candidate
timers, no env, no logging, no diagnostic allocation on the production path.
No other crate may enable the feature, and a diagnostics build and a decision
build must never share one cargo invocation (feature unification).

Four ablation modes, each changing only the mechanism it names, each required
to keep references, output and the global refs digest identical to `current`:
`without-memo` (memo untouched), `without-prefilter` (delta is prefilter +
memo-population combined), `fresh-parser-per-call` (parser lifecycle only,
native grammar only). Precisely: without-prefilter admits the scan-empty
candidates the prefilter would have rejected, and the parse may accept them
— `parse_accepted`, memo population and `scans_run` may rise — but the scan
then emits nothing, so refs, output and digest stay identical; verdict
counters are not required to match for those candidates, while
`parse_no_verdict` and `grammar_unavailable` must still match exactly or the
run is INVALID. A mode that changes output is not a performance variant.

## Protocol (pinned in `protocol.json`, validated by the driver)

Runner `ubuntu-22.04`, release build, sequential harness over the pinned
public corpora serde_json-1.0.145 then tokio-1.53.1, in that pinned traversal
order (checksums verified before extraction; the diff allowlist is likewise
pinned to exactly 12 files, and the workflow asserts the changed-file set
equals it). One warmup round of all four modes, discarded for timing only;
then 12 measured rounds = 48 fresh-process invocations in Latin-square
rotation (three complete cycles), mode set once before extraction,
Hyndman–Fan Type 7 quartiles. No outlier removal, no rerun, no subset, no
statistic changed after numbers exist. Equivalence is mandatory every
invocation, warmup included (warmup elapsed times never enter a statistic):
one global refs digest across all modes, warmup and rounds, identical
`parse_no_verdict` and `grammar_unavailable`, counters and file counts
repeating exactly per mode, invariants holding per mode. Any failure is
INVALID — stop and return to the gate, no
replacement sample. Output is aggregate only: counters, histograms,
medians/spreads, one global digest; never source text, names, paths,
snippets or per-file digests. Captured post-memo texts stay in harness memory
for the grouped re-parse ceiling (64 MiB cap; overflow cancels that
measurement, never truncates it).

The triage margin is 25 ms of sequential extraction time for one complete
traversal of the pinned corpora, as the median paired delta (ablation mode
minus current, same round). Meeting it is a necessary condition for
nominating a candidate change, never sufficient, and never a gate pass: this
diagnostic is not a decision run and cannot declare the index-time gate or
its internal target met. Sequential time excludes resolve/store/commit and
the one-context memo runs hotter than per-worker index memo, so deltas are an
upper estimate of wall effect; any wall estimate is reported separately with
its assumptions. A real candidate still needs the full decision protocol
under a separate gate.

## Benchmark lock

While `benchmark_approved` in `protocol.json` is `false`, the benchmark is
locked. The workflow runs identity/allowlist checks, protocol unit tests,
default and feature tests, and (GREEN) feature-graph and symbol evidence
(the harness is built for symbol evidence only and never run) -- but no
corpus fetch and no measurement. GREEN is not permission to benchmark:
flipping the flag -- that one field in `protocol.json` alone -- is a
separate approval after that evidence is reviewed, and the driver itself
refuses to run while locked.

## RED → GREEN

RED: contract tests + feature scaffolding + zero-stub counters, hooks no-op,
benchmark locked; default build/test green, feature tests fail by assertion.
GREEN: counters + four modes + harness + workflow evidence; the same tests
pass with no assertion weakened, protocol unchanged. Neither push touches
the #201 head, the decision workflow's thresholds, the sync declaration, or
any held-out material.
