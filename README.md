<div align="center">

<h1>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo/lockup-dark-transparent.svg">
  <img alt="codegraphV" src="assets/logo/lockup-light.svg" width="320" height="68">
</picture>
</h1>

**A full rewrite in Rust of the original [CodeGraph](https://github.com/colbymchenry/codegraph) project.**
One native executable: indexer, CLI and MCP server. No Node.js, no npm, no telemetry.

Current release: **v0.0.16** (14 December 2026). Its release archives are x64 only:
Windows x64, macOS x64 (Intel) and Linux x64. From the next release, archives cover
Windows, macOS and Linux in both x64 and arm64 (see [Install](#install)).

<a href="https://github.com/UntaDotMy/codegraphV/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/UntaDotMy/codegraphV?label=release"></a>
<a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/github/license/UntaDotMy/codegraphV"></a>
<a href="CONTRIBUTORS.md"><img alt="50 contributors" src="https://img.shields.io/badge/contributors-50-blue"></a>

Windows · macOS · Linux

</div>

<p align="center">
  <a href="https://untadotmy.github.io/codegraphV/video/codegraphV.mp4">
    <img alt="Watch the 18-second silent codegraphV demo: callers, callees and impact answered from the index" src="assets/video/codegraphV-poster.png" width="960">
  </a>
</p>

> **Credit where it is due.** The original CodeGraph project
> ([colbymchenry/codegraph](https://github.com/colbymchenry/codegraph), MIT) supplied the ideas, the
> graph model, the MCP tools, the language extractors and the framework resolvers: all of it is
> the work of its author and contributors. This project ports that TypeScript engine to Rust line by line and checks the result
> against it: on the parity repos checked, the Rust engine builds the **same graph** (same files,
> nodes and edges) as the TypeScript engine it was ported from (v1.6.2). That parity result is
> not a claim of perfect retrieval accuracy on every repository; see
> [Accuracy limitation](#accuracy-limitation). If you want the original,
> with its website, npm package and browser viewer, use
> [colbymchenry/codegraph](https://github.com/colbymchenry/codegraph). The original README is
> kept at [`docs/upstream-README.md`](docs/upstream-README.md).

**Why the name codegraphV?** So it never collides with the original. Every name you see is
its own, and the two can be installed side by side:

| | the original | this rewrite |
|---|---|---|
| command | `codegraph` | `codegraphV` |
| MCP server and tools | `codegraph`, `codegraph_explore`, ... | `codegraphV`, `codegraphV_explore`, ... |
| per-project index | `.codegraph/` | `.codegraphV/` |
| settings and caches | `~/.codegraph` | `~/.codegraphV` |
| environment variables | `CODEGRAPH_*` | `CODEGRAPHV_*` |

A project's `codegraph.json` config file keeps its name, so one file serves both.

## What it does

codegraphV parses your code with tree-sitter and stores every symbol and every relation
between symbols (calls, imports, extends, implements, routes and more) in a local SQLite
database in `.codegraphV/`. AI coding agents (Claude Code, Cursor, Codex, opencode and others)
query it over MCP, so a question like "how does a login request reach the database?" is
answered by one `codegraphV_explore` call. Without it, the agent loops over grep and file reads.

Everything runs on your machine. The rewrite keeps:

- **The same MCP tools:** `codegraphV_explore`, `codegraphV_node`, `codegraphV_search`,
  `codegraphV_callers`, `codegraphV_callees`, `codegraphV_impact`, `codegraphV_files` and
  `codegraphV_status`, plus `codegraphV_context` (the CLI's `context`). All are listed by
  default; set `CODEGRAPHV_MCP_TOOLS` to a comma list (e.g. `explore,callers`) to list fewer.
  Discovery stays compact: with no default project every tool advertises `projectPath`
  and optional numeric/boolean types are omitted, while names, required arguments and
  enums stay; values are still validated by the server.
- **The same languages:** TypeScript, JavaScript, Python, Go, Rust, Java, C#, PHP, Ruby, C,
  C++, Objective-C, Swift, Kotlin, Scala, Dart, Svelte, Vue, Astro, Liquid, Pascal/Delphi,
  Lua, Luau, R, CFML, COBOL, VB.NET, Erlang, Solidity, Terraform, Nix, ArkTS and more.
- **The same framework resolvers:** Express, Next.js, Django, Rails, Laravel, Spring, FastAPI,
  React Native, SvelteKit, Nuxt and the rest.
- **The same dynamic-dispatch bridges** (callbacks, events, React re-renders).
- **The same agent installer** for Claude Code, Cursor, Codex, opencode, Gemini, Kiro,
  Hermes, Antigravity, GitHub Copilot, IBM Bob, Factory Droid, Windsurf, Qwen Code,
  DeepSeek Harness, Grok Build, Kimi Code, Qoder CLI and Pi; and new in codegraphV: Devin,
  Zed, Cline, Kilo Code, Amp, goose and Crush.
- **Automatic sync:** the index follows your edits while an agent session runs, and catches
  up on edits made while no session was running.
- **The Claude Code and Codex CLI prompt hook,** which adds codegraphV context to prompts that
  name indexed code. In Codex, review the new hook once with `/hooks` after installing.
- **The Claude Code search guard** (new in codegraphV): in an indexed project, a Grep, Glob
  or shell search for an indexed symbol is denied until the agent has asked codegraphV
  about it this session, and the denial names the exact `codegraphV_explore` call to make.
  A content search is denied only where the files it covers define or reference the symbol,
  and it passes in files a `codegraphV_explore` call named this session. Plain-text
  searches (quoted string literals and kebab-case words included), pipe filters, reads and
  edits always pass. `install` and every `upgrade` write it; `CODEGRAPHV_GUARD=0` in Claude
  Code's environment turns it off.
- **The update notice and `codegraphV upgrade`.**

## Install

**Windows (PowerShell):**

```powershell
irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex
```

**macOS / Linux:**

```bash
curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh
```

Both scripts download the release archive for your platform, check it against the release's
`SHA256SUMS`, verify its build-provenance attestation (below), and delete their temporary
files. The GitHub CLI (`gh`) is required for that verification.
From the next release, archives cover six platforms: Windows x64 and arm64, macOS
x64 (Intel) and arm64 (Apple Silicon), and Linux x64 and arm64, each built and
tested on a native runner. A release publishes only when all six archives are
present, and `SHA256SUMS` and the build-provenance attestation cover the complete
set. The installers select the archive for your exact platform and fail closed —
installing nothing — when the selected release has no archive or no single
`SHA256SUMS` entry for it, as v0.0.16 does not for arm64; until the next release,
arm64 machines build from source with `cargo build --release -p codegraph-cli`.
`codegraphV upgrade` likewise refuses a platform with no archive instead of
downloading another architecture's binary.
The Windows installer stages the replacement before switching executables and restores the
previous executable if activation fails.

- **Windows:** the binary goes in `%LOCALAPPDATA%\codegraphV\bin`, which is added to your user
  PATH.
- **macOS / Linux:** the binary goes in `~/.local/bin`.
- **Options:** set `CODEGRAPHV_VERSION` (for example `v0.0.16`) to pin a version, or
  `CODEGRAPHV_INSTALL_DIR` to pick the folder. `CODEGRAPHV_GH` names the GitHub CLI to
  verify with (default: `gh` on PATH).

**Verify provenance manually.** Release archives and `SHA256SUMS` carry a GitHub artifact
attestation (SLSA build provenance) created by the release workflow before publishing;
`SHA256SUMS` alone proves integrity, not origin. With the GitHub CLI, verify a downloaded
archive before installing it, pinning both the repository and the signer workflow:

```sh
gh attestation verify <file> -R UntaDotMy/codegraphV --signer-workflow UntaDotMy/codegraphV/.github/workflows/rust-release.yml
```

The installers enforce this themselves: after the checksum check and before extracting
anything, they run the same `gh attestation verify` command, pinned to this repository's
release workflow. Without `gh`, or when verification fails, nothing is installed (fail
closed) and any existing install is left untouched. The only way past is the explicit
override `CODEGRAPHV_SKIP_ATTESTATION=1`, which prints a warning and still checks
`SHA256SUMS`; use it only when provenance cannot be verified and the risk is accepted
deliberately. Because `codegraphV upgrade` and auto-upgrade re-run the same installer,
they inherit the same gate: on a machine without `gh`, upgrades stop until `gh` is
installed or the override is set in the environment.

Then connect your agents and index a project:

```bash
codegraphV install          # detects your agents and writes their MCP config (asks first)
cd your-project
codegraphV init             # builds .codegraphV/ for this project
```

Restart the agent once after `codegraphV install`. New projects only need `codegraphV init`.

With Codex CLI chosen, `codegraphV install` also offers the prompt hook: it adds one
`UserPromptSubmit` entry to `$CODEX_HOME/hooks.json` (default `~/.codex/hooks.json`), or
`.codex/hooks.json` for a local install, which Codex applies only in a trusted project. Codex
runs a new hook only after you review it: open Codex, type `/hooks` and trust the CodeGraphV
prompt hook. Your other Codex hooks are kept, an entry already there is never rewritten, and
`codegraphV uninstall` removes only this one. Upgrading does not add it; run
`codegraphV install` again to be asked. If this layer's hooks are declared in `config.toml`,
no `hooks.json` is created beside them (Codex warns when a layer uses both);
`codegraphV install --print-config codex` shows the entry to add there by hand.

## Coming from the original codegraph

Install codegraphV as above, then run:

```bash
codegraphV migrate --dry-run   # show what would change
codegraphV migrate             # do it (asks first; --yes skips the question)
```

`migrate` works for the npm package (`@colbymchenry/codegraph`) and for this fork's v0.0.1,
which was still called `codegraph`. It does four things:

1. **Agents:** in every agent's config it removes the original's entries (its MCP server,
   tool permission, prompt hook and instructions block) and writes codegraphV's, including
   Claude Code's and Codex CLI's prompt hooks. Each file it changes is backed up first to
   `~/.codegraphV/migrate-backup/`.
2. **Indexes:** it moves each project's `.codegraph/` to `.codegraphV/` — the current folder,
   every project Claude Code knows, and any folder you name with `--path`. Nothing is
   re-indexed. A project that already has `.codegraphV/` keeps it.
3. **The original's program:** it removes the npm package, or v0.0.1's binary and its PATH
   entry.
4. **The original's settings:** it removes `~/.codegraph`.

On this fork's v0.0.1, `codegraph upgrade` does all of this for you: it installs codegraphV
and runs `codegraphV migrate --yes`. It then reports that `codegraph` was not updated. That is
expected, because codegraphV replaced it.

If an agent session still has an index or the old binary open, `migrate` says so; close the
session and run `codegraphV migrate` again to finish. Running it again is always safe.

If `.codegraphV/` already exists, migration checks that it contains a healthy, completed
index before removing `.codegraph/`. An empty, damaged or unfinished destination keeps
both folders and prints recovery instructions. Resolve any reported failure and retry;
the original program and settings stay installed until the agents and indexes migrate
successfully, and each retry saves configuration backups in a separate folder.

### Copy-paste prompts for your agent

Paste one of these into Claude Code, Cursor, Codex or any agent that can run shell commands.
The agent does the work and reports back.

**Install**

```text
Install codegraphV (https://github.com/UntaDotMy/codegraphV) for me:
1. On Windows run in PowerShell: irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex
   On macOS/Linux run: curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh
2. Run `codegraphV --version` (open a new shell if it is not found yet) and show me the output.
3. Run `codegraphV install --yes` to connect my coding agents, and show me which config files it changed.
4. In this project, run `codegraphV init` and then `codegraphV status`.
Tell me to restart my agent when you are done. Do not change anything else.
```

**Migrate from the original codegraph**

```text
Move me from the original codegraph to codegraphV (https://github.com/UntaDotMy/codegraphV):
1. If `codegraphV --version` fails, install it first. On Windows run in PowerShell:
   irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex
   On macOS/Linux run: curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh
   (open a new shell if `codegraphV` is not found yet).
2. Run `codegraphV migrate --dry-run` and show me the plan.
3. Run `codegraphV migrate --yes` and show me its output.
Tell me to restart my agent, and that if it said something was in use, I should run
`codegraphV migrate` once more after the restart. Do not change anything else.
```

**Upgrade**

```text
Upgrade my codegraphV: run `codegraphV upgrade --check` and show me the result. If an update is
available, run `codegraphV upgrade`, then `codegraphV --version`, and tell me whether it says a
re-index is needed (if it does, run `codegraphV index` in this project). Tell me to restart my
agent afterwards. Do not change anything else.
```

**Uninstall**

```text
Uninstall codegraphV from this machine: run `codegraphV uninstall --yes` and show me its output
(it removes the codegraphV entries from my agents' config files and then removes the codegraphV
binary). Do not delete any .codegraphV/ folders unless I ask; if I want an index gone, it is
`codegraphV uninit` inside that project. Tell me to restart my agent afterwards.
```

### Upgrade and uninstall yourself

```bash
codegraphV upgrade              # latest release (re-runs the installer script, then refreshes agent config)
codegraphV upgrade v0.0.16      # a specific version
codegraphV upgrade --check      # only report whether an update exists

codegraphV uninstall            # remove agent config, then the codegraphV binary and its PATH entry
codegraphV uninstall --keep-cli # remove agent config only
codegraphV uninit               # inside a project: delete its .codegraphV/ index
```

While an MCP session runs, the server checks GitHub at most once a day for a newer release
and tells the agent when one exists. It does not upgrade by itself unless
`CODEGRAPHV_AUTO_UPGRADE=1` is set (opt-in seamless auto-upgrade). Turn the check off with
`CODEGRAPHV_NO_UPDATE_CHECK=1` (or `DO_NOT_TRACK=1`). The installer keeps the previous
binary as `codegraphV.prev`; `codegraphV upgrade --rollback` restores that verified
previous binary and stops auto-upgrade reinstalling the version rolled back from.

An upgrade does not end open agent sessions. Each session's MCP process keeps its connection to
the agent; the project's daemon notices the new binary and leaves between two requests (after a
running full sync, waiting at most 5 minutes for it), and the session moves to the new binary's
daemon with its `initialize` replayed and its unanswered requests sent there. The installer
writes the sha256 of the binary it checked against the release's `SHA256SUMS` to
`codegraphV.sha256` beside it; when that file changed, the daemon moves only to a binary with that
sha256. A binary copied in by hand, with the file unchanged, is taken as before. The daemon of
the version you upgrade from does the check, so upgrading from a release without it moves
sessions without the check.

## Accuracy limitation

Retrieval accuracy is **below the project's 1.0 gate**. The latest measured
figures available for this audit are recall **0.7262**, precision **0.7993**
and completeness **0.7632**. codegraphV therefore does not claim perfect or
1.0 accuracy: answers can miss relevant symbols or edges, and important
conclusions should be checked against the source. Proven bindings such as
a name destructured from a namespace import (`const { helper } = NS`) link
to the exported member they name; ambiguous or unproven bindings abstain.
The older benchmark tables below measure narrower questions on named repositories and releases; a
recall of 1.00 in one of those tables is not the current accuracy-gate result.

In native Astro indexing, a `<script>`-shaped string inside a recognized
`---` frontmatter fence is not a browser script. The markup scan starts after
the fence and reports positions in the original file. Tag-like text within
the markup itself is a separate case.

## Benchmarks

Every number below was produced by a script in this repository, and each section names the script
that reproduces it. Ground truth is always found from source text, never from either index. Where a
table is from an older release it says so — these figures are not re-measured on every release.

### Answering questions: Rust vs TypeScript vs ripgrep

[`scripts/bench/bench.py`](scripts/bench/bench.py) · measured 2026-10-26 with **v0.0.2**
([raw results](docs/benchmarks/rust-v0.0.2/report.md), [v0.0.1's](docs/benchmarks/rust-v0.0.1/report.md))

- **Machine:** Windows 11, AMD Ryzen 5 2600 (6 cores / 12 threads), 16 GB RAM.
- **Engines:** the Rust engine, the TypeScript engine it was ported from (v1.6.2), and a
  ripgrep-and-read baseline that models an agent without codegraph.
- **Inputs:** each engine indexes its own copy. "this repo" is pinned to commit `592b255e`.

| repo | engine | queries | recall | time | peak memory | est. output tokens |
|---|---|---|---|---|---|---|
| serde_json | **Rust** | 11 | **1.00** | **37 ms** | 12 MB | **696** |
| serde_json | TypeScript | 11 | 0.94 | 1039 ms | 190 MB | 3367 |
| serde_json | rg + read | 11 | 0.88 | 94 ms | 8 MB | 28970 |
| tokio | **Rust** | 11 | **0.92** | **48 ms** | 20 MB | **2433** |
| tokio | TypeScript | 11 | 0.80 | 1175 ms | 211 MB | 6239 |
| tokio | rg + read | 11 | 0.39 | 215 ms | 8 MB | 58016 |
| this repo | **Rust** | 12 | **1.00** | **53 ms** | 26 MB | **2632** |
| this repo | TypeScript | 12 | 0.74 | 1949 ms | 332 MB | 6235 |
| this repo | rg + read | 12 | 0.51 | 462 ms | 33 MB | 52987 |

- **recall:** the share of each query's target definitions whose source is in the answer.
- **est. output tokens:** response characters ÷ 4. A size estimate, not a provider tokenizer count
  and not whole-session usage.
- **time:** includes process start-up. Each CLI query is a new process, so most of the TypeScript
  time is Node start-up. A long-running MCP server pays that once.
- **Why recall differs:** both engines build the same graph, but the explore *renderer* is written to
  its own design rather than copied, so these columns compare renderers, not graphs.
- **The rg + read row varies between runs** (tokio was 0.64 in v0.0.1's run) because ripgrep searches
  in parallel and its capped output order is not fixed. A later `fix(bench)` pinned the sampled
  block; the v0.0.2 report predates that fix.

### Indexing a project from scratch

[`scripts/bench/bench.py`](scripts/bench/bench.py) · measured 2026-10-26 with **v0.0.2**

| repo | files | engine | wall time | CPU time | avg cores | peak memory |
|---|---|---|---|---|---|---|
| serde_json | 69 | **Rust** | **1.1 s** | 1.6 s | 1.4 | **68 MB** |
| serde_json | 69 | TypeScript | 4.1 s | 9.5 s | 2.3 | 480 MB |
| tokio | 555 | **Rust** | **5.2 s** | 7.9 s | 1.5 | **175 MB** |
| tokio | 555 | TypeScript | 15.3 s | 46.2 s | 3.0 | 1110 MB |
| codegraph (this repo) | 1878 | **Rust** | **30.9 s** | 120.5 s | 3.9 | **2126 MB** |
| codegraph (this repo) | 1878 | TypeScript | 51.0 s | 225.7 s | 4.4 | 3976 MB |

Both engines produced identical node and edge counts on every row (2100/6135, 9934/25384 and
49367/180304).

### Index speed between releases

Measured with the former `scripts/bench/index_speed.py` · median of 3 interleaved runs · now
`cargo xtask index-speed`

- **v0.0.1 → v0.0.2:** on this repo, 54.7 s → 30.8 s with a byte-identical graph. v0.0.2 resolves
  references and runs synthesis on every core, and reads SQLite inside one transaction per unit of
  work instead of re-taking its lock per statement.

### Efficiency between releases

Measured with the former `scripts/bench/efficiency_gate.py` · median of 3 interleaved runs · now
`cargo xtask efficiency-gate`

- **v0.0.2 → v0.0.3:** on this repo (pinned to `014ac5c0`, files over 1 MB skipped so both builds
  index the same files): 30.2 s vs 30.7 s, **88.7 vs 118.6 CPU-seconds (−25%)**, **1.8 vs 3.4 GB
  peak (−47%)**, identical graph. From not copying each file per `super` call, a JIT stack that
  starts at one page instead of 32 KB for each of thousands of compiled regexes, byte-limited
  resolver caches, and one resolve worker per physical core instead of per hardware thread.

### Memory on large inputs

Measured with the former `scripts/bench/memory_budget_gate.py` · now `cargo xtask memory-budget`

- Several generated files up to the 10 MB limit index without blowing up memory.
- Parsing holds at most about 12 MB of source at a time. A graph of two million symbols (12
  generated 8 MB files) still peaks near 1.5 GB during the synthesis passes; those files parse one
  after the other. Lower `CODEGRAPHV_MAX_FILE_MB` to skip such files.

### Graph parity with the TypeScript engine

These are correctness gates, not speed measurements — did the Rust engine build the *same* graph?

| script | what it checks |
|---|---|
| [`scripts/bench/lang_parity.py`](scripts/bench/lang_parity.py) | Indexes one repo with both engines and diffs the graphs; exits non-zero on any difference. Run per language. |
| `cargo xtask verify-identical` | Indexes the bench repos fresh and diffs each against a baseline index. |
| [`scripts/bench/compare_index.py`](scripts/bench/compare_index.py) | Diffs two `codegraph.db` files as multisets of nodes, edges and unresolved refs. |
| [`crates/codegraph-cli/tests/languages.rs`](crates/codegraph-cli/tests/languages.rs) | One sample file per README language; fails if any yields no symbols. |

### Extraction and retrieval gates

| script | what it checks |
|---|---|
| [`scripts/rust-golden/verify.mjs`](scripts/rust-golden/verify.mjs) | Rust↔TS graph parity with a one-directional divergence class: a Rust file may *gain* rows from an unwrapped macro body, never lose or change one. |
| [`scripts/bench/gate_explore.py`](scripts/bench/gate_explore.py) | Gates a bench report's explore numbers: Rust recall and token use against TypeScript. |
| [`scripts/bench/gate_index.py`](scripts/bench/gate_index.py) | Gates a bench report's index numbers: Rust no slower than TS, CPU within budget. |
| [`crates/codegraph-cli/tests/autosync.rs`](crates/codegraph-cli/tests/autosync.rs) | End-to-end: the MCP server keeps the graph in sync with file edits. |

### Agent A/B — does an agent actually do better?

[`scripts/agent-eval/`](scripts/agent-eval/) · the harness that measures retrieval *from the agent's
side*, rather than from the CLI

Deterministic probes measure what a command prints. They cannot measure whether that output let an
agent stop reading. These harnesses run a real agent twice — with and without codegraphV, or against
two builds — and score the transcript. Entry point:
[`docs/benchmarks/agent-eval-feedback-metrics.md`](docs/benchmarks/agent-eval-feedback-metrics.md).

| metric | the question it answers |
|---|---|
| **Residual context occupancy** | How many tokens the arm's retrieval still occupies when the run ends — the headroom every following turn works in. |
| **Explore sufficiency** | Was the response *enough*? Read from what the agent did next: explored again, read a file, or answered. |
| **Explore allocation** | What share of the returned bytes did the final answer actually cite. |

| harness | compares |
|---|---|
| [`ab-new-vs-baseline.sh`](scripts/agent-eval/ab-new-vs-baseline.sh) | Two codegraphV builds on one question (the main A/B). |
| [`ab-rust-builds.sh`](scripts/agent-eval/ab-rust-builds.sh) | The same, for two Rust binaries — each arm indexes with *its own* binary and serves it as the MCP server, with a daemon pre-warmed per arm. |
| [`run-all.sh`](scripts/agent-eval/run-all.sh) | with codegraphV vs without. |
| [`ab-sufficiency.sh`](scripts/agent-eval/ab-sufficiency.sh), [`ab-impl.sh`](scripts/agent-eval/ab-impl.sh), [`ab-adoption.sh`](scripts/agent-eval/ab-adoption.sh), [`ab-hook.sh`](scripts/agent-eval/ab-hook.sh) | Purpose-built arms (sufficiency, implementation, adoption, hook). |

`cargo xtask parse-run` scores a transcript; `cargo xtask compare-arms` prints the side-by-side table;
`cargo xtask parse-session` scores an interactive session. The runners need cargo: they build xtask
in release on first use (`scripts/agent-eval/xtask.sh`). `ab-hook.sh` and `ab-new-vs-baseline.sh`
also need Node, for the TypeScript reference build they compare.

### Audit reports

| date | baseline → release | what it covers |
|---|---|---|
| [2026-10-30](docs/benchmarks/audit-2026-10-30/report.md) | `c645adc0` | Reliability: SQLite WAL fix, Windows installer recovery, migration safety, query cost. |
| [2026-11-03](docs/benchmarks/audit-2026-11-03/report.md) | v0.0.8 → v0.0.9 | All 16 crates, retrieval, search, graph accuracy, components, protocol recovery, locking. Its [upstream ledger](docs/benchmarks/audit-2026-11-03/upstream.json) marks every reviewed upstream commit ported, partial, native, reference-only or pending. |

The audit is explicit that it does not certify every function, and the broad parity checkpoint is
deliberately not advanced on its own.

### Where Rust is not better

- **Indexing a very large repo uses more memory than v0.0.1 did.** On this repo (2,053 files) the
  peak with v0.0.12 is about 1.6 GB, against 1.1 GB for v0.0.1 (and 4.0 GB for TypeScript). Lower
  `CODEGRAPHV_RESOLVE_WORKERS` and `CODEGRAPHV_PARSE_WORKERS` to trade speed for memory.
- **The binary is large:** about 77 MB on Windows, because tree-sitter grammars for every language
  are compiled in, plus a WebAssembly runtime for some grammars. Shrinking it is open work.
- **Fewer surfaces than the original:** no npm package, no JavaScript library API and no browser
  viewer; `codegraphV init` does not yet offer to index the other repositories it finds under
  the folder.
- **This is an early release.** Parity was checked on serde_json, tokio, this repo and one public
  repo for each of 15 languages, plus the workspace test suite. That is a lot of code, but not every
  repo in the world: if the two engines disagree on your code, that is a bug — please open an issue
  with the repo.

## How it stays in sync

- **During a session:** the MCP server watches the project (native file events on Windows,
  macOS and Linux) and re-indexes the files you change.
- **Between sessions:** when a session starts, it first catches up on edits made while no
  session was running, so the first answer is already current.
- **Several sessions on one project:** they share one background server per project
  (`codegraphV daemon` shows or stops it). It exits on its own once no session uses it,
  and also once the project folder it serves has been gone for 30 seconds (checked every
  5 seconds), so a removed worktree does not keep its watcher and index alive; a folder
  back inside that grace period keeps it running.
- **When the agent goes away:** its server notices within about 5 seconds and exits, even if
  the agent was killed or something else still holds its input open.
- **Turning it off:** set `CODEGRAPHV_NO_WATCH=1`, then run `codegraphV sync` by hand.
- **The CLI:** `query`, `explore`, `node`, `callers`, `callees` and `impact` check for
  changed files and auto-sync (blocking) before answering when the index is stale.
  `CODEGRAPHV_NO_AUTO_SYNC=1` opts out and prints a stale-answer warning instead; a
  failed auto-sync also warns rather than answering silently from a stale index.
  `files` and `status` stay read-only and report the index as it is (`status` reports
  staleness); `context`, `affected`, `implementations` and `cycles` also read the index
  as it is, so run `codegraphV sync` first when those must include recent edits and no
  agent session is keeping the index current.

## CLI

```
codegraphV init [path]          index a project            codegraphV status      index status
codegraphV index / sync         rebuild / reconcile        codegraphV explore "<symbols or question>"
codegraphV query <name>         search symbols             codegraphV node <symbol>
codegraphV callers|callees <s>  relations                  codegraphV impact <symbol>
codegraphV affected <files…>    files affected by a change codegraphV context "<task>"
codegraphV implementations <t>  types implementing t       codegraphV cycles [path]   circular imports (exit 1)
codegraphV files                list tracked files         codegraphV uninit   delete the index
codegraphV install / uninstall  agent config               codegraphV upgrade [version] [--check]
codegraphV serve --mcp          the MCP server agents run  codegraphV daemon [--stop]
codegraphV migrate              move over from the original codegraph
codegraphV unlock               remove a stale lock        codegraphV version  print the version
```

`codegraphV <command> --help` lists each command's options, and the
[CLI page](https://untadotmy.github.io/codegraphV/reference/cli/) has them all, with the exit codes.

`query`, `callers`, `callees`, `impact` and `explore` also accept `--exact`,
which prints compact labelled facts instead of prose: a `!exact` header,
`S` symbol and `E` edge assertions, `P[...]` path assertions, and
`~`-prefixed context lines that assert nothing. In exact mode a function
handed on as a value is registration context, not dispatch: it is never
asserted as a call, never listed as a call site and never extends impact
depth, and a synthesized hop without proven function-value identity stays
context. A unique same-file `this.member` registration records proven
identity, so its matched dispatch hop is asserted; other registrations
stay context. Relation rows and same-name representatives order direct calls
before proven function values before other references, before any limit
applies. Exact `explore` resolves exact-name symbols anywhere in a long
question and asserts the shortest recorded call/instantiation path between a
named pair; exact relation commands default to a limit of 100 rather than
the human surface's 20. For MCP, `CODEGRAPHV_MCP_EXACT=1` selects an exact
session profile in which `search`, `callers`, `callees`, `impact` and
`explore` answer in the same compact grammar without changing the advertised
tool schema; the default MCP surface stays human-readable.

`query`, `callers` and `callees` page with `--limit` plus `--offset`
(default 0), as do the MCP `codegraphV_search`, `codegraphV_callers` and
`codegraphV_callees` tools with `limit` plus `offset`: a truncated text
answer names the exact next offset (`Showing 1-100 of 106; pass offset 100
for the next page.`), relation JSON carries `offset` and `nextOffset`, and
non-test caller/callee rows sort before test rows within each relation
rank. `files` and `impact` have no `limit`, so no `offset`: narrow them
with path/pattern/max-depth and file/depth.

## Getting useful answers from your agent

Start with `codegraphV_explore` and name the symbols or files you need. For a call path,
name both ends in one query, such as `loginUser createSession`. Include a file path when
several definitions share a name. Returned source has line numbers and can be used to edit.

When source does not fit, follow the returned continuation arguments. Exact ranges such
as `src/auth.ts:40-90` return those lines even if they were shown earlier. Oversized lines
come with character pages and a source hash that detects edits between pages.

| Symptom | Next step |
|---|---|
| The agent cannot see `codegraphV_explore` after installation | Restart the agent once and check its MCP server status; `codegraphV install --print-config codex` shows the expected Codex configuration (replace `codex` with your agent's target name). |
| The server has no default project, or you are working in a monorepo | Pass `projectPath` for the indexed project; indexing a different project is a separate choice. |
| A recent CLI answer is stale | `query`/`explore`/`node`/`callers`/`callees`/`impact` auto-sync first unless `CODEGRAPHV_NO_AUTO_SYNC=1`; for `files`/`status`/`context`/`affected`/`implementations`/`cycles`, run `codegraphV sync` in that project. The MCP server follows edits while a session is running. |
| A query has no matches | Use an exact symbol name or indexed file path; matching is lexical, and does not require an embedding service. |
| Migration reports a damaged or unfinished destination | Keep both folders, move the destination aside as directed, then rerun `codegraphV migrate`. |

## Configuration

| variable | effect |
|---|---|
| `CODEGRAPHV_NO_UPDATE_CHECK=1` / `DO_NOT_TRACK=1` | no daily release check |
| `CODEGRAPHV_NO_PROMPT_HOOK=1` or `CODEGRAPHV_PROMPT_HOOK=0` | the Claude Code / Codex CLI prompt hook prints nothing |
| `CODEGRAPHV_WATCH_DEBOUNCE_MS` | file-watcher quiet window in ms (default 2000, accepted 100–60000; other values keep the default) |
| `CODEGRAPHV_GUARD=0` | the Claude search guard allows everything |
| `CODEGRAPHV_NO_WATCH=1` | no file watching in MCP sessions |
| `CODEGRAPHV_DAEMON=0` | each session runs its own server instead of the shared one |
| `CODEGRAPHV_DAEMON_ROOT_CHECK_MS` | how often (ms) a daemon checks its project folder is still there (default 5000, `0` = never, capped at a day) |
| `CODEGRAPHV_DAEMON_ROOT_GRACE_MS` | how long (ms) the project must stay gone before its daemon exits (default 30000, capped at a day) |
| `CODEGRAPHV_PPID_POLL_MS` | how often (ms) a server checks that its agent is still there (default 5000, `0` = never) |
| `CODEGRAPHV_DIR` | the per-project folder name (default `.codegraphV`) |
| `CODEGRAPHV_PARSE_WORKERS` / `CODEGRAPHV_RESOLVE_WORKERS` | thread counts for indexing (default: parsing uses every hardware thread, resolving one per physical core) |
| `CODEGRAPHV_MAX_FILE_MB` | largest source file indexed, in MB (default 10, `0` = no limit) |
| `CODEGRAPHV_PARSE_TIMEOUT_MS` | how long one file may parse before it is recorded as a parse error, in ms (default 10000, plus as much again per MiB of source; `0` = no limit) |
| `CODEGRAPHV_RESOLVER_CACHE_MB` | file text each resolve worker may cache, in MB (default 8) |
| `CODEGRAPHV_SYNTH_CACHE_SIZE` | entries each synthesis pass thread may hold per resolver cache (default 100, at most `CODEGRAPHV_RESOLVER_CACHE_SIZE`, default 5000) |
| `CODEGRAPHV_INSTALL_DIR`, `CODEGRAPHV_VERSION` | install-script / upgrade location and version |
| `CODEGRAPHV_MCP_TOOLS` | comma list of MCP tools to list (default: all nine) |
| `CODEGRAPHV_MCP_EXACT=1` | exact MCP session profile for search/callers/callees/impact/explore |
| `CODEGRAPHV_NO_AUTO_SYNC=1` | CLI reads warn about staleness instead of auto-syncing first |
| `CODEGRAPHV_AUTO_UPGRADE=1` | opt-in seamless auto-upgrade in a running server |
| `CODEGRAPHV_PROMPT_HOOK_TIMEOUT_MS` | Claude prompt-hook budget in ms (100-5000) |
| `CODEGRAPHV_GH`, `CODEGRAPHV_SKIP_ATTESTATION=1` | the GitHub CLI that verifies a download, and the override that installs without that check (see [Install](#install)) |
| `CODEGRAPHV_NO_INSTALL_REFRESH=1` | `upgrade` leaves the agents' configuration as it is |
| `CODEGRAPHV_CATCHUP_GATE_TIMEOUT_MS` | how long (ms) the first answer of a session waits for edits made while no session ran; after that they are read in the background (default 3000, `0` = always wait) |
| `CODEGRAPHV_PROJECT_IDLE_TIMEOUT_MS` | how long (ms) another project opened with `projectPath` stays open unused (default 600000, `0` = for the whole session) |
| `CODEGRAPHV_SYNTH_MIN_INTERVAL_MS` | the least time (ms) between two whole-graph passes for dynamic calls while files keep changing (1000 to 86400000; default: no least time) |
| `CODEGRAPHV_FORCE_WATCH=1` | watch a project on a Windows drive under WSL (`/mnt/…`), which is off by default because it is slow there |
| `CODEGRAPHV_MAX_DIR_WATCHES` | most folders to watch one by one where the system cannot watch a whole tree (default 50000) |
| `CODEGRAPHV_VALUE_REFS=0` | index without the links from a constant to the code that reads it |
| `CODEGRAPHV_WAL_HEAL_MB` | size in MB past which a write-ahead log a killed process left is cut back (default 64) |
| `CODEGRAPHV_PI_GUARD_BLOCK=1` | the search guard in Pi blocks a search instead of only advising |
| `CODEGRAPHV_DEBUG=1`, `CODEGRAPHV_SYNTH_TIMINGS=1` | diagnostics on standard error: what the engine does, and how long each indexing pass takes |

The [configuration page](https://untadotmy.github.io/codegraphV/getting-started/configuration/#for-finding-a-fault-in-the-engine)
also lists the switches that turn one optimization off to find a fault.

A project needs no settings file. An optional `codegraph.json` at its root takes these keys; the
[configuration page](https://untadotmy.github.io/codegraphV/getting-started/configuration/) has
an example of each:

| key | effect |
|---|---|
| `extensions` | reads files with another extension as a supported language: `{ ".tpl": "php" }` |
| `exclude` | leaves out folders and files that Git tracks: `["static/"]` |
| `include` | indexes source that `.gitignore` leaves out: `["Tools/"]` |
| `includeIgnored` | indexes Git repositories inside ignored folders: `["packages/"]` |
| `webRoot` | the folder a PHP project's web server serves |

Run `codegraphV index` after a change to the first four. `webRoot` is for a PHP project whose web
server serves a subfolder, so that an include built from `$_SERVER['DOCUMENT_ROOT']` links under it:

```json
{ "webRoot": "public" }
```

`webRoot` is relative to the project root (`"."` means the root itself). An absolute path,
a path that leaves the project, or a non-string value is ignored with a warning and counts
as unset; with no `webRoot`, the folder is worked out from the project's own includes only
on clear evidence, and otherwise such an include links nothing. Changing `webRoot` is
picked up by the next sync.

## Privacy

codegraphV sends no usage data anywhere. Its network requests are the daily check for a
new release (a request to github.com, which you can turn off) and, only with
`CODEGRAPHV_AUTO_UPGRADE=1` or an explicit `codegraphV upgrade`, downloading a release
archive from GitHub. The TypeScript original has
opt-out anonymous usage statistics. This rewrite removed them entirely: there is no telemetry
code in the binary.

## Building from source

```bash
git clone https://github.com/UntaDotMy/codegraphV
cd codegraphV
cargo build --release -p codegraph-cli    # target/release/codegraphV(.exe)
cargo test --workspace --release
```

The TypeScript engine stays in `src/` as the parity reference. `scripts/bench/lang_parity.py`
diffs the two graphs on any repo, `scripts/bench/bench.py` reproduces the tables above, and
`cargo xtask check-names` checks that no user-visible text still uses the original's names.

## Changelog

Release history lives in three places, all in this repository:

- [`CHANGELOG.md`](CHANGELOG.md) — unreleased changes, plus the inherited upstream
  history kept for provenance (see the note at the top of that file).
- [`release-notes/`](release-notes/) — one file per codegraphV release,
  [v0.0.1](release-notes/v0.0.1.md) through [v0.0.16](release-notes/v0.0.16.md).
- [GitHub Releases](https://github.com/UntaDotMy/codegraphV/releases) — the published
  release for each version, with its downloadable archives.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Security reporting and supported versions are in
[SECURITY.md](SECURITY.md). Code comments follow the [code comment, `@param` and documentation standard](docs/code-comment-standard.md): comment blocks of at most two lines, no summary `//` comments, `@param` for every named parameter, independent review, and documentation in the same change.

### Contributors

<table>
  <tr>
    <td align="center"><a href="https://github.com/UntaDotMy"><img src="https://avatars.githubusercontent.com/u/42847931?s=192" width="96" height="96" alt=""><br><b>UntaDotMy</b></a><br><sub>Owner and maintainer</sub></td>
    <td align="center"><a href="https://github.com/Qwertyysl"><img src="https://avatars.githubusercontent.com/u/60127160?s=192" width="96" height="96" alt=""><br><b>Qwertyysl</b></a><br><sub>Pull requests</sub></td>
    <td align="center"><a href="https://github.com/colbymchenry"><img src="https://avatars.githubusercontent.com/u/18431132?s=192" width="96" height="96" alt=""><br><b>colbymchenry</b></a><br><sub>The original CodeGraph</sub></td>
  </tr>
</table>

[CONTRIBUTORS.md](CONTRIBUTORS.md) says what each did and names the 47 others who built the original CodeGraph. An issue that proves right counts as much as a merged pull request.

## License

MIT, the same as the original. See [LICENSE](LICENSE) for the copyright and permission
notice. The Rust port is distributed under the same license, with the original
copyright notice kept.

<div align="center">

Original project: **[colbymchenry/codegraph](https://github.com/colbymchenry/codegraph)** · Rust rewrite: [UntaDotMy/codegraphV](https://github.com/UntaDotMy/codegraphV) · [Report a bug](https://github.com/UntaDotMy/codegraphV/issues)

</div>
