# Documentation index

Status: current
Owner role: Documentation
Review date: 22 December 2026

## Canonical user documentation

- [`../README.md`](../README.md) — install, upgrade, uninstall, migration,
  CLI, MCP tools, configuration, privacy and the current accuracy
  limitation. Current release: v0.0.16 (14 December 2026); its archives are
  Windows x64, macOS x64 (Intel) and Linux x64, and from the next release
  also arm64 for each.
- [`../CHANGELOG.md`](../CHANGELOG.md) — unreleased codegraphV changes, then
  those that v0.0.16 and earlier already have, then the numbered history of
  the original project, kept for provenance.
- [`../release-notes/`](../release-notes/) — one file per codegraphV
  release, v0.0.1 through v0.0.16.
- [`../CONTRIBUTING.md`](../CONTRIBUTING.md),
  [`../CONTRIBUTORS.md`](../CONTRIBUTORS.md) and
  [`../SECURITY.md`](../SECURITY.md) — contribution process, who contributed,
  supported versions and vulnerability reporting.
- [`code-comment-standard.md`](code-comment-standard.md) — code comment,
  `@param` and documentation standard enforced on pull-request diffs.
- [`registry.toml`](registry.toml) — registry of every Markdown file
  under `docs/` with category, owner role, reviewer role, status and
  review dates.

## Site content

[`../site/`](../site/) is the source of the documentation site,
https://untadotmy.github.io/codegraphV/. A push to `main` that changes
`site/` or its deploy workflow publishes it, and the workflow can be run by
hand. The README above is canonical where the two differ.

## Internal and historical material

The remaining files under `docs/` are internal design notes, benchmark and
audit reports, plans and upstream-reference material. They record how a
decision or measurement was reached at a stated date and version; they are
not current user documentation and must not be read as a promise about the
current release. In particular:

- `upstream-README.md` and `typescript-reference.md` describe the original
  TypeScript project, retained for parity checks. Their npm, bundled
  runtime, viewer and telemetry behaviour does not apply to the Rust
  release.
- `viewer-launch-changelog.md` describes a browser viewer that the Rust
  release does not ship. There is no `codegraphV ui` command.
- [`benchmarks/binary-memory-budget.md`](benchmarks/binary-memory-budget.md)
  — measured binary-size and peak-memory baseline with budget tiers
  approved by the owner on 20 December 2026; the CI ceilings are
  regression guards.
- Benchmark and audit reports are dated measurements. Retrieval accuracy
  remains below the project's 1.0 gate (latest measured recall 0.7262,
  precision 0.7993, completeness 0.7632); no historical table in this
  directory overrides that limitation.
