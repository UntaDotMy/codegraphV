//! The `CodeGraph` facade — port of `src/index.ts`.
//!
//! Wires the store, the extraction orchestrator, the reference resolver and the graph layers over
//! one project, and owns the two long-running flows built from them: `index_all` (a full build)
//! and `sync` (an incremental reconcile that converges on what a full rebuild would produce).
//!
//! The TypeScript facade is async because its work crosses worker threads; this port is
//! synchronous; live watching owns a separate engine connection on its indexing thread.
//! The in-process index mutex becomes a re-entrancy guard, and the WAL checkpoint valve — a worker thread that backfilled the WAL
//! off the writer — becomes "defer auto-checkpointing, fold once at the end".

use crate::directory::{create_directory, is_initialized, remove_directory, validate_directory};
use crate::errors::{CodeGraphError, Result};
use crate::extract::has_grammar_load_failure;
use crate::orchestrator::{ChangedFiles, ExtractionOrchestrator, IndexPhase, IndexProgress, IndexResult, ProgressFn, SyncResult};
use crate::utils::FileLock;
use crate::directory::database_path;
use codegraph_db::{remove_database_files, OpenOptions as DbOpenOptions, Store};
use codegraph_extract::languages::{detect_language, is_file_level_only_language, yields_symbols};
use codegraph_extract::scan::config::load_deprioritize_patterns;
use codegraph_extract::scan::ignore::Ignore;
use codegraph_graph::{GraphQueryManager, GraphTraverser};
use codegraph_resolve::callback_synthesizer::{alias_may_name, has_synthesis_pattern, is_jsx_child_candidate, synthesize_callback_edges};
use codegraph_resolve::module_importers::{
    reopen_name_matched_imports, reopen_references_through_added_files, reopen_references_through_barrels,
    reopen_references_through_changed_defaults, reopen_references_through_declared_packages, ChangedFile, ImportReader,
};
use codegraph_resolve::resolver::changed_routes;
use codegraph_resolve::ReferenceResolver;
use codegraph_search::query_utils::derive_project_name_tokens;
use codegraph_types::{ExtractionError, FileRecord, IndexHealth, Language, Node, NodeKind, Severity, UnresolvedReference};
use indexmap::IndexSet;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The extraction version this engine stamps into an index it builds (`extraction-version.ts`).
/// Bump when a release changes extraction output enough that existing indexes should be rebuilt.
pub const EXTRACTION_VERSION: u32 = 31;

/// The package version stamped as `indexed_with_version`.
pub const PACKAGE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// `project_metadata` key for the Python package-root digest (see `sync`).
const PYTHON_ROOTS_METADATA_KEY: &str = "python_root_fingerprint";
/// Metadata key: the PHP web roots the index placed document-root includes under.
const PHP_WEB_ROOTS_METADATA_KEY: &str = "php_web_roots";
/// Metadata key: the digest of the workspace packages and path dependencies the index was
/// resolved by (see `sync`).
const WORKSPACE_METADATA_KEY: &str = "js_workspace_fingerprint";
/// Metadata key: the frameworks (sorted JSON names) the last full index extracted every file with.
const FRAMEWORKS_AT_INDEX_KEY: &str = "frameworks_at_index";
/// Metadata key: `{added, removed}` — the frameworks a sync detected since the last full index,
/// against `FRAMEWORKS_AT_INDEX_KEY`; '' when none.
const FRAMEWORKS_SINCE_INDEX_KEY: &str = "frameworks_since_index";
/// Metadata key: the frameworks (sorted JSON names) the resolver had at the last full index
/// (upstream 5526e33d). A sync detects again only when it extracts a file, so one that finds just
/// `package.json` changed records nothing in `FRAMEWORKS_SINCE_INDEX_KEY`; the resolver detects on
/// every open, so its set is compared with this one as it is now.
const RESOLVER_FRAMEWORKS_AT_INDEX_KEY: &str = "resolver_frameworks_at_index";
/// The ES module family whose references a moved workspace map re-opens (ESM_IMPORT_LANGUAGES).
const ESM_IMPORT_LANGUAGES: [Language; 8] =
    [Language::TypeScript, Language::Tsx, Language::JavaScript, Language::Jsx, Language::ArkTs, Language::Svelte, Language::Vue, Language::Astro];

/// How long a recreated, not-yet-indexed database is treated as a rebuild in progress.
const RECREATE_GRACE_MS: u128 = 120_000;

/// A single word ("state") can match hundreds of names in a big repo — that is noise. Ceiling for
/// the single-word tier of segment matching; co-occurrence is exempt.
pub const SEGMENT_RARITY_CEILING: i64 = 25;

/// Options for opening an existing CodeGraph project.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenOptions {
    /// Run a sync before returning.
    pub sync: bool,
    /// Open the database read-only.
    pub read_only: bool,
}

/// Options for `index_all` / `sync`.
#[derive(Debug, Clone, Default)]
pub struct IndexOptions {
    /// Enable verbose logging (worker lifecycle, memory, timeouts).
    pub verbose: bool,
    /// Watcher fast path: reconcile ONLY these project-relative paths.
    pub paths: Option<Vec<String>>,
}

/// The frameworks a sync detected since the last full index, against the ones that index extracted
/// every file with: files indexed before the change were read without the added ones and with the
/// removed ones, so a full re-index brings them in line.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FrameworkChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

/// Completeness of the last full index run (`index_state` metadata).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexState {
    Indexing,
    Complete,
    Partial,
    Failed,
}

impl IndexState {
    pub fn as_str(self) -> &'static str {
        match self {
            IndexState::Indexing => "indexing",
            IndexState::Complete => "complete",
            IndexState::Partial => "partial",
            IndexState::Failed => "failed",
        }
    }
}

/// Files found against files that yielded symbols, by language, for `status` (upstream
/// 7889da66): `GraphStats::files_by_language` reads the same for a language that parsed and one
/// that yielded nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageCoverage {
    /// Files that yielded a symbol, for the languages expected to yield any.
    pub parsed_files_by_language: std::collections::BTreeMap<String, u64>,
    /// Of those, the languages with files and no symbols at all.
    pub unparsed_languages: Vec<String>,
}

/// Which engine built the current index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexBuildInfo {
    pub version: Option<String>,
    pub extraction_version: Option<u32>,
}

fn lock_unavailable(message: String) -> CodeGraphError {
    CodeGraphError::LockUnavailable(message)
}

fn emit(progress: &mut Option<ProgressFn<'_>>, phase: IndexPhase, current: usize, total: usize) {
    if let Some(cb) = progress {
        cb(&IndexProgress::new(phase, current, total));
    }
}

fn reborrow<'a, 'b>(progress: &'a mut Option<ProgressFn<'b>>) -> Option<ProgressFn<'a>> {
    progress.as_mut().map(|cb| &mut **cb as ProgressFn<'a>)
}

fn env_flag(name: &str) -> bool {
    std::env::var(name).map(|v| v == "1").unwrap_or(false)
}

fn timings() -> bool {
    std::env::var("CODEGRAPHV_SYNTH_TIMINGS").map(|v| !v.is_empty()).unwrap_or(false)
}

/// Return what a sync or synthesis freed to the OS: a long-lived process (the MCP server, a
/// watcher) otherwise keeps it in the allocator's heaps between edits.
fn release_after(work: &str) {
    let before = if timings() { codegraph_types::memory::rss_anon_mb() } else { None };
    let started = Instant::now();
    let released = codegraph_types::memory::release_memory();
    if timings() {
        let mb = |v: Option<u64>| v.map_or("n/a".to_string(), |mb| format!("{mb} MB"));
        let thread = if std::thread::current().name() == Some("main") { "main" } else { "spawned" };
        eprintln!(
            "[phase-timing]   release after {work}: {} ({}ms, {thread} thread); RssAnon {} before, {} after",
            if released { "ran" } else { "no hook" },
            started.elapsed().as_millis(),
            mb(before),
            mb(codegraph_types::memory::rss_anon_mb()),
        );
    }
}

fn is_python_init(path: &str) -> bool {
    path == "__init__.py" || path.ends_with("/__init__.py") || path.ends_with("\\__init__.py")
}

fn is_python_file(path: &str) -> bool {
    path.ends_with(".py") || path.ends_with(".pyi")
}

/// Releases the re-entrancy flag on drop.
struct IndexingGuard<'a>(&'a Cell<bool>);

impl Drop for IndexingGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// Releases the cross-process write lock on drop, on every exit path.
struct FileLockGuard<'a>(&'a RefCell<FileLock>);

impl Drop for FileLockGuard<'_> {
    fn drop(&mut self) {
        self.0.borrow_mut().release();
    }
}

/// Main CodeGraph type: the primary interface for interacting with the code knowledge graph.
pub struct CodeGraph {
    pub(crate) watcher:Option<codegraph_sync::watcher::FileWatcher>,
    /// Where the watcher's full syncs report their outcome (`full_sync_ticket`). Declared after
    /// `watcher`, so a dropped instance stops the watcher before it ends the waits.
    pub(crate) full_syncs:Option<crate::full_sync::CloseOnDrop<crate::orchestrator::SyncResult>>,
    pub(crate) watch_readers:std::cell::OnceCell<crate::watch::WatchReadView>,
    pub(crate) last_watch_revision:Cell<u64>,
    project_root: String,
    store: Rc<Store>,
    orchestrator: ExtractionOrchestrator,
    /// Built on first use: detecting frameworks costs ~80 ms on a large index, and a read-only
    /// query never resolves anything.
    resolver: std::cell::OnceCell<ReferenceResolver>,
    /// Cross-process write lock (CLI, MCP, git hooks).
    file_lock: RefCell<FileLock>,
    /// Only `recreate` hands over an acquired lock, for the first `index_all`.
    has_rebuild_lock: Cell<bool>,
    /// True while an index/sync is on the stack — the port of the in-process index mutex.
    indexing: Cell<bool>,
    /// Set when this instance followed a database replaced on disk (#1902): the next sync that
    /// can run reconciles the whole tree.
    pending_full_reconcile: Cell<bool>,
    /// When this instance last rebuilt the synthesized edges, for
    /// `CODEGRAPHV_SYNTH_MIN_INTERVAL_MS` (upstream 17395382). Per instance: the watcher's own
    /// engine is what syncs on every edit, and its first synthesis is never held.
    last_synthesis_at: Cell<Option<Instant>>,
}

/// `CODEGRAPHV_SYNTH_MIN_INTERVAL_MS`: the least time between two whole-graph synthesis passes a
/// long-lived instance's syncs run (upstream 17395382, #2911). Whole milliseconds, 1 s to 24 h;
/// unset, empty or out of range means no hold.
pub fn parse_synth_min_interval(raw: Option<&str>) -> Option<Duration> {
    let raw = raw?.trim();
    let ms: u64 = raw.parse().ok()?;
    (1_000..=86_400_000).contains(&ms).then(|| Duration::from_millis(ms))
}

fn synth_min_interval() -> Option<Duration> {
    parse_synth_min_interval(std::env::var("CODEGRAPHV_SYNTH_MIN_INTERVAL_MS").ok().as_deref())
}

impl CodeGraph {
    /// @param store: open store. @param project_root: resolved root.
    fn from_store(store: Rc<Store>, project_root: String) -> CodeGraph {
        Self::from_store_with_lock(store, project_root, None)
    }

    /// Build an instance, optionally taking over a lock `recreate` acquired.
    /// @param store: open store. @param project_root: resolved root. @param rebuild_lock: held lock, if any.
    fn from_store_with_lock(store: Rc<Store>, project_root: String, rebuild_lock: Option<FileLock>) -> CodeGraph {
        let has_rebuild_lock = rebuild_lock.is_some();
        let file_lock = rebuild_lock.unwrap_or_else(|| FileLock::new(Path::new(&crate::directory::get_code_graph_dir(&project_root)).join("codegraph.lock")));
        let orchestrator = Self::wire_layers(&store, &project_root);
        CodeGraph {
            watcher:None,full_syncs:None,watch_readers:std::cell::OnceCell::new(),last_watch_revision:Cell::new(0),
            project_root,
            store,
            orchestrator,
            resolver: std::cell::OnceCell::new(),
            file_lock: RefCell::new(file_lock),
            has_rebuild_lock: Cell::new(has_rebuild_lock),
            indexing: Cell::new(false),
            pending_full_reconcile: Cell::new(false),
            last_synthesis_at: Cell::new(None),
        }
    }

    /// (Re)build the extraction layer over `store`. Factored out of the constructor so
    /// `reopen_replaced_database` can rebuild it against a fresh connection. The resolver is built
    /// on first use (see [`CodeGraph::resolver`]).
    fn wire_layers(store: &Rc<Store>, project_root: &str) -> ExtractionOrchestrator {
        // Down-weight the project name as a query term in search ranking — it names the whole
        // repo, not a symbol, so it has no discriminative value (#720).
        store.set_project_name_tokens(derive_project_name_tokens(Path::new(project_root)));
        ExtractionOrchestrator::new(project_root, store.clone())
    }

    // ===========================================================================
    // Lifecycle
    // ===========================================================================

    fn resolve_root(project_root: &str) -> String {
        let p = Path::new(project_root);
        let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
        // `path.resolve` normalizes `.` and `..` lexically without touching the filesystem.
        let mut out = std::path::PathBuf::new();
        for comp in abs.components() {
            match comp {
                std::path::Component::ParentDir => {
                    out.pop();
                }
                std::path::Component::CurDir => {}
                other => out.push(other.as_os_str()),
            }
        }
        out.to_string_lossy().into_owned()
    }

    /// Initialize a new CodeGraph project: creates the `.codegraph` directory and database.
    pub fn init(project_root: &str) -> Result<CodeGraph> {
        let root = Self::resolve_root(project_root);
        if is_initialized(&root) {
            return Err(CodeGraphError::other(format!("CodeGraphV already initialized in {root}")));
        }
        create_directory(&root).map_err(CodeGraphError::other)?;
        let store = Store::initialize(database_path(Path::new(&root)))?;
        Ok(Self::from_store(Rc::new(store), root))
    }

    /// Initialize, then index every file, reporting progress.
    pub fn init_and_index(project_root: &str, on_progress: Option<ProgressFn<'_>>) -> Result<CodeGraph> {
        let mut cg = Self::init(project_root)?;
        cg.index_all(&IndexOptions::default(), on_progress, None)?;
        Ok(cg)
    }

    /// Open an existing CodeGraph project.
    /// @param project_root: the project's folder; @param options: how to open it.
    pub fn open(project_root: &str, options: OpenOptions) -> Result<CodeGraph> {
        let root = Self::resolve_root(project_root);
        if !is_initialized(&root) {
            return Err(CodeGraphError::other(format!("CodeGraphV not initialized in {root}. Run init() first.")));
        }
        let validation = validate_directory(&root);
        if !validation.valid {
            return Err(CodeGraphError::other(format!("Invalid CodeGraphV directory: {}", validation.errors.join(", "))));
        }
        let store = Store::open(database_path(Path::new(&root)), DbOpenOptions { read_only: options.read_only })?;
        let mut instance = Self::from_store(Rc::new(store), root);
        if options.sync && !options.read_only {
            instance.sync(&IndexOptions::default(), None)?;
        }
        Ok(instance)
    }

    /// Rebuild under the write lock taken before replacing the database (upstream 9e729910); the returned
    /// instance holds it, so call `index_all` (releases even on error) or `close()` before dropping it. @param project_root: project.
    pub fn recreate(project_root: &str) -> Result<CodeGraph> {
        let root = Self::resolve_root(project_root);
        if !is_initialized(&root) {
            return Err(CodeGraphError::other(format!("CodeGraphV not initialized in {root}. Run init() first.")));
        }
        let db_path = database_path(Path::new(&root));
        let mut lock = FileLock::new(Path::new(&crate::directory::get_code_graph_dir(&root)).join("codegraph.lock"));
        if lock.acquire().is_err() {
            return Err(lock_unavailable("Could not acquire file lock - another process may be indexing".into()));
        }
        let rebuilt = remove_database_files(&db_path)
            .map_err(|err| CodeGraphError::other(format!(
                "Could not rebuild the index — the database file is in use ({err}). Stop any running CodeGraphV MCP server/daemon for this project and retry, or remove the {} directory and run \"codegraphV init\".",
                crate::directory::get_code_graph_dir(&root)
            )))
            .and_then(|()| Store::initialize(&db_path).map_err(CodeGraphError::from));
        match rebuilt {
            Ok(store) => Ok(Self::from_store_with_lock(Rc::new(store), root, Some(lock))),
            Err(err) => { lock.release(); Err(err) }
        }
    }

    /// Check if a directory has been initialized as a CodeGraph project.
    pub fn is_initialized(project_root: &str) -> bool {
        is_initialized(&Self::resolve_root(project_root))
    }

    /// Close the instance, releasing any rebuild lock it still holds, and free resources.
    pub fn close(mut self) {
        self.unwatch();
        self.file_lock.borrow_mut().release();
        drop(self.orchestrator);
        drop(self.resolver);
        if let Ok(store) = Rc::try_unwrap(self.store) {
            let _ = store.close();
        }
    }

    /// The project root directory.
    pub fn project_root(&self) -> &str {
        &self.project_root
    }

    /// The underlying store, for the query surfaces (CLI, MCP) that read it directly.
    pub fn store(&self) -> &Rc<Store> {
        let store=if self.watcher.is_some(){self.watch_readers.get_or_init(||crate::watch::WatchReadView::new(self.store.clone())).current()}else{&self.store};
        let revision=self.watcher.as_ref().map(|w|w.revision()).unwrap_or(0);
        if self.last_watch_revision.replace(revision)!=revision{store.clear_cache();}
        store
    }

    pub fn resolver(&self) -> &ReferenceResolver {
        self.resolver.get_or_init(|| ReferenceResolver::create(&self.project_root, self.store.clone()))
    }

    pub fn orchestrator(&self) -> &ExtractionOrchestrator {
        &self.orchestrator
    }

    pub fn graph_manager(&self) -> GraphQueryManager<'_> {
        GraphQueryManager::new(self.store())
    }

    pub fn traverser(&self) -> GraphTraverser<'_> {
        GraphTraverser::new(self.store())
    }

    /// A `(path) => boolean` test for the paths the project named in `codegraph.json`
    /// `deprioritize` — indexed and findable, but never outranking real code (#982). Read lazily
    /// (the config loader is mtime-cached) so an edit to `codegraph.json` applies to a long-lived
    /// instance; ranking-only, so a bad pattern costs relevance, never recall.
    pub fn deprioritized_path_matcher(&self) -> impl Fn(&str) -> bool + '_ {
        let cached: RefCell<Option<(Vec<String>, Ignore)>> = RefCell::new(None);
        move |file_path: &str| -> bool {
            let patterns = load_deprioritize_patterns(Path::new(&self.project_root));
            if patterns.is_empty() {
                return false;
            }
            let mut slot = cached.borrow_mut();
            if slot.as_ref().map(|(p, _)| p != &patterns).unwrap_or(true) {
                let mut ig = Ignore::new();
                ig.add_patterns(&patterns);
                *slot = Some((patterns, ig));
            }
            let rel = if Path::new(file_path).is_absolute() {
                match Path::new(file_path).strip_prefix(&self.project_root) {
                    Ok(r) => r.to_string_lossy().replace('\\', "/"),
                    Err(_) => return false,
                }
            } else {
                file_path.replace('\\', "/")
            };
            if rel.is_empty() || codegraph_types::nodepath::leaves_root(&rel) {
                return false;
            }
            slot.as_ref().map(|(_, ig)| ig.ignores(&rel).unwrap_or(false)).unwrap_or(false)
        }
    }

    // ===========================================================================
    // Database replaced on disk (#925, #1902)
    // ===========================================================================

    /// The database file at the path was written within the recreate grace window.
    fn is_freshly_recreated(&self) -> bool {
        std::fs::metadata(self.store.path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|age| age.as_millis() < RECREATE_GRACE_MS)
            .unwrap_or(false)
    }

    /// Heal a stale database handle in place. If `.codegraph/` was removed and recreated at the
    /// SAME path while this instance held the DB open, our open handle points at the unlinked
    /// inode and can never see the new index (#925). When detected, open the live file at the same
    /// path, rebuild the layers and swap them in. Returns true iff it reopened. Refuses (false)
    /// while an index/sync is running.
    pub fn reopen_if_replaced(&mut self) -> bool {
        if self.indexing.get() {
            return false;
        }
        let followed=self.watch_readers.get().is_some_and(|r|r.followed());
        let reopened=self.reopen_replaced_database().unwrap_or(false);
        reopened&&!followed
    }

    fn reopen_replaced_database(&mut self) -> Result<bool> {
        if !self.store.is_replaced_on_disk() {
            return Ok(false);
        }
        // Open the live file FIRST — if that throws (e.g. mid-recreate), the old handle stays in
        // place and the caller retries on the next query.
        let fresh = Rc::new(Store::open(self.store.path(), DbOpenOptions { read_only: self.store.is_read_only() })?);
        self.orchestrator = Self::wire_layers(&fresh, &self.project_root);
        self.store = fresh;
        self.resolver = std::cell::OnceCell::new();
        self.watch_readers.take();
        // Whoever reopened — a sync, or a tool call's self-heal — the next sync must reconcile the
        // whole tree (#1902).
        self.pending_full_reconcile.set(true);
        Ok(true)
    }

    // ===========================================================================
    // Indexing
    // ===========================================================================

    fn failed_index_result(message: &str) -> IndexResult {
        IndexResult {
            success: false,
            errors: vec![ExtractionError { message: message.to_string(), file_path: None, line: None, column: None, severity: Severity::Error, code: None }],
            ..Default::default()
        }
    }

    fn begin_indexing(&self) -> Result<IndexingGuard<'_>> {
        if self.indexing.replace(true) {
            return Err(CodeGraphError::other("An index or sync is already running on this CodeGraphV instance"));
        }
        Ok(IndexingGuard(&self.indexing))
    }

    /// Check if an indexing operation is currently in progress.
    pub fn is_indexing(&self) -> bool {
        self.indexing.get()||self.watcher.as_ref().is_some_and(|w|w.is_syncing())
    }

    /// Index all files under the write lock (a `recreate` rebuild lock is already held); the lock is
    /// released on success, early error and panic alike. @param options: index options. @param on_progress: progress callback. @param signal: cancel flag.
    pub fn index_all(&mut self, options: &IndexOptions, mut on_progress: Option<ProgressFn<'_>>, signal: Option<&AtomicBool>) -> Result<IndexResult> {
        let _guard = self.begin_indexing()?;
        let started = Instant::now();
        if !self.has_rebuild_lock.replace(false) && self.file_lock.borrow_mut().acquire().is_err() {
            return Ok(Self::failed_index_result("Could not acquire file lock - another process may be indexing"));
        }
        let _lock_guard = FileLockGuard(&self.file_lock);

        // Fast-init: on a COMPLETELY fresh DB, trade crash-durability for speed during the bulk
        // build (journal in memory, no fsync). Safe because the DB is disposable until the index
        // completes — index_state stays 'indexing' and a crashed init is re-run from scratch.
        // Kill switch: CODEGRAPH_NO_FAST_INIT=1.
        let (nodes_before, edges_before) = self.store.get_node_and_edge_count()?;
        let fresh_db = nodes_before == 0;
        let fast_init = !env_flag("CODEGRAPHV_NO_FAST_INIT") && fresh_db;
        if fast_init {
            let _ = self.store.conn().execute_batch("PRAGMA journal_mode = MEMORY; PRAGMA synchronous = OFF;");
        }
        // Defer WAL auto-checkpointing for the whole bulk run (#1231); runMaintenance does the
        // final fold-up before the interval is restored. Kill switch: CODEGRAPH_NO_WAL_DEFER=1.
        let defer_wal = !fast_init && !env_flag("CODEGRAPHV_NO_WAL_DEFER") && self.store.journal_mode().map(|m| m == "wal").unwrap_or(false);
        let mut prior_autocheckpoint = 1000i64;
        if defer_wal {
            prior_autocheckpoint = self.store.wal_autocheckpoint().unwrap_or(1000);
            let _ = self.store.set_wal_autocheckpoint(0);
        }

        let outcome = self.index_all_inner(options, &mut on_progress, signal, fresh_db, (nodes_before, edges_before), started);

        if defer_wal {
            let _ = self.store.set_wal_autocheckpoint(prior_autocheckpoint.max(0) as u32);
        }
        if fast_init {
            // Back to the durable defaults; journal_mode=WAL folds the MEMORY journal state into a
            // normal WAL-mode database file.
            let _ = self.store.conn().execute_batch("PRAGMA synchronous = NORMAL; PRAGMA journal_mode = WAL;");
        }
        outcome
    }

    /// Full index run, with the frameworks detected from the index as it stands before it writes (as at open).
    /// @param options index options; @param on_progress progress callback; @param signal cancel flag; @param fresh_db new database; @param before node/edge counts; @param started start time.
    #[allow(clippy::too_many_arguments)]
    fn index_all_inner(
        &self,
        options: &IndexOptions,
        on_progress: &mut Option<ProgressFn<'_>>,
        signal: Option<&AtomicBool>,
        fresh_db: bool,
        before: (i64, i64),
        started: Instant,
    ) -> Result<IndexResult> {
        self.resolver();
        let git_state = self.orchestrator.begin_git_index_state(true)?;
        // Mark the index as in-flight BEFORE any writes: a run killed mid-index leaves this marker
        // behind, so `codegraph status` can tell a truncated index from a completed one.
        let _ = self.store.set_metadata("index_state", "indexing");
        // Segment vocabulary. On a fresh database it starts empty, and the node write path fills it
        // as every file indexes below. Over an existing graph the store skips unchanged files,
        // which never write their names again, so clearing here lost them until a rebuild, and a
        // cancelled or failed run left the table empty (#2252). There the table is kept, and the
        // names no symbol carries any more are pruned once the run completes.
        if fresh_db {
            let _ = self.store.clear_name_segment_vocab();
        }
        // Bulk FTS mode for the mass-insert phase: drop the per-row FTS sync triggers, rebuild
        // nodes_fts once from the nodes table afterwards.
        self.store.begin_bulk_node_load()?;
        if fresh_db {
            self.store.begin_bulk_parse_load()?;
        }
        let indexed = self.orchestrator.index_all(reborrow(on_progress), signal, options.verbose);
        let (tables, library) = (self.orchestrator.tables.take(), self.orchestrator.library.take());
        if fresh_db {
            let t = Instant::now();
            self.store.end_bulk_parse_load()?;
            if timings() {
                eprintln!("[phase-timing] parse-index-rebuild: {}ms", t.elapsed().as_millis());
            }
        }
        let t = Instant::now();
        self.store.end_bulk_node_load()?;
        if timings() {
            eprintln!("[phase-timing] fts-rebuild: {}ms", t.elapsed().as_millis());
        }
        let mut result = indexed?;

        // Re-detect frameworks now that the index is populated: framework resolvers whose
        // detect() consults the indexed file list return false on the initial pass.
        if result.success && result.files_indexed > 0 {
            let t = Instant::now();
            self.resolver().initialize();
            // Cross-file finalization (e.g. NestJS RouterModule prefixes). Runs before resolution
            // so updated names show up in subsequent reads.
            self.resolver().run_post_extract();
            let (scripts, python) = tables.into_parts();
            let parsed = self.resolver().context().parsed();
            parsed.scripts.hand_on(scripts);
            parsed.python.hand_on(python);
            parsed.rust.hand_on(library);
            if timings() {
                eprintln!("[phase-timing] resolver-reinit: {}ms", t.elapsed().as_millis());
            }

            let unresolved_count = self.store.get_unresolved_references_count()? as usize;
            emit(on_progress, IndexPhase::Resolving, 0, unresolved_count);
            let t = Instant::now();
            self.resolve_references_batched(on_progress, true)?;
            if timings() {
                eprintln!("[phase-timing] resolution: {}ms", t.elapsed().as_millis());
            }
            // Second pass: chained calls whose method lives on a supertype the receiver conforms to
            // (needs the implements/extends edges the main pass just built, #750), and `this.<member>`
            // callback registrations whose member is inherited (#808).
            self.resolver().resolve_chained_calls_via_conformance()?;
            self.resolver().resolve_deferred_this_member_refs()?;
            // A call on a Ruby parameter takes its class from the method's call sites: last, once
            // every call has an answer.
            self.resolver().resolve_parameter_flows();

            // Over an existing graph the vocabulary was kept (see the top of the run). Every write
            // of this run has landed, so drop the rows of names deleted or renamed since they
            // were written — the orphan cleanup the up-front clear used to do. A cancelled run
            // keeps them all.
            if !fresh_db && !signal.is_some_and(|s| s.load(Ordering::SeqCst)) {
                let t = Instant::now();
                let _ = self.store.prune_name_segment_vocab();
                if timings() {
                    eprintln!("[phase-timing] vocab-prune: {}ms", t.elapsed().as_millis());
                }
            }

            // Refresh planner stats + checkpoint the WAL after bulk writes.
            let t = Instant::now();
            self.store.run_maintenance();
            if timings() {
                eprintln!("[phase-timing] maintenance: {}ms", t.elapsed().as_millis());
            }

            // The orchestrator only sees extraction-phase counts; resolution and synthesizer edges
            // come later. Recompute against the DB so the summary reports the true totals.
            let (nodes_after, edges_after) = self.store.get_node_and_edge_count()?;
            result.nodes_created = (nodes_after - before.0).max(0) as usize;
            result.edges_created = (edges_after - before.1).max(0) as usize;
        }

        if result.success {
            self.stamp_python_root_fingerprint(None);
            self.stamp_workspace_fingerprint(None);
            let (aliases, go, cargo, php) = self.resolver().context().refresh_module_configuration();
            let snapshot = self.resolver().get_php_web_root_snapshot();
            let php_moved = self.store.get_metadata("module_php_web_root_config")?.is_some_and(|old| old != php)
                || self.store.get_metadata(PHP_WEB_ROOTS_METADATA_KEY)?.is_some_and(|old| self.resolver().php_web_roots_moved(&old, &snapshot));
            if php_moved {
                self.resolver().clear_caches();
                self.orchestrator.resurrect_resolution_edges_for_language(Language::Php)?;
                self.resolve_references_batched(on_progress, true)?;
            }
            self.stamp_php_web_roots(Some(snapshot));
            self.store.set_metadata("module_alias_config", &aliases)?;
            self.store.set_metadata("module_go_config", &go)?;
            self.store.set_metadata("module_cargo_config", &cargo)?;
            self.store.set_metadata("module_php_web_root_config", &php)?;
            self.stamp_indexed_frameworks();
        }
        if result.success && result.files_indexed > 0 {
            let _ = self.store.set_metadata("indexed_with_version", PACKAGE_VERSION);
            let _ = self.store.set_metadata("indexed_with_extraction_version", &EXTRACTION_VERSION.to_string());
        }
        if result.success
            && result.files_errored == 0
            && result.files_discovered.is_none_or(|d| result.files_indexed + result.files_skipped >= d)
        {
            self.orchestrator.finish_git_index_state(&git_state, true, &[])?;
        }

        // Reconcile the scan's ground truth against what the pipeline accounted for. A shortfall
        // means files were silently dropped — record it and tell the user, don't let the index
        // pass as complete.
        if !result.success {
            let _ = self.store.set_metadata("index_state", "failed");
        } else {
            let accounted = result.files_indexed + result.files_skipped + result.files_errored;
            let shortfall = result.files_discovered.map(|d| d as i64 - accounted as i64).unwrap_or(0);
            if let (Some(discovered), true) = (result.files_discovered, shortfall > 0) {
                let _ = self.store.set_metadata("index_state", "partial");
                let _ = self.store.set_metadata("index_files_discovered", &discovered.to_string());
                let _ = self.store.set_metadata("index_files_accounted", &accounted.to_string());
                result.errors.push(ExtractionError {
                    message: format!(
                        "Index is missing {shortfall} of {discovered} discovered files (indexed {}, skipped {}, errored {}). The index is PARTIAL — re-run `codegraphV index`.",
                        result.files_indexed, result.files_skipped, result.files_errored
                    ),
                    file_path: None,
                    line: None,
                    column: None,
                    severity: Severity::Warning,
                    code: Some("index_partial".to_string()),
                });
            } else {
                let _ = self.store.set_metadata("index_state", "complete");
                if let Some(discovered) = result.files_discovered {
                    let _ = self.store.set_metadata("index_files_discovered", &discovered.to_string());
                    let _ = self.store.set_metadata("index_files_accounted", &accounted.to_string());
                }
            }
        }

        // The time covers the whole run, like the totals above (#2334).
        result.duration_ms = started.elapsed().as_millis() as u64;
        Ok(result)
    }

    /// Index specific files.
    pub fn index_files(&self, file_paths: &[String]) -> Result<IndexResult> {
        let _guard = self.begin_indexing()?;
        if self.file_lock.borrow_mut().acquire().is_err() {
            return Ok(Self::failed_index_result("Could not acquire file lock - another process may be indexing"));
        }
        let out = self.orchestrator.index_files(file_paths);
        // The files' nodes are new to the resolver: a resolution after this reloads its caches,
        // the set of node names included, as index_all and sync do before they resolve (#2829).
        // A resolver not built yet has none to drop.
        if let Some(resolver) = self.resolver.get() {
            resolver.clear_caches();
        }
        self.file_lock.borrow_mut().release();
        out
    }

    /// Indexed Python file paths — the before/after sets a sync diffs.
    fn python_file_paths(&self) -> Result<HashSet<String>> {
        Ok(self.store.get_all_file_paths()?.into_iter().filter(|f| f.ends_with(".py")).collect())
    }

    /// Record the Python package-root digest a later sync compares against.
    fn stamp_python_root_fingerprint(&self, fingerprint: Option<String>) {
        let fingerprint = fingerprint.unwrap_or_else(|| self.resolver().get_python_root_fingerprint());
        let _ = self.store.set_metadata(PYTHON_ROOTS_METADATA_KEY, &fingerprint);
    }

    /// Record the PHP web roots a later sync compares against.
    /// @param snapshot snapshot text, read from the resolver when none.
    fn stamp_php_web_roots(&self, snapshot: Option<String>) {
        let snapshot = snapshot.unwrap_or_else(|| self.resolver().get_php_web_root_snapshot());
        let _ = self.store.set_metadata(PHP_WEB_ROOTS_METADATA_KEY, &snapshot);
    }

    /// Record the workspace-package digest a later sync compares against.
    fn stamp_workspace_fingerprint(&self, fingerprint: Option<String>) {
        let fingerprint = fingerprint.unwrap_or_else(|| self.resolver().get_workspace_fingerprint());
        let _ = self.store.set_metadata(WORKSPACE_METADATA_KEY, &fingerprint);
    }

    /// Record the frameworks a full index extracted every file with; none has come or gone since.
    fn stamp_indexed_frameworks(&self) {
        let Some(mut names) = self.orchestrator.detected_framework_names() else { return };
        names.sort();
        if let Ok(json) = serde_json::to_string(&names) {
            let _ = self.store.set_metadata(FRAMEWORKS_AT_INDEX_KEY, &json);
            let _ = self.store.set_metadata(FRAMEWORKS_SINCE_INDEX_KEY, "");
        }
        let mut resolver_names = self.resolver().detected_frameworks();
        resolver_names.sort();
        if let Ok(json) = serde_json::to_string(&resolver_names) {
            let _ = self.store.set_metadata(RESOLVER_FRAMEWORKS_AT_INDEX_KEY, &json);
        }
    }

    /// A sync detected frameworks again because what detection read had changed (#2516): a
    /// framework arrived mid-session, like Express in a new `package.json`, or one left. Files the
    /// sync extracted were read with the new set already. The resolver detects again when its set
    /// differs, so resolution and the passes after it use the new one too. Files indexed before the
    /// change were extracted without it, so the change against the last full index is recorded for
    /// `codegraphV status`, which recommends a re-index: re-extracting every file a framework can
    /// touch would mean re-parsing most of the project inside a watcher's sync.
    fn follow_detected_frameworks(&self, detected: &[String]) {
        let mut now = detected.to_vec();
        now.sort();
        let mut resolver_now = self.resolver().detected_frameworks();
        resolver_now.sort();
        if now != resolver_now {
            self.resolver().initialize();
        }
        let Some(at_index) = self.store.get_metadata(FRAMEWORKS_AT_INDEX_KEY).ok().flatten().and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok()) else {
            return; // indexed before this was recorded: nothing to compare with
        };
        let added: Vec<&String> = now.iter().filter(|n| !at_index.contains(n)).collect();
        let removed: Vec<&String> = at_index.iter().filter(|n| !now.contains(n)).collect();
        let value = if added.is_empty() && removed.is_empty() { String::new() } else { serde_json::json!({ "added": added, "removed": removed }).to_string() };
        if self.store.get_metadata(FRAMEWORKS_SINCE_INDEX_KEY).ok().flatten().unwrap_or_default() != value {
            let _ = self.store.set_metadata(FRAMEWORKS_SINCE_INDEX_KEY, &value);
        }
    }

    /// Resolve every pending reference in batches (memory-bounded), then synthesize.
    fn resolve_references_batched(&self, on_progress: &mut Option<ProgressFn<'_>>, synthesize: bool) -> Result<codegraph_resolve::types::ResolutionStats> {
        let progress = RefCell::new(reborrow(on_progress));
        let report = |current: usize, total: usize| {
            if let Some(cb) = progress.borrow_mut().as_mut() {
                cb(&IndexProgress::new(IndexPhase::Resolving, current, total));
            }
        };
        let total = self.store.get_unresolved_references_count()? as usize;
        // On big runs, drop the non-unique edge/ref indexes for the batch loop and recreate them
        // before synthesis (which reads kind-keyed).
        let bulk = total >= min_refs_for_bulk();
        if bulk {
            self.store.begin_bulk_edge_load()?;
            self.store.begin_bulk_ref_load()?;
        }
        let t = Instant::now();
        let stats = self.resolver().resolve_and_persist_batched(Some(&report), 5000, false);
        if timings() {
            eprintln!("[phase-timing]   resolve-batches: {}ms ({total} refs)", t.elapsed().as_millis());
        }
        let t = Instant::now();
        if bulk {
            self.store.end_bulk_ref_load()?;
            self.store.end_bulk_edge_load(true)?;
            self.store.create_synthesis_site_index()?;
        }
        if timings() {
            eprintln!("[phase-timing]   bulk-index-rebuild: {}ms", t.elapsed().as_millis());
        }
        let mut stats = stats?;
        if synthesize {
            let t = Instant::now();
            let count = synthesize_callback_edges(&self.store, self.resolver().context()).unwrap_or(0);
            self.last_synthesis_at.set(Some(Instant::now()));
            stats.by_method.insert("callback-synthesis".to_string(), count);
            if timings() {
                eprintln!("[phase-timing]   synthesis: {}ms", t.elapsed().as_millis());
            }
        }
        Ok(stats)
    }

    /// Sync incrementally; errors with [`CodeGraphError::LockUnavailable`] when the write lock is held or a
    /// freshly recreated database is still in its grace window. @param options: sync options. @param on_progress: progress callback.
    pub fn sync(&mut self, options: &IndexOptions, mut on_progress: Option<ProgressFn<'_>>) -> Result<SyncResult> {
        if self.indexing.get() {
            return Err(CodeGraphError::other("An index or sync is already running on this CodeGraphV instance"));
        }
        let started = Instant::now();
        if let Err(err) = self.file_lock.borrow_mut().acquire() {
            return Err(lock_unavailable(format!("Sync could not acquire the file lock; retry when the index is available. {err}")));
        }
        // A full rebuild in another process unlinks the database and creates a new file at the same
        // path. Follow the path before writing, and widen a scoped sync to a full one (#1902). If the
        // reopen fails (the rebuild is mid-way), report lock contention so the watcher retries.
        if let Err(err) = self.reopen_replaced_database() {
            self.file_lock.borrow_mut().release();
            return Err(lock_unavailable(format!("Sync could not open the rebuilt index yet; retry when the rebuild finishes. {err}")));
        }
        let mut options = options.clone();
        if self.pending_full_reconcile.get() {
            if self.get_index_state().is_none() && self.is_freshly_recreated() {
                self.file_lock.borrow_mut().release();
                return Err(lock_unavailable("A rebuild of this index is in progress; retry when it finishes.".to_string()));
            }
            options.paths = None;
        }
        self.indexing.set(true);
        let outcome = self.sync_inner(&options, &mut on_progress, started);
        self.indexing.set(false);
        self.file_lock.borrow_mut().release();
        // A sync that found nothing changed (a tool call checking freshness) freed next to nothing.
        if outcome.as_ref().is_ok_and(|r| r.files_added + r.files_modified + r.files_removed > 0) {
            release_after("sync");
        }
        outcome
    }

    /// How much longer a sync must wait before it may rebuild the synthesized edges: the rest of
    /// `CODEGRAPHV_SYNTH_MIN_INTERVAL_MS` since this instance last did. Zero when the variable is
    /// unset or invalid, the instance has not synthesized yet, or the interval has passed.
    fn synthesis_hold(&self) -> Duration {
        match (synth_min_interval(), self.last_synthesis_at.get()) {
            (Some(interval), Some(last)) => interval.saturating_sub(last.elapsed()),
            _ => Duration::ZERO,
        }
    }

    /// Run the synthesis a sync put off under `CODEGRAPHV_SYNTH_MIN_INTERVAL_MS`, under the lock a
    /// sync takes. `Ok(None)` when it ran or nothing was pending; `Ok(Some(ms))` to try again
    /// after `ms`: the interval is not up yet, or another process holds the index. The watcher
    /// calls this when the interval is up, so a held synthesis runs even if no edit follows.
    pub fn run_deferred_synthesis(&mut self) -> Result<Option<u64>> {
        let retry_ms = || synth_min_interval().map_or(1_000, |d| d.as_millis() as u64);
        if self.indexing.get() {
            return Ok(Some(retry_ms()));
        }
        if self.store().get_metadata("synthesis_pending")?.as_deref() != Some("1") {
            return Ok(None);
        }
        let hold = self.synthesis_hold();
        if !hold.is_zero() {
            return Ok(Some(hold.as_millis().max(1) as u64));
        }
        if self.file_lock.borrow_mut().acquire().is_err() {
            return Ok(Some(retry_ms()));
        }
        self.indexing.set(true);
        let outcome = (|| -> Result<bool> {
            // A rebuild may have replaced the file meanwhile, as sync checks.
            self.reopen_replaced_database()?;
            if self.store().get_metadata("synthesis_pending")?.as_deref() != Some("1") {
                return Ok(false);
            }
            self.resolver().refresh_synthesis()?;
            self.store().set_metadata("synthesis_pending", "0")?;
            self.last_synthesis_at.set(Some(Instant::now()));
            self.store().run_maintenance();
            Ok(true)
        })();
        self.indexing.set(false);
        self.file_lock.borrow_mut().release();
        if matches!(outcome, Ok(true)) {
            release_after("deferred synthesis");
        }
        outcome.map(|_| None)
    }

    fn sync_inner(&self, options: &IndexOptions, on_progress: &mut Option<ProgressFn<'_>>, started: Instant) -> Result<SyncResult> {
        // Detect frameworks from the index as it stands before this sync writes (as at open).
        self.resolver();
        // Defer WAL auto-checkpointing for the whole incremental run, exactly as index_all does for
        // the bulk path (#1231); runMaintenance at the end folds the WAL.
        let defer_wal = !env_flag("CODEGRAPHV_NO_WAL_DEFER") && self.store.journal_mode().map(|m| m == "wal").unwrap_or(false);
        let mut prior_autocheckpoint = 1000i64;
        if defer_wal {
            prior_autocheckpoint = self.store.wal_autocheckpoint().unwrap_or(1000);
            let _ = self.store.set_wal_autocheckpoint(0);
        }
        let outcome = self.sync_body(options, on_progress, started);
        if defer_wal {
            let _ = self.store.set_wal_autocheckpoint(prior_autocheckpoint.max(0) as u32);
        }
        outcome
    }

    /// Incremental sync run.
    /// @param options index options; @param on_progress progress callback; @param started start time.
    fn sync_body(&self, options: &IndexOptions, on_progress: &mut Option<ProgressFn<'_>>, started: Instant) -> Result<SyncResult> {
        let store = &self.store;
        // Captured BEFORE the sync runs: the sync's own incremental writes populate vocab rows for
        // the files it touches, so an end-of-sync emptiness check would see "non-empty" and skip the
        // backfill forever.
        let vocab_was_empty = store.is_name_segment_vocab_empty().unwrap_or(false);

        let scoped: Option<&[String]> = options.paths.as_deref().filter(|p| !p.is_empty());
        let full_reconcile = scoped.is_none();
        let git_state = self.orchestrator.begin_git_index_state(full_reconcile)?;

        let python_files_before = self.python_file_paths()?;
        // An interrupted index may have absorbed its changed files before resolution/synthesis.
        // Detect those orphans BEFORE this sync adds refs.
        let mut refresh_synthesis = store.get_metadata("synthesis_pending")?.as_deref() == Some("1") || store.get_unresolved_references_count()? > 0;
        if refresh_synthesis {
            store.set_metadata("synthesis_pending", "1")?;
        }
        // The route nodes as they were before this sync replaced or removed a file — read at the
        // first change, so a sync that changes nothing reads nothing, and only where a router binds
        // navigation calls to routes.
        let watch_routes = self.resolver().has_navigation_routers();
        let mut routes_before: Option<Vec<Node>> = None;
        // A call in one Ruby file types a parameter in another, so an edit of the caller can move
        // the callee's edges.
        let mut ruby_changed = false;
        let mut result = {
            let mut on_file_change = |file_path: &str, content: Option<&str>| {
                ruby_changed = ruby_changed || detect_language(file_path, content, None, None) == Language::Ruby;
                if watch_routes && routes_before.is_none() {
                    routes_before = store.get_nodes_by_kind(NodeKind::Route).ok();
                }
                if !refresh_synthesis
                    && (store.has_synthesized_edges_touching_file(file_path).unwrap_or(false)
                        || store.was_synthesis_input(file_path).unwrap_or(false)
                        || content.is_some_and(|c| has_synthesis_pattern(file_path, c)))
                {
                    refresh_synthesis = true;
                    let _ = store.set_metadata("synthesis_pending", "1");
                }
            };
            self.orchestrator.sync(reborrow(on_progress), scoped, None, Some(&mut on_file_change))?
        };

        // Frameworks detected again because what detection read changed: the passes below use the
        // new set (#2516).
        if let Some(detected) = &result.detected_frameworks {
            self.follow_detected_frameworks(detected);
        }

        // A component a tag in an unchanged file may render: `<Team />` links to the `Team` this
        // sync adds. Removing one needs no check: a component a tag rendered had synthesized edges
        // into its file. A function a const in an unchanged file names is the same: `const late =
        // fns.join` links to the `join` this sync adds.
        if !refresh_synthesis {
            if let (Some(delta), Some(changed)) = (&result.definition_delta, &result.changed_file_paths) {
                let delta: HashSet<&str> = delta.iter().map(String::as_str).collect();
                let defined: Vec<Node> = store.get_nodes_by_files(changed)?.into_iter().filter(|n| delta.contains(n.name.as_str())).collect();
                if defined.iter().any(|n| is_jsx_child_candidate(n.kind, &n.name, n.language)) || alias_may_name(store, &defined) {
                    refresh_synthesis = true;
                    store.set_metadata("synthesis_pending", "1")?;
                }
            }
        }

        // Cross-file finalization (e.g. NestJS RouterModule prefixes). Runs on every sync that
        // touched files so edits to `app.module.ts` propagate to controllers in unchanged files. A
        // removal counts too (a pure-removal sync also drops the resolver's warmed name caches).
        if result.files_added > 0 || result.files_modified > 0 || result.files_removed > 0 {
            self.resolver().run_post_extract();
        }

        // A route that appeared, went away or was renamed changes what a navigation call in an
        // UNCHANGED file resolves to. Put those calls back in the pending set for the sweep below,
        // and let the synthesizers redraw the links markup makes to routes.
        if let Some(before) = &routes_before {
            let t = Instant::now();
            let routes = changed_routes(before, &store.get_nodes_by_kind(NodeKind::Route)?);
            let reopened = self.resolver().reopen_navigations_for(&routes, result.changed_file_paths.as_deref().unwrap_or(&[]), 500)?;
            if !routes.is_empty() && !refresh_synthesis {
                refresh_synthesis = true;
                store.set_metadata("synthesis_pending", "1")?;
            }
            if timings() {
                eprintln!("[phase-timing] sync-navigation-retry: {}ms ({} routes changed, {} refs re-opened)", t.elapsed().as_millis(), routes.len(), reopened);
            }
        }

        // Workspace packages and path dependencies (#2456, #2502). A package.json edit moves what
        // an import of the package resolves to in files it never touched. A full reconcile reads
        // the manifests again; when what they declare moved, every JavaScript-family reference is
        // re-opened and the orphan sweep resolves them by the new map, as a fresh index would. The
        // watcher's scoped syncs skip the read. An index stamped by an older engine has no
        // digest: record one.
        if full_reconcile {
            let t = Instant::now();
            let before = store.get_metadata(WORKSPACE_METADATA_KEY)?;
            let now = self.resolver().refresh_workspace_packages();
            if before.as_deref().is_some_and(|b| b != now) {
                let mut reopened = 0;
                for language in ESM_IMPORT_LANGUAGES {
                    reopened += self.orchestrator.resurrect_resolution_edges_for_language(language)?;
                }
                refresh_synthesis = true;
                store.set_metadata("synthesis_pending", "1")?;
                if timings() {
                    eprintln!("[phase-timing] sync-workspace-packages: {}ms ({} refs re-opened)", t.elapsed().as_millis(), reopened);
                }
            }
            if before.as_deref() != Some(now.as_str()) {
                self.stamp_workspace_fingerprint(Some(now));
            }
        }

        // Resolve references if files were updated.
        let (aliases, go, cargo, php) = self.resolver().context().refresh_module_configuration();
        for (key, current, languages) in [
            ("module_alias_config", aliases, ESM_IMPORT_LANGUAGES.to_vec()),
            ("module_go_config", go, vec![Language::Go]),
            ("module_cargo_config", cargo, vec![Language::Rust]),
            ("module_php_web_root_config", php, vec![Language::Php]),
        ] {
            let previous = store.get_metadata(key)?;
            if previous.as_deref().is_some_and(|old| old != current) {
                self.resolver().clear_caches();
                for language in languages { self.orchestrator.resurrect_resolution_edges_for_language(language)?; }
                refresh_synthesis = true;
                store.set_metadata("synthesis_pending", "1")?;
            }
            if previous.as_deref() != Some(current.as_str()) { store.set_metadata(key, &current)?; }
        }

        // Resolve references if files were updated.
        let files_changed = result.files_added > 0 || result.files_modified > 0;
        // The last edge before the failed-ref retry below: the rebind's per-name ceiling counts
        // only edges up to it (see resurrect_stale_resolution_edges).
        let mut edges_before_retry: Option<i64> = None;
        // And the last edge before this sync resolved anything: an importer's edge up to it was
        // bound before a module this sync adds was there.
        let edges_before_resolution = store.get_max_edge_id()?;
        // A sync that only deleted or renamed definitions still has work: failed references that
        // shared the removed name can now bind (upstream 2d98c1b6).
        let has_delta = result.definition_delta.as_ref().is_some_and(|delta| !delta.is_empty());
        if files_changed || has_delta {
            if let Some(changed) = result.changed_file_paths.clone() {
                self.resolve_changed_files(&result, &changed, edges_before_resolution, &mut edges_before_retry, on_progress)?;
            } else if files_changed {
                // No git info — use batched resolution to avoid OOM.
                let unresolved_count = store.get_unresolved_references_count()? as usize;
                emit(on_progress, IndexPhase::Resolving, 0, unresolved_count);
                self.resolve_references_batched(on_progress, false)?;
            } else {
                self.resolve_changed_files(&result, &[], edges_before_resolution, &mut edges_before_retry, on_progress)?;
            }
        }

        // Re-open resolution edges this sync may have invalidated ELSEWHERE in the repo (CG-33):
        // references in files the sync never touched whose answer depended on a definition that
        // just appeared or disappeared. The resurrected refs are pending rows, so the orphan sweep
        // below resolves them. `definition_delta` is empty for a body-only edit.
        // CODEGRAPH_NO_REBIND=1 disables it.
        if let Some(delta) = &result.definition_delta {
            if !env_flag("CODEGRAPHV_NO_REBIND") {
                let t = Instant::now();
                let rebound = self.orchestrator.resurrect_stale_resolution_edges(delta, result.changed_file_paths.as_deref().unwrap_or(&[]), edges_before_retry)?;
                if timings() {
                    eprintln!("[phase-timing] sync-rebind: {}ms ({} changed names, {} edges re-opened)", t.elapsed().as_millis(), delta.len(), rebound);
                }
            }
        }

        // The same for a route whose answer is read from a module: one that renders
        // `const Docs = lazy(() => import('./pages/Docs'))` binds to the component the module
        // exports, so it moves when the module is added or edited.
        if files_changed {
            if let Some(changed) = &result.changed_file_paths {
                let t = Instant::now();
                let reopened = self.resolver().reopen_route_module_readers(changed)?;
                if timings() {
                    eprintln!("[phase-timing] sync-route-modules: {}ms ({} refs re-opened)", t.elapsed().as_millis(), reopened);
                }
            }
        }

        // Python module answers this sync may have moved in files it never touched.
        {
            let before = store.get_metadata(PYTHON_ROOTS_METADATA_KEY)?;
            let now = self.resolver().get_python_root_fingerprint();
            if let Some(before_value) = &before {
                if *before_value != now {
                    self.resolver().clear_caches();
                    self.orchestrator.resurrect_resolution_edges_for_language(Language::Python)?;
                    // Any Python edge may move, so any synthesis built on one may too.
                    refresh_synthesis = true;
                    store.set_metadata("synthesis_pending", "1")?;
                } else {
                    let after = self.python_file_paths()?;
                    let mut moved: Vec<String> = after.iter().filter(|f| !python_files_before.contains(*f)).cloned().collect();
                    for f in &python_files_before {
                        if !after.contains(f) {
                            moved.push(f.clone());
                        }
                    }
                    let mut reopened: IndexSet<String> = IndexSet::new();
                    if !moved.is_empty() {
                        self.resolver().clear_caches();
                        let scope = self.resolver().get_python_reopen_scope(&moved);
                        reopened.extend(self.orchestrator.resurrect_resolution_edges_touching(Language::Python, &scope.target_files, &scope.source_dirs, &scope.module_leaves)?);
                    }
                    // An edited `__init__.py` can add, drop or repoint what its package binds, which
                    // moves what its importers' names resolve to.
                    let edited_inits: Vec<String> = result
                        .changed_file_paths
                        .iter()
                        .flatten()
                        .filter(|f| python_files_before.contains(*f) && after.contains(*f) && is_python_init(f))
                        .cloned()
                        .collect();
                    if !edited_inits.is_empty() {
                        self.resolver().clear_caches();
                        let bindings = self.resolver().get_python_package_importers(&edited_inits);
                        reopened.extend(self.orchestrator.resurrect_python_package_importers(&bindings)?);
                    }
                    // An edit can give a module that only a script's folder provides the names its importers take, or take them away.
                    let edited_modules: Vec<String> = result
                        .changed_file_paths
                        .iter()
                        .flatten()
                        .filter(|f| python_files_before.contains(*f) && after.contains(*f))
                        .cloned()
                        .collect();
                    if !edited_modules.is_empty() {
                        let scope = self.resolver().get_python_script_module_scope(&edited_modules);
                        if !scope.target_files.is_empty() {
                            self.resolver().clear_caches();
                            reopened.extend(self.orchestrator.resurrect_resolution_edges_touching(
                                Language::Python,
                                &scope.target_files,
                                &scope.source_dirs,
                                &scope.module_leaves,
                            )?);
                        }
                    }
                    // Resolve the narrow set now, the way the changed files' own references were
                    // resolved above, rather than leaving a handful of refs to the orphan sweep.
                    if !reopened.is_empty() {
                        let files: Vec<String> = reopened.iter().cloned().collect();
                        self.resolver().resolve_and_persist(&store.get_unresolved_references_by_files(&files)?)?;
                        // A moved edge in a file synthesis read or wrote means synthesis must be rebuilt.
                        if !refresh_synthesis
                            && files.iter().any(|f| store.has_synthesized_edges_touching_file(f).unwrap_or(false) || store.was_synthesis_input(f).unwrap_or(false))
                        {
                            refresh_synthesis = true;
                            store.set_metadata("synthesis_pending", "1")?;
                        }
                    }
                }
            }
            if before.as_deref() != Some(now.as_str()) {
                self.stamp_python_root_fingerprint(Some(now));
            }
        }

        {
            let before = store.get_metadata(PHP_WEB_ROOTS_METADATA_KEY)?;
            let now = self.resolver().get_php_web_root_snapshot();
            if let Some(before_value) = &before {
                if self.resolver().php_web_roots_moved(before_value, &now) {
                    self.resolver().clear_caches();
                    self.orchestrator.resurrect_resolution_edges_for_language(Language::Php)?;
                    refresh_synthesis = true;
                    store.set_metadata("synthesis_pending", "1")?;
                }
            }
            if before.as_deref() != Some(now.as_str()) {
                self.stamp_php_web_roots(Some(now));
            }
        }

        // Orphan sweep (#1187). A resolution pass that dies mid-run leaves the refs it never
        // reached pending; any pending row now is such an orphan (or a row from an older engine's
        // scoped pass). Grind them down with the batched resolver; on a healthy index this is one
        // COUNT query.
        result.pending_refs_processed = Some(0);
        result.pending_refs_resolved = Some(0);
        result.pending_refs_unresolved = Some(0);
        let orphan_count = store.get_unresolved_references_count()? as usize;
        if orphan_count > 0 {
            emit(on_progress, IndexPhase::Resolving, 0, orphan_count);
            let recovery = self.resolve_references_batched(on_progress, false)?;
            result.pending_refs_processed = Some(recovery.total);
            result.pending_refs_resolved = Some(recovery.resolved);
            result.pending_refs_unresolved = Some(recovery.unresolved);
        }

        // Python attribute types read from OTHER files — a factory's return, a base class's
        // `__init__` — change with a body-only edit the definition delta cannot see.
        if !env_flag("CODEGRAPHV_NO_REBIND") {
            let touched: Vec<String> = result.changed_file_paths.iter().flatten().chain(result.removed_file_paths.iter().flatten()).cloned().collect();
            let touched_py: Vec<String> = touched.into_iter().filter(|p| is_python_file(p)).collect();
            if !touched_py.is_empty() {
                let t = Instant::now();
                let reopened_files = self.orchestrator.resurrect_type_dependent_edges(&touched_py, result.changed_file_paths.as_deref().unwrap_or(&[]))?;
                // CODEGRAPH_PY_ATTR_RETRY_CEILING overrides the candidate ceiling (tests).
                let ceiling = std::env::var("CODEGRAPHV_PY_ATTR_RETRY_CEILING").ok().and_then(|v| v.parse::<usize>().ok()).filter(|n| *n > 0).unwrap_or(2000);
                let failed = self.resolver().python_attr_retry_candidates(&touched_py, ceiling)?;
                let mut retry = store.get_unresolved_references_by_files(&reopened_files)?;
                let over_ceiling = failed.is_none();
                retry.extend(failed.unwrap_or_default());
                if !retry.is_empty() {
                    self.resolver().resolve_and_persist(&retry)?;
                }
                if timings() {
                    eprintln!("[phase-timing] sync-type-rebind: {}ms ({} refs{})", t.elapsed().as_millis(), retry.len(), if over_ceiling { ", failed-ref fan-in over ceiling" } else { "" });
                }
            }
        }

        self.resolver().resolve_chained_calls_via_conformance()?;
        self.resolver().resolve_deferred_this_member_refs()?;

        let mut calls_moved = ruby_changed || orphan_count > 0;
        if !result.moved_names.is_empty() && !env_flag("CODEGRAPHV_NO_REBIND") {
            let t = Instant::now();
            self.resolver().clear_caches();
            let touched = (!result.moved_globals)
                .then(|| result.importers_before.iter().chain(result.changed_file_paths.iter().flatten()).cloned().collect());
            let changed: Vec<String> = result.changed_file_paths.iter().flatten().cloned().collect();
            self.orchestrator.add_names_handed_on(&mut result.moved_names, &result.handed_on_before, &changed)?;
            let moved = self.resolver().references_answered_anew(&result.moved_names, touched)?;
            let files = self.orchestrator.reopen_moved(&moved)?;
            calls_moved |= !files.is_empty();
            if !files.is_empty() {
                self.resolver().resolve_and_persist(&store.get_unresolved_references_by_files(&files)?)?;
                self.resolver().resolve_chained_calls_via_conformance()?;
                self.resolver().resolve_deferred_this_member_refs()?;
                if !refresh_synthesis && files.iter().any(|f| store.has_synthesized_edges_touching_file(f).unwrap_or(false) || store.was_synthesis_input(f).unwrap_or(false)) {
                    refresh_synthesis = true;
                    store.set_metadata("synthesis_pending", "1")?;
                }
            }
            if timings() {
                eprintln!(
                    "[phase-timing] sync-moved-names: {}ms ({} names, {} refs asked again, {} edges and {} failed refs moved)",
                    t.elapsed().as_millis(),
                    result.moved_names.len(),
                    moved.asked,
                    moved.edges.len(),
                    moved.failed.len()
                );
            }
        }

        // The synthesis passes read the whole graph whatever this sync changed, so on a large repo
        // almost every edit paid for a whole-repo pass (#2911). With CODEGRAPHV_SYNTH_MIN_INTERVAL_MS
        // set, one within that long of this instance's last is put off, not dropped:
        // `synthesis_pending` stays set, a later sync or `run_deferred_synthesis` runs it.
        let mut synthesized = false;
        if refresh_synthesis {
            let hold = self.synthesis_hold();
            if hold.is_zero() {
                let t = Instant::now();
                self.resolver().refresh_synthesis()?;
                if timings() {
                    eprintln!("[phase-timing] sync-synthesis: {}ms", t.elapsed().as_millis());
                }
                store.set_metadata("synthesis_pending", "0")?;
                self.last_synthesis_at.set(Some(Instant::now()));
                synthesized = true;
            } else {
                result.synthesis_deferred_ms = Some(hold.as_millis().max(1) as u64);
            }
        }

        // Last, as in a full index.
        if calls_moved {
            self.resolver().resolve_parameter_flows();
        }

        // Refresh planner stats + checkpoint the WAL after bulk writes.
        if files_changed || result.files_removed > 0 || orphan_count > 0 || synthesized {
            store.run_maintenance();
        }

        // Heal the segment vocabulary on indexes built before the table existed (upgrade path):
        // a vocab that was empty when this sync STARTED means the bulk was never segmented.
        if vocab_was_empty && store.get_node_and_edge_count().map(|(n, _)| n > 0).unwrap_or(false) {
            let _ = self.rebuild_name_segment_vocab();
        }

        // A killed full index leaves the `indexing` marker. Sync repairs missing files, pending refs
        // and dropped indexes, so a successful recovery must also close the metadata state (#1556).
        if full_reconcile && self.get_index_state() == Some(IndexState::Indexing) {
            let _ = store.set_metadata("index_state", "complete");
        }

        self.orchestrator.finish_git_index_state(&git_state, full_reconcile, result.failed_file_paths.as_deref().unwrap_or(&[]))?;

        if full_reconcile && result.files_checked > 0 {
            self.pending_full_reconcile.set(false);
        }
        // The whole sync, as for index_all: resolution and linking included (#2334).
        result.duration_ms = started.elapsed().as_millis() as u64;
        Ok(result)
    }

    /// The git-scoped half of a sync's resolution: the changed files' own references, then every
    /// reference elsewhere that the change may now satisfy (#1240) and the module-importer reopen
    /// passes.
    fn resolve_changed_files(
        &self,
        result: &SyncResult,
        changed: &[String],
        edges_before_resolution: i64,
        edges_before_retry: &mut Option<i64>,
        on_progress: &mut Option<ProgressFn<'_>>,
    ) -> Result<()> {
        let store = &self.store;
        // Scope resolution to changed files (git fast path — bounded set).
        let t = Instant::now();
        let unresolved = store.get_unresolved_references_by_files(changed)?;
        if timings() {
            eprintln!("[phase-timing] sync-ref-load: {}ms ({} refs)", t.elapsed().as_millis(), unresolved.len());
        }
        emit(on_progress, IndexPhase::Resolving, 0, unresolved.len());
        self.resolver().resolve_and_persist(&unresolved)?;
        emit(on_progress, IndexPhase::Resolving, unresolved.len(), unresolved.len());

        // Retry previously-failed refs the changed files may now satisfy (#1240). Look them up by
        // the symbol names the changed files now carry (plus each file's own keys, the keys a
        // route's lazily loaded module waits under, and the module keys of an import binding).
        let t = Instant::now();
        *edges_before_retry = Some(store.get_max_edge_id()?);
        let mut names: IndexSet<String> = store.get_node_names_by_files(changed, None)?.into_iter().collect();
        // A deletion or a rename removes definitions the changed files no longer list, so the
        // failed references that shared those names are only visible through the delta
        // (upstream 2d98c1b6).
        names.extend(result.definition_delta.iter().flatten().cloned());
        for f in changed {
            names.extend(codegraph_db::reference_tail::module_reference_keys(f));
        }
        let names: Vec<String> = names.into_iter().collect();
        let mut retryable = store.get_retryable_failed_references(&names, 500, 5000)?;
        // A failed import waits for a file, a folder or a namespace, not a symbol: look those up by
        // what the ADDED files can be imported as, and by the namespaces and modules the changed
        // files declare.
        let added_files: HashSet<String> = result.added_file_paths.iter().flatten().cloned().collect();
        let added_list: Vec<String> = result.added_file_paths.clone().unwrap_or_default();
        let resolves_to_added = |specifier: &str, from_file: &str, language: Language| -> bool {
            self.resolver().resolve_module_file(specifier, from_file, language).is_some_and(|f| added_files.contains(&f))
        };
        let resolved_modules: Vec<String> = if added_files.is_empty() {
            Vec::new()
        } else {
            store.get_failed_scoped_imports()?.into_iter().filter(|s| resolves_to_added(&s.name, &s.file_path, s.language)).map(|s| s.name).collect()
        };
        let folder_imports: Vec<UnresolvedReference> = if added_files.is_empty() {
            Vec::new()
        } else {
            store
                .get_failed_folder_imports()?
                .into_iter()
                .filter(|r| match (&r.file_path, r.language) {
                    (Some(fp), Some(lang)) => resolves_to_added(&r.reference_name, fp, lang),
                    _ => false,
                })
                .collect()
        };
        let mut retry_rows: HashSet<Option<i64>> = retryable.iter().map(|r| r.row_id).collect();
        let path_keys: Vec<String> = added_list.iter().flat_map(|f| codegraph_db::reference_tail::import_path_keys(f)).collect();
        let namespace_names = store.get_node_names_by_files(changed, Some(&[NodeKind::Namespace, NodeKind::Module]))?;
        let could_name = self.resolver().could_name_any_of(&added_list);
        let import_retry = store.get_retryable_failed_imports(&path_keys, &namespace_names, 500, &resolved_modules, 5000, Some(&*could_name))?;
        for r in import_retry.into_iter().chain(folder_imports) {
            if retry_rows.insert(r.row_id) {
                retryable.push(r);
            }
        }
        // In row order, as a full index resolves them: when two refs make the same edge, the one
        // written first names it, as it does in a fresh index.
        retryable.sort_by_key(|r| r.row_id.unwrap_or(0));
        if !retryable.is_empty() {
            emit(on_progress, IndexPhase::Resolving, 0, retryable.len());
            self.resolver().resolve_and_persist(&retryable)?;
            emit(on_progress, IndexPhase::Resolving, retryable.len(), retryable.len());
        }
        if timings() {
            eprintln!("[phase-timing] sync-failed-ref-retry: {}ms ({} refs)", t.elapsed().as_millis(), retryable.len());
        }

        // A module that appeared, such as a package `__init__.py` or an `index.ts` re-exporting what
        // it imports: what the files importing it bound by name in its absence, or failed, goes back
        // to pending for the sweep below. (The removal half runs before removed files are deleted.)
        let reader = ImportReader::new(&self.project_root);
        let module_resolver = |specifier: &str, from_file: &str, language: Language| self.resolver().resolve_module_file(specifier, from_file, language);
        let mut added: Vec<ChangedFile> = Vec::new();
        for file_path in &added_list {
            if let Some(file) = store.get_file_by_path(file_path)? {
                added.push(ChangedFile { path: file_path.clone(), language: file.language });
            }
        }
        if !added.is_empty() {
            let t = Instant::now();
            let package_dir_of = |file: &str| self.resolver().workspace_package_dir_of(file);
            let reopened =
                reopen_references_through_added_files(store, &reader, &added, edges_before_resolution, Some(&module_resolver), Some(&package_dir_of))?;
            if timings() {
                eprintln!("[phase-timing] sync-added-module-importers: {}ms ({} refs re-opened)", t.elapsed().as_millis(), reopened);
            }
        }

        // A reference that reaches a module through a barrel waits for a file below it. Those that
        // reach a file this sync adds, or one whose definitions it changed, go back to pending for
        // the sweep. A body-only edit satisfies none.
        let t = Instant::now();
        let delta: HashSet<&str> = result.definition_delta.iter().flatten().map(String::as_str).collect();
        let mut seeds: indexmap::IndexMap<String, Language> = added.iter().map(|f| (f.path.clone(), f.language)).collect();
        let modified: Vec<String> = changed.iter().filter(|f| !seeds.contains_key(*f)).cloned().collect();
        if !delta.is_empty() && !modified.is_empty() {
            for node in store.get_nodes_by_files(&modified)? {
                if delta.contains(node.name.as_str()) {
                    seeds.insert(node.file_path.clone(), node.language);
                }
            }
        }
        let seed_files: Vec<ChangedFile> = seeds.into_iter().map(|(path, language)| ChangedFile { path, language }).collect();
        let through_barrels = reopen_references_through_barrels(store, &reader, &seed_files, edges_before_resolution)?;
        if timings() {
            eprintln!("[phase-timing] sync-barrel-modules: {}ms ({} refs re-opened)", t.elapsed().as_millis(), through_barrels);
        }

        // A declaration file that declares a package itself (`declare module 'mammoth' { … }`).
        let declared = reopen_references_through_declared_packages(store, &reader, changed, edges_before_resolution)?;
        if timings() && declared > 0 {
            eprintln!("[phase-timing] sync-declared-packages: {declared} refs re-opened");
        }

        // An edited module whose default export moved to another declaration, or went away, while
        // the old one stayed declared. Read off the edges into the edited modules.
        let t = Instant::now();
        let moved_defaults = self.resolver().changed_default_exports(&modified, changed, edges_before_resolution)?;
        let through_defaults = if moved_defaults.is_empty() { 0 } else { reopen_references_through_changed_defaults(store, &reader, &moved_defaults, edges_before_resolution)? };
        if timings() {
            eprintln!("[phase-timing] sync-default-exports: {}ms ({} defaults moved, {} refs re-opened)", t.elapsed().as_millis(), moved_defaults.len(), through_defaults);
        }

        // An import a name match took while its module did not export the name, once the binding
        // resolves another way; and a name match into the edited module itself.
        let t = Instant::now();
        let mut edited_modules: Vec<ChangedFile> = Vec::new();
        for file_path in &modified {
            if let Some(file) = store.get_file_by_path(file_path)? {
                edited_modules.push(ChangedFile { path: file_path.clone(), language: file.language });
            }
        }
        let resolve_now = |r: &UnresolvedReference| self.resolver().resolve_now(r);
        let name_matched = reopen_name_matched_imports(store, &reader, &edited_modules, edges_before_resolution, &module_resolver, &resolve_now)?;
        if timings() {
            eprintln!("[phase-timing] sync-name-matched-imports: {}ms ({} refs re-opened)", t.elapsed().as_millis(), name_matched);
        }
        if let Some(paths) = &result.re_exports_changed_file_paths {
            let modules: Vec<_> = edited_modules.iter().filter(|m| paths.contains(&m.path)).cloned().collect();
            codegraph_resolve::module_importers::reopen_references_through_retargeted_modules(store, &reader, &modules)?;
        }

        // A call through an object literal another module exports, `api.bar()` with
        // `export const api = { foo, bar }`, binds to the member the literal names, or to the
        // object when it names none. An edit that adds, drops or rebinds a member declares no name
        // (`{ foo }` to `{ foo, bar }`), so nothing above re-opens the caller's unchanged file
        // (upstream bbaf7185): read each edited literal and send back what its importers'
        // references now disagree with. CODEGRAPHV_NO_REBIND=1 turns it off with the rebind.
        let t = Instant::now();
        let through_members = if edited_modules.is_empty() || env_flag("CODEGRAPHV_NO_REBIND") {
            0
        } else {
            let root = Path::new(&self.project_root);
            let read_lines = |file: &str| std::fs::read_to_string(root.join(file)).ok().map(|text| codegraph_resolve::ctx::split_lines(&text));
            codegraph_resolve::module_importers::reopen_references_through_object_members(store, &reader, &edited_modules, &read_lines)?
        };
        if timings() {
            eprintln!("[phase-timing] sync-object-members: {}ms ({} refs re-opened)", t.elapsed().as_millis(), through_members);
        }
        Ok(())
    }

    /// Rebuild the segment vocabulary from the current graph, batched — the upgrade-heal path for
    /// indexes built before the vocab table existed.
    fn rebuild_name_segment_vocab(&self) -> Result<()> {
        const BATCH: usize = 2000;
        let mut offset = 0usize;
        loop {
            let names = self.store.get_distinct_node_names(BATCH, offset)?;
            if names.is_empty() {
                break;
            }
            self.store.insert_name_segments_batch(&names)?;
            offset += BATCH;
        }
        Ok(())
    }


    /// Whether another live process is rebuilding this index: a full index marks the index state
    /// `indexing` and holds the index lock until it ends. A read command that finds this should say
    /// its answer may be incomplete, and skip the advice meant for an index at rest.
    pub fn is_rebuild_in_progress(&self) -> bool {
        self.get_index_state() == Some(IndexState::Indexing) && self.file_lock.borrow().held_by_another()
    }

    // ===========================================================================
    // Index state
    // ===========================================================================

    /// Cheap staleness probe (stat + name scan, no hashing, no git process):
    /// whether anything changed since the last sync. See
    /// `ExtractionOrchestrator::has_changed_files_fast`.
    pub fn has_changed_files_fast(&self) -> Result<(bool, i64, i64)> {
        if self.watcher.is_some(){ExtractionOrchestrator::new(&self.project_root,self.store().clone()).has_changed_files_fast()}else{self.orchestrator.has_changed_files_fast()}
    }

    /// Files that have changed since the last index.
    pub fn get_changed_files(&self) -> Result<ChangedFiles> {
        if self.watcher.is_some(){ExtractionOrchestrator::new(&self.project_root,self.store().clone()).get_changed_files()}else{self.orchestrator.get_changed_files()}
    }

    /// Most recent index timestamp (ms since epoch) across all tracked files, or None when nothing
    /// is indexed yet (#329).
    pub fn get_last_indexed_at(&self) -> Result<Option<i64>> {
        Ok(self.store().get_last_indexed_at()?)
    }

    /// Completeness of the last full index run. `Complete` is the only good state; `None` = the
    /// index predates this marker.
    pub fn get_index_state(&self) -> Option<IndexState> {
        match self.store().get_metadata("index_state").ok().flatten().as_deref() {
            Some("indexing") => Some(IndexState::Indexing),
            Some("complete") => Some(IndexState::Complete),
            Some("partial") => Some(IndexState::Partial),
            Some("failed") => Some(IndexState::Failed),
            _ => None,
        }
    }

    /// Which engine built the current index: the package version + extraction version stamped at
    /// the last full `index_all`.
    pub fn get_index_build_info(&self) -> IndexBuildInfo {
        let version = self.store().get_metadata("indexed_with_version").ok().flatten();
        let extraction_version = self.store().get_metadata("indexed_with_extraction_version").ok().flatten().and_then(|v| v.trim().parse::<u32>().ok());
        IndexBuildInfo { version, extraction_version }
    }

    /// True when the on-disk index was built by an engine whose extraction is older than the one
    /// now running — a re-index would add data a migration can't backfill.
    pub fn is_index_stale(&self) -> bool {
        if self.store().get_last_indexed_at().ok().flatten().is_none() {
            return false;
        }
        self.get_index_build_info().extraction_version.is_none_or(|v| v < EXTRACTION_VERSION)
    }

    /// References extracted but never attempted by a resolution pass. Zero on a healthy index.
    pub fn get_pending_reference_count(&self) -> Result<i64> {
        Ok(self.store().get_unresolved_references_count()?)
    }

    /// Detected frameworks in the project.
    pub fn get_detected_frameworks(&self) -> Vec<String> {
        if self.watcher.is_some(){ReferenceResolver::create(&self.project_root,self.store().clone()).detected_frameworks()}else{self.resolver().detected_frameworks()}
    }

    /// Re-initialize the resolver (useful after adding new files).
    /// The frameworks a sync detected since the last full index, against the ones that index
    /// extracted every file with. `None` when nothing changed, or for an index built before this
    /// was recorded.
    ///
    /// A sync that only finds a manifest changed (`express` added to `package.json`, no source
    /// edited) extracts nothing, so it records nothing; the resolver's set as detected now, against
    /// the one the last full index stamped, covers that (upstream 5526e33d).
    pub fn get_framework_changes_since_index(&self) -> Option<FrameworkChanges> {
        let mut added = std::collections::BTreeSet::new();
        let mut removed = std::collections::BTreeSet::new();
        if let Some(value) = self.store().get_metadata(FRAMEWORKS_SINCE_INDEX_KEY).ok().flatten().filter(|v| !v.is_empty()) {
            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&value) {
                for (key, into) in [("added", &mut added), ("removed", &mut removed)] {
                    if let Some(list) = parsed.get(key).and_then(|l| l.as_array()) {
                        into.extend(list.iter().filter_map(|n| n.as_str().map(String::from)));
                    }
                }
            }
        }
        let at_index = self.store().get_metadata(RESOLVER_FRAMEWORKS_AT_INDEX_KEY).ok().flatten().and_then(|v| serde_json::from_str::<Vec<String>>(&v).ok());
        if let Some(at_index) = at_index {
            let now = self.get_detected_frameworks();
            added.extend(now.iter().filter(|n| !at_index.contains(n)).cloned());
            removed.extend(at_index.iter().filter(|n| !now.contains(n)).cloned());
        }
        let changes = FrameworkChanges { added: added.into_iter().collect(), removed: removed.into_iter().collect() };
        (!changes.added.is_empty() || !changes.removed.is_empty()).then_some(changes)
    }

    /// `(runs, scans)` of framework detection in this instance: a test seam for "detected once,
    /// and without walking the project".
    #[doc(hidden)]
    pub fn framework_detection_stats(&self) -> (usize, usize) {
        self.orchestrator.detection_stats()
    }

    pub fn reinitialize_resolver(&self) {
        self.resolver().initialize();
    }

    /// Resolve the pending references and create edges.
    pub fn resolve_references(&self) -> Result<codegraph_resolve::types::ResolutionResult> {
        let refs = self.store.get_unresolved_references()?;
        Ok(self.resolver().resolve_and_persist(&refs)?)
    }

    /// Files found against files that yielded symbols, by language. Reported by `status`, whose
    /// `--strict` fails on a language that yielded none.
    pub fn get_language_coverage(&self) -> Result<LanguageCoverage> {
        let mut coverage = LanguageCoverage::default();
        for (language, _files, parsed) in self.store().get_parsed_file_counts()? {
            if !Language::parse(&language).is_some_and(yields_symbols) {
                continue;
            }
            if parsed == 0 {
                coverage.unparsed_languages.push(language.clone());
            }
            coverage.parsed_files_by_language.insert(language, parsed);
        }
        Ok(coverage)
    }

    /// Indexed files whose symbols are missing although their content is current — rows a
    /// content-hash comparison calls up to date (#2336). `sync` repairs the `needs_reindex` group.
    pub fn get_index_health(&self) -> Result<IndexHealth> {
        let mut needs_reindex: Vec<String> = Vec::new();
        let mut parse_errors: Vec<String> = Vec::new();
        for file in self.store().get_files_without_nodes_or_with_errors()? {
            let errors: &[ExtractionError] = file.errors.as_deref().unwrap_or(&[]);
            if has_grammar_load_failure(errors) {
                // Stored without being parsed — its grammar could not load (#2335).
                needs_reindex.push(file.path.clone());
            } else if file.node_count == 0 {
                // Every parse stores at least the file node, so zero nodes means a wiped row (#1541)
                // or a recorded failure — except file-level-only languages and files over the size
                // limit, which are empty on purpose.
                if is_file_level_only_language(file.language) {
                    continue;
                }
                if errors.is_empty() {
                    needs_reindex.push(file.path.clone());
                } else if errors.iter().any(|e| e.severity == Severity::Error || e.code.as_deref() == Some("parse_error")) {
                    parse_errors.push(file.path.clone());
                }
            } else if errors.iter().any(|e| e.code.as_deref() == Some("parse_error")) {
                // Parsed, but the tree had errors and no symbols survived.
                parse_errors.push(file.path.clone());
            }
        }
        Ok(IndexHealth { needs_reindex, parse_errors })
    }

    /// Get a file record by path.
    pub fn get_file(&self, file_path: &str) -> Result<Option<FileRecord>> {
        Ok(self.store().get_file_by_path(file_path)?)
    }

    /// Get all tracked files.
    pub fn get_files(&self) -> Result<Vec<FileRecord>> {
        Ok(self.store().get_all_files()?)
    }

    /// Whether an OS watcher event points at a file whose index metadata is still current. Used on Windows to discard NTFS last-access notifications (#1451).
    /// @param file_path: the file, relative to the project.
    pub fn is_indexed_file_state_current(&self, file_path: &str) -> bool {
        let Ok(Some(tracked)) = self.store().get_file_by_path(file_path) else { return false };
        let Ok(stat) = crate::orchestrator::FileStat::of(&Path::new(&self.project_root).join(file_path)) else { return false };
        stat.size == tracked.size && stat.mtime_ms.floor() == (tracked.modified_at as f64).floor()
    }

    /// Optimize the database (vacuum and analyze).
    pub fn optimize(&self) -> Result<()> {
        Ok(self.store.optimize()?)
    }

    /// Clear all data from the graph.
    pub fn clear(&self) -> Result<()> {
        Ok(self.store.clear()?)
    }

    /// Completely remove CodeGraph from the project: closes the database and deletes the
    /// `.codegraph` directory. WARNING: permanently deletes all CodeGraph data for the project.
    pub fn uninitialize(self) -> std::io::Result<()> {
        let root = self.project_root.clone();
        self.close();
        remove_directory(&root)
    }
}

/// `minRefsForPool`: the pending-ref count past which a resolution run drops the non-unique
/// edge/ref indexes for its batch loop.
fn min_refs_for_bulk() -> usize {
    std::env::var("CODEGRAPHV_PARALLEL_RESOLVE_MIN").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(150_000)
}
