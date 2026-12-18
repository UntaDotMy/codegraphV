---
title: Integrations
description: Supported agents and manual MCP setup for codegraphV.
---

`codegraphV install` detects supported agents and writes their MCP
configuration, asking first. Supported targets include Claude Code,
Cursor, Codex, opencode, Gemini, Kiro, Hermes, Antigravity, GitHub
Copilot, IBM Bob, Factory Droid, Windsurf, Qwen Code, DeepSeek Harness,
Grok Build, Kimi Code, Qoder CLI and Pi. Run
`codegraphV install --help` for target names and options, and
`codegraphV install --print-config <target>` to print one target's
configuration without changing anything. Restart the agent once after
installing.

## Manual setup

Install the executable first (see Installation), then point the agent's MCP
configuration at it. For a JSON-configured agent the server entry is:

```json
{
  "mcpServers": {
    "codegraphV": {
      "type": "stdio",
      "command": "codegraphV",
      "args": ["serve", "--mcp"]
    }
  }
}
```

All nine `codegraphV_*` tools are listed by default; set
`CODEGRAPHV_MCP_TOOLS` to a comma list to list fewer. Cursor launches MCP
subprocesses with the wrong working directory, so the installer injects a
`--path` argument for that target; manual Cursor setup must pass the
project path explicitly.

`codegraphV uninstall` removes the configuration the installer wrote;
`codegraphV uninstall --keep-cli` keeps the executable.
