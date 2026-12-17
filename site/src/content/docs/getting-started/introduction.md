---
title: Introduction
description: What codegraphV is, and how it helps AI coding agents answer structural questions.
---

codegraphV is a **local-first code-intelligence tool** and a full rewrite in
Rust of the original CodeGraph project. It parses a codebase with
[tree-sitter](https://tree-sitter.github.io/), stores symbols, edges and
files in a local SQLite database in `.codegraphV/`, and exposes the result
as a queryable knowledge graph over the Model Context Protocol (MCP) and a
CLI. There is no npm package, no JavaScript library API and no browser
viewer in a codegraphV release.

Current release: **v0.0.16** (14 December 2026). Release archives are x64
only: Windows x64, macOS x64 (Intel) and Linux x64. Apple Silicon and Linux
arm64 build from source.

An agent queries the pre-built index instead of fanning out across grep,
glob and file reads to reconstruct how code fits together, so a question
such as "how does a login request reach the database?" can be answered by
one `codegraphV_explore` call with the relevant source and the call paths
between symbols.

## Accuracy limitation

Retrieval accuracy is **below the project's 1.0 gate**: latest measured
recall **0.7218**, precision **0.8006** and completeness **0.7632**.
codegraphV does not claim perfect or 1.0 accuracy; answers can miss
relevant symbols or edges, and important conclusions should be checked
against the source.

## Local by default

Indexing and queries run on the local machine and no usage telemetry is
sent anywhere. The only network behaviour is the daily release check
(turn it off with `CODEGRAPHV_NO_UPDATE_CHECK=1` or `DO_NOT_TRACK=1`) and
downloading a release archive on an explicit upgrade or with the opt-in
`CODEGRAPHV_AUTO_UPGRADE=1`.
