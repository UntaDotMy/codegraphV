---
title: Configuration
description: codegraphV is zero-config by default, with one optional codegraph.json for custom extensions, excluding tracked directories, indexing gitignored source, indexing nested git repositories and the web root of a PHP project.
---

Next to none — codegraphV is **zero-config by default**, with nothing to write or keep in sync to get started. Language support is automatic from the file extension; there's nothing to wire up per language. The one optional file, `codegraph.json`, covers [custom file extensions](#custom-file-extensions), [excluding tracked directories](#excluding-a-tracked-directory), [indexing gitignored source](#indexing-gitignored-source-a-second-vcs), [indexing nested git repositories](#indexing-nested-git-repositories), and [the web root of a PHP project](#the-web-root-of-a-php-project).

## What it skips out of the box

- **Dependency, build, and cache directories** — `node_modules`, `vendor`, `dist`, `build`, `target`, `.venv`, `Pods`, `.next`, and the like across every [supported stack](../../reference/languages/) — so the graph is your code, not third-party noise. This holds even with no `.gitignore`. A `build` folder inside `src/` is the exception: no build step writes TypeScript, JSX, Vue, Svelte, Astro, Go, C# or Rust files into one, so those are indexed from it, and a Java, Kotlin or Scala package named `build` is indexed whole.
- **Anything in your `.gitignore`** — honored in git repos via git, and in non-git projects by reading `.gitignore` directly (root and nested).
- **Files larger than 10 MB by default** — generated bundles, minified JS, vendored blobs. `CODEGRAPHV_MAX_FILE_MB` changes the limit (`0` means no limit).

## Excluding or including more

To keep something else out, add it to `.gitignore`. To pull a default-excluded directory back **in** (e.g. you really want a vendored dependency indexed), add a negation — `!vendor/`.

The defaults apply uniformly, so committing a dependency or build directory doesn't force it into the graph — the `.gitignore` negation is the explicit opt-in.

## Excluding a tracked directory

`.gitignore` only affects files git **doesn't already track** — it can't drop a directory you've committed. So a vendored theme, SDK, or asset bundle that's checked into the repo (say a Metronic admin theme under `static/`, with hundreds of `.js` files) can't be excluded that way. For those, list them under `exclude` in `codegraph.json`:

```json
{
  "exclude": ["static/", "**/vendor/**"]
}
```

Each entry is a gitignore-style pattern, matched against project-root-relative paths, and honored everywhere codegraphV looks at files — the full index, incremental `sync`, and file-watching. It applies even to tracked files (that's the whole point) and takes precedence over everything else, so it's the right tool for a large committed dependency that bloats the graph but isn't really your code. (This is the opposite of [`includeIgnored`](#indexing-nested-git-repositories), which pulls gitignored directories back *in*.)

Re-index (`codegraphV index`) after adding or changing `exclude`.

## Indexing gitignored source (a second VCS)

`.gitignore` keeps files out of the index — which is usually what you want, but not when the gitignored files are real first-party source. The case this exists for: a project tracked by **SVN, Perforce, or another VCS alongside Git**, where some source is committed to that VCS and deliberately listed in `.gitignore` so it never lands in Git. That source is still yours and you want it in the graph, but git never lists it, so codegraphV never sees it. (`includeIgnored` doesn't help — it only revives *embedded git repositories* inside a gitignored directory, not plain source.)

List those paths under `include` in `codegraph.json` to force them in:

```json
{
  "include": ["Tools/", "Local/typescript/"]
}
```

Each entry is a gitignore-style pattern, matched against project-root-relative paths (a directory like `"Tools/"`, a recursive `"Tools/**"` glob, or a single file all work). codegraphV discovers the matching files directly off disk — overriding `.gitignore` — and indexes them everywhere it looks at files: the full index, incremental `sync`, and file-watching.

A few things to know:

- An explicit [`exclude`](#excluding-a-tracked-directory) still wins — listing the same path in both keeps it out.
- Built-in skips like `node_modules`, `dist`, and `.git` are never re-included, even when an `include` pattern would match inside them.
- This is the opposite of `exclude` (which keeps tracked files *out*); it's for source git itself never tracks.

Re-index (`codegraphV index`) after adding or changing `include`.

## Custom file extensions

If your project uses a non-standard extension for a [supported language](../../reference/languages/) — say `.dota_lua` for Lua, or `.tpl` for PHP — those files are skipped by default, because the extension isn't one codegraphV recognizes. Map them with an optional `codegraph.json` at your project root:

```json
{
  "extensions": {
    ".dota_lua": "lua",
    ".tpl": "php"
  }
}
```

Each value is a supported language id. The mappings merge on top of the built-in defaults and win on conflict, so you can also re-point a built-in (e.g. `".h": "cpp"`). Commit the file to share the mapping with your team.

A typo'd language or a malformed file is warned about and skipped — it never breaks indexing — and a project with no `codegraph.json` behaves exactly as before. Re-index (`codegraphV index`) after adding or changing mappings.

## Indexing nested git repositories

codegraphV respects your `.gitignore`, so a directory you've gitignored stays out of the graph — **including any git repositories nested inside it.** If you keep cloned reference projects, vendored copies, or a folder of unrelated repos in a gitignored directory (a `resource/`, `.repos/`, or `examples/` dir), codegraphV leaves it untouched: it won't walk in, discover the embedded repos, or index them.

If instead you run a **"super-repo" of independent clones** — a workspace whose own `.gitignore` lists its child repos to keep `git status` quiet, where you genuinely want every child indexed into one graph — opt those directories back in with `includeIgnored`:

```json
{
  "includeIgnored": ["packages/", "services/"]
}
```

Each entry is a gitignore-style pattern naming a gitignored directory whose nested git repositories should be indexed anyway. codegraphV descends into the directories you list and indexes each embedded repo by its own `git ls-files`, so every child repo's own `.gitignore` is still honored. Directories you don't list stay excluded.

A few things to know:

- **Untracked** nested repositories (ones you haven't gitignored) are indexed automatically — `includeIgnored` is only for the ones your `.gitignore` excludes.
- Built-in skips like `node_modules` are never re-included, even inside an opted-in directory.
- A project without this layout needs no `codegraph.json` at all.

Re-index (`codegraphV index`) after adding or changing `includeIgnored`.

## Where data lives

Per-project data lives in a `.codegraphV/` directory at your project root, containing the SQLite database (`codegraph.db`). Nothing leaves your machine.

## The web root of a PHP project

A PHP project whose web server serves a subfolder can name it with `webRoot`, so an include built from `$_SERVER['DOCUMENT_ROOT']` links to its file under that folder:

```json
{ "webRoot": "public" }
```

The folder is relative to the project root (`"."` is the root itself). An absolute path, one that leaves the project, or a value that is not a string is ignored with a warning. Without `webRoot`, codegraphV works the folder out from the project's own includes only on clear evidence, and otherwise links nothing. The next sync picks a change up.

## Environment variables

None of them needs to be set.

| Variable | Effect |
|---|---|
| `CODEGRAPHV_NO_UPDATE_CHECK=1` / `DO_NOT_TRACK=1` | No daily release check |
| `CODEGRAPHV_NO_PROMPT_HOOK=1` or `CODEGRAPHV_PROMPT_HOOK=0` | The Claude Code / Codex CLI prompt hook prints nothing |
| `CODEGRAPHV_WATCH_DEBOUNCE_MS` | File-watcher quiet window in ms (default 2000, accepted 100–60000; other values keep the default) |
| `CODEGRAPHV_GUARD=0` | The Claude search guard allows everything |
| `CODEGRAPHV_NO_WATCH=1` | No file watching in MCP sessions |
| `CODEGRAPHV_DAEMON=0` | Each session runs its own server instead of the shared one |
| `CODEGRAPHV_DAEMON_ROOT_CHECK_MS` | How often (ms) a daemon checks its project folder is still there (default 5000, `0` = never, capped at a day) |
| `CODEGRAPHV_DAEMON_ROOT_GRACE_MS` | How long (ms) the project must stay gone before its daemon exits (default 30000, capped at a day) |
| `CODEGRAPHV_PPID_POLL_MS` | How often (ms) a server checks that its agent is still there (default 5000, `0` = never) |
| `CODEGRAPHV_DIR` | The per-project folder name (default `.codegraphV`) |
| `CODEGRAPHV_PARSE_WORKERS` / `CODEGRAPHV_RESOLVE_WORKERS` | Thread counts for indexing (default: parsing uses every hardware thread; resolving takes one for every 2,000 references, up to one per physical core) |
| `CODEGRAPHV_MAX_FILE_MB` | Largest source file indexed, in MB (default 10, `0` = no limit) |
| `CODEGRAPHV_PARSE_TIMEOUT_MS` | How long one file may parse before it is recorded as a parse error, in ms (default 10000, plus as much again per MiB of source; `0` = no limit) |
| `CODEGRAPHV_RESOLVER_CACHE_MB` | File text each resolve worker may cache, in MB (default 8) |
| `CODEGRAPHV_SYNTH_CACHE_SIZE` | Entries each synthesis pass thread may hold per resolver cache (default 100, at most `CODEGRAPHV_RESOLVER_CACHE_SIZE`, default 5000) |
| `CODEGRAPHV_INSTALL_DIR`, `CODEGRAPHV_VERSION` | Install-script / upgrade location and version |
| `CODEGRAPHV_MCP_TOOLS` | Comma list of MCP tools to list (default: all nine) |
| `CODEGRAPHV_MCP_EXACT=1` | Exact MCP session profile for search/callers/callees/impact/explore |
| `CODEGRAPHV_NO_AUTO_SYNC=1` | CLI reads warn about staleness instead of auto-syncing first |
| `CODEGRAPHV_AUTO_UPGRADE=1` | Opt-in seamless auto-upgrade in a running server |
| `CODEGRAPHV_PROMPT_HOOK_TIMEOUT_MS` | Claude prompt-hook budget in ms (100-5000) |
| `CODEGRAPHV_VERIFY_ATTESTATION=1`, `CODEGRAPHV_GH` | An install or upgrade also verifies where the download was built, and the GitHub CLI that does it (see [Installation](../installation/)) |
| `CODEGRAPHV_NO_INSTALL_REFRESH=1` | `upgrade` leaves the agents' configuration as it is |
| `CODEGRAPHV_CATCHUP_GATE_TIMEOUT_MS` | How long (ms) the first answer of a session waits for edits made while no session ran; after that they are read in the background (default 3000, `0` = always wait) |
| `CODEGRAPHV_PROJECT_IDLE_TIMEOUT_MS` | How long (ms) another project opened with `projectPath` stays open unused (default 600000, `0` = for the whole session) |
| `CODEGRAPHV_SYNTH_MIN_INTERVAL_MS` | The least time (ms) between two whole-graph passes for dynamic calls while files keep changing (1000 to 86400000; default: no least time) |
| `CODEGRAPHV_FORCE_WATCH=1` | Watch a project on a Windows drive under WSL (`/mnt/…`), which is off by default because it is slow there |
| `CODEGRAPHV_MAX_DIR_WATCHES` | Most folders to watch one by one where the system cannot watch a whole tree (default 50000) |
| `CODEGRAPHV_VALUE_REFS=0` | Index without the links from a constant to the code that reads it |
| `CODEGRAPHV_WAL_HEAL_MB` | Size in MB past which a write-ahead log a killed process left is cut back (default 64) |
| `CODEGRAPHV_PI_GUARD_BLOCK=1` | The search guard in Pi blocks a search instead of only advising |
| `CODEGRAPHV_DEBUG=1`, `CODEGRAPHV_SYNTH_TIMINGS=1` | Diagnostics on standard error: what the engine does, and how long each indexing pass takes |

### For finding a fault in the engine

These turn one optimization or limit off, to compare answers or times with and without it. Leave them unset otherwise.

| Variable | Effect |
|---|---|
| `CODEGRAPHV_NO_REBIND=1` | A sync does not look again at links in unchanged files whose target an edit added, moved or removed, so they can be out of date until `codegraphV index` |
| `CODEGRAPHV_NO_FAST_INIT=1` | The first index of a project is written through the disk's journal, as every later one is |
| `CODEGRAPHV_NO_WAL_DEFER=1` | The write-ahead log is folded into the database during a run, not once at its end |
| `CODEGRAPHV_AMBIGUOUS_NAME_CEILING` | With more definitions of one name than this, a call that only names it is left without a link (default 500) |
| `CODEGRAPHV_PY_ATTR_RETRY_CEILING` | With more waiting Python references than this, a sync does not try them all again after an edit to an attribute's type (default 2000) |
| `CODEGRAPHV_PARALLEL_RESOLVE_MIN` | With more references to resolve than this, the database's indexes are dropped while they are written and built again after (default 150000) |
| `CODEGRAPHV_BIN` | The program that the Pi extension runs, instead of the path the installer wrote |
