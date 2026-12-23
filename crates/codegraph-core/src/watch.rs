//! Live watching over a background engine connection. Rc/SQLite owners never
//! cross threads; readers invalidate their node cache after each sync attempt.
use crate::{
    errors::{CodeGraphError, Result},
    orchestrator::FileStat,
    CodeGraph, IndexOptions, OpenOptions,
};
use codegraph_db::{OpenOptions as DbOptions, Store};
use codegraph_sync::watcher::{
    FileWatcher, PendingFile, SyncError, WatchOptions, WatchSnapshot, WatchSyncResult,
};
use std::{cell::OnceCell, path::Path, rc::Rc, sync::Arc, time::Duration};

/// Borrowed read APIs may outlive a later read, so a replacement connection
/// remains alive until the facade next mutably reconciles/adopts it. This
/// mirrors the main engine's inode check without mutating borrowed layers.
pub(crate) struct WatchReadView {
    store: Rc<Store>,
    next: OnceCell<Box<WatchReadView>>,
}
impl WatchReadView {
    pub(crate) fn new(store: Rc<Store>) -> Self {
        Self {
            store,
            next: OnceCell::new(),
        }
    }
    pub(crate) fn followed(&self) -> bool {
        self.next.get().is_some()
    }
    pub(crate) fn current(&self) -> &Rc<Store> {
        if self.store.is_replaced_on_disk() && self.next.get().is_none() {
            if let Ok(store) = Store::open(
                self.store.path(),
                DbOptions {
                    read_only: self.store.is_read_only(),
                },
            ) {
                store.set_project_name_tokens(self.store.project_name_tokens());
                let _ = self.next.set(Box::new(Self::new(Rc::new(store))));
            }
        }
        self.next.get().map_or(&self.store, |next| next.current())
    }
}

impl CodeGraph {
    /// @param options: the debounce and what to call back.
    pub fn watch(&mut self, mut options: WatchOptions) -> Result<bool> {
        if self.is_watching() {
            return Ok(true);
        }
        self.unwatch();
        if self.store().is_read_only() {
            return Err(CodeGraphError::other(
                "Cannot auto-sync a read-only CodeGraphV instance",
            ));
        }
        let root = self.project_root().to_string();
        let sync_root = root.clone();
        let full_syncs = crate::full_sync::FullSyncSlot::new();
        let runs = full_syncs.clone();
        let factory = Box::new(move || {
            let mut engine: Option<CodeGraph> = None;
            // @param paths: the files that changed; none asks for a full sync.
            let sync = move |paths: Option<Vec<String>>| {
                // A full sync (no paths) reports its outcome to whoever asked for one. The guard
                // records an early return or a panic as a failure, so no waiter is left behind.
                let run = paths.is_none().then(|| runs.begin());
                if engine.is_none() {
                    match CodeGraph::open(&sync_root, OpenOptions::default()) {
                        Ok(opened) => engine = Some(opened),
                        Err(error) => {
                            let error = map_error(error);
                            if let Some(run) = run {
                                run.finish(Err(error.to_string()));
                            }
                            return Err(error);
                        }
                    }
                }
                let engine = engine.as_mut().unwrap();
                // No paths: the sync thread's re-run for a synthesis a sync held under
                // CODEGRAPHV_SYNTH_MIN_INTERVAL_MS (upstream 17395382). A failure is logged and
                // tried again after the interval, never left to end the watcher.
                if paths.as_ref().is_some_and(|p| p.is_empty()) {
                    let rerun_after_ms = engine.run_deferred_synthesis().unwrap_or_else(|error| {
                        codegraph_types::log::log_warn(
                            "Put-off synthesis failed, trying again after the interval",
                            &[("error", error.to_string())],
                        );
                        Some(crate::codegraph::parse_synth_min_interval(
                            std::env::var("CODEGRAPHV_SYNTH_MIN_INTERVAL_MS").ok().as_deref(),
                        )
                        .map_or(1_000, |d| d.as_millis() as u64))
                    });
                    return Ok(WatchSyncResult { files_changed: 0, duration_ms: 0, rerun_after_ms });
                }
                let result = engine
                    .sync(
                        &IndexOptions {
                            paths,
                            ..Default::default()
                        },
                        None,
                    )
                    .map_err(map_error);
                if let Some(run) = run {
                    run.finish(result.as_ref().map_err(ToString::to_string).cloned());
                }
                let result = result?;
                Ok(WatchSyncResult {
                    files_changed: result.files_added
                        + result.files_modified
                        + result.files_removed,
                    duration_ms: result.duration_ms,
                    rerun_after_ms: result.synthesis_deferred_ms,
                })
            };
            Box::new(sync) as codegraph_sync::watcher::SyncCallback
        });
        let guard = if cfg!(windows) {
            let guard_root = root.clone();
            let path = crate::directory::database_path(Path::new(&root));
            Some(Box::new(move || {
                let mut store: Option<Store> = None;
                // @param rel: the file, relative to the project.
                let is_current = move |rel: &str| {
                    if store.as_ref().is_none_or(|s| s.is_replaced_on_disk()) {
                        store = Store::open(&path, DbOptions { read_only: true }).ok();
                    }
                    let Some(store) = &store else {
                        return false;
                    };
                    let Ok(Some(file)) = store.get_file_by_path(rel) else {
                        return false;
                    };
                    let Ok(stat) = FileStat::of(&Path::new(&guard_root).join(rel)) else {
                        return false;
                    };
                    stat.size == file.size
                        && stat.mtime_ms.floor() == file.modified_at as f64
                };
                Box::new(is_current) as codegraph_sync::watcher::MetadataGuard
            })
                as Box<
                    dyn FnOnce() -> codegraph_sync::watcher::MetadataGuard + Send,
                >)
        } else {
            None
        };
        // A watcher that gives up ends the waits for a full sync; the caller's own callback
        // still runs.
        let closing = full_syncs.clone();
        let caller = options.on_degraded.take();
        options.on_degraded = Some(Arc::new(move |reason: String| {
            closing.close(&reason);
            if let Some(callback) = &caller {
                callback(reason);
            }
        }));
        let watcher = FileWatcher::with_factories(&root, factory, guard, options)?;
        let started = watcher.start();
        self.watcher = Some(watcher);
        self.full_syncs = Some(crate::full_sync::CloseOnDrop(full_syncs));
        self.last_watch_revision.set(0);
        Ok(started)
    }
    pub fn unwatch(&mut self) {
        let had_watcher = self.watcher.is_some();
        if let Some(watcher) = self.watcher.take() {
            watcher.stop();
            drop(watcher);
        }
        // Dropping the holder ends any wait for a full sync the stopped watcher will not run.
        self.full_syncs.take();
        if had_watcher {
            self.reopen_if_replaced();
        }
        self.watch_readers.take();
        self.last_watch_revision.set(0);
        self.store().clear_cache();
    }
    /// The outcome of a full sync that begins after this call, for a caller that must know
    /// the index is fresh (the daemon's `codegraphV sync`). None when not watching or the
    /// watcher refused the request; the caller then syncs itself.
    pub fn full_sync_ticket(
        &self,
    ) -> Option<crate::full_sync::Ticket<crate::orchestrator::SyncResult>> {
        let slot = &self.full_syncs.as_ref()?.0;
        let watcher = self.watcher.as_ref().filter(|w| w.is_active())?;
        // Taken before the request, so the full sync it asks for numbers above the ticket.
        let ticket = slot.ticket();
        watcher.request_full_sync().then_some(ticket)
    }
    /// Reconcile the index with the files on disk once, for edits made while nothing watched
    /// (the MCP server's post-open catch-up). Watching: the watcher runs a full sync on its own
    /// connection and this waits for it up to `wait` (None = until done), returning false when
    /// it is still running — it then finishes in the background. Not watching: a blocking sync.
    pub fn catch_up(&mut self, wait: Option<Duration>) -> Result<bool> {
        if self.store().is_read_only() {
            return Ok(true);
        }
        if let Some(watcher) = self.watcher.as_ref().filter(|w| w.is_active()) {
            if !watcher.request_full_sync() {
                return Ok(true);
            }
            let done = watcher.wait_until_idle(wait.unwrap_or(Duration::from_secs(u32::MAX as u64))).is_ok();
            return Ok(done);
        }
        self.sync(&IndexOptions::default(), None)?;
        Ok(true)
    }
    pub fn is_watching(&self) -> bool {
        self.watcher.as_ref().is_some_and(FileWatcher::is_active)
    }
    pub fn watcher_snapshot(&self) -> WatchSnapshot {
        self.watcher
            .as_ref()
            .map(FileWatcher::snapshot)
            .unwrap_or_default()
    }
    pub fn is_watcher_degraded(&self) -> bool {
        self.watcher.as_ref().is_some_and(FileWatcher::is_degraded)
    }
    pub fn get_watcher_degraded_reason(&self) -> Option<String> {
        self.watcher.as_ref().and_then(FileWatcher::degraded_reason)
    }
    pub fn is_watcher_recovering(&self) -> bool {
        self.watcher
            .as_ref()
            .is_some_and(FileWatcher::is_recovering)
    }
    pub fn rearm_watcher_after_lock_contention(&self) -> bool {
        self.watcher
            .as_ref()
            .is_some_and(FileWatcher::rearm_after_lock_contention)
    }
    pub fn get_pending_files(&self) -> Vec<PendingFile> {
        self.watcher
            .as_ref()
            .map(FileWatcher::get_pending_files)
            .unwrap_or_default()
    }
    pub fn wait_until_watcher_ready(&self, timeout: Duration) -> std::io::Result<()> {
        self.watcher
            .as_ref()
            .map(|w| w.wait_until_ready(timeout))
            .unwrap_or(Ok(()))
    }
    pub fn ingest_watch_event(&self, relative_path: &str) {
        if let Some(watcher) = &self.watcher {
            watcher.ingest_event(relative_path);
        }
    }
    pub fn wait_until_watcher_idle(&self, timeout: Duration) -> std::io::Result<()> {
        self.watcher
            .as_ref()
            .map(|w| w.wait_until_idle(timeout))
            .unwrap_or(Ok(()))
    }
}
fn map_error(error: CodeGraphError) -> SyncError {
    match error {
        CodeGraphError::LockUnavailable(message) => SyncError::LockUnavailable(message),
        other => SyncError::Other(other.to_string()),
    }
}
