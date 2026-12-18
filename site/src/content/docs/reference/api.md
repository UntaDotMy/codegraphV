---
title: Programmatic Surfaces
description: Automate codegraphV through its CLI and MCP tools.
---

The programmatic surfaces in a release are:

- The **MCP server** (`codegraphV serve --mcp`, launched by the agent),
  listing nine tools by default: `codegraphV_explore`, `codegraphV_node`,
  `codegraphV_search`, `codegraphV_callers`, `codegraphV_callees`,
  `codegraphV_impact`, `codegraphV_files`, `codegraphV_status` and
  `codegraphV_context`. Set `CODEGRAPHV_MCP_TOOLS` to a comma list to list
  fewer, and `CODEGRAPHV_MCP_EXACT=1` for the exact session profile.
- The **CLI**, including `--json` output on the query commands and the
  compact `--exact` surface on `query`, `callers`, `callees`, `impact` and
  `explore`. Run `codegraphV <command> --help` for each command's options.

The TypeScript implementation retained in the repository supports
development parity checks against the Rust executable.
