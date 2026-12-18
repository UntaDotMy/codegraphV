---
title: Affected Tests in CI
description: Run only the tests a change actually touches.
---

`codegraphV affected` traces dependencies transitively to find which source and test files are affected by a set of changed source files — so CI can run only the relevant tests.

```bash
codegraphV affected src/utils.ts src/api.ts          # pass files as arguments
git diff --name-only | codegraphV affected --stdin    # pipe from git diff
codegraphV affected src/auth.ts --filter "e2e/*"      # custom test-file pattern
```

## Options

| Option | Description | Default |
|---|---|---|
| `--stdin` | Read the file list from stdin | `false` |
| `-d, --depth <n>` | Max dependency traversal depth | `5` |
| `-f, --filter <glob>` | Custom glob to identify test files | auto-detect |
| `-j, --json` | Output as JSON | `false` |
| `-q, --quiet` | Output affected test files only, one per line | `false` |
| `--tests-only` | Print only affected test files | `false` |
| `--cross-tier` | Also follow links across a process boundary (HTTP route, Tauri command, event) | `false` |

## CI / hook example

```bash
#!/usr/bin/env bash
AFFECTED=$(git diff --name-only HEAD | codegraphV affected --stdin --quiet)
if [ -n "$AFFECTED" ]; then
  npx vitest run $AFFECTED
fi
```
