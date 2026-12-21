# Documentation index

Status: current
Owner role: Documentation
Review date: 18 December 2026

## Canonical user documentation

- [`../README.md`](../README.md) — install, upgrade, uninstall, migration,
  CLI, MCP tools, configuration, privacy and the current accuracy
  limitation. Current release: v0.0.16 (14 December 2026); release archives
  are Windows x64, macOS x64 (Intel) and Linux x64 only; from the next
  release archives are Windows and Linux (x64 and arm64) and macOS is not
  supported, built or tested.
- [`../CHANGELOG.md`](../CHANGELOG.md) — unreleased codegraphV changes,
  followed by inherited upstream history kept for provenance. The inherited
  `Fixes` subsection and the numbered upstream entries are not codegraphV
  releases.
- [`../release-notes/`](../release-notes/) — one file per codegraphV
  release, v0.0.1 through v0.0.16.
- [`../CONTRIBUTING.md`](../CONTRIBUTING.md) and
  [`../SECURITY.md`](../SECURITY.md) — contribution process, supported
  versions and vulnerability reporting.
- [`code-comment-standard.md`](code-comment-standard.md) — code comment,
  `@param` and documentation standard enforced on pull-request diffs.
- [`registry.toml`](registry.toml) — registry of every Markdown file
  under `docs/` with category, owner role, reviewer role, status and
  review dates.

## Site content

[`../site/`](../site/) holds documentation-site content for codegraphV,
with the codegraphV identity and routing
(https://untadotmy.github.io/codegraphV/). The site is not currently
published from this repository: GitHub Pages is not enabled for it, and
the deploy workflow is manual-only, so merging site changes never
triggers a deploy. Until Pages is enabled deliberately and the deploy
workflow is run, the README above is the canonical documentation and the
site must not be linked as the published codegraphV documentation.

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
