---
title: Integrations
description: Supported agents and manual MCP setup for codegraphV.
---

`codegraphV install` detects the agents on this machine and writes their MCP
configuration, asking first. Restart the agent once after installing.

| Command | What it does |
| --- | --- |
| `codegraphV install` | sets up every detected agent, after asking |
| `codegraphV install --yes` | the same, without asking |
| `codegraphV install -t kilo,amp` | sets up the named targets, detected or not |
| `codegraphV install --dry-run` | lists the files it would change and changes nothing |
| `codegraphV install --print-config zed` | prints one target's configuration and changes nothing |
| `codegraphV install --location local` | writes this project's files instead of yours |
| `codegraphV install --refresh` | brings the agents already set up to this version; `upgrade` runs it |
| `codegraphV uninstall` | removes what the installer wrote in every agent, then the program |
| `codegraphV uninstall -t kilo` | removes it from one agent and keeps the program |
| `codegraphV uninstall --keep-cli` | removes it from every agent and keeps the program |

## Targets

`~/.config` is `%APPDATA%` on Windows for Devin and Zed. A folder variable the
agent itself reads (`CODEX_HOME`, `XDG_CONFIG_HOME`, `CLINE_MCP_SETTINGS_PATH`
and so on) is honoured.

| Agent | Target | Your configuration | Project configuration |
| --- | --- | --- | --- |
| Claude Code | `claude` | `~/.claude.json` | `.mcp.json` |
| Cursor | `cursor` | `~/.cursor/mcp.json` | `.cursor/mcp.json` |
| Codex CLI | `codex` | `~/.codex/config.toml` | `.codex/config.toml` |
| opencode | `opencode` | `~/.config/opencode/opencode.jsonc` | `opencode.jsonc` |
| Hermes | `hermes` | `~/.hermes/config.yaml` | |
| Gemini CLI | `gemini` | `~/.gemini/settings.json` | `.gemini/settings.json` |
| Antigravity | `antigravity` | `~/.gemini/antigravity/mcp_config.json` | |
| Kiro | `kiro` | `~/.kiro/settings/mcp.json` | `.kiro/settings/mcp.json` |
| Copilot in VS Code | `copilot-vscode` | `mcp.json` in the VS Code user folder | `.vscode/mcp.json` |
| Copilot CLI | `copilot-cli` | `~/.copilot/mcp-config.json` | |
| Copilot in JetBrains | `copilot-jetbrains` | `~/.config/github-copilot/intellij/mcp.json` | |
| IBM Bob | `bob` | `~/.bob/settings/mcp.json` | `.bob/mcp.json` |
| Factory Droid | `droid` | `~/.factory/mcp.json` | `.factory/mcp.json` |
| Windsurf | `windsurf` | `~/.codeium/windsurf/mcp_config.json` | |
| Qwen Code | `qwen` | `~/.qwen/settings.json` | `.qwen/settings.json` |
| DeepSeek Harness | `dsh` | `~/.dsh`, its patch file | |
| Grok Build | `grok` | `~/.grok/config.toml` | `.grok/config.toml` |
| Kimi Code | `kimi` | `~/.kimi-code/mcp.json` | `.kimi-code/mcp.json` |
| Qoder CLI | `qoder` | `~/.qoder/settings.json` | `.qoder/settings.local.json` |
| Pi | `pi` | `~/.pi/agent/mcp.json` | `.pi/mcp.json` |
| Devin | `devin` | `~/.config/devin/mcp_config.json` | `.devin/mcp_config.json` |
| Zed | `zed` | `~/.config/zed/settings.json` | |
| Cline CLI | `cline` | `~/.cline/data/settings/cline_mcp_settings.json` | |
| Kilo Code | `kilo` | `~/.config/kilo/kilo.jsonc` | `kilo.jsonc`, else `.kilo/kilo.jsonc` |
| Amp | `amp` | `~/.config/amp/settings.json` | `.amp/settings.json` |
| goose | `goose` | `~/.config/goose/config.yaml` (Windows: `%APPDATA%\Block\goose\config`) | |
| Crush | `crush` | `~/.config/crush/crushrc` | `.crushrc` |

Agents that read a rules file (`CLAUDE.md`, `AGENTS.md`, `GEMINI.md` and the
like) also get a short marked block there that names the tools. opencode, Kilo
Code, Amp and Pi read `CLAUDE.md` only while there is no `AGENTS.md`, so the
block goes in your `CLAUDE.md` when that is the one they read. Your own text and
settings in all of these files are kept, and uninstalling removes only what the
installer wrote.

Some agents ask before they run a project's server: Amp needs
`amp mcp approve codegraphV`, and Codex, Grok, Kimi Code, Qoder and Pi load it
once you trust the folder.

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
