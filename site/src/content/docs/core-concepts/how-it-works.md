---
title: How It Works
description: The extraction, storage, resolution and auto-sync pipeline.
---

codegraphV turns source code into a queryable graph in four stages:

```text
files -> Extraction (tree-sitter) -> DB (nodes/edges/files)
              |
        Resolution (imports, name-matching, framework patterns)
              |
        Graph queries (callers, callees, impact)
              |
        Context building (markdown / JSON for AI consumption)
```

## 1. Extraction

tree-sitter parses source into ASTs. Language-specific extractors emit
nodes (functions, classes, methods, types and more) and edges (calls,
imports, extends, implements and more).

## 2. Storage

Everything is stored in a local SQLite database in the per-project
`.codegraphV/` directory, with full-text search. One native Rust executable
is the indexer, the CLI and the MCP server; no Node.js runtime is involved.

## 3. Resolution

References are resolved to definitions: imports to source files, calls to
their definitions, inheritance between types, and framework routes to
handlers. Some dynamic-dispatch boundaries (callbacks, observers, React
re-render, JSX children) are bridged by synthesizers, and synthesized hops
without proven identity stay context in exact answers rather than being
asserted as calls.

## 4. Auto-sync

The MCP server watches the project with native file events and re-indexes
changed files, and catches up on edits made while no session was running.
The CLI commands `query`, `explore`, `node`, `callers`, `callees` and
`impact` also auto-sync before answering when the index is stale;
`CODEGRAPHV_NO_AUTO_SYNC=1` opts out with a stale-answer warning.

Retrieval accuracy remains below the project's 1.0 gate (recall 0.7262,
precision 0.7993, completeness 0.7632).
