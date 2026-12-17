---
title: Your First Graph
description: Build an index and run the first queries against it.
---

## Index a project

```bash
cd your-project
codegraphV init
```

`init` creates `.codegraphV/` and builds the graph. While an agent session
runs, the MCP server watches the project and re-indexes changed files;
between sessions it catches up on edits made while no session was running.

```bash
codegraphV index    # full rebuild
codegraphV sync     # incremental update of changed files
codegraphV status   # index status and counts
```

## Run a query

```bash
codegraphV explore "how does login work"
codegraphV query UserService
codegraphV callers handleRequest
codegraphV callees handleRequest
codegraphV impact AuthMiddleware
```

`query`, `explore`, `node`, `callers`, `callees` and `impact` auto-sync
before answering when files changed since the last sync, unless
`CODEGRAPHV_NO_AUTO_SYNC=1` is set. `files` and `status` stay read-only.

Add `--exact` to `query`, `callers`, `callees`, `impact` or `explore` for
compact labelled facts instead of prose. Retrieval accuracy is below the
project's 1.0 gate (recall 0.7262, precision 0.7993, completeness 0.7632),
so check important conclusions against the source.
