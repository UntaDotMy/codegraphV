---
title: Get Started
description: Install codegraphV, connect an agent and index a project.
---

## 1. Install the executable

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex
```

Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh
```

The scripts download the release archive for the platform, check it against
the release `SHA256SUMS` and delete their temporary files. Release archives
cover Windows x64, macOS x64 (Intel) and Linux x64; from the next release
they cover Windows and Linux only, and macOS is not supported, built or
tested. A source build uses
`cargo build --release -p codegraph-cli`.

## 2. Connect agents

```bash
codegraphV install
```

This detects supported agents and writes their MCP configuration, asking
first. Restart the agent once afterwards.

## 3. Index a project

```bash
cd your-project
codegraphV init
codegraphV status
```

`init` builds the `.codegraphV/` index for the project. New projects only
need `init`; the MCP server keeps the index in sync while a session runs,
and the CLI read commands `query`, `explore`, `node`, `callers`, `callees`
and `impact` auto-sync before answering when the index is stale.
