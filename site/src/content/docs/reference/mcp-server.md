---
title: MCP Server
description: The tools codegraphV exposes to AI agents over MCP.
---

Agents configured by `codegraphV install` launch the MCP server
automatically:

```bash
codegraphV serve --mcp
```

## Nine tools, listed by default

| Tool | Purpose |
|---|---|
| `codegraphV_explore` | Relevant symbols' source plus call paths, in one call |
| `codegraphV_node` | One symbol's source and trail, or a file read with line numbers |
| `codegraphV_search` | Find symbols by name |
| `codegraphV_callers` | Find what calls a function |
| `codegraphV_callees` | Find what a function calls |
| `codegraphV_impact` | Analyze what a change to a symbol would affect |
| `codegraphV_files` | Indexed file structure |
| `codegraphV_status` | Index health and statistics |
| `codegraphV_context` | Build task context from the graph |

Set `CODEGRAPHV_MCP_TOOLS` to a comma list of short names (for example
`explore,callers`) to list fewer tools.

With no default project, every tool still advertises a compact
`projectPath` property; pass `projectPath` naming a directory that contains
`.codegraphV/`. Indexing a project stays the user's decision: the server
does not run `codegraphV init` by itself.

## Exact session profile

`CODEGRAPHV_MCP_EXACT=1` makes `search`, `callers`, `callees`, `impact` and
`explore` answer in the compact exact grammar (`!exact` header, `S`/`E`
assertions, `P[...]` paths, `~` context that asserts nothing) without
changing the advertised tool schema. The default surface stays
human-readable.

## Guidance delivered to agents

The server sends short instructions in the MCP `initialize` response:
explore first, name symbols and both ends of a call path, and treat
returned source as already read. The installer also writes a short
marker-fenced instructions block for agents that read an instructions
file, so subagents and non-MCP harnesses learn the
`codegraphV explore` CLI equivalent.

Retrieval accuracy is below the project's 1.0 gate (recall 0.7262,
precision 0.7993, completeness 0.7632); exact context lines assert nothing
and must not be read as proven edges.
