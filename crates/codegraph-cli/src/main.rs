use clap::{Args, Parser, Subcommand};
#[cfg(test)]
mod cli_reference;
mod guard_hook;
mod implementations;
mod migrate;
mod phrasing;
mod prompt_hook;
mod remove_cli;
mod upgrade;
mod wire;

/// Indexing allocates heavily on every core. The system allocator on Windows returns large blocks to the kernel and takes a process-wide lock for them, so resolve stops scaling with threads; mimalloc keeps memory per thread (DEV-87).
/// Its feature `no_thp` is on, for on Linux it asks for pages of 2 MB otherwise: one byte in such a page takes all of it, and that was a sixth to a half of the memory of an index run, for no gain in time.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

// mimalloc's own collect, in the C library `mimalloc` links (its Rust binding needs a feature).
extern "C" {
    fn mi_collect(force: bool);
}

/// Return freed memory to the OS: mimalloc keeps it in its heaps otherwise. Forced, it also
/// purges what threads that have ended left behind (and, on the main thread, takes it over).
fn release_memory() {
    // SAFETY: mi_collect takes a bool and only frees memory no allocation still holds.
    unsafe { mi_collect(true) }
}

use codegraph_core::{directory, CodeGraph, IndexOptions, OpenOptions};
use codegraph_mcp::{render, tools::{ToolHandler, ToolResult}};
use codegraph_types::*;
use serde_json::{json, Value};
use std::{
    io::{self, IsTerminal, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Parser)]
#[command(
    name = "codegraphV",
    version,
    about = "Local code intelligence — native Rust executable"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}
#[derive(Args, Clone)]
struct Project {
    /// Project folder, or any folder in it (default: this one).
    #[arg(short, long)]
    path: Option<String>,
}
#[derive(Args)]
struct Symbol {
    /// Name of the symbol; `Type.method` or `Type::method` also works.
    symbol: String,
    #[command(flatten)]
    project: Project,
    /// Only definitions in this file (a path or its end).
    #[arg(short, long)]
    file: Option<String>,
    /// Most relationships (default 20; --exact defaults to 100 so an exact
    /// answer is not silently capped).
    #[arg(short, long)]
    limit: Option<usize>,
    /// Relationships to skip before the page (default 0); pair with
    /// --limit to page past the 100-row cap.
    #[arg(long)]
    offset: Option<usize>,
    /// Print JSON.
    #[arg(short, long, conflicts_with = "exact")]
    json: bool,
    /// Compact labelled exact facts (!exact header, S/E lines, ~ context).
    #[arg(long)]
    exact: bool,
    /// Assert every same-name definition instead of one representative
    /// plus a `~also` count (exact answers only).
    #[arg(long, requires = "exact")]
    expand: bool,
}
#[derive(Subcommand)]
enum Command {
    /// Initialize and index a project.
    Init {
        /// Project folder (default: this one).
        #[arg(default_value = ".")]
        path: String,
        /// Index a folder that looks too broad for a project, such as a home folder.
        #[arg(short, long)]
        force: bool,
        /// Print what each stage of indexing does.
        #[arg(short, long)]
        verbose: bool,
        /// Accepted for compatibility; `init` never prompts.
        #[arg(short, long)]
        yes: bool,
        #[arg(short, long, hide = true)]
        index: bool,
        /// Install CodeGraphV's Git sync hooks (post-commit, post-merge, post-checkout).
        #[arg(long)]
        git_hooks: bool,
        /// Keep .codegraphV/ out of git entirely: its .gitignore ignores itself too. Also converts
        /// an initialized project, without indexing again.
        #[arg(long)]
        local_only: bool,
    },
    /// Rebuild the code graph.
    Index {
        /// Project folder (default: this one).
        #[arg(default_value = ".")]
        path: String,
        /// Index a folder that looks too broad for a project, such as a home folder.
        #[arg(short, long)]
        force: bool,
        /// Print errors only.
        #[arg(short, long)]
        quiet: bool,
        /// Print what each stage of indexing does.
        #[arg(short, long)]
        verbose: bool,
    },
    /// Reconcile changed files with the index.
    Sync {
        /// Project folder, or any folder in it (default: this one).
        #[arg(default_value = ".")]
        path: String,
        /// Print errors only.
        #[arg(short, long)]
        quiet: bool,
    },
    /// Remove this project's index. Agent configuration is removed separately by uninstall.
    Uninit {
        /// Project folder (default: this one).
        #[arg(default_value = ".")]
        path: String,
        /// Do not ask before removing.
        #[arg(short, long)]
        force: bool,
    },
    /// Show index status.
    Status {
        /// Project folder, or any folder in it (default: this one).
        #[arg(default_value = ".")]
        path: String,
        /// Print JSON.
        #[arg(short, long)]
        json: bool,
        /// Exit 1 unless the index is finished, up to date, and every language that should yield
        /// symbols did.
        #[arg(long)]
        strict: bool,
    },
    /// Search indexed symbols (the MCP tool codegraphV_search).
    #[command(alias = "search")]
    Query {
        /// A name, part of one, or words; `kind:function` and the like narrow it.
        search: String,
        #[command(flatten)]
        project: Project,
        /// Most results.
        #[arg(short, long, default_value_t = 10)]
        limit: usize,
        /// Results to skip before the page (default 0); pair with --limit
        /// to page. Exact answers are uncapped, so --exact rejects it.
        #[arg(long, default_value_t = 0, conflicts_with = "exact")]
        offset: usize,
        /// Only this kind, such as function, class or route.
        #[arg(short, long)]
        kind: Option<String>,
        /// Print JSON.
        #[arg(short, long, conflicts_with = "exact")]
        json: bool,
        /// Only definitions with exactly this name, each as `<kind> <path>:<line>`; `n=0` when there
        /// is none.
        #[arg(long)]
        exact: bool,
    },
    /// Find flows and read relevant source.
    Explore {
        /// Symbol and file names, or a question; both ends of a call path give the path.
        #[arg(required=true,num_args=1..)]
        query: Vec<String>,
        #[command(flatten)]
        project: Project,
        /// Most files to show source from, 1 to 20 (default: by the size of the project).
        #[arg(long)]
        max_files: Option<usize>,
        /// Unicode character column for a single-line source fragment.
        #[arg(long)]
        column: Option<usize>,
        /// Content hash from the previous source fragment.
        #[arg(long, requires = "column")]
        source_hash: Option<String>,
        /// Compact labelled exact facts: P path, node S lines and explicit
        /// E lines instead of source bodies.
        #[arg(long, conflicts_with_all = ["column", "source_hash"])]
        exact: bool,
    },
    /// Read a symbol or indexed file.
    Node {
        /// Symbol to read; leave out to read a file with --file.
        name: Option<String>,
        #[command(flatten)]
        project: Project,
        /// File to read, or the one the symbol is defined in.
        #[arg(short, long)]
        file: Option<String>,
        /// First line of the file to print (default 1).
        #[arg(long)]
        offset: Option<usize>,
        /// Most lines of the file to print (default and most 2000).
        #[arg(long)]
        limit: Option<usize>,
        /// List the file's symbols instead of its source.
        #[arg(long)]
        symbols_only: bool,
    },
    /// List tracked files.
    Files {
        #[command(flatten)]
        project: Project,
        /// Only files whose path starts with this.
        #[arg(long)]
        filter: Option<String>,
        /// Only files that match this glob, such as `*.test.ts`.
        #[arg(long)]
        pattern: Option<String>,
        /// Show only test files.
        #[arg(long, conflicts_with = "no_tests")]
        tests: bool,
        /// Exclude test files.
        #[arg(long)]
        no_tests: bool,
        /// How to lay the list out.
        #[arg(long,default_value="tree",value_parser=["tree","flat","grouped","package"])]
        format: String,
        /// Leave out files more than this many folders deep.
        #[arg(long)]
        max_depth: Option<usize>,
        /// Print paths only, without language and symbol count.
        #[arg(long)]
        no_metadata: bool,
        /// Print JSON.
        #[arg(short, long)]
        json: bool,
    },
    /// List what calls a symbol.
    Callers(Symbol),
    /// List what a symbol calls.
    Callees(Symbol),
    /// Show the symbols affected by a change.
    Impact {
        /// Name of the symbol that changes.
        symbol: String,
        #[command(flatten)]
        project: Project,
        /// Only definitions in this file (a path or its end).
        #[arg(short, long)]
        file: Option<String>,
        /// How many steps to follow from the symbol.
        #[arg(short, long, default_value_t = 2)]
        depth: usize,
        /// Print JSON.
        #[arg(short, long, conflicts_with = "exact")]
        json: bool,
        /// Compact labelled exact facts grouped by ~depth, with E edges.
        #[arg(long)]
        exact: bool,
        /// Assert every same-name definition instead of one representative
        /// plus a `~also` count (exact answers only).
        #[arg(long, requires = "exact")]
        expand: bool,
    },
    /// List the types that implement or extend a trait, interface or class.
    Implementations {
        /// Name of the trait, interface or class.
        symbol: String,
        #[command(flatten)]
        project: Project,
        /// Narrow definitions by file path or suffix (no match: show all with a note).
        #[arg(short, long)]
        file: Option<String>,
        /// Levels of subtypes to list (1: direct implementors only).
        #[arg(short, long, default_value_t = 1)]
        depth: u32,
        /// Print JSON.
        #[arg(short, long)]
        json: bool,
    },
    /// List circular imports between files (exits 1 when there are any).
    Cycles {
        /// Project folder, or any folder in it (default: this one).
        #[arg(default_value = ".")]
        path: String,
        /// Print JSON, with every file of each group.
        #[arg(short, long)]
        json: bool,
    },
    /// Show files affected by changes to source files.
    Affected {
        /// Changed files.
        files: Vec<String>,
        #[command(flatten)]
        project: Project,
        /// Also read changed files from standard input, one a line, as `git diff --name-only` prints them.
        #[arg(long)]
        stdin: bool,
        /// How many steps to follow from the changed files.
        #[arg(short, long, default_value_t = 5)]
        depth: u32,
        /// Count files that match this glob as the tests, instead of finding them by name.
        #[arg(short, long)]
        filter: Option<String>,
        /// Print JSON.
        #[arg(short, long)]
        json: bool,
        /// Print only the test files, one a line, for a test runner.
        #[arg(short, long)]
        quiet: bool,
        /// Also follow links across a process boundary: a client's HTTP call to its server's
        /// route, a Tauri command or an event to its handler in another process.
        #[arg(long)]
        cross_tier: bool,
        /// Print only the affected test files, as before 0.0.16 (`--quiet` always prints only tests).
        #[arg(long)]
        tests_only: bool,
    },
    /// Build task context from the graph.
    Context {
        /// What you are about to do, in words or symbol names.
        #[arg(required=true,num_args=1..)]
        task: Vec<String>,
        #[command(flatten)]
        project: Project,
        /// Form of the answer.
        #[arg(short,long,default_value="markdown",value_parser=["markdown","json"])]
        format: String,
        /// Most symbols to include (default 20).
        #[arg(short = 'n', long)]
        max_nodes: Option<usize>,
        /// Leave the source out.
        #[arg(long)]
        no_code: bool,
    },
    /// Run the MCP server for coding agents (`serve --mcp`, on stdin/stdout).
    ///
    /// Every tool is listed by default. CODEGRAPHV_MCP_TOOLS, a comma list such as
    /// `explore,callers,context`, lists only those.
    Serve {
        #[command(flatten)]
        project: Project,
        /// Speak MCP on standard input and output.
        #[arg(long)]
        mcp: bool,
        /// Do not watch the project for edits.
        #[arg(long)]
        no_watch: bool,
        /// Accepted for host compatibility; codegraphV has no telemetry to disable.
        #[arg(long)]
        no_telemetry: bool,
        /// Resume a session from a handoff file written by a previous binary
        /// before an exec self-restart (internal; Phase 2 seamless update).
        #[arg(long, hide = true)]
        resume: Option<String>,
        /// Validate a resume handoff file and exit 0 when this binary can
        /// resume from it, 1 when it cannot (internal pre-check).
        #[arg(long, hide = true)]
        resume_check: Option<String>,
    },
    #[command(name = "__daemon", hide = true)]
    DaemonServer {
        #[arg(long)]
        path: String,
        #[arg(long, default_value_t = 600)]
        idle_timeout: u64,
    },
    /// Show or stop the current project's native background server.
    #[command(alias = "daemons")]
    Daemon {
        #[command(flatten)]
        project: Project,
        /// Stop the server.
        #[arg(long)]
        stop: bool,
        /// Print JSON.
        #[arg(short, long)]
        json: bool,
    },
    /// Remove a stale database lock after its owner has exited.
    Unlock {
        /// Project folder, or any folder in it (default: this one).
        #[arg(default_value = ".")]
        path: String,
    },
    /// Connect codegraphV to coding agents.
    Install {
        /// Agents to set up, separated by commas; `auto` is the ones found here, `all` every one.
        #[arg(short, long, default_value = "auto", long_help = install_targets_help("Agents to set up"))]
        target: String,
        /// `global` (default) writes your own agent settings, `local` this project's.
        #[arg(short,long,value_parser=["global","local"])]
        location: Option<String>,
        /// Do not ask before writing.
        #[arg(short, long)]
        yes: bool,
        /// Also index this project.
        #[arg(short, long)]
        init: bool,
        /// Do not pre-approve the codegraphV tools in the agents that ask for each tool.
        #[arg(long)]
        no_permissions: bool,
        /// Prompt hook choice (Claude Code, Codex CLI); refresh preserves it by default.
        #[arg(long, value_parser=["preserve", "on", "off"])]
        prompt_hook: Option<String>,
        /// Print one target's MCP configuration (or `auto`: each detected target's) and change
        /// nothing.
        #[arg(long)]
        print_config: Option<String>,
        /// Bring the agents already set up to this version, without asking.
        #[arg(long)]
        refresh: bool,
        /// Show the files install would change, and change nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove codegraphV configuration from coding agents.
    Uninstall {
        /// Agents to remove codegraphV from, separated by commas; `all` also removes the program.
        #[arg(short, long, default_value = "all", long_help = install_targets_help("Agents to remove codegraphV from"))]
        target: String,
        /// `global` (default) edits your own agent settings, `local` this project's.
        #[arg(short,long,value_parser=["global","local"])]
        location: Option<String>,
        /// Do not ask before removing.
        #[arg(short, long)]
        yes: bool,
        /// Keep the codegraphV program itself.
        #[arg(long)]
        keep_cli: bool,
    },
    /// UserPromptSubmit hook (Claude Code, Codex CLI): inject codegraphV context for structural
    /// prompts (reads {prompt,cwd} JSON on stdin).
    #[command(hide = true)]
    PromptHook,
    /// Claude PreToolUse hook: deny searches for indexed symbols until codegraphV was asked
    /// (reads the hook event JSON on stdin).
    #[command(hide = true)]
    GuardHook,
    /// Update codegraphV to the latest release, or to the version given.
    Upgrade {
        /// Release to install, for example v0.0.2 (default: the latest)
        version: Option<String>,
        /// Show current and latest versions without changing anything
        #[arg(long)]
        check: bool,
        /// Reinstall even when already on that version
        #[arg(long)]
        force: bool,
        /// Revert to the previous version the installer kept (`codegraphV.prev`) and
        /// stop auto-upgrade reinstalling this version
        #[arg(long, conflicts_with_all = ["version", "check", "force"])]
        rollback: bool,
    },
    /// Move from the original codegraph to codegraphV: agent configuration, project indexes
    /// (kept, not rebuilt) and the original's install.
    Migrate {
        /// Show what would change and change nothing
        #[arg(long)]
        dry_run: bool,
        /// Do not ask before changing anything
        #[arg(short, long)]
        yes: bool,
        /// Another project folder whose .codegraph/ index to move (repeatable)
        #[arg(long = "path", value_name = "DIR")]
        paths: Vec<std::path::PathBuf>,
    },
    /// Print the installed version.
    Version,
}
fn main() {
    codegraph_core::memory::set_release_memory(release_memory);
    if let Err(error) = run() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}
fn root(path: Option<&str>) -> Result<String> {
    let path = path.unwrap_or(".");
    let absolute = nodepath::resolve(&[path]);
    directory::find_nearest_code_graph_root(&absolute).ok_or_else(|| {
        format!("Project is not indexed: {absolute}. Run `codegraphV init` first.").into()
    })
}
fn open(project: &Project) -> Result<CodeGraph> {
    Ok(CodeGraph::open(
        &root(project.path.as_deref())?,
        OpenOptions::default(),
    )?)
}
/// Said on stderr by a read command that finds another process rebuilding the index, so a `--json`
/// answer stays parseable.
const REBUILD_NOTE: &str = "A rebuild of this index is in progress (another codegraphV process is indexing); answers may be incomplete until it finishes.";

/// Open the index for a command that only reads it. Migrations, bulk-load repair and WAL
/// maintenance are the writer's: a read-write open during a full index recreates the indexes the
/// indexer dropped for its bulk load, and the indexer's next write then fails with "database is
/// locked" (upstream 01873666, 475e56b2). `announce` says on stderr when another process is rebuilding.
fn open_read_only(project: &Project, announce: bool) -> Result<CodeGraph> {
    let cg = CodeGraph::open(&root(project.path.as_deref())?, OpenOptions { read_only: true, ..OpenOptions::default() })?;
    if announce && cg.is_rebuild_in_progress() {
        eprintln!("{REBUILD_NOTE}");
    }
    Ok(cg)
}
/// Files `cycles` prints per group; `--json` lists them all.
const CYCLE_FILES_SHOWN: usize = 12;

/// The `cycles` report: one numbered group per set of files that import each other.
/// Most use sites `query` prints under a field.
const FIELD_USES_SHOWN: usize = 10;

/// Under a field result, the lines that read or set it, with the function and the line's text
/// (real-usage report 0.0.14, finding 3: the line that implements a flag is what the query is for).
fn print_field_uses(cg: &CodeGraph, field: &Node) -> Result<()> {
    let mut uses: Vec<(Node, u32)> = Vec::new();
    for edge in cg.get_incoming_edges(&field.id)? {
        if edge.kind != EdgeKind::References {
            continue;
        }
        if let (Some(source), Some(line)) = (cg.get_node(&edge.source)?, edge.line) {
            uses.push((source, line));
        }
    }
    if uses.is_empty() {
        return Ok(());
    }
    uses.sort_by(|a, b| (&a.0.file_path, a.1).cmp(&(&b.0.file_path, b.1)));
    uses.dedup_by(|a, b| a.0.file_path == b.0.file_path && a.1 == b.1);
    println!("  Used at:");
    let mut files: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    for (source, line) in uses.iter().take(FIELD_USES_SHOWN) {
        let lines = files.entry(source.file_path.clone()).or_insert_with(|| {
            std::fs::read_to_string(std::path::Path::new(cg.project_root()).join(&source.file_path))
                .map(|text| text.lines().map(str::to_owned).collect())
                .unwrap_or_default()
        });
        let text = lines.get((*line as usize).saturating_sub(1)).map_or("", |l| l.trim());
        println!("    {}:{line}  {}  {text}", source.file_path, source.name);
    }
    if uses.len() > FIELD_USES_SHOWN {
        println!("    ... and {} more", uses.len() - FIELD_USES_SHOWN);
    }
    Ok(())
}

fn render_cycles(cycles: &[Vec<String>], as_json: bool) -> Result<String> {
    if as_json {
        return Ok(format!("{}
", serde_json::to_string_pretty(&json!({"count": cycles.len(), "cycles": cycles}))?));
    }
    if cycles.is_empty() {
        return Ok("No circular imports found
".into());
    }
    // Distinct files: a file in two groups is one file (finding 20 counted it twice).
    let files = cycles.iter().flatten().collect::<std::collections::HashSet<_>>().len();
    let mut out = format!("
Circular imports: {} group{}, {files} files

", cycles.len(), if cycles.len() == 1 { "" } else { "s" });
    for (i, group) in cycles.iter().enumerate() {
        out += &format!("{}. {} files
", i + 1, group.len());
        for file in group.iter().take(CYCLE_FILES_SHOWN) {
            out += &format!("   {file}
");
        }
        if group.len() > CYCLE_FILES_SHOWN {
            out += &format!("   ... and {} more (--json lists them all)
", group.len() - CYCLE_FILES_SHOWN);
        }
        out += "
";
    }
    Ok(out)
}
/// Sync re-reads changed files only, so files left alone keep what an older engine extracted.
/// Warn and carry on: the git hooks discard this output, so refusing would quietly stop them
/// after every upgrade (upstream 0603ad9e).
fn warn_if_built_by_older_engine(cg: &CodeGraph) {
    if cg.is_index_stale() {
        eprintln!("Warning: this index was built by an older CodeGraphV engine, and sync only re-reads changed files. Run \"codegraphV index\" for a full rebuild.");
    }
}
fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
/// The `--target` help with every name it takes. @param what: what the names are for.
fn install_targets_help(what: &str) -> String {
    format!("{what}, separated by commas, or `auto` (the ones found here), `all` or `none`:\n{}", codegraph_installer::TARGETS.join(", "))
}
/// What `install` says when target auto finds no supported client.
const NO_CLIENT_FOUND: &str = "No supported coding agent was found on this machine, so nothing was changed. Name one with --target (for example --target claude); --print-config <target> shows its configuration.";
/// P1 (0.0.17): a one-shot CLI read must not silently answer from a stale
/// index. When files changed since the last sync, sync silently and blocking
/// before answering (through the daemon when one serves the project, so its
/// watcher stays the only writer). `CODEGRAPHV_NO_AUTO_SYNC=1` opts out and
/// warns on stderr instead; a failed sync also warns, never silently stale.
/// `status` does not call this: reporting staleness is its job.
fn ensure_fresh(project: &Project) -> Result<()> {
    let root = root(project.path.as_deref())?;
    let cg = CodeGraph::open(&root, OpenOptions { read_only: true, ..OpenOptions::default() })?;
    if cg.is_rebuild_in_progress() {
        // Never race a rebuild; the caller's read-only open announces it.
        cg.close();
        return Ok(());
    }
    // Fast probe first (stat + name scan): the full changed-files check
    // costs hundreds of ms on a large repo and would tax every fresh read.
    let probe = cg.has_changed_files_fast();
    cg.close();
    // The stamp records the newest directory mtime a previous auto-sync
    // already reconciled; without it a once-touched directory (whose sync
    // changed no file, so indexed_at never advanced) would re-sync forever.
    let stamp_path = std::path::Path::new(&directory::get_code_graph_dir(&root)).join("auto-sync-probe.txt");
    let stamp: i64 = std::fs::read_to_string(&stamp_path).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let max_dir_mtime = match probe {
        Ok((false, max_dir_mtime, indexed_at)) if max_dir_mtime <= stamp.max(indexed_at) => return Ok(()),
        Ok((_, max_dir_mtime, _)) => max_dir_mtime,
        Err(error) => {
            eprintln!("Warning: could not check whether the index is stale ({error}); answers may miss recent edits. Run `codegraphV sync`.");
            return Ok(());
        }
    };
    let write_stamp = |stamp_path: &std::path::Path| {
        let _ = std::fs::write(stamp_path, max_dir_mtime.to_string());
    };
    if std::env::var("CODEGRAPHV_NO_AUTO_SYNC").as_deref() == Ok("1") {
        eprintln!("Warning: files changed since the last sync and CODEGRAPHV_NO_AUTO_SYNC=1, so answers may be stale. Run `codegraphV sync`.");
        return Ok(());
    }
    if codegraph_mcp::daemon::sync(&root).is_some() {
        write_stamp(&stamp_path);
        return Ok(());
    }
    let mut cg = match CodeGraph::open(&root, OpenOptions::default()) {
        Ok(cg) => cg,
        Err(error) => {
            eprintln!("Warning: auto-sync could not open the index ({error}); answers may be stale. Run `codegraphV sync`.");
            return Ok(());
        }
    };
    match cg.sync(&IndexOptions::default(), None) {
        Ok(_) => write_stamp(&stamp_path),
        Err(error) => eprintln!("Warning: auto-sync failed ({error}); answers may be stale. Run `codegraphV sync`."),
    }
    cg.close();
    Ok(())
}
fn tool(project: Project, name: &str, args: Value) -> Result<()> {
    // P1 covers the symbol-reading commands; `files` only lists the index
    // as it is (a migrated index must stay byte-identical under it).
    if name != "codegraphV_files" {
        ensure_fresh(&project)?;
    }
    let path = root(project.path.as_deref())?;
    let mut handler = ToolHandler::new(Some(path), false);
    handler.catch_up = false; // ensure_fresh above already synced; no second catch-up
    handler.read_only = true;
    let result = handler.call(name, &args);
    if handler.rebuild_in_progress() {
        eprintln!("{REBUILD_NOTE}");
    }
    if result.is_error {
        return Err(phrasing::as_cli(&result.message()).into());
    }
    let missing = print_answer(&result);
    drop(handler);
    if missing {
        exit_missing();
    }
    Ok(())
}
/// Prints a lookup's answer as the CLI says it; true when the symbol asked
/// about is not in the index.
fn print_answer(result: &ToolResult) -> bool {
    println!("{}", phrasing::as_cli(&result.message()));
    result.not_found
}
/// Exit 1 for a symbol or project that is not there, so a script can tell; the
/// message itself is already on stdout.
fn exit_missing() -> ! {
    let _ = io::Write::flush(&mut io::stdout());
    std::process::exit(1);
}
/// Whether a lookup's JSON names no definition of the symbol asked about.
fn no_targets(data: &Value) -> bool {
    data["targets"].as_array().is_none_or(|targets| targets.is_empty())
}
/// `n` with thousands separators, as `status` prints counts.
/// @param n: the count.
fn format_number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Up to three of `paths`, and how many more there are.
fn sample_paths(paths: &[String]) -> String {
    let shown = paths.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if paths.len() > 3 { format!("{shown} (+{} more)", format_number(paths.len() as u64 - 3)) } else { shown }
}

/// `status`'s files-by-language rows, each with how many files yielded symbols when that isn't all of them, and a warning for a language where none did (upstream 7889da66).
/// @param cg: the open project; @param coverage: files and files with symbols, by language.
fn print_language_coverage(cg: &CodeGraph, coverage: &codegraph_core::codegraph::LanguageCoverage) -> Result<()> {
    let mut rows: Vec<(String, u64)> = cg
        .get_stats()?
        .files_by_language
        .iter()
        .filter(|(_, n)| **n > 0)
        .map(|(l, n)| (l.as_str().to_string(), *n))
        .collect();
    rows.sort_by_key(|row| std::cmp::Reverse(row.1));
    println!("\nFiles by Language:");
    for (language, count) in &rows {
        let with_symbols = match coverage.parsed_files_by_language.get(language) {
            Some(parsed) if parsed != count => format!("  ({} with symbols)", format_number(*parsed)),
            _ => String::new(),
        };
        println!("  {language:<15} {}{with_symbols}", format_number(*count));
    }
    // Worded for both causes: a lone config stub with nothing to extract reads exactly like a
    // parser that isn't working, and the file names are what tell them apart.
    if !coverage.unparsed_languages.is_empty() {
        let files = cg.get_files()?;
        println!();
        for language in &coverage.unparsed_languages {
            let paths: Vec<String> = files.iter().filter(|f| f.language.as_str() == language).map(|f| f.path.clone()).collect();
            println!("Warning: No symbols came from any {language} file — fine if they hold no code, otherwise its parser isn't working: {}", sample_paths(&paths));
        }
    }
    Ok(())
}

/// `init` on a project whose index is complete and built by this engine: sync the files changed
/// since, and leave the rest to the watcher and git hooks. Returns false when a full index is
/// needed instead: no index, an unfinished one, or one an older extraction engine built.
fn sync_current_index(root: &str) -> Result<bool> {
    if !directory::is_initialized(root) {
        return Ok(false);
    }
    let mut cg = CodeGraph::open(root, OpenOptions::default())?;
    let current = cg.get_last_indexed_at()?.is_some()
        && matches!(cg.get_index_state(), Some(codegraph_core::codegraph::IndexState::Complete))
        && !cg.is_index_stale();
    if current {
        // As `sync` does: a daemon serving the project syncs it, so this never races its watcher.
        let changed = match codegraph_mcp::daemon::sync(root) {
            Some(result) => ["filesAdded", "filesModified", "filesRemoved"]
                .iter()
                .map(|key| result[*key].as_u64().unwrap_or(0))
                .sum::<u64>() as usize,
            None => {
                let result = cg.sync(&IndexOptions::default(), None)?;
                result.files_added + result.files_modified + result.files_removed
            }
        };
        println!("Already indexed; synced {changed} changed file(s). Run \"codegraphV index\" for a full rebuild.");
    }
    cg.close();
    Ok(current)
}

fn index_project(path: &str, force: bool, verbose: bool, quiet: bool) -> Result<()> {
    let root = nodepath::resolve(&[path]);
    if let Some(reason) = codegraph_core::utils::validate_project_path(&root) {
        return Err(reason.into());
    }
    if !force {
        if let Some(reason) = directory::unsafe_index_root_reason(&root) {
            return Err(format!("{reason}; pass --force to index this directory.").into());
        }
    }
    let mut cg = if directory::is_initialized(&root) {
        CodeGraph::open(&root, OpenOptions::default())?
    } else {
        CodeGraph::init(&root)?
    };
    let cancelled = Arc::new(AtomicBool::new(false));
    let signal = cancelled.clone();
    ctrlc::set_handler(move || {
        signal.store(true, Ordering::SeqCst);
    })?;
    let result = cg.index_all(
        &IndexOptions {
            verbose,
            ..Default::default()
        },
        None,
        Some(&cancelled),
    )?;
    if !quiet {
        print_json(&result)?;
    }
    cg.close();
    if !result.success {
        return Err("Indexing did not complete; see the errors above.".into());
    }
    Ok(())
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let command = match cli.command {
        Some(command) => command,
        None if io::stdin().is_terminal() => Command::Install {
            target: "auto".into(),
            location: None,
            yes: false,
            init: false,
            no_permissions: false,
            prompt_hook: None,
            print_config: None,
            refresh: false,
            dry_run: false,
        },
        None => {
            use clap::CommandFactory;
            Cli::command().print_help()?;
            println!();
            return Ok(());
        }
    };
    match command {
        Command::Version => println!("{}", env!("CARGO_PKG_VERSION")),
        Command::Migrate { dry_run, yes, paths } => {
            let code = migrate::run(migrate::Options { dry_run, yes, paths })?;
            if code != 0 {
                std::process::exit(code);
            }
        }
        Command::PromptHook => prompt_hook::run(),
        Command::GuardHook => guard_hook::run(),
        Command::Upgrade {
            version,
            check,
            force,
            rollback,
        } => {
            let code = if rollback {
                upgrade::rollback()
            } else {
                upgrade::run(version, check, force)
            };
            if code != 0 {
                std::process::exit(code);
            }
        }
        Command::Init {
            path,
            force,
            verbose,
            git_hooks,
            local_only,
            ..
        } => {
            let root = nodepath::resolve(&[&path]);
            // `--local-only` on an initialized project only converts the file (upstream fb71a9f4).
            if !(local_only && directory::is_initialized(&root)) && !sync_current_index(&root)? {
                index_project(&path, force, verbose, false)?;
            }
            if local_only {
                let file = format!("{}/.gitignore", std::path::Path::new(&directory::get_code_graph_dir(&root)).file_name().unwrap_or_default().to_string_lossy());
                match directory::make_gitignore_local_only(&root)? {
                    directory::LocalOnlyGitignore::Linked => println!("Left {file} alone because it is linked or is not a regular file."),
                    directory::LocalOnlyGitignore::Written => println!("{file} now ignores itself, so nothing of CodeGraphV's shows in git."),
                    directory::LocalOnlyGitignore::Unchanged => println!("{file} already ignores itself."),
                    directory::LocalOnlyGitignore::Customized => println!("Left {file} as it is because it has your own rules. A lone * in it would keep the whole folder out of git."),
                    directory::LocalOnlyGitignore::Tracked => println!("Left {file} as it is because it is committed to this repository, so changing it would show up in git."),
                }
            }
            if git_hooks {
                let root = nodepath::resolve(&[&path]);
                let result = codegraph_sync::git_hooks::install_git_sync_hook(&root, None)?;
                if let Some(reason) = &result.skipped {
                    println!("Git sync hooks skipped: {reason}");
                } else {
                    let names: Vec<_> = result.installed.iter().map(|h| h.as_str()).collect();
                    println!("Installed Git sync hooks: {}", names.join(", "));
                    if let Some(unsupported) = &result.unsupported {
                        let names: Vec<_> = unsupported.iter().map(|h| h.as_str()).collect();
                        println!("Kept existing non-shell hooks unchanged: {}", names.join(", "));
                    }
                }
            }
        }
        Command::Index {
            path,
            force,
            quiet,
            verbose,
        } => index_project(&path, force, verbose, quiet)?,
        Command::Sync { path, quiet } => {
            // A daemon serving the project syncs it with its own watcher: one writer, nothing
            // waiting on the lock. Without one (or an older one), sync here as before.
            let project = root(Some(&path))?;
            if let Some(result) = codegraph_mcp::daemon::sync(&project) {
                if !quiet {
                    print_json(&result)?;
                    let cg = CodeGraph::open(&project, OpenOptions { read_only: true, ..OpenOptions::default() })?;
                    warn_if_built_by_older_engine(&cg);
                    cg.close();
                }
                return Ok(());
            }
            let mut cg = open(&Project { path: Some(path) })?;
            let result = cg.sync(&IndexOptions::default(), None)?;
            if !quiet {
                print_json(&result)?;
                warn_if_built_by_older_engine(&cg);
            }
            cg.close();
        }
        Command::Uninit { path, force } => {
            let root = nodepath::resolve(&[&path]);
            if !directory::is_initialized(&root) {
                println!("No CodeGraphV index in {root}");
                return Ok(());
            }
            if !force && !confirm(&format!("Remove {}?", directory::get_code_graph_dir(&root)))? {
                return Ok(());
            }
            // Owned Git hook blocks go first: they only need the project path, and leaving
            // them behind after removing the index would run `sync` against nothing.
            match codegraph_sync::git_hooks::remove_git_sync_hook(&root, None) {
                Ok(result) if !result.installed.is_empty() => {
                    let names: Vec<_> = result.installed.iter().map(|h| h.as_str()).collect();
                    println!("Removed Git sync hooks: {}", names.join(", "));
                }
                Ok(_) => {}
                Err(error) => eprintln!("Warning: could not remove Git sync hooks: {error}"),
            }
            // A live daemon owns the database; stop it and wait for it to release the endpoint
            // and lock before deleting the directory (A06).
            if codegraph_mcp::daemon::stop(&root).unwrap_or(false) {
                let endpoint = std::path::Path::new(&directory::get_code_graph_dir(&root))
                    .join("native-daemon.json");
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while endpoint.exists() && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
            directory::remove_directory(&root).map_err(|error| {
                format!(
                    "Could not remove the index while another CodeGraphV process is using it ({error}). Stop the MCP server or indexer and retry."
                )
            })?;
            println!("Removed index: {root}");
        }
        Command::Status {
            path,
            json: as_json,
            strict,
        } => {
            // `--strict` (upstream 7889da66): the output is a plain status; only the exit differs.
            let mut strict_failed = false;
            let absolute = nodepath::resolve(&[&path]);
            let initialized = directory::is_initialized(&absolute)
                || directory::find_nearest_code_graph_root(&absolute).is_some();
            if !initialized {
                if as_json {
                    print_json(
                        &json!({"initialized":false,"version":env!("CARGO_PKG_VERSION"),"projectPath":absolute,"indexPath":directory::get_code_graph_dir(&absolute),"lastIndexed":null}),
                    )?;
                } else {
                    println!(
                        "Not initialized: {absolute}\nRun `codegraphV init` to index this project."
                    );
                }
                // A gate with no index to read has proved nothing.
                strict_failed = true;
            } else {
                let cg = open_read_only(&Project { path: Some(path) }, false)?;
                let status = render::status(&cg)?;
                let coverage = cg.get_language_coverage()?;
                if strict {
                    // A grammar that can't load leaves no row and no zero to count, only files the
                    // index doesn't have yet, so "up to date" is part of the gate. Parse errors are
                    // not: one bad fixture shouldn't fail a whole project.
                    let changes = cg.get_changed_files()?;
                    let pending = changes.added.len() + changes.modified.len() + changes.removed.len();
                    strict_failed = status["rebuildInProgress"] == true
                        || matches!(cg.get_index_state().map(|s| s.as_str()), Some("indexing" | "partial" | "failed"))
                        || pending > 0
                        || !cg.get_index_health()?.needs_reindex.is_empty()
                        || !coverage.unparsed_languages.is_empty();
                }
                if as_json {
                    print_json(&status)?;
                } else {
                    println!("Project: {}\nFiles: {}\nSymbols: {}\nEdges: {}\nBackend: {}\nIndex state: {}",cg.project_root(),status["fileCount"],status["nodeCount"],status["edgeCount"],status["backend"],status["index"]["state"]);
                    let changed = &status["index"]["changedSinceSync"];
                    if let Some(files) = changed["files"].as_array().filter(|f| !f.is_empty()) {
                        let total: u64 = ["added", "modified", "removed"].iter().filter_map(|k| changed[*k].as_u64()).sum();
                        let names: Vec<&str> = files.iter().filter_map(Value::as_str).take(5).collect();
                        let more = if total as usize > names.len() { format!(", +{} more", total as usize - names.len()) } else { String::new() };
                        println!(
                            "Changed since the last sync: {total} file{} ({}{more}). Answers miss these edits until `codegraphV sync`.",
                            if total == 1 { "" } else { "s" },
                            names.join(", ")
                        );
                    }
                    print_language_coverage(&cg, &coverage)?;
                    if status["rebuildInProgress"] == true {
                        println!("\n{REBUILD_NOTE}");
                    } else if cg.is_index_stale() {
                        // Sync never advances the extraction stamp, so only a full index helps
                        // (upstream 0410b310).
                        let built = cg.get_index_build_info().version.filter(|v| !v.is_empty())
                            .map_or_else(|| "an earlier version".to_string(), |v| format!("v{}", v.trim_start_matches('v')));
                        println!("\nIndex was built by {built}; re-index to pick up this engine's improvements.\nRun \"codegraphV index\" for a full rebuild");
                    }
                    if let Some(changes) = cg.get_framework_changes_since_index().filter(|_| status["rebuildInProgress"] != true) {
                        let changed = [("added", &changes.added), ("removed", &changes.removed)]
                            .iter()
                            .filter(|(_, names)| !names.is_empty())
                            .map(|(what, names)| format!("{what} {}", names.join(", ")))
                            .collect::<Vec<_>>()
                            .join("; ");
                        println!("\nFrameworks changed since the last full index ({changed}); files indexed before then were read without the change.\nRun `codegraphV index` to re-index every file with them.");
                    }
                }
                cg.close();
            }
            if strict && strict_failed {
                std::process::exit(1);
            }
            if !initialized {
                exit_missing();
            }
        }
        Command::Query {
            search,
            project,
            limit,
            offset,
            kind,
            json: as_json,
            exact,
        } => {
            // B-02: an empty query must error, not list the index. search_nodes
            // with no text falls back to listing every node, so the guard has
            // to live here, before any search runs. (A kind-only query such
            // as "kind:function" is non-empty and still lists as before.)
            if search.trim().is_empty() {
                return Err("query must be a non-empty string.".into());
            }
            ensure_fresh(&project)?;
            let cg = open_read_only(&project, true)?;
            if exact {
                let kind = kind
                    .as_deref()
                    .map(|k| NodeKind::parse(k).ok_or_else(|| format!("Unknown node kind: {k}")))
                    .transpose()?;
                print!("{}", codegraph_mcp::exact::query(&cg, &search, limit, kind)?);
                cg.close();
                return Ok(());
            }
            // One effective limit drives the query, the sentinel row, the warning and output.
            // The cap is a hard ceiling; a request above it must not look complete.
            let effective = limit.clamp(1, 10_000);
            let results = cg.search_nodes(
                &search,
                &SearchOptions {
                    limit: Some(effective + 1),
                    offset: Some(offset),
                    kinds: kind
                        .as_deref()
                        .map(|k| {
                            NodeKind::parse(k).ok_or_else(|| format!("Unknown node kind: {k}"))
                        })
                        .transpose()?
                        .map(|k| vec![k]),
                    ..Default::default()
                },
            )?;
            let truncated = results.len() > effective;
            if truncated {
                let requested = if effective != limit {
                    format!(" (requested {limit}; maximum {effective})")
                } else {
                    String::new()
                };
                eprintln!("Results truncated at {effective}{requested}; pass --offset {} for the next page or --limit to widen.", offset + effective);
            }
            if as_json {
                print_json(&results.into_iter().take(effective).collect::<Vec<_>>())?;
            } else {
                println!("\nSearch Results for \"{search}\":\n");
                for r in results.into_iter().take(effective) {
                    println!(
                        "{:<12} {}\n  {}:{}",
                        r.node.kind.as_str(),
                        r.node.name,
                        r.node.file_path,
                        r.node.start_line
                    );
                    if let Some(sig) = &r.node.signature {
                        println!("  {sig}");
                    }
                    if r.node.kind == NodeKind::Field {
                        print_field_uses(&cg, &r.node)?;
                    }
                    println!();
                }
            }
            cg.close();
        }
        Command::Explore {
            query,
            project,
            max_files,
            column,
            source_hash,
            exact,
        } => {
            if exact {
                ensure_fresh(&project)?;
                let cg = open_read_only(&project, true)?;
                print!("{}", codegraph_mcp::exact_paths::explore(&cg, &query.join(" "))?);
                cg.close();
                return Ok(());
            }
            let mut args = json!({"query":query.join(" ")});
            if let Some(n) = max_files {
                args["maxFiles"] = json!(n);
            }
            if let Some(n) = column {
                args["column"] = json!(n);
            }
            if let Some(hash) = source_hash {
                args["sourceHash"] = json!(hash);
            }
            tool(project, "codegraphV_explore", args)?;
        }
        Command::Node {
            name,
            project,
            file,
            offset,
            limit,
            symbols_only,
        } => {
            let mut args = json!({"includeCode":true,"symbolsOnly":symbols_only});
            if let Some(s) = name {
                args["symbol"] = json!(s);
            }
            if let Some(f) = file {
                args["file"] = json!(f);
            }
            if let Some(n) = offset {
                args["offset"] = json!(n);
            }
            if let Some(n) = limit {
                args["limit"] = json!(n);
            }
            tool(project, "codegraphV_node", args)?;
        }
        Command::Files {
            project,
            filter,
            pattern,
            tests,
            no_tests,
            format,
            max_depth,
            no_metadata,
            json: as_json,
        } => {
            // `--tests` / `--no-tests` filter before any output format (upstream b6ea6179).
            let only_tests = (tests || no_tests).then_some(tests);
            let mut args = json!({"path":filter,"pattern":pattern,"format":format,"maxDepth":max_depth,"includeMetadata":!no_metadata,"whole":true});
            if let Some(only) = only_tests {
                args["tests"] = json!(only);
            }
            if as_json {
                let cg = open_read_only(&project, true)?;
                let mut files = wire::files(&cg, filter.as_deref(), pattern.as_deref())?;
                if let Some(only) = only_tests {
                    files.retain(|f| codegraph_search::query_utils::is_test_path(&f.path) == only);
                }
                print_json(&wire::file_json(&files))?;
                cg.close();
            } else {
                tool(project, "codegraphV_files", args)?;
            }
        }
        Command::Callers(s) => symbol_command(s, true)?,
        Command::Callees(s) => symbol_command(s, false)?,
        Command::Cycles { path, json: as_json } => {
            let cg = open_read_only(&Project { path: Some(path) }, true)?;
            let cycles = cg.find_circular_dependency_groups()?;
            cg.close();
            print!("{}", render_cycles(&cycles, as_json)?);
            // Any cycle fails, so `codegraphV cycles || exit 1` is a CI check.
            if !cycles.is_empty() {
                // exit() skips destructors: a piped --json must reach its reader whole.
                io::Write::flush(&mut io::stdout())?;
                std::process::exit(1);
            }
        }
        Command::Implementations {
            symbol,
            project,
            file,
            depth,
            json: as_json,
        } => {
            let cg = open_read_only(&project, true)?;
            let request = implementations::Request { symbol: &symbol, file: file.as_deref(), depth, json: as_json };
            let missing = print_answer(&implementations::run(&cg, &request)?);
            cg.close();
            if missing {
                exit_missing();
            }
        }
        Command::Impact {
            symbol,
            project,
            file,
            depth,
            json: as_json,
            exact,
            expand,
        } => {
            let args = json!({"symbol":symbol,"file":file,"depth":depth,"expand":expand});
            ensure_fresh(&project)?;
            let cg = open_read_only(&project, true)?;
            if exact {
                let missing = print_answer(&codegraph_mcp::exact::impact(&cg, &args)?);
                cg.close();
                if missing {
                    exit_missing();
                }
                return Ok(());
            }
            let missing;
            if as_json {
                let data = wire::impact(&cg, &args)?;
                print_json(&data)?;
                missing = no_targets(&data);
                // On stderr, so stdout stays JSON (upstream #3260).
                if let Some(notice) = render::drift_notice(&cg, &data) {
                    eprintln!("{notice}");
                }
            } else {
                missing = print_answer(&render::impact(&cg, &args)?);
            }
            cg.close();
            if missing {
                exit_missing();
            }
        }
        Command::Context {
            task,
            project,
            format,
            max_nodes,
            no_code,
        } => {
            let cg = open_read_only(&project, true)?;
            let result = cg.build_context(
                &TaskInput::Text(task.join(" ")),
                &BuildContextOptions {
                    format: Some(if format == "json" {
                        ContextFormat::Json
                    } else {
                        ContextFormat::Markdown
                    }),
                    max_nodes,
                    include_code: Some(!no_code),
                    ..Default::default()
                },
            )?;
            match result {
                codegraph_context::BuildOutput::Text(s) => println!("{s}"),
                codegraph_context::BuildOutput::Context(context) => print_json(&context)?,
            };
            cg.close();
        }
        Command::Affected {
            mut files,
            project,
            stdin,
            depth,
            filter,
            json: as_json,
            quiet,
            cross_tier,
            tests_only,
        } => {
            let cg = open_read_only(&project, true)?;
            if stdin {
                let mut input = String::new();
                io::stdin().read_to_string(&mut input)?;
                files.extend(
                    input
                        .lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string),
                );
            }
            let affected = wire::affected(&cg, &files, depth, filter.as_deref(), cross_tier)?;
            let names = |key: &str| -> Vec<&str> { affected[key].as_array().into_iter().flatten().filter_map(Value::as_str).collect() };
            let (sources, tests) = (names("affectedFiles"), names("affectedTests"));
            let count = |n: usize, what: &str| format!("{n} {what}{}:", if n == 1 { "" } else { "s" });
            if as_json {
                print_json(&affected)?;
            } else if quiet {
                // One test path per line, for a test runner: scripts pipe this, so it stays tests.
                for file in tests {
                    println!("{file}");
                }
            } else if tests_only {
                println!("{} affected test files:\n{}", tests.len(), tests.join("\n"));
            } else {
                println!("{}\n{}", count(sources.len(), "dependent source file"), sources.join("\n"));
                println!("{}\n{}", count(tests.len(), "affected test file"), tests.join("\n"));
            }
            cg.close();
        }
        Command::Serve {
            project,
            mcp,
            no_watch,
            no_telemetry,
            resume,
            resume_check,
        } => {
            let _ = no_telemetry; // no telemetry is emitted by the native runtime
            // Pre-check for an exec self-restart: validate the handoff and exit
            // without serving. A binary that predates --resume-check fails here,
            // so it never takes over a session it cannot resume.
            if let Some(file) = resume_check {
                return match codegraph_mcp::session::validate_resume(std::path::Path::new(&file)) {
                    Ok(()) => Ok(()),
                    Err(error) => Err(format!("Cannot resume from {file}: {error}").into()),
                };
            }
            if !mcp {
                return Err(
                    "Pass --mcp to serve the MCP protocol over standard input/output.".into(),
                );
            }
            // Exit when the agent that started this server is gone (BUG-89).
            codegraph_core::supervision::start();
            let path = project.path.map(|path| nodepath::resolve(&[&path]));
            let from = path.clone().unwrap_or_else(|| nodepath::resolve(&["."]));
            // A resumed session stays in-process: it IS the fallback session the
            // old binary was serving, and the daemon proxy would have no record
            // of the client's initialize to replay. New sessions use the daemon.
            let shared = if resume.is_some() {
                None
            } else {
                directory::resolve_server_root(&from, true).root
            };
            let proxied = match shared {
                // An exact-profile session stays in-process: the shared
                // daemon serves many clients from one environment, so a
                // proxied exact session could leak its grammar into a
                // human client's session (or lose it to one).
                Some(shared)
                    if !no_watch
                        && std::env::var("CODEGRAPHV_DAEMON").as_deref() != Ok("0")
                        && !codegraph_mcp::tools::mcp_exact() =>
                {
                    codegraph_mcp::daemon::proxy(&shared, &std::env::current_exe()?)?
                }
                _ => false,
            };
            if !proxied {
                if let Some(file) = resume {
                    let state = codegraph_mcp::session::load_resume(std::path::Path::new(&file))
                        .map_err(|error| format!("Cannot resume from {file}: {error}"))?;
                    // The handoff is single-use: remove it once loaded, so a stale
                    // file is never resumed twice.
                    let _ = std::fs::remove_file(&file);
                    let session = codegraph_mcp::session::Session::restore(&state);
                    // The old reader may have consumed input it never framed:
                    // seed the new reader with those bytes, so a line split
                    // across the exec completes instead of dying. Unix only:
                    // on Windows the generic reader has no drain, so the
                    // successor starts with no pending input.
                    #[cfg(unix)]
                    codegraph_mcp::session::serve_stdio(
                        io::stdout().lock(),
                        session,
                        state.pending_input,
                    )?;
                    #[cfg(not(unix))]
                    codegraph_mcp::session::serve_with_session(
                        io::BufReader::new(io::stdin()),
                        io::stdout().lock(),
                        session,
                    )?;
                } else {
                    #[cfg(unix)]
                    codegraph_mcp::session::serve_stdio(
                        io::stdout().lock(),
                        codegraph_mcp::session::Session::new(path, !no_watch),
                        Vec::new(),
                    )?;
                    #[cfg(not(unix))]
                    codegraph_mcp::session::serve(
                        io::BufReader::new(io::stdin()),
                        io::stdout().lock(),
                        path,
                        !no_watch,
                    )?;
                }
            }
        }
        Command::DaemonServer { path, idle_timeout } => {
            // A launcher never starts a daemon for a sensitive folder (see `Serve`). One started
            // by hand for such a folder leaves rather than take the folder's locks and serve it.
            if let Some(refusal) = codegraph_core::utils::sensitive_directory_refusal(&path)
                .or_else(|| directory::resolve_server_root(&path, true).refusal)
            {
                eprintln!("[CodeGraphV daemon] {refusal}; exiting.");
                return Ok(());
            }
            let stop = Arc::new(AtomicBool::new(false));
            let signal = stop.clone();
            ctrlc::set_handler(move || signal.store(true, Ordering::Relaxed))?;
            codegraph_mcp::daemon::run(&path, &stop, std::time::Duration::from_secs(idle_timeout))?;
        }
        Command::Daemon {
            project,
            stop,
            json: as_json,
        } => {
            let root = root(project.path.as_deref())?;
            if stop {
                println!(
                    "{}",
                    if codegraph_mcp::daemon::stop(&root)? {
                        "Stopped native daemon."
                    } else {
                        "No native daemon is running."
                    }
                );
            } else if let Some(status) = codegraph_mcp::daemon::status(&root) {
                if as_json {
                    print_json(&status)?;
                } else {
                    println!(
                        "Native daemon PID {}\nProject: {}\nClients: {}",
                        status["pid"], status["projectPath"], status["clients"]
                    );
                }
            } else if as_json {
                print_json(&json!({"running":false,"projectPath":root}))?;
            } else {
                println!("No native daemon is running for {root}.");
            }
        }
        Command::Unlock { path } => {
            let root = root(Some(&path))?;
            let lock = std::path::Path::new(&directory::get_code_graph_dir(&root)).join("codegraph.lock");
            if !lock.exists() {
                println!("No database lock present.");
            } else {
                let mut guard = codegraph_core::utils::FileLock::new(&lock);
                guard.acquire()?;
                guard.release();
                println!("Removed stale database lock.");
            }
        }
        Command::Install {
            target,
            location,
            yes,
            init,
            no_permissions,
            prompt_hook,
            print_config,
            refresh,
            dry_run,
        } => {
            use codegraph_installer::{Environment, InstallOptions, Location};
            let environment = Environment::current()?;
            let loc = if location.as_deref() == Some("local") {
                Location::Local
            } else {
                Location::Global
            };
            if let Some(id) = print_config {
                if id != "auto" {
                    println!("{}", environment.print_config(&id, loc)?);
                    return Ok(());
                }
                let found = environment.resolve_targets("auto", loc)?;
                if found.is_empty() {
                    println!("{NO_CLIENT_FOUND}");
                }
                for id in found {
                    println!("# {id}: {}\n{}", environment.config_path(&id, loc)?.display(), environment.print_config(&id, loc)?);
                }
                return Ok(());
            }
            let mut targets = environment.resolve_targets(&target, loc)?;
            if targets.is_empty() && target == "auto" && !refresh {
                println!("{NO_CLIENT_FOUND}");
                return Ok(());
            }
            if refresh {
                targets.retain(|id| environment.configured(id, loc));
            }
            if !yes
                && !refresh
                && !dry_run
                && !targets.is_empty()
                && !confirm(&format!(
                    "Configure {} at {} scope?",
                    targets.join(", "),
                    if loc == Location::Global {
                        "global"
                    } else {
                        "local"
                    }
                ))?
            {
                return Ok(());
            }
            let hook_targets: Vec<&str> = targets.iter().map(String::as_str).filter(|t| matches!(*t, "claude" | "codex")).collect();
            let prompt_hook = if let Some(choice) = prompt_hook.as_deref() {
                match choice { "on" => Some(true), "off" => Some(false), _ => None }
            } else if refresh || hook_targets.is_empty() {
                None
            } else if yes || dry_run {
                Some(true)
            } else {
                let where_ = match hook_targets.as_slice() { ["claude"] => "Claude Code only", ["codex"] => "Codex CLI only", _ => "Claude Code and Codex CLI" };
                Some(confirm_default_yes(&format!(
                    "Front-load CodeGraphV on \"how / where / trace\" prompts? Auto-injects structural context so answers need fewer steps (adds a moment to those prompts; {where_}). In Codex, review the new hook once with /hooks."
                ))?)
            };
            let requests: Vec<_> = targets
                .into_iter()
                .map(|id| {
                    (
                        id,
                        InstallOptions {
                            auto_allow: !no_permissions,
                            preserve_permissions: refresh && !no_permissions,
                            prompt_hook,
                            dry_run,
                        },
                    )
                })
                .collect();
            if dry_run {
                println!("Dry run: nothing is changed. Install would make these changes:");
            }
            for (id, result) in environment.apply_many(&requests, loc, false)? {
                for file in result.files {
                    println!("{id}: {} {}", file.action, file.path.display());
                }
                for note in result.notes {
                    println!("{note}");
                }
            }
            if dry_run {
                if init {
                    println!("--init: this project would be indexed.");
                }
                return Ok(());
            }
            if init {
                let root = environment.project.to_string_lossy();
                if let Some(reason) = directory::unsafe_index_root_reason(&root) {
                    return Err(reason.into());
                }
                let mut cg = if directory::is_initialized(&root) {
                    CodeGraph::open(&root, OpenOptions::default())?
                } else {
                    CodeGraph::init(&root)?
                };
                let result = cg.index_all(&IndexOptions::default(), None, None)?;
                print_json(&result)?;
                cg.close();
                if !result.success {
                    return Err("Indexing did not complete.".into());
                }
            }
        }
        Command::Uninstall {
            target,
            location,
            yes,
            keep_cli,
        } => {
            use codegraph_installer::{Environment, Location};
            let environment = Environment::current()?;
            let loc = if location.as_deref() == Some("local") {
                Location::Local
            } else {
                Location::Global
            };
            let targets = environment.resolve_targets(&target, loc)?;
            if !yes
                && !confirm(&format!(
                    "Remove CodeGraphV configuration for {}?",
                    targets.join(", ")
                ))?
            {
                return Ok(());
            }
            for (id, result) in environment.remove_many_as(
                &codegraph_installer::CODEGRAPHV,
                &targets,
                loc,
                false,
            )? {
                for file in result.files {
                    println!("{id}: {} {}", file.action, file.path.display());
                }
                for note in result.notes {
                    println!("{note}");
                }
            }
            // A selected integration cannot establish ownership of the shared executable.
            // Only explicit all-target removal may remove it, and never with known consumers.
            let remaining = codegraph_installer::TARGETS.iter().any(|id|
                environment.configured(id, Location::Global)
                    || environment.supports(id, Location::Local) && environment.configured(id, Location::Local));
            if loc == Location::Global && !keep_cli && target == "all" && !remaining {
                let exe = std::env::current_exe()?;
                let env = |name: &str| std::env::var(name).ok();
                match codegraph_types::paths::home_dir() {
                    Some(home) => {
                        let plan = remove_cli::plan(&exe, &env, &home);
                        remove_cli::execute(&plan, &exe, &env, &home);
                    }
                    None => println!("No home directory found; the codegraphV CLI was left installed."),
                }
            } else if loc == Location::Global && !keep_cli {
                println!("CodeGraphV CLI retained: selected integrations or remaining consumers may share it.");
            }
        }
    }
    Ok(())
}
/// @param s: symbol command arguments; @param callers: incoming direction when true.
fn symbol_command(s: Symbol, callers: bool) -> Result<()> {
    ensure_fresh(&s.project)?;
    let cg = open_read_only(&s.project, true)?;
    // An exact answer must not silently cap at the human-surface default.
    let limit = s.limit.unwrap_or(if s.exact { 100 } else { 20 });
    if s.exact {
        let args = json!({"symbol":s.symbol,"file":s.file,"limit":limit,"offset":s.offset.unwrap_or(0),"expand":s.expand});
        let missing = print_answer(&codegraph_mcp::exact::relations(&cg, &args, callers)?);
        cg.close();
        if missing {
            exit_missing();
        }
        return Ok(());
    }
    let args = json!({"symbol":s.symbol,"file":s.file,"limit":limit,"offset":s.offset.unwrap_or(0)});
    let missing;
    if s.json {
        let data = wire::relations(&cg, &args, callers)?;
        print_json(&data)?;
        missing = no_targets(&data);
        // On stderr, so stdout stays JSON (upstream #3260).
        if let Some(notice) = render::drift_notice(&cg, &data) {
            eprintln!("{notice}");
        }
    } else {
        missing = print_answer(&render::relations(&cg, &args, callers)?);
    }
    cg.close();
    if missing {
        exit_missing();
    }
    Ok(())
}
/// A yes/no question whose default (Enter) is yes; no terminal answers yes, as --yes would.
fn confirm_default_yes(message: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        return Ok(true);
    }
    print!("{message} [Y/n] ");
    io::stdout().flush()?;
    let mut reply = String::new();
    io::stdin().read_line(&mut reply)?;
    Ok(!matches!(reply.trim().to_lowercase().as_str(), "n" | "no"))
}
fn confirm(message: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        return Err("This command needs confirmation. Pass --yes (or --force for uninit) for a non-interactive invocation.".into());
    }
    print!("{message} [y/N] ");
    io::stdout().flush()?;
    let mut reply = String::new();
    io::stdin().read_line(&mut reply)?;
    Ok(matches!(reply.trim().to_lowercase().as_str(), "y" | "yes"))
}
