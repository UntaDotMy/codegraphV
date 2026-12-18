---
title: CLI
description: Every codegraphV command in the Rust executable.
---

```bash
codegraphV init [path]          # index a project
codegraphV index / sync         # rebuild / reconcile changed files
codegraphV uninit               # delete the project's .codegraphV/ index
codegraphV status               # index status
codegraphV explore "<query>"    # relevant source plus call paths
codegraphV query <name>         # search symbols (alias: search)
codegraphV node <symbol>        # one symbol or indexed file
codegraphV files                # list tracked files
codegraphV callers <symbol>     # what calls a function
codegraphV callees <symbol>     # what a function calls
codegraphV impact <symbol>      # what a change would affect
codegraphV implementations <t>  # types implementing a trait/interface/class
codegraphV cycles [path]        # circular imports (exit 1 when any exist)
codegraphV affected <files...>  # dependent source and test files
codegraphV context "<task>"     # build task context from the graph
codegraphV install              # connect coding agents
codegraphV uninstall            # remove agent config, then the binary
codegraphV upgrade [version]    # update (--check, --force, --rollback)
codegraphV migrate              # move over from the original codegraph
codegraphV serve --mcp          # the MCP server agents run
codegraphV daemon [--stop]      # show or stop the background server
codegraphV unlock               # remove a stale database lock
codegraphV version              # print the installed version
```

`codegraphV <command> --help` lists each command's options. There is no
`ui`, `web` or `telemetry` command in codegraphV.

## Auto-sync on reads

`query`, `explore`, `node`, `callers`, `callees` and `impact` check for
changed files and auto-sync before answering when the index is stale.
`CODEGRAPHV_NO_AUTO_SYNC=1` opts out and prints a stale-answer warning; a
failed auto-sync also warns. `files` and `status` stay read-only, and
`context`, `affected`, `implementations` and `cycles` read the index as it
is, so run `codegraphV sync` first when those must include recent edits.

## Exact output

`query`, `callers`, `callees`, `impact` and `explore` accept `--exact` for
compact labelled facts: a `!exact` header, `S` symbol and `E` edge
assertions, `P[...]` path assertions and `~`-prefixed context lines that
assert nothing. Exact relations default to a limit of 100. A function
handed on as a value is registration context, not dispatch, and a
synthesized hop without proven function-value identity stays context.
Exact `explore` asserts the shortest recorded path between a named pair;
when no directed path connects the two named symbols, it may assert one
local bridge over one unnamed intermediate, or over two unnamed
intermediates in the same file when both named symbols call into that
shared local dependency, using only recorded call/instantiation edges,
with no path line and a closing `~no-path`.

## Pagination

`query`, `callers` and `callees` page with `--limit` plus `--offset`
(default 0) past the 100-row cap; a truncated answer names the exact
next offset, and relation JSON carries `offset` and `nextOffset`.
Non-test caller/callee rows sort before test rows within each relation
rank. `files` and `impact` take no `--limit`, so no `--offset`: narrow
them with `--pattern`/`--max-depth` and `--file`/`--depth`. Exact
`callers`, `callees` and `impact` answers assert one representative
definition per name and count other call-linked same-name definitions
under `~also n=`; pass `--expand` with `--exact` to assert every
same-name definition instead.
