//! Whole-graph edge synthesis — port of `src/resolution/callback-synthesizer.ts`.
//!
//! Static extraction cannot see computed or indirect calls (a callback registered here and fired
//! there, an event bus, a framework dispatching by name), so these passes bridge them with
//! heuristic edges that carry `metadata.synthesizedBy` and the `registeredAt` wiring site.

mod angular_template;
mod c_fnptr;
mod const_alias;
pub use const_alias::alias_may_name;
mod channels;
mod common;
mod cpp_template;
mod dispatch;
mod event_emitter;
mod go;
mod go_func_field;
mod iface;
mod jsx;
mod jsx_scope;
pub use jsx::is_jsx_child_candidate;
mod native;
mod routers;
mod stores;
mod tauri;
mod tier;

use crate::ctx::Ctx;
use crate::frameworks::react::lazy_value_modules;
use codegraph_db::Store;
use codegraph_jsre::re;
use codegraph_types::memory::{release_memory, rss_anon_mb};
use codegraph_types::Edge;
use indexmap::IndexSet;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// `has('a', 'b')`: does the project hold a file in any of these languages?
type Has<'a> = &'a dyn Fn(&[&str]) -> bool;

struct SynthPass {
    name: &'static str,
    gate: fn(Has) -> bool,
    run: fn(&Ctx) -> Vec<Edge>,
}

const JS: [&str; 4] = ["typescript", "javascript", "tsx", "jsx"];
const VUE_AND_JS: [&str; 5] = ["vue", "typescript", "javascript", "tsx", "jsx"];
const VUE_SVELTE_AND_JS: [&str; 6] = ["vue", "svelte", "typescript", "javascript", "tsx", "jsx"];
const IFACE_LANGUAGES: [&str; 12] =
    ["java", "kotlin", "csharp", "swift", "scala", "go", "rust", "arkts", "typescript", "javascript", "tsx", "jsx"];

/// The independent passes, in MERGE ORDER — the first-seen dedup in `synthesize_callback_edges`
/// follows this array, so reordering entries changes which duplicate edge wins. The two Go
/// pre-passes (cross-file method `contains`, implicit `implements`) are NOT here: they persist
/// before these run because the interface pass reads their edges from the DB.
fn synth_passes() -> Vec<SynthPass> {
    fn always(_: Has) -> bool {
        true
    }
    let p = |name, gate, run| SynthPass { name, gate, run };
    vec![
        p("fieldEdges", always, channels::field_channel_edges),
        p("closureCollEdges", always, channels::closure_collection_edges),
        // Cross-tier channels — a client's `fetch('/api/x')` onto its own route, a queue job onto
        // its consumer, a bus / socket event onto its handler. Before the in-process emitter
        // pass: the same (source, target) pair keeps the more specific edge.
        p("tierEdges", |has| has(&JS), tier::cross_tier_edges),
        // A Tauri frontend's `invoke('x')` onto the Rust command, and events across that seam.
        p("tauriEdges", |has| has(&["rust"]) && has(&VUE_SVELTE_AND_JS), tauri::tauri_edges),
        // A Spring / Laravel test's request onto the route it reaches.
        p("testRequestEdges", |has| has(&["java", "kotlin", "php"]), tier::test_request_edges),
        p("emitterEdges", always, event_emitter::event_emitter_edges),
        p("renderEdges", always, channels::react_render_edges),
        p("jsxEdges", |has| has(&JS), jsx::react_jsx_child_edges),
        p("vueEdges", |has| has(&["vue"]), jsx::vue_template_edges),
        p("svelteKitEdges", |has| has(&["svelte"]), native::svelte_kit_load_edges),
        p("pascalEdges", always, native::pascal_form_edges),
        p("flutterEdges", |has| has(&["dart"]), channels::flutter_build_edges),
        p("arkuiStateEdges", |has| has(&["arkts"]), channels::arkui_state_build_edges),
        p("arkuiEmitter", |has| has(&["arkts"]), channels::arkui_emitter_edges),
        p("arkuiRoutes", |has| has(&["arkts"]), channels::arkui_router_edges),
        p("cppEdges", |has| has(&["cpp"]), channels::cpp_override_edges),
        p("ifaceEdges", |has| has(&IFACE_LANGUAGES), iface::interface_override_edges),
        p("kotlinExpectActual", |has| has(&["kotlin"]), iface::kotlin_expect_actual_edges),
        p("goGrpcEdges", |has| has(&["go"]), iface::go_grpc_stub_impl_edges),
        p("rnEventEdgesList", |has| has(&JS), native::rn_event_edges),
        p("fabricNativeEdges", always, native::fabric_native_impl_edges),
        // Expo module nodes are emitted only from .swift/.kt files, and a pair needs BOTH
        // platforms.
        p("expoXPlatEdges", |has| has(&["swift"]) && has(&["kotlin"]), native::expo_cross_platform_edges),
        // An RN cross-platform edge requires a JS-language caller on the native method.
        p("rnXPlatEdges", |has| has(&JS), native::rn_cross_platform_edges),
        p("mybatisEdges", |has| has(&["java", "kotlin"]) && has(&["xml"]), native::mybatis_java_xml_edges),
        p("ginEdges", |has| has(&["go"]), native::gin_middleware_chain_edges),
        p("thunkEdges", |has| has(&JS), stores::redux_thunk_edges),
        // `export const extname = isWin ? win32.extname : posix.extname` onto each function it can hold.
        p("constAliasEdges", |has| has(&JS), const_alias::const_alias_edges),
        p("registryEdges", always, stores::object_registry_edges),
        p("rtkEdges", |has| has(&JS), stores::rtk_query_edges),
        p("piniaEdges", |has| has(&VUE_AND_JS), stores::pinia_store_edges),
        p("vuexEdges", |has| has(&VUE_AND_JS), stores::vuex_dispatch_edges),
        p("celeryEdges", |has| has(&["python"]), stores::celery_dispatch_edges),
        p("springEdges", |has| has(&["java"]), dispatch::spring_event_edges),
        p("mediatrEdges", |has| has(&["csharp"]), dispatch::mediatr_dispatch_edges),
        p("sidekiqEdges", |has| has(&["ruby"]), dispatch::sidekiq_dispatch_edges),
        p("erlangBehaviourEdges", |has| has(&["erlang"]), dispatch::erlang_behaviour_dispatch_edges),
        p("laravelEdges", |has| has(&["php"]), dispatch::laravel_event_edges),
        p("cFnPtrEdges", |has| has(&["c", "cpp"]), c_fnptr::c_fn_pointer_dispatch_edges),
        // `Txn::Put(…)` in `template <typename Txn> class Mixin` onto each class the project writes
        // as `Txn`. After the other C++ passes: a pair one of them bridges keeps its edge.
        p("cppTemplateEdges", |has| has(&["cpp"]), cpp_template::cpp_template_argument_edges),
        p("goframeEdges", |has| has(&["go"]), routers::goframe_route_edges),
        // `d.refreshf(ctx)` onto the functions put in that func field. After the Go framework
        // passes: a pair one of them bridges keeps its more specific edge.
        p("goFuncFieldEdges", |has| has(&["go"]), go_func_field::go_func_field_edges),
        // `router.push(await helper())` — the helper's return literals are the screens.
        p("expoRouterReturnEdges", |has| has(&JS), routers::expo_router_return_edges),
        // `<Link href="/x">` / an internal `<a href>` — markup, not a call; the component navigates.
        p("nextLinkEdges", |has| has(&JS), routers::next_link_edges),
        // `proxy.ts` / `middleware.ts` — every route its `config.matcher` accepts runs it first.
        p("nextProxyEdges", |has| has(&JS), routers::next_proxy_edges),
        p("reactRouterLinkEdges", |has| has(&JS), routers::react_router_link_edges),
        p("tanstackLinkEdges", |has| has(&JS), routers::tanstack_link_edges),
        p("vueRouterLinkEdges", |has| has(&VUE_AND_JS), routers::vue_router_link_edges),
        // An Angular template: the child components it renders and its `routerLink`s.
        p("angularTemplateEdges", |has| has(&["typescript"]), angular_template::angular_template_edges),
        p("svelteKitPageEdges", |has| has(&["svelte"]), routers::svelte_kit_page_component_edges),
        p("svelteKitLinkEdges", |has| has(&["svelte"]), routers::svelte_kit_link_edges),
        p("nixOptionEdges", |has| has(&["nix"]), dispatch::nix_option_path_edges),
    ]
}

/// Insert synthesized edges in chunks (the Linux kernel's merged set is ~275k rows).
fn insert_chunked(store: &Store, edges: &[Edge]) -> codegraph_db::Result<()> {
    for chunk in edges.chunks(2000) {
        store.insert_edges(chunk)?;
    }
    Ok(())
}

/// Run every synthesis pass over the resolved graph, inserting the edges they find. Returns how
/// many were added.
pub fn synthesize_callback_edges(store: &Rc<Store>, ctx: &Rc<Ctx>) -> codegraph_db::Result<usize> {
    // Language gating: one indexed DISTINCT over the files table lets a pass whose own filters
    // reference a specific language be skipped outright when the project has no such files — its
    // result is provably empty (the Kotlin pass was the OOM culprit on the pure-C Linux kernel).
    let langs = store.get_distinct_file_languages()?;
    let has = |ls: &[&str]| ls.iter().any(|l| langs.contains(*l));
    let ctx: &Ctx = ctx;

    // Cross-file Go method→type `contains` edges are synthesized AND persisted FIRST: a method
    // declared in a different file from its receiver type is otherwise orphaned from the struct,
    // and the implements pass derives a struct's method set from its `contains` edges. (#583)
    let go_method_contains = if has(&["go"]) { go::go_cross_file_method_contains_edges(ctx) } else { Vec::new() };
    insert_chunked(store, &go_method_contains)?;

    // Go implicit `implements` edges next: the interface-dispatch bridge reads `implements` edges
    // from the DB, and Go has none statically.
    let go_impl = if has(&["go"]) { go::go_implements_edges(ctx) } else { Vec::new() };
    insert_chunked(store, &go_impl)?;

    // The independent passes. Their results merge in REGISTRY ORDER below and none of their edges
    // persist until that merge, so every pass sees the same committed post-resolution DB state.
    // A Jest or Vitest manual mock answers only for test code (#2455): whatever pass paired
    // them, production code never links into a `__mocks__/` file.
    let passes: Vec<SynthPass> = synth_passes().into_iter().filter(|pass| (pass.gate)(&has)).collect();
    let merged = merge(ctx, run_passes(store, ctx, &passes));
    insert_chunked(store, &merged)?;
    store.replace_synthesis_inputs(&collect_inputs(ctx))?;
    Ok(merged.len() + go_impl.len() + go_method_contains.len())
}

/// @param edge: synthesized edge.
fn proven_identity(edge: &Edge) -> bool {
    edge.metadata.as_ref().and_then(|m| m.get("fnRefIdentity")).and_then(|v| v.as_str()) == Some("proven")
}

/// @param ctx: resolution context; @param results: pass edges in merge order.
fn merge(ctx: &Ctx, results: Vec<Vec<Edge>>) -> Vec<Edge> {
    let mock_nodes: HashSet<String> = ctx
        .get_all_files()
        .iter()
        .filter(|f| crate::ctx::is_manual_mock_path(f))
        .flat_map(|f| ctx.get_nodes_in_file(f).iter().map(|n| n.id.clone()).collect::<Vec<_>>())
        .collect();
    let from_test_code = |id: &str| ctx.node_by_id(id).is_none_or(|n| codegraph_search::is_test_path(&n.file_path));
    let filtered: Vec<Vec<Edge>> = results.into_iter().map(|edges| edges.into_iter().filter(|e| mock_nodes.is_empty() || !mock_nodes.contains(&e.target) || from_test_code(&e.source)).collect()).collect();
    merge_edges(filtered)
}

/// @param results: pass edges in merge order.
fn merge_edges(results: Vec<Vec<Edge>>) -> Vec<Edge> {
    let mut merged: Vec<Edge> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    for edges in results {
        for e in edges {
            let key = format!("{}>{}", e.source, e.target);
            if let Some(&had) = seen.get(&key) {
                if proven_identity(&e) && !proven_identity(&merged[had]) {
                    merged[had] = e;
                }
                continue;
            }
            seen.insert(key, merged.len());
            merged.push(e);
        }
    }
    merged
}

/// Which path a sync's synthesis refresh took (see [`refresh_staged`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refresh {
    /// The passes ran in parallel against staged connections; one transaction swapped the edges.
    Staged,
    /// Everything ran inside one write transaction on the calling thread.
    InTransaction,
}

thread_local! {
    static LAST_REFRESH: Cell<Option<Refresh>> = const { Cell::new(None) };
    static FAIL_STAGING: Cell<bool> = const { Cell::new(false) };
    static LAST_PASS_CACHE_LIMIT: Cell<Option<usize>> = const { Cell::new(None) };
    static LAST_START_ORDER: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The passes the last parallel run started on this thread handed to its pass threads, in the
/// order it handed them out (tests); reading it clears it.
#[doc(hidden)]
pub fn take_last_start_order() -> Vec<&'static str> {
    LAST_START_ORDER.with(|o| std::mem::take(&mut *o.borrow_mut()))
}

/// Each pass's time on this project's last run, as JSON `{name: ms}`.
const PASS_MS_KEY: &str = "synthesis_pass_ms";

/// The order the pass threads take `passes` in: slowest on this project's last run first, so the
/// slowest doesn't start last and finish late. Recorded for [`take_last_start_order`].
fn start_order(store: &Store, passes: &[SynthPass]) -> Vec<usize> {
    let names: Vec<&str> = passes.iter().map(|pass| pass.name).collect();
    let order = slowest_first(&names, store.get_metadata(PASS_MS_KEY).ok().flatten().as_deref());
    LAST_START_ORDER.with(|o| *o.borrow_mut() = order.iter().map(|&i| passes[i].name).collect());
    order
}

/// Indices into `names`, slowest in `stored` first. A pass with no time on record comes first of
/// all (it may be slow); ties keep list order. Always a permutation of `0..names.len()`, whatever
/// `stored` holds: unreadable text is no record at all.
fn slowest_first(names: &[&str], stored: Option<&str>) -> Vec<usize> {
    let times = stored.map(parse_pass_ms).unwrap_or_default();
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(times.get(names[i]).copied().unwrap_or(u64::MAX)));
    order
}

fn parse_pass_ms(stored: &str) -> HashMap<String, u64> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(stored) else { return HashMap::new() };
    map.into_iter().filter_map(|(name, ms)| Some((name, ms.as_u64()?))).collect()
}

/// The stored pass times with this run's laid over them, as the JSON to store.
fn pass_ms_json(store: &Store, passes: &[SynthPass], results: &[(Vec<Edge>, std::time::Duration)]) -> String {
    let mut times: std::collections::BTreeMap<String, u64> =
        store.get_metadata(PASS_MS_KEY).ok().flatten().as_deref().map(parse_pass_ms).unwrap_or_default().into_iter().collect();
    for (pass, (_, took)) in passes.iter().zip(results) {
        times.insert(pass.name.to_string(), u64::try_from(took.as_millis()).unwrap_or(u64::MAX));
    }
    serde_json::to_string(&times).unwrap_or_default()
}

/// The path the last refresh on this thread took; reading it clears it.
pub fn take_last_refresh() -> Option<Refresh> {
    LAST_REFRESH.with(Cell::take)
}

/// The largest cache entry limit a pass thread of the last parallel run started on this thread
/// built its context with; reading it clears it (tests).
#[doc(hidden)]
pub fn take_last_pass_cache_limit() -> Option<usize> {
    LAST_PASS_CACHE_LIMIT.with(Cell::take)
}

pub(crate) fn note_refresh(refresh: Refresh) {
    LAST_REFRESH.with(|c| c.set(Some(refresh)));
}

/// Make the pass threads of a staged refresh started on this thread refuse their stage, so the
/// refresh abandons it after the Go stage and the threads ran and takes the in-transaction path
/// (tests).
#[doc(hidden)]
pub fn fail_staging_on_this_thread(fail: bool) {
    FAIL_STAGING.with(|c| c.set(fail));
}

/// Turn a read-only connection into a stage: `edges` becomes the base graph without any
/// synthesized row, plus whatever is inserted through it, which lands in a private TEMP table
/// (ids above the database's own, so they never collide in the view). An insert of an edge the
/// base graph already holds is dropped, as `INSERT OR IGNORE` drops it in the real table. Every
/// query names `edges` unqualified, so the passes read the stage without knowing it.
fn prepare_stage(store: &Store) -> bool {
    let synthesized = codegraph_db::sync_queries::SYNTHESIZED_EDGE;
    let columns = "id, source, target, kind, metadata, line, col, provenance";
    let identity = "source = NEW.source AND target = NEW.target AND kind = NEW.kind \
        AND IFNULL(line, -1) = IFNULL(NEW.line, -1) AND IFNULL(col, -1) = IFNULL(NEW.col, -1)";
    let sql = format!(
        "CREATE TEMP TABLE synthesis_edges (
           id INTEGER PRIMARY KEY, source TEXT NOT NULL, target TEXT NOT NULL, kind TEXT NOT NULL,
           metadata TEXT, line INTEGER, col INTEGER, provenance TEXT);
         CREATE UNIQUE INDEX temp.synthesis_identity ON synthesis_edges (source, target, kind, IFNULL(line, -1), IFNULL(col, -1));
         CREATE INDEX temp.synthesis_source ON synthesis_edges (source, kind);
         CREATE INDEX temp.synthesis_target ON synthesis_edges (target, kind);
         CREATE TEMP VIEW edges AS
           SELECT {columns} FROM main.edges WHERE NOT COALESCE(({synthesized}), 0)
           UNION ALL SELECT {columns} FROM synthesis_edges;
         CREATE TEMP TRIGGER synthesis_insert INSTEAD OF INSERT ON edges BEGIN
           INSERT OR IGNORE INTO synthesis_edges (id, source, target, kind, metadata, line, col, provenance)
           SELECT (SELECT IFNULL(MAX(id), 0) FROM main.edges) + (SELECT COUNT(*) FROM synthesis_edges) + 1,
                  NEW.source, NEW.target, NEW.kind, NEW.metadata, NEW.line, NEW.col, NEW.provenance
           WHERE NOT EXISTS (SELECT 1 FROM main.edges WHERE {identity} AND NOT COALESCE(({synthesized}), 0));
         END;"
    );
    store.conn().execute_batch(&sql).is_ok()
}

fn open_stage(db_path: &std::path::Path) -> Option<Store> {
    let store = Store::open(db_path, codegraph_db::OpenOptions { read_only: true }).ok()?;
    prepare_stage(&store).then_some(store)
}

/// Rebuild the synthesized edges with the passes off the write transaction (the sync path).
///
/// The passes read the committed graph through staged read-only connections that hide the old
/// synthesized edges and hold the fresh Go `contains` / `implements` edges, so they see exactly
/// what they see inside the in-transaction path, on as many threads as `synth_threads` allows
/// for the graph's size. Then one short
/// transaction deletes the old set and inserts the new one: another connection never sees the
/// graph without its synthesized edges. `None` when the stage cannot run (no database file, a
/// transaction open on the store, a stage connection or a pass thread that failed): nothing was
/// written, and the caller runs the in-transaction path.
pub fn refresh_staged(store: &Rc<Store>, ctx: &Rc<Ctx>) -> Option<codegraph_db::Result<usize>> {
    if !store.conn().is_autocommit() || !store.path().is_file() {
        return None;
    }
    let langs = store.get_distinct_file_languages().ok()?;
    let has = |ls: &[&str]| ls.iter().any(|l| langs.contains(*l));
    let db_path = store.path().to_path_buf();
    let root = ctx.project_root().to_string();
    let started = std::time::Instant::now();

    // The Go pre-passes, in order, on one stage: the implements pass reads the containment the
    // first one adds.
    let (go_method_contains, go_impl) = if has(&["go"]) {
        let stage = Ctx::new(root.clone(), Rc::new(open_stage(&db_path)?));
        let contains = go::go_cross_file_method_contains_edges(&stage);
        stage_chunked(stage.store(), &contains).ok()?;
        stage.clear_caches();
        let implements = go::go_implements_edges(&stage);
        (contains, implements)
    } else {
        (Vec::new(), Vec::new())
    };
    let staged: Vec<Edge> = go_method_contains.iter().chain(&go_impl).cloned().collect();
    let go_done = std::time::Instant::now();

    let ctx: &Ctx = ctx;
    let passes: Vec<SynthPass> = synth_passes().into_iter().filter(|pass| (pass.gate)(&has)).collect();
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let nodes = store.get_node_and_edge_count().map_or(0, |(n, _)| n.max(0) as u64);
    let threads = synth_threads(cpus, passes.len(), nodes).max(1);
    let refuse = FAIL_STAGING.with(Cell::get);
    let prepare = |thread_store: &Store| !refuse && prepare_stage(thread_store) && stage_chunked(thread_store, &staged).is_ok();
    // The input scan after the swap reads every file through this context: read them now, while
    // the passes run elsewhere, as the in-transaction passes read them on the way.
    let prefetch = || {
        for file in ctx.get_all_files() {
            let _ = ctx.read_file(&file);
        }
    };
    let timed = std::env::var("CODEGRAPHV_SYNTH_TIMINGS").is_ok_and(|v| !v.is_empty());
    let anon = || if timed { rss_anon_mb() } else { None };
    let anon_before = anon();
    let order = start_order(store, &passes);
    let slots = on_threads(&db_path, &root, threads, &passes, &order, &prepare, prefetch);
    let passes_done = std::time::Instant::now();
    let anon_after = anon();
    // The pass threads have ended: memory they freed may still sit in their allocator's heaps.
    let released = release_memory();
    let anon_released = anon();
    let mut results = Vec::with_capacity(passes.len());
    for slot in slots {
        results.push(slot?);
    }
    report_timings(threads, &passes, &order, &results);
    let pass_ms = pass_ms_json(store, &passes, &results);
    let merged = merge(ctx, results.into_iter().map(|(edges, _)| edges).collect());
    let merge_done = std::time::Instant::now();

    let input_scan = Cell::new(std::time::Duration::ZERO);
    let result = store.transaction(|| {
        store.delete_synthesized_edges()?;
        insert_chunked(store, &go_method_contains)?;
        insert_chunked(store, &go_impl)?;
        insert_chunked(store, &merged)?;
        let scan = std::time::Instant::now();
        let inputs = collect_inputs(ctx);
        input_scan.set(scan.elapsed());
        store.replace_synthesis_inputs(&inputs)?;
        // Best effort: a timing record never fails the refresh.
        let _ = store.set_metadata(PASS_MS_KEY, &pass_ms);
        Ok(merged.len() + go_impl.len() + go_method_contains.len())
    });
    if timed {
        let mb = |mb: Option<u64>| mb.map_or("n/a".to_string(), |mb| format!("{mb} MB"));
        eprintln!(
            "[phase-timing]   staged synthesis: go {}ms, passes {}ms, merge {}ms, publish {}ms (input scan {}ms); \
             RssAnon {} before the passes, {} after, {}",
            (go_done - started).as_millis(),
            (passes_done - go_done).as_millis(),
            (merge_done - passes_done).as_millis(),
            merge_done.elapsed().as_millis(),
            input_scan.get().as_millis(),
            mb(anon_before),
            mb(anon_after),
            if released { format!("{} after the release", mb(anon_released)) } else { "no release hook".to_string() },
        );
    }
    Some(result)
}

/// Insert edges through a stage's `edges` view, in the chunks `insert_chunked` uses.
fn stage_chunked(store: &Store, edges: &[Edge]) -> codegraph_db::Result<()> {
    for chunk in edges.chunks(2000) {
        store.insert_edges(chunk)?;
    }
    Ok(())
}

/// Address space for a pass thread's stack: the passes walk nested code recursively.
const PASS_STACK_BYTES: usize = 256 * 1024 * 1024;

/// Node-thread products a synthesis run may hold: every pass thread warms its own copy of the
/// graph's name index, so memory grows with threads x nodes. Up to this many nodes' worth every
/// core runs; a bigger graph gets fewer threads (never fewer than two) and the same edges.
const SYNTH_NODE_THREAD_BUDGET: u64 = 4_000_000;

fn synth_threads(cpus: usize, passes: usize, nodes: u64) -> usize {
    let by_memory = usize::try_from(SYNTH_NODE_THREAD_BUDGET / nodes.max(1)).unwrap_or(usize::MAX).max(2);
    cpus.min(passes).min(by_memory).max(1)
}

/// Every pass's edges, in `passes` order. The passes read only the committed database, so they
/// run on every core at once, each thread with its own read-only connection and context; a pass
/// whose thread fails runs here on `ctx`. Inside a transaction (a sync's refresh) other
/// connections cannot see its writes, so every pass runs here.
fn run_passes(store: &Store, ctx: &Ctx, passes: &[SynthPass]) -> Vec<Vec<Edge>> {
    let cpus = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let nodes = store.get_node_and_edge_count().map_or(0, |(n, _)| n.max(0) as u64);
    let threads = if store.in_transaction() { 1 } else { synth_threads(cpus, passes.len(), nodes) };
    let db_path = store.path().to_path_buf();
    let threaded = threads > 1 && db_path.is_file();
    let order = if threaded { start_order(store, passes) } else { (0..passes.len()).collect() };
    let slots = if threaded {
        let slots = on_threads(&db_path, ctx.project_root(), threads, passes, &order, &|_: &Store| true, || {});
        release_memory();
        slots
    } else {
        passes.iter().map(|_| None).collect()
    };
    let results: Vec<(Vec<Edge>, std::time::Duration)> = slots
        .into_iter()
        .zip(passes)
        .map(|(slot, pass)| {
            slot.unwrap_or_else(|| {
                let start = std::time::Instant::now();
                ((pass.run)(ctx), start.elapsed())
            })
        })
        .collect();
    report_timings(threads, passes, &order, &results);
    // Best effort: a store that cannot take the write still has its edges.
    let _ = store.set_metadata(PASS_MS_KEY, &pass_ms_json(store, passes, &results));
    results.into_iter().map(|(edges, _)| edges).collect()
}

/// The edges a pass made and how long it took.
type TimedEdges = (Vec<Edge>, std::time::Duration);

/// Run `passes` on `threads` threads, each with its own read-only connection to `db_path` that `prepare` readies first (a thread whose connection does not open or prepare runs nothing), while the calling thread runs `while_waiting`. The threads take the passes in `order` (indices into `passes`). Each pass's edges and time, in `passes` order; `None` for a pass no thread finished.
/// @param db_path: the index; @param root: the project's folder; @param threads: how many threads; @param passes: the passes; @param order: the order to start them in; @param prepare: readies a connection; false when it cannot be used; @param while_waiting: runs on this thread meanwhile.
fn on_threads(
    db_path: &std::path::Path,
    root: &str,
    threads: usize,
    passes: &[SynthPass],
    order: &[usize],
    prepare: &(dyn Fn(&Store) -> bool + Sync),
    while_waiting: impl FnOnce(),
) -> Vec<Option<TimedEdges>> {
    use std::sync::{atomic::{AtomicUsize, Ordering}, Mutex};
    let slots: Vec<Mutex<Option<TimedEdges>>> = passes.iter().map(|_| Mutex::new(None)).collect();
    // Read once, before any thread starts: every pass thread of a run uses the same limit.
    let cache_limit = crate::ctx::synthesis_cache_limit();
    // What the threads' contexts were built with, as they report it.
    let built_limit = AtomicUsize::new(0);
    {
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for n in 0..threads {
                let (next, slots, built_limit) = (&next, &slots, &built_limit);
                let body = move || {
                    let Ok(store) = Store::open(db_path, codegraph_db::OpenOptions { read_only: true }) else { return };
                    if !prepare(&store) {
                        return;
                    }
                    let store = Rc::new(store);
                    let ctx = Ctx::for_pass_thread(root.to_string(), store.clone(), cache_limit);
                    built_limit.fetch_max(ctx.cache_entry_limit(), Ordering::Relaxed);
                    // One read transaction for all of this thread's passes (nothing writes while
                    // they run): outside one, every statement takes SQLite's WAL read lock anew.
                    let _ = store.begin_batch();
                    ctx.warm_caches();
                    while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let Some(pass) = passes.get(i) else { break };
                        let start = std::time::Instant::now();
                        if let Ok(edges) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (pass.run)(&ctx))) {
                            *slots[i].lock().unwrap_or_else(|e| e.into_inner()) = Some((edges, start.elapsed()));
                        }
                        // Hand back what the pass freed before the next one grows: otherwise this
                        // thread's heap keeps every earlier pass's garbage until the thread ends.
                        release_memory();
                    }
                    store.rollback_batch(); // read-only: ends the transaction, nothing to undo
                };
                let _ = std::thread::Builder::new()
                    .name(format!("codegraph-synth-{n}"))
                    .stack_size(PASS_STACK_BYTES)
                    .spawn_scoped(scope, body);
            }
            while_waiting();
        });
    }
    let built_limit = built_limit.into_inner();
    LAST_PASS_CACHE_LIMIT.with(|c| c.set((built_limit > 0).then_some(built_limit)));
    slots.into_iter().map(|slot| slot.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
}

fn report_timings(threads: usize, passes: &[SynthPass], order: &[usize], results: &[(Vec<Edge>, std::time::Duration)]) {
    if !std::env::var("CODEGRAPHV_SYNTH_TIMINGS").is_ok_and(|v| !v.is_empty()) {
        return;
    }
    let mut timings: Vec<(std::time::Duration, &str)> = results.iter().zip(passes).map(|((_, took), pass)| (*took, pass.name)).collect();
    timings.sort_by(|a, b| b.cmp(a));
    let top: Vec<String> = timings.iter().take(8).map(|(d, name)| format!("{name} {}ms", d.as_millis())).collect();
    let first: Vec<&str> = order.iter().take(3).map(|&i| passes[i].name).collect();
    eprintln!("[phase-timing]     synthesis passes on {threads} threads, slowest: {}; started first: {}", top.join(", "), first.join(", "));
}

/// Files whose text could feed a pass (inputs that produce NO edges included, e.g. an over-cap
/// channel: deleting one may make the full pass viable). A module a file's own lazy value loads
/// feeds the JSX that names the value, even with no markup of its own: a page given its default
/// export, or a barrel rewired, redraws it. So does every file a tag imported from the project is
/// read through, and every module an EventEmitter site's file imports a handler, class or emitter from.
fn collect_inputs(ctx: &Ctx) -> Vec<String> {
    let mut found: IndexSet<String> = IndexSet::new();
    let mut tag_modules: HashMap<String, IndexSet<String>> = HashMap::new();
    for file in ctx.get_all_files() {
        let Some(content) = ctx.read_file(&file) else { continue };
        if !has_synthesis_pattern(&file, &content) {
            continue;
        }
        found.insert(file.clone());
        if re!(r"\bimport\s*\(").is_match(&content) {
            for read in lazy_value_modules(&file, ctx) {
                found.insert(read);
            }
        }
        for read in event_emitter::input_modules(ctx, &file, &content) {
            found.insert(read);
        }
        if re!(r"\.(?:[cm]?[jt]sx?|vue|svelte|astro)$").is_match(&file) && (content.contains("</") || content.contains("/>")) {
            for read in jsx::imported_tag_modules(ctx, &file, &content, &mut tag_modules) {
                found.insert(read);
            }
        }
    }
    found.into_iter().collect()
}

/// Conservative input gates for the passes; keep these in sync when adding a pass.
pub fn has_synthesis_pattern(file_path: &str, content: &str) -> bool {
    // These passes consume declarations/layouts as well as dispatch sites. A header or markup
    // edit can change a channel whose endpoints live elsewhere.
    if re!(r"\.(?:vue|svelte|dfm|fmx|nix|xml)$").is_match(file_path) {
        return true;
    }
    // A Next proxy and the routes its matcher covers are joined by path and config, not by any line
    // of code.
    if crate::frameworks::next_proxy::is_next_proxy_file(file_path) || crate::frameworks::nextjs::next_route_for_file(file_path).is_some() {
        return true;
    }
    if re!(r"\.(?:c|h|cc|cpp|cxx|hpp|hh|hxx|cppm|ipp|inl|tcc|def|inc|tbl)$", "i").is_match(file_path)
        && re!(r"\b(?:struct|union|typedef|virtual|override)\b|#\s*(?:include|define|if)|=|->|\[|<").is_match(content)
    {
        return true;
    }
    if re!(r"\b(?:class|interface|protocol|trait|impl|extends|implements|expect|actual)\b").is_match(content) {
        return true;
    }
    // Every Go file: besides the declarations the interface passes read, a call through a func
    // field, or a function put in one, can sit in any of them.
    if file_path.ends_with(".go") {
        return true;
    }
    if tier::has_cross_tier_pattern(content)
        || tier::has_test_request_pattern(file_path, content)
        || tauri::has_tauri_pattern(file_path, content)
    {
        return true;
    }
    if re!(r"\b(?:render|build|setState|defineStore|createStore|createApi|Store|href|sendEvent|sendEventWithName)\b|</|/>")
        .is_match(content)
    {
        return true;
    }
    // A wrapper renders the component it wraps, in a file with no markup of its own too.
    if re!(r"\b(?:styled|memo|forwardRef)\s*\(\s*[A-Z]").is_match(content) {
        return true;
    }
    if const_alias::has_const_alias_shape(file_path, content) {
        return true;
    }
    if re!(r"\.(?:forEach|append|add|push|insert|fire|dispatchEvent|addListener|Use|GET|POST|PUT|PATCH|DELETE|OPTIONS|HEAD|Any|Handle)\s*\(")
        .is_match(content)
    {
        return true;
    }
    if re!(r"[\w$]\s*\[\s*[A-Za-z_$]").is_match(content) || re!(r"\b(?:dispatch|commit)\s*\(").is_match(content) {
        return true;
    }
    let patterns = [
        re!(r"create(?:Async)?Thunk"),
        re!(r"@\s*(?:[A-Za-z_][\w.]*\.)?(?:shared_task|task)\b"),
        re!(r"\b([A-Za-z_]\w*)\s*\.\s*(?:delay|apply_async)\s*\("),
        re!(r"@(?:EventListener|TransactionalEventListener)\b"),
        re!(r"\bApplicationListener\s*<"),
        re!(r"\.publishEvent\s*\(\s*new\s+([A-Z][A-Za-z0-9_]*)"),
        re!(r"(?:IRequestHandler|INotificationHandler)\s*<\s*([A-Za-z_]\w*)"),
        re!(r"([A-Za-z_][\w.]*)\s*\.\s*(?:Send|Publish)\s*\(\s*(new\s+[A-Z]\w*|[A-Za-z_]\w*)"),
        re!(r"\binclude\s+Sidekiq::(?:Job|Worker)\b"),
        re!(r"([A-Z][A-Za-z0-9_]*(?:::[A-Z][A-Za-z0-9_]*)*)\s*\.\s*perform_(?:async|in|at)\b"),
        re!(r"(^|\n)\s*-callback\s+('[^'\n]+'|[a-z][A-Za-z0-9_@]*)\s*\("),
        re!(r"(^|[^?\w@'])([A-Z][A-Za-z0-9_@]*):([a-z][A-Za-z0-9_@]*)\("),
        re!(r"\bevent\s*\(\s*new\s+\\?([A-Za-z_][\w\\]*)"),
        re!(r"\bemitter\s*\.\s*(emit|on|once)\s*\(\s*([A-Za-z_$][\w$.]*|\{[^)]{0,120}?\beventId\s*:\s*[^,}]+[^)]*?\})"),
        re!(r##"\brouter\s*\.\s*(?:pushUrl|replaceUrl)\s*\(\s*\{[^)]{0,200}?\burl\s*:\s*['"]([\w\-./]+)['"]"##),
    ];
    if patterns.iter().any(|p| p.is_match(content)) {
        return true;
    }
    // Field-backed observers use method-name gates rather than fixed call names.
    let registrar = re!(r"^(on[A-Z]\w*|subscribe|addListener|addEventListener|register|watch|listen|addCallback)$");
    let dispatcher = re!(r"(emit|trigger|notify|dispatch|fire|publish|flush)", "i");
    let bytes = content.as_bytes();
    let is_start = |b: u8| b.is_ascii_alphabetic() || b == b'_' || b == b'$';
    let is_part = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut i = 0;
    while i < bytes.len() {
        if !is_start(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && is_part(bytes[i]) {
            i += 1;
        }
        let name = &content[start..i];
        if registrar.is_match(name) || dispatcher.is_match(name) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod pass_order_tests {
    use super::slowest_first;

    const NAMES: [&str; 4] = ["a", "b", "c", "d"];

    #[test]
    fn the_slowest_on_record_starts_first_and_ties_keep_list_order() {
        assert_eq!(slowest_first(&NAMES, Some(r#"{"a":5,"b":900,"c":5,"d":40}"#)), [1, 3, 0, 2]);
    }

    #[test]
    fn a_pass_with_no_record_starts_before_every_recorded_one() {
        assert_eq!(slowest_first(&NAMES, Some(r#"{"a":5,"c":900,"gone":7000}"#)), [1, 3, 2, 0]);
    }

    #[test]
    fn no_record_or_an_unreadable_one_keeps_list_order() {
        for stored in [None, Some(""), Some("not json"), Some("[1,2]"), Some(r#"{"a":"slow","b":-3,"c":1.5}"#)] {
            assert_eq!(slowest_first(&NAMES, stored), [0, 1, 2, 3], "{stored:?}");
        }
    }
}

#[cfg(test)]
mod synth_thread_tests {
    use super::synth_threads;

    #[test]
    fn a_normal_graph_uses_every_core_up_to_the_pass_count() {
        assert_eq!(synth_threads(12, 20, 50_000), 12);
        assert_eq!(synth_threads(32, 20, 50_000), 20);
        assert_eq!(synth_threads(12, 20, 0), 12);
    }

    #[test]
    fn a_huge_graph_gets_fewer_threads_but_at_least_two() {
        assert_eq!(synth_threads(12, 20, 1_000_000), 4);
        assert_eq!(synth_threads(12, 20, 1_900_000), 2);
        assert_eq!(synth_threads(12, 20, 50_000_000), 2);
        assert_eq!(synth_threads(1, 20, 50_000_000), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_types::EdgeKind;

    /// @param identity: identity marker; @param via: registrar label; @param line: dispatch line.
    fn edge(identity: &str, via: &str, line: u32) -> Edge {
        Edge {
            source: "dispatcher".to_string(),
            target: "handler".to_string(),
            kind: EdgeKind::Calls,
            metadata: Some(serde_json::json!({"synthesizedBy": "callback", "fnRef": true, "fnRefIdentity": identity, "via": via, "registeredAt": format!("main.ts:{line}")}).as_object().unwrap().clone()),
            line: Some(line),
            column: None,
            provenance: None,
        }
    }

    #[test]
    fn cross_pass_proven_edge_replaces_unproven_metadata() {
        let merged = merge_edges(vec![vec![edge("unproven", "onA", 3)], vec![edge("proven", "onB", 7)]]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].line, Some(7));
        assert_eq!(merged[0].metadata.as_ref().unwrap().get("via").and_then(|v| v.as_str()), Some("onB"));
        assert!(proven_identity(&merged[0]));
    }
}
