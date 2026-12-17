---
title: Troubleshooting
description: Fixes for common codegraphV problems.
---

## The agent cannot see the tools

Restart the agent once after `codegraphV install` and check its MCP server
status. `codegraphV install --print-config <target>` shows the expected
configuration for a target without changing anything.

## Project is not indexed

Run `codegraphV init` in the project directory. Indexing is the user's
decision; the MCP server does not index a project by itself. In a monorepo
or a session with no default project, pass `projectPath` naming the
indexed project directory (the one containing `.codegraphV/`).

## A CLI answer looks stale

`query`, `explore`, `node`, `callers`, `callees` and `impact` auto-sync
before answering unless `CODEGRAPHV_NO_AUTO_SYNC=1` is set. `files`,
`status`, `context`, `affected`, `implementations` and `cycles` read the
index as it is; run `codegraphV sync` first when those must include recent
edits and no agent session is keeping the index current. `codegraphV status`
reports staleness without changing the index.

## Missing symbols

Check that the file's language is supported, that the file is not inside a
gitignored or default-excluded directory, and that it is not larger than
the indexed size limit (`CODEGRAPHV_MAX_FILE_MB`, default 10). Matching is
lexical; use an exact symbol name or an indexed file path. Retrieval
accuracy is below the project's 1.0 gate (recall 0.7262, precision 0.7993,
completeness 0.7632), so a missing edge is a known limitation, not proof
that no relationship exists.

## Database is locked

Close other codegraphV sessions for the project, then retry. If a lock is
stale because its owner exited, `codegraphV unlock` removes it. Do not
point Windows and WSL at the same `.codegraphV/` index; keep a separate
index per operating system.

## Migration reports a damaged destination

Keep both `.codegraph/` and `.codegraphV/` folders, move the destination
aside as directed, then rerun `codegraphV migrate`. Running migration
again is safe, and configuration backups are saved before files change.

## Unsupported platform

Release archives cover Windows x64, macOS x64 (Intel) and Linux x64 only.
On Apple Silicon or Linux arm64 the install script stops and prints the
build-from-source command: `cargo build --release -p codegraph-cli`.
