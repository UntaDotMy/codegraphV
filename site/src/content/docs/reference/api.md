---
title: API
description: codegraphV exposes a CLI and MCP tools, not a library API.
---

codegraphV does not ship a JavaScript or TypeScript library API, and there
is no npm package to embed. The supported programmatic surfaces in a
release are:

- The **MCP server** (`codegraphV serve --mcp`, launched by the agent),
  listing nine tools by default: `codegraphV_explore`, `codegraphV_node`,
  `codegraphV_search`, `codegraphV_callers`, `codegraphV_callees`,
  `codegraphV_impact`, `codegraphV_files`, `codegraphV_status` and
  `codegraphV_context`. Set `CODEGRAPHV_MCP_TOOLS` to a comma list to list
  fewer, and `CODEGRAPHV_MCP_EXACT=1` for the exact session profile.
- The **CLI**, including `--json` output on the query commands and the
  compact `--exact` surface on `query`, `callers`, `callees`, `impact` and
  `explore`. Run `codegraphV <command> --help` for each command's options.

The TypeScript implementation retained in the repository is a parity
reference for development; it is not a published codegraphV API.
