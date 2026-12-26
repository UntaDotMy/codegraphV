# AGENTS.md

codegraphV: Rust rewrite of CodeGraph (local code-intelligence indexer + CLI + MCP server). Production code: `crates/`. `src/`, `dist/`, `__tests__/`, `package.json` are the TypeScript reference, kept only for parity checks; change them only when asked (guide: `docs/typescript-reference.md`, on demand).

## Build / test
```text
cargo build --release --locked -p codegraph-cli      # target/release/codegraphV(.exe)
cargo test --workspace --locked                      # regression suite
cargo test --locked -p <crate> [--test <file>]       # targeted
cargo test --locked -p codegraph-mcp --test explore_render
cargo test --locked -p codegraph-installer --test contracts
cargo test --locked -p codegraph-cli --test executable  # end to end through the built binary
node scripts/rust-golden/verify.mjs                  # Rust↔TS graph parity (scripts/rust-golden/README.md)
python3 scripts/check_docs.py                        # links and anchors; a docs-only PR builds nothing (CONTRIBUTING.md)
cargo clippy --locked --workspace --all-targets      # no warning is allowed, in any target, C grammar or doc comment
```
- A warning is an error in CI (`rust-pr.yml`): fix its cause, never hide it with `#[allow]` or a `-Wno-…` flag. Where a lint's advice would make the code worse, `#[expect(…, reason = "…")]` says why.
- `rust-toolchain.toml` names the one compiler for local work, CI and releases: a new Rust brings new lints, so raising it is a change of its own that fixes what it finds.
- Windows: never build a Cargo target while its probe executable runs. Checkouts may be CRLF; split on `\r?\n` in tests.
- Tests use real files in `tempfile` dirs and real SQLite; no DB mocking.
- Benchmarks/gates: `cargo xtask` (`bench`, `report-gate`, `index-speed`, `efficiency-gate`, `memory-budget`, `sync-equivalence`, `compare-index`); `scripts/bench/` keeps the TS-reference comparisons (`bench.py`, `lang_parity.py`) and `gate_explore.py`/`gate_index.py`. `cargo xtask check-names`: no user-visible text may use the original's names.

## Map
- Runtime data `.codegraphV/`; env `CODEGRAPHV_*`; MCP server `codegraphV`, tools `codegraphV_*`. `codegraph.json` keeps its name.
- CLI `crates/codegraph-cli/src/main.rs`. Claude `UserPromptSubmit` hook: `crates/codegraph-cli/src/prompt_hook.rs` + `crates/codegraph-core/src/prompt_hook.rs`; must never break a prompt (every failure prints nothing, exit 0).
- Claude `PreToolUse` search guard: `crates/codegraph-cli/src/guard_hook.rs` (`guard-hook`), installed by `GUARD_HOOK`/`GUARD_MATCHER` in `crates/codegraph-installer/src/lib.rs` on every global Claude install and refresh (never into a project's own settings: per-machine path). Load-bearing: every failure path allows; `CODEGRAPHV_GUARD=0` turns it off. The matcher must cover every tool the guard inspects.
- MCP dispatch `crates/codegraph-mcp/src/tools.rs`; explore rendering `crates/codegraph-mcp/src/render.rs` + `src/explore/`.
- Agent-facing tool guidance, single source: `crates/codegraph-mcp/src/assets/{server_instructions.md,server_instructions_no_root_index.md,tools.json}`. Installer's instructions block: `crates/codegraph-installer/src/assets/instructions.md` (tool + CLI names only; change only on a rename or removal).
- Installer `crates/codegraph-installer/`: every target change needs `tests/contracts.rs` coverage (idempotent install, sibling preservation, uninstall reverses install). Keep Cursor's injected `--path` MCP arg (wrong cwd, no `rootUri`).
- `NodeKind`/`EdgeKind`: `crates/codegraph-types/src/kinds.rs`; extractors/resolvers use those exact strings.
- Synthesizers `crates/codegraph-resolve/src/callback_synthesizer/`; frameworks `crates/codegraph-resolve/src/frameworks/`.
- Release: `.github/workflows/rust-release.yml`, notes `release-notes/vX.Y.Z.md`, installers `install-rust.{ps1,sh}`. `CHANGELOG.md` is upstream's. No version bump, tag, push or publish unless asked.

## Retrieval contract (do not regress)
Goal: a flow question ("how does X reach Y", trace, impact, callers) resolves in 1 codegraphV call on small repos, 3–5 on large, with zero Read/Grep. Optimize tool calls and wall-clock first, then tokens (limit: `audit/2026-11-30-baseline/README.md`). Judge every change by: does the answer let the agent *stop* reading?
- **Adapt the tool, not the agent.** Instructions and tool descriptions are low-salience; rewording them or adding tools doesn't move tool choice (measured: it regressed). Make `codegraphV_explore`, which agents already call with a symbol bag, return more: the call path among named symbols (≤1 unnamed bridge; a PascalCase type token biases overloads), full bodies, every overload of an ambiguous name. Fuzzy descriptions can't pick endpoints (why `context`/`trace` were cut).
- **Errors teach abandonment.** `isError: true` only for security refusals and real malfunctions. Not indexed / symbol not found / file not indexed → success-shaped guidance. Tools stay exposed at an un-indexed root (per-project instructions variant). Never index automatically.
- **Malformed required arguments are not retrieval outcomes.** An empty query (and any malformed required argument) is `isError: true`: no retrieval was attempted, so it falls outside the "errors are not isError" rule (MCP analogue of JSON-RPC invalid params).
- **Explore budget** (`explore_budget` in `render.rs`, `get_explore_budget` in `explore/helpers.rs`): calls `<500→1, <5000→2, <15000→3, <25000→4, else 5`; per-call chars/files/per-file never shrink as repos grow (a smaller `per_file` forced Reads on god-files). Output never says "use Read": steer to another explore; returned source counts as read. Room an answer has left finishes the bodies it cut; no tool's answer passes `ANSWER_CHARS`, and one that would says what is there and how to ask for a part (`tests/answer_sizes.rs`).
- **Dynamic dispatch: close flows end to end.** Partial bridging is worse than none (a revealed hop makes the agent drill and read). Synthesized edges carry `provenance: heuristic`, `metadata.synthesizedBy`, `registeredAt`. Reactive/reconciler runtimes without static edges stay silent: silent beats wrong.
- **New language/framework:** validate on small/medium/large real repos, ≥3 flow prompts each: deterministic probes, then agent A/B (≥2 runs/arm). Pass: ~0 Read/Grep within budget, faster than without, no control-repo regression. Method: `docs/AGENTS.md`, `docs/design/dynamic-dispatch-coverage-playbook.md`, `docs/benchmarks/call-sequence-analysis.md`. Before touching routers/frameworks/`WHEN` rules, read `docs/design/framework-coverage.md` and update it in the same change.

## House rules
- Platform-specific behavior (paths, drive letters, sockets/pipes, watchers, process lifecycle) is gated per OS (`#[cfg]`/runtime checks) and validated on that OS, never assumed.
- CodeGraphV gives code context, not requirements: ask the user about UX, edge cases and acceptance criteria.
- Anchor issue/PR reports to a date and version (the latest released notes: a `release-notes/v0.0.x.md` with its own `v0.0.x` tag, never a draft; `git log -1 origin/main`, current branch) before calling something unfixed.
- README images carry `?v=N`; bump N when the asset bytes change.

## Owner rules
- Have the plan or diff verified by the session's advisor/reviewer tool before changing files or calling a diff final; none → ask the owner. Never a subagent for this.
- Tests and builds run on GitHub Actions; local only when needed. This checkout is a fork: `gh pr create --repo` this repository; for CI on a branch, open a draft PR into `main`. Merge only when every leg on the head commit is green; cancelled is not green.
- When a task is done, delete what it left that nothing needs. Never `git clean -X` at the repo root (it removes `.codegraphV/`, `node_modules/`, `dist/`).
