# Binary size and memory budget

Status: approved. The budget tiers below were approved by the
owner on 20 December 2026. The CI ceilings are regression
ceilings derived from measurement.
Owner role: Engineering with Testing
Review date: 20 December 2026

## Measured baseline (18 December 2026)

Method: CI artifact from workflow `Rust PR`, run 50319185963, head
`c4856a20af87acab6ccc9c88263f947226e2b97b`. That head's tree
(`94bbf38d89f34cc873bed00b664c48c2849e2462`) is identical to the
`main` head tree at measurement time
(`ba7b1ed26a10ec1aabeb2b4341fa2274402dfa18`); `main` itself has no
push-triggered binary artifact. Size is deterministic (n=1);
compressed size is Python `gzip` level 9. Peak RSS is Linux
`ru_maxrss` of the child process, fresh wrapper per run.

| Item | Bytes | MiB |
| --- | ---: | ---: |
| Linux binary (`codegraphV-Linux` artifact) | 77,656,128 | 74.06 |
| Linux artifact zip | 20,584,566 | 19.63 |
| Linux binary, gzip level 9 | 20,024,401 | 19.10 |
| Windows binary (`codegraphV-Windows` artifact) | 82,558,464 | 78.73 |
| Windows artifact zip | 20,793,865 | 19.83 |

ELF section breakdown of the Linux binary: `.rodata` 45,232,377
bytes (58.2%), `.text` 27,673,378 (35.6%), `.eh_frame` 1,699,520
(2.2%), `.rela.dyn` 976,776 (1.3%) and `.gcc_except_table` 822,416
(1.1%). The binary is stripped of symbols, built with
`opt-level = 3`, fat LTO and one codegen unit, and links only
`libgcc_s`, `libm` and `libc` dynamically. Read-only data, not
code or symbols, is the majority: the bundled language grammars
and their parse tables dominate. Any serious size reduction is a
grammar packaging decision (fewer bundled grammars, compressed
tables, or on-demand grammar loading), not a compiler-flag tweak.

Peer context, for scale only: the tree-sitter CLI without bundled
grammars installs at roughly 12-17 MB, and a single-purpose Rust
search tool (ripgrep 16.0.0) at about 4.2 MB. Neither bundles
dozens of grammars plus a SQLite database engine, so the gap is
explained by scope; it is still large enough that download size
(about 19.6 MiB zipped) and install footprint deserve an explicit
budget rather than silent growth; that budget is recorded below.

## Measured peak memory (corpus-v1)

Corpus `corpus-v1` is generated deterministically by
`scripts/check_binary_budget.py`: 500 source files (125 each of
Python, TypeScript, Rust and Go), 1,092,710 source bytes, 10,500
symbols and 19,500 edges after indexing. Broad explore is the
query `process handler service flow`, whose terms occur in every
file.

| Operation | n | Peak RSS (KiB) | Median | Wall |
| --- | ---: | --- | ---: | --- |
| `init -y .` (fresh index) | 3 | 204,612 / 217,236 / 218,416 | 217,236 KiB (212.1 MiB) | 6.6-13.2 s on a contended host |
| Broad `explore` | 3 | 51,924 / 52,128 / 52,172 | 52,128 KiB (50.9 MiB) | 0.42-0.62 s |
| Exact-symbol `explore` | 1 | 28,140 | - | 0.015 s |
| `--version` | 1 | 12,776 | - | 0.009 s |

A fourth fresh index through the gate script measured 202,568 KiB
peak RSS and a broad-explore median of 50,204 KiB, consistent with
the table. The resulting index database is 15,622,144 bytes for
this corpus. Indexing 500 small files peaking above 200 MiB is the
number to watch: it is roughly 190 times the source size, so
larger real repositories need the same measurement before any
memory claim is made.

## Approved budget (owner decision, 20 December 2026)

| Tier | Value | Meaning |
| --- | ---: | --- |
| CI ceiling, Linux binary | 82 MiB (85,983,232 bytes) | Measured size plus about 11% headroom; growth past this fails CI until a new owner decision accepts it. |
| Target, Linux binary | 64 MiB | Needs a grammar packaging decision; not reachable by flags alone. |
| Stretch, Linux binary | 48 MiB | Needs compressed or on-demand grammar tables. |
| Gzip ceiling | 22 MiB (23,068,672 bytes) | Download-size guard, about 15% above the measured gzip size. |
| Index peak RSS ceiling, corpus-v1 | 320 MiB (327,680 KiB) | About 1.5x the measured median; catches order-of-magnitude regressions without flaking. |
| Broad-explore peak RSS ceiling, corpus-v1 | 96 MiB (98,304 KiB) | About 1.9x the measured median, median of 3 runs. |

All tiers above were approved by the owner on 20 December 2026.
Raising a ceiling in the same change that breaches it requires a
new owner decision stated in the pull request.

## CI gate

The Linux legs (x64 and arm64) of `.github/workflows/rust-pr.yml`
run, after the release build smoke:

```sh
python3 scripts/test_check_binary_budget.py
python3 scripts/check_binary_budget.py target/release/codegraphV \
  --max-bytes 85983232 --max-gzip-bytes 23068672 \
  --index-fixture --max-index-rss-kib 327680 \
  --max-explore-rss-kib 98304
```

Size and gzip checks are deterministic. RSS checks use wide
ceilings (and a median of three for explore), so runner noise
does not flake the gate. The script prints a JSON report with
every measured value, so each run also records the current
numbers. The fixture index adds roughly ten seconds to the job.
