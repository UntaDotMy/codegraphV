---
title: Installation
description: Install codegraphV and configure AI coding agents.
---

## Install the executable

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.ps1 | iex
```

Linux:

```bash
curl -fsSL https://raw.githubusercontent.com/UntaDotMy/codegraphV/main/install-rust.sh | sh
```

Both scripts download the release archive, check it against the release
`SHA256SUMS` and delete their temporary files. Set `CODEGRAPHV_VERSION`
(for example `v0.0.16`) to pin a version, or `CODEGRAPHV_INSTALL_DIR` to
choose the folder. On Windows the binary goes in
`%LOCALAPPDATA%\codegraphV\bin` and is added to the user PATH; on Linux
it goes in `~/.local/bin`. macOS is not supported: it is not built or
tested, no macOS archive is published from the next release, and the shell
installer refuses on macOS.

## Supported platforms

| Platform | Release archive | Notes |
|---|---|---|
| Windows x64 | Yes | PowerShell installer |
| Windows arm64 | Next release | PowerShell installer |
| macOS (Intel and Apple Silicon) | No — not supported | Installer refuses |
| Linux x64 | Yes | Shell installer |
| Linux arm64 | Next release | Shell installer |

The current release (v0.0.16) ships x64 archives only. From the next release, all
four platforms ship together: a release publishes only when every archive is
present, with `SHA256SUMS` and a build-provenance attestation covering the complete
set. The installers fail closed — installing nothing — when the selected release
has no archive or no single `SHA256SUMS` entry for your platform, and
`codegraphV upgrade` refuses a platform with no archive. Until then, arm64
machines build from source with `cargo build --release -p codegraph-cli`.

## Connect agents and index

```bash
codegraphV install          # detect agents, write MCP config (asks first)
cd your-project
codegraphV init             # build .codegraphV/ for this project
```

Restart the agent once after `install`. Non-interactive forms include
`codegraphV install --yes`, `--target <name>` and
`--print-config <name>`; run `codegraphV install --help` for the full list.

## Upgrade and uninstall

```bash
codegraphV upgrade              # latest release
codegraphV upgrade v0.0.16      # a specific version
codegraphV upgrade --check      # report only
codegraphV upgrade --rollback   # restore the kept previous binary
codegraphV uninstall            # remove agent config, then the binary
codegraphV uninstall --keep-cli # remove agent config only
codegraphV uninit               # inside a project: delete its index
```

Uninstall leaves project `.codegraphV/` indexes untouched; remove one with
`codegraphV uninit` inside that project.
