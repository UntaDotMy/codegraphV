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

`codegraphV <command> --help` lists each command's options, and
[every option](#every-option) has them all. There is no `ui`, `web` or
`telemetry` command in codegraphV.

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

## Exit codes

| Code | When |
|---|---|
| 0 | The command did what was asked. A `query`, `files` or `context` that found nothing is one of these |
| 1 | An error, a project that is not indexed, or a name that `explore`, `node`, `callers`, `callees`, `impact` or `implementations` did not find. Also a `cycles` that found a circular import, and a failed `status --strict` |
| 2 | A command, option or argument that does not exist or is missing |

## Every option

<!-- options:start -->

### codegraphV init

Initialize and index a project.

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder (default: this one). |
| `-f, --force` | Index a folder that looks too broad for a project, such as a home folder. |
| `-v, --verbose` | Print what each stage of indexing does. |
| `-y, --yes` | Accepted for compatibility; `init` never prompts. |
| `--git-hooks` | Install CodeGraphV's Git sync hooks (post-commit, post-merge, post-checkout). |
| `--local-only` | Keep .codegraphV/ out of git entirely: its .gitignore ignores itself too. Also converts an initialized project, without indexing again. |

### codegraphV index

Rebuild the code graph.

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder (default: this one). |
| `-f, --force` | Index a folder that looks too broad for a project, such as a home folder. |
| `-q, --quiet` | Print errors only. |
| `-v, --verbose` | Print what each stage of indexing does. |

### codegraphV sync

Reconcile changed files with the index.

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder, or any folder in it (default: this one). |
| `-q, --quiet` | Print errors only. |

### codegraphV uninit

Remove this project's index. Agent configuration is removed separately by uninstall.

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder (default: this one). |
| `-f, --force` | Do not ask before removing. |

### codegraphV status

Show index status.

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder, or any folder in it (default: this one). |
| `-j, --json` | Print JSON. |
| `--strict` | Exit 1 unless the index is finished, up to date, and every language that should yield symbols did. |

### codegraphV query

Search indexed symbols (the MCP tool codegraphV_search).

Also: `codegraphV search`.

| Option | Meaning |
|---|---|
| `<SEARCH>` | A name, part of one, or words; `kind:function` and the like narrow it. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-l, --limit <LIMIT>` | Most results. Default: `10`. |
| `--offset <OFFSET>` | Results to skip before the page (default 0); pair with --limit to page. Exact answers are uncapped, so --exact rejects it. |
| `-k, --kind <KIND>` | Only this kind, such as function, class or route. |
| `-j, --json` | Print JSON. |
| `--exact` | Only definitions with exactly this name, each as `<kind> <path>:<line>`; `n=0` when there is none. |

### codegraphV explore

Find flows and read relevant source.

| Option | Meaning |
|---|---|
| `<QUERY>...` | Symbol and file names, or a question; both ends of a call path give the path. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `--max-files <MAX_FILES>` | Most files to show source from, 1 to 20 (default: by the size of the project). |
| `--column <COLUMN>` | Unicode character column for a single-line source fragment. |
| `--source-hash <SOURCE_HASH>` | Content hash from the previous source fragment. |
| `--exact` | Compact labelled exact facts: P path, node S lines and explicit E lines instead of source bodies. |

### codegraphV node

Read a symbol or indexed file.

| Option | Meaning |
|---|---|
| `[NAME]` | Symbol to read; leave out to read a file with --file. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-f, --file <FILE>` | File to read, or the one the symbol is defined in. |
| `--offset <OFFSET>` | First line of the file to print (default 1). |
| `--limit <LIMIT>` | Most lines of the file to print (default and most 2000). |
| `--symbols-only` | List the file's symbols instead of its source. |

### codegraphV files

List tracked files.

| Option | Meaning |
|---|---|
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `--filter <FILTER>` | Only files whose path starts with this. |
| `--pattern <PATTERN>` | Only files that match this glob, such as `*.test.ts`. |
| `--tests` | Show only test files. |
| `--no-tests` | Exclude test files. |
| `--format <FORMAT>` | How to lay the list out. One of `tree`, `flat`, `grouped`, `package`. Default: `tree`. |
| `--max-depth <MAX_DEPTH>` | Leave out files more than this many folders deep. |
| `--no-metadata` | Print paths only, without language and symbol count. |
| `-j, --json` | Print JSON. |

### codegraphV callers

List what calls a symbol.

| Option | Meaning |
|---|---|
| `<SYMBOL>` | Name of the symbol; `Type.method` or `Type::method` also works. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-f, --file <FILE>` | Only definitions in this file (a path or its end). |
| `-l, --limit <LIMIT>` | Most relationships (default 20; --exact defaults to 100 so an exact answer is not silently capped). |
| `--offset <OFFSET>` | Relationships to skip before the page (default 0); pair with --limit to page past the 100-row cap. |
| `-j, --json` | Print JSON. |
| `--exact` | Compact labelled exact facts (!exact header, S/E lines, ~ context). |
| `--expand` | Assert every same-name definition instead of one representative plus a `~also` count (exact answers only). |

### codegraphV callees

List what a symbol calls.

| Option | Meaning |
|---|---|
| `<SYMBOL>` | Name of the symbol; `Type.method` or `Type::method` also works. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-f, --file <FILE>` | Only definitions in this file (a path or its end). |
| `-l, --limit <LIMIT>` | Most relationships (default 20; --exact defaults to 100 so an exact answer is not silently capped). |
| `--offset <OFFSET>` | Relationships to skip before the page (default 0); pair with --limit to page past the 100-row cap. |
| `-j, --json` | Print JSON. |
| `--exact` | Compact labelled exact facts (!exact header, S/E lines, ~ context). |
| `--expand` | Assert every same-name definition instead of one representative plus a `~also` count (exact answers only). |

### codegraphV impact

Show the symbols affected by a change.

| Option | Meaning |
|---|---|
| `<SYMBOL>` | Name of the symbol that changes. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-f, --file <FILE>` | Only definitions in this file (a path or its end). |
| `-d, --depth <DEPTH>` | How many steps to follow from the symbol. Default: `2`. |
| `-j, --json` | Print JSON. |
| `--exact` | Compact labelled exact facts grouped by ~depth, with E edges. |
| `--expand` | Assert every same-name definition instead of one representative plus a `~also` count (exact answers only). |

### codegraphV implementations

List the types that implement or extend a trait, interface or class.

| Option | Meaning |
|---|---|
| `<SYMBOL>` | Name of the trait, interface or class. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-f, --file <FILE>` | Narrow definitions by file path or suffix (no match: show all with a note). |
| `-d, --depth <DEPTH>` | Levels of subtypes to list (1: direct implementors only). Default: `1`. |
| `-j, --json` | Print JSON. |

### codegraphV cycles

List circular imports between files (exits 1 when there are any).

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder, or any folder in it (default: this one). |
| `-j, --json` | Print JSON, with every file of each group. |

### codegraphV affected

Show files affected by changes to source files.

| Option | Meaning |
|---|---|
| `[FILES]...` | Changed files. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `--stdin` | Also read changed files from standard input, one a line, as `git diff --name-only` prints them. |
| `-d, --depth <DEPTH>` | How many steps to follow from the changed files. Default: `5`. |
| `-f, --filter <FILTER>` | Count files that match this glob as the tests, instead of finding them by name. |
| `-j, --json` | Print JSON. |
| `-q, --quiet` | Print only the test files, one a line, for a test runner. |
| `--cross-tier` | Also follow links across a process boundary: a client's HTTP call to its server's route, a Tauri command or an event to its handler in another process. |
| `--tests-only` | Print only the affected test files, as before 0.0.16 (`--quiet` always prints only tests). |

### codegraphV context

Build task context from the graph.

| Option | Meaning |
|---|---|
| `<TASK>...` | What you are about to do, in words or symbol names. |
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `-f, --format <FORMAT>` | Form of the answer. One of `markdown`, `json`. Default: `markdown`. |
| `-n, --max-nodes <MAX_NODES>` | Most symbols to include (default 20). |
| `--no-code` | Leave the source out. |

### codegraphV serve

Run the MCP server for coding agents (`serve --mcp`, on stdin/stdout).

| Option | Meaning |
|---|---|
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `--mcp` | Speak MCP on standard input and output. |
| `--no-watch` | Do not watch the project for edits. |
| `--no-telemetry` | Accepted for host compatibility; codegraphV has no telemetry to disable. |

### codegraphV daemon

Show or stop the current project's native background server.

Also: `codegraphV daemons`.

| Option | Meaning |
|---|---|
| `-p, --path <PATH>` | Project folder, or any folder in it (default: this one). |
| `--stop` | Stop the server. |
| `-j, --json` | Print JSON. |

### codegraphV unlock

Remove a stale database lock after its owner has exited.

| Option | Meaning |
|---|---|
| `[PATH]` | Project folder, or any folder in it (default: this one). |

### codegraphV install

Connect codegraphV to coding agents.

| Option | Meaning |
|---|---|
| `-t, --target <TARGET>` | Agents to set up, separated by commas; `auto` is the ones found here, `all` every one. Default: `auto`. |
| `-l, --location <LOCATION>` | `global` (default) writes your own agent settings, `local` this project's. One of `global`, `local`. |
| `-y, --yes` | Do not ask before writing. |
| `-i, --init` | Also index this project. |
| `--no-permissions` | Do not pre-approve the codegraphV tools in the agents that ask for each tool. |
| `--prompt-hook <PROMPT_HOOK>` | Prompt hook choice (Claude Code, Codex CLI); refresh preserves it by default. One of `preserve`, `on`, `off`. |
| `--print-config <PRINT_CONFIG>` | Print one target's MCP configuration (or `auto`: each detected target's) and change nothing. |
| `--refresh` | Bring the agents already set up to this version, without asking. |
| `--dry-run` | Show the files install would change, and change nothing. |

### codegraphV uninstall

Remove codegraphV configuration from coding agents.

| Option | Meaning |
|---|---|
| `-t, --target <TARGET>` | Agents to remove codegraphV from, separated by commas; `all` also removes the program. Default: `all`. |
| `-l, --location <LOCATION>` | `global` (default) edits your own agent settings, `local` this project's. One of `global`, `local`. |
| `-y, --yes` | Do not ask before removing. |
| `--keep-cli` | Keep the codegraphV program itself. |

### codegraphV upgrade

Update codegraphV to the latest release, or to the version given.

| Option | Meaning |
|---|---|
| `[VERSION]` | Release to install, for example v0.0.2 (default: the latest). |
| `--check` | Show current and latest versions without changing anything. |
| `--force` | Reinstall even when already on that version. |
| `--rollback` | Revert to the previous version the installer kept (`codegraphV.prev`) and stop auto-upgrade reinstalling this version. |

### codegraphV migrate

Move from the original codegraph to codegraphV: agent configuration, project indexes (kept, not rebuilt) and the original's install.

| Option | Meaning |
|---|---|
| `--dry-run` | Show what would change and change nothing. |
| `-y, --yes` | Do not ask before changing anything. |
| `--path <DIR>` | Another project folder whose .codegraph/ index to move (repeatable). |

### codegraphV version

Print the installed version.

<!-- options:end -->
