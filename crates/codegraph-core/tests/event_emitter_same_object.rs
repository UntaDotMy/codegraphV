//! Upstream ddac1222 (their #3362, issue #2973): the EventEmitter pass (`x.on('e', handler)` ↔
//! `y.emit('e')`) pairs an emit with the handlers registered on the same object, not with every
//! handler of that event name:
//!  - the handler is the function the registration names in its own scope, never a namesake in
//!    another file;
//!  - two module-level emitters are two channels; an emitter a module exports is one channel with
//!    everything that imports it;
//!  - `this` in a class method, a `new C()` binding and a typed parameter are instances of C, and a
//!    method of a base class emits on its subclasses' too;
//!  - a receiver the code ties to nothing pairs only within its own file;
//!  - every edge carries the line of its `emit` and its own registration site.
//!
//! Ported from upstream's `__tests__/event-emitter-synthesizer.test.ts`, plus the event-bus part of
//! `__tests__/jest-manual-mocks.test.ts` as that commit rewrote it, plus sync cases: a sync must
//! give the emitter edges a fresh index of the same tree gives.
use codegraph_core::{CodeGraph, IndexOptions};
use std::fs;
use std::path::Path;

fn write(root: &Path, rel: &str, content: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        write(dir.path(), rel, content);
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// One synthesized emitter edge: `from@file -> to@file`, the edge's line, its event and where the
/// handler was registered.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Row {
    from_file: String,
    from: String,
    to_file: String,
    to: String,
    line: Option<u32>,
    event: String,
    registered_at: String,
}

impl Row {
    fn hop(&self) -> String {
        format!("{}@{} -> {}@{}", self.from, self.from_file, self.to, self.to_file)
    }
}

/// Every `event-emitter` edge, ordered by source file, source name, target file, target name.
fn emitter_edges(cg: &CodeGraph) -> Vec<Row> {
    let nodes = cg.store().get_all_nodes().unwrap();
    let by_id: std::collections::HashMap<&str, &codegraph_types::Node> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut out = Vec::new();
    for n in &nodes {
        for e in cg.store().get_outgoing_edges(&n.id, &[], None).unwrap() {
            let Some(m) = e.metadata.as_ref() else { continue };
            if m.get("synthesizedBy").and_then(|v| v.as_str()) != Some("event-emitter") {
                continue;
            }
            let Some(t) = by_id.get(e.target.as_str()) else { continue };
            out.push(Row {
                from_file: n.file_path.clone(),
                from: n.name.clone(),
                to_file: t.file_path.clone(),
                to: t.name.clone(),
                line: e.line,
                event: m.get("event").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                registered_at: m.get("registeredAt").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            });
        }
    }
    out.sort();
    out
}

fn hops(rows: &[Row]) -> Vec<String> {
    rows.iter().map(Row::hop).collect()
}

fn edges_of(files: &[(&str, &str)]) -> Vec<Row> {
    let (_dir, cg) = index(files);
    emitter_edges(&cg)
}

#[test]
fn links_each_module_emitter_to_its_own_same_named_handler_at_the_emit_line_and_its_own_registration() {
    let edges = edges_of(&[
        (
            "src/a_cart.js",
            "const EventEmitter = require('events')\nconst cart = new EventEmitter()\nfunction handleSave () { return 'cart' }\ncart.on('save', handleSave)\nfunction saveCart () { cart.emit('save') }",
        ),
        (
            "src/b_profile.js",
            "const EventEmitter = require('events')\nconst profile = new EventEmitter()\nfunction handleSave () { return 'profile' }\nprofile.on('save', handleSave)\nfunction saveProfile () { profile.emit('save') }",
        ),
    ]);
    assert_eq!(
        hops(&edges),
        ["saveCart@src/a_cart.js -> handleSave@src/a_cart.js", "saveProfile@src/b_profile.js -> handleSave@src/b_profile.js"]
    );
    let sites: Vec<(Option<u32>, &str, &str)> = edges.iter().map(|e| (e.line, e.event.as_str(), e.registered_at.as_str())).collect();
    assert_eq!(sites, [(Some(5), "save", "src/a_cart.js:4"), (Some(5), "save", "src/b_profile.js:4")]);
}

#[test]
fn keeps_two_emitters_that_share_an_event_name_apart_when_their_handlers_differ() {
    let edges = edges_of(&[
        (
            "src/a_cart.js",
            "const EventEmitter = require('events')\nconst cart = new EventEmitter()\nfunction onCartSaved () { return 'cart' }\ncart.on('save', onCartSaved)\nfunction saveCart () { cart.emit('save') }",
        ),
        (
            "src/b_profile.js",
            "const EventEmitter = require('events')\nconst profile = new EventEmitter()\nfunction onProfileSaved () { return 'profile' }\nprofile.on('save', onProfileSaved)\nfunction saveProfile () { profile.emit('save') }",
        ),
    ]);
    assert_eq!(
        hops(&edges),
        ["saveCart@src/a_cart.js -> onCartSaved@src/a_cart.js", "saveProfile@src/b_profile.js -> onProfileSaved@src/b_profile.js"]
    );
}

const SHARED_BUS: &[(&str, &str)] = &[
    ("src/bus.js", "const { EventEmitter } = require('events');\nconst bus = new EventEmitter();\nmodule.exports = { bus };\n"),
    ("src/handlers.js", "const { bus } = require('./bus');\nfunction onSaved(doc) { return doc; }\nbus.on('saved', onSaved);\n"),
    ("src/service.js", "const { bus } = require('./bus');\nfunction save(doc) { bus.emit('saved', doc); return doc; }\n"),
    ("src/events.ts", "import { EventEmitter } from 'events';\nconst events = new EventEmitter();\nexport default events;\n"),
    ("src/audit.ts", "import events from './events';\nexport function record(x: unknown) { return x; }\nevents.on('changed', record);\n"),
    ("src/store.ts", "import events from './events';\nexport function update(x: unknown) { events.emit('changed', x); }\n"),
    // Its own emitter, same event names: no edge into or out of it.
    ("src/local.js", "const { EventEmitter } = require('events');\nconst own = new EventEmitter();\nfunction onLocal() {}\nown.on('saved', onLocal);\nown.on('changed', onLocal);\n"),
];

#[test]
fn pairs_across_files_through_an_emitter_a_module_exports_and_others_import() {
    let edges = edges_of(SHARED_BUS);
    assert_eq!(hops(&edges), ["save@src/service.js -> onSaved@src/handlers.js", "update@src/store.ts -> record@src/audit.ts"]);
    let sites: Vec<&str> = edges.iter().map(|e| e.registered_at.as_str()).collect();
    assert_eq!(sites, ["src/handlers.js:3", "src/audit.ts:3"]);
}

#[test]
fn links_a_class_s_emit_to_listeners_on_its_instances_and_its_subclasses_not_to_another_class_s() {
    let edges = edges_of(&[
        (
            "lib/receiver.js",
            "const EventEmitter = require('events');\nclass Receiver extends EventEmitter {\n  dataMessage(data) { this.emit('message', data); }\n}\nmodule.exports = Receiver;",
        ),
        (
            "lib/sender.js",
            "const EventEmitter = require('events');\nclass Sender extends EventEmitter {\n  flush() { this.emit('message', 'sent'); }\n}\nmodule.exports = Sender;",
        ),
        (
            "lib/socket.js",
            "const Receiver = require('./receiver');\nfunction onMessage(data) { return data; }\nfunction setSocket() {\n  const receiver = new Receiver();\n  receiver.on('message', onMessage);\n}\nmodule.exports = { setSocket };",
        ),
        (
            "lib/ticker.ts",
            "import { EventEmitter } from 'events';\nexport class Ticker extends EventEmitter {\n  fire() { this.emit('tick'); }\n}\nexport class Clock extends Ticker {\n  constructor() { super(); this.on('tick', this.onTick); }\n  onTick() { return 1; }\n}",
        ),
        (
            "lib/watch.ts",
            "import { Ticker } from './ticker';\nexport function onTock() { return 2; }\nexport function watch(ticker: Ticker) { ticker.on('tock', onTock); }\nexport class Pendulum extends Ticker { swing() { this.emit('tock'); } }",
        ),
    ]);
    assert_eq!(
        hops(&edges),
        [
            "dataMessage@lib/receiver.js -> onMessage@lib/socket.js",
            "fire@lib/ticker.ts -> onTick@lib/ticker.ts",
            "swing@lib/watch.ts -> onTock@lib/watch.ts",
        ]
    );
}

#[test]
fn reads_a_field_by_its_declared_type_a_parameter_by_its_jsdoc_and_a_class_through_the_index_that_hands_it_on() {
    let edges = edges_of(&[
        (
            "src/transport.ts",
            "import { EventEmitter } from 'events';\nexport class Transport extends EventEmitter {\n  onPacket(packet: unknown) { this.emit('packet', packet); }\n}\nexport class Polling extends Transport { write() { this.emit('drain'); } }",
        ),
        (
            "src/socket.ts",
            "import { Transport } from './transport';\nexport class Socket {\n  public transport: Transport;\n  constructor(transport: Transport) {\n    this.transport = transport;\n    this.transport.on('drain', this.onDrain);\n    const onPacket = this.onPacket.bind(this);\n    this.transport.on('packet', onPacket);\n  }\n  onDrain() { return 1; }\n  onPacket(packet: unknown) { return packet; }\n}",
        ),
        // Another class that emits the same events on itself: never the transport.
        (
            "src/stream.js",
            "const EventEmitter = require('events');\nclass Stream extends EventEmitter { flush() { this.emit('drain'); } }\n/**\n * @param {Stream} stream The stream.\n */\nfunction pipe(stream) {\n  stream.on('packet', onStreamPacket);\n}\nfunction onStreamPacket() {}\nmodule.exports = { Stream, pipe };",
        ),
        ("index.js", "module.exports = { Stream: require('./src/stream').Stream };\n"),
        (
            "test/stream.test.js",
            "const { Stream } = require('..');\nfunction onTestDrain() {}\nfunction run() {\n  const stream = new Stream();\n  stream.on('drain', onTestDrain);\n}\nmodule.exports = { run };",
        ),
    ]);
    let mut got = hops(&edges);
    got.sort();
    assert_eq!(
        got,
        [
            "flush@src/stream.js -> onTestDrain@test/stream.test.js",
            "onPacket@src/transport.ts -> onPacket@src/socket.ts",
            "write@src/transport.ts -> onDrain@src/socket.ts",
        ]
    );
}

#[test]
fn keeps_receivers_the_code_ties_to_nothing_inside_their_own_file() {
    let edges = edges_of(&[
        // express's shape: the app passed in emits, `this` listens.
        (
            "lib/application.js",
            "var app = exports = module.exports = {};\napp.init = function init() {\n  this.on('mount', function onmount(parent) { return parent; });\n};\napp.use = function use(fn) {\n  fn.emit('mount', this);\n};",
        ),
        (
            "lib/other.js",
            "function onOtherMount(parent) { return parent; }\nfunction boot(x) { x.on('mount', onOtherMount); }\nmodule.exports = { boot };",
        ),
    ]);
    assert_eq!(hops(&edges), ["use@lib/application.js -> onmount@lib/application.js"]);
    assert_eq!(edges[0].line, Some(6));
}

#[test]
fn never_takes_a_handler_from_another_file_the_registering_file_does_not_import() {
    let edges = edges_of(&[
        ("lib/extension.js", "function push(list, item) { list.push(item); }\nmodule.exports = { push };\n"),
        (
            "lib/receiver.js",
            "const EventEmitter = require('events');\nclass Receiver extends EventEmitter {\n  dataMessage(data) { this.emit('message', data); }\n}\nmodule.exports = Receiver;",
        ),
        (
            "test/receiver.test.js",
            "const Receiver = require('../lib/receiver');\nfunction run(results) {\n  const receiver = new Receiver();\n  const push = results.push.bind(results);\n  receiver.on('message', push);\n}\nmodule.exports = { run };",
        ),
    ]);
    assert_eq!(edges, []);
}

/// Upstream's jest-manual-mocks event bus, as ddac1222 rewrote it: production code emits on a
/// shared bus; production code registers `handleReady`, which a manual mock declares too, and a test
/// registers the mock's `onSavedMock` (#2455).
#[test]
fn a_shared_bus_links_production_s_own_handler_never_a_manual_mock_s() {
    let edges = edges_of(&[
        ("packages/api/package.json", "{\"name\":\"api\"}\n"),
        ("packages/api/src/bus.ts", "import { EventEmitter } from 'events';\nexport const bus = new EventEmitter();\nexport function start() {\n  bus.emit('ready');\n  bus.emit('saved');\n}\n"),
        ("packages/api/src/wire.ts", "import { bus } from './bus';\nimport { handleReady } from './handlers';\nexport function wire() {\n  bus.on('ready', handleReady);\n}\n"),
        ("packages/api/src/handlers.ts", "export function handleReady(): void {}\n"),
        ("packages/api/__mocks__/handlers.ts", "export function handleReady(): void {}\nexport function onSavedMock(): void {}\n"),
        ("packages/api/src/bus.test.ts", "import { bus } from './bus';\nimport { onSavedMock } from '../__mocks__/handlers';\nexport function listen() {\n  bus.on('saved', onSavedMock);\n}\n"),
    ]);
    let from_bus: Vec<String> = edges.iter().filter(|e| e.from_file == "packages/api/src/bus.ts").map(|e| format!("{}@{}", e.to, e.to_file)).collect();
    assert!(from_bus.contains(&"handleReady@packages/api/src/handlers.ts".to_string()), "{from_bus:?}");
    assert!(!from_bus.contains(&"handleReady@packages/api/__mocks__/handlers.ts".to_string()), "{from_bus:?}");
    // Registered by a test: what the test hands the bus, never what production code calls.
    assert!(!from_bus.contains(&"onSavedMock@packages/api/__mocks__/handlers.ts".to_string()), "{from_bus:?}");
}

#[test]
fn a_sync_that_adds_the_handler_a_python_registration_imports_links_it() {
    // Outside JavaScript a receiver has no identity, so an emit and an `on` pair in one file; the
    // handler that file imports is still read from its own module.
    let before: &[(&str, &str)] = &[
        ("src/service.py", "from handlers import record\n\n\ndef save(doc):\n    bus.on('saved', record)\n    bus.emit('saved', doc)\n    return doc\n"),
        ("src/handlers.py", "def other(x):\n    return x\n"),
    ];
    let edits: &[(&str, &str)] = &[("src/handlers.py", "def other(x):\n    return x\n\n\ndef record(x):\n    return x\n")];
    assert_eq!(hops(&sync_matches_fresh_index(before, edits)), ["save@src/service.py -> record@src/handlers.py"]);
}

/// Index `before`, apply `edits`, sync, and compare the emitter edges with a fresh index of the
/// tree as it now is.
fn sync_matches_fresh_index(before: &[(&str, &str)], edits: &[(&str, &str)]) -> Vec<Row> {
    let (dir, mut cg) = index(before);
    for (rel, content) in edits {
        write(dir.path(), rel, content);
    }
    cg.sync(&IndexOptions::default(), None).unwrap();
    let synced = emitter_edges(&cg);
    let mut after: Vec<(&str, &str)> = before.iter().filter(|(rel, _)| !edits.iter().any(|(e, _)| e == rel)).copied().collect();
    after.extend_from_slice(edits);
    let fresh = edges_of(&after);
    assert_eq!(synced, fresh, "sync differs from a fresh index");
    fresh
}

#[test]
fn a_sync_that_adds_a_registration_in_a_file_with_no_other_signal_links_it() {
    // `bus.on('saved', record)` is the file's only sign of an event channel.
    let before: &[(&str, &str)] = &[
        ("src/bus.js", "const { EventEmitter } = require('events');\nconst bus = new EventEmitter();\nmodule.exports = { bus };\n"),
        ("src/service.js", "const { bus } = require('./bus');\nfunction save(doc) { bus.emit('saved', doc); return doc; }\nmodule.exports = { save };\n"),
        ("src/audit.js", "const { bus } = require('./bus');\nfunction record(x) { return x; }\nmodule.exports = { record };\n"),
    ];
    let edits: &[(&str, &str)] = &[("src/audit.js", "const { bus } = require('./bus');\nfunction record(x) { return x; }\nbus.on('saved', record);\nmodule.exports = { record };\n")];
    assert_eq!(hops(&sync_matches_fresh_index(before, edits)), ["save@src/service.js -> record@src/audit.js"]);
}

#[test]
fn a_sync_that_adds_the_handler_a_registration_imports_links_it() {
    let before: &[(&str, &str)] = &[
        ("src/bus.js", "const { EventEmitter } = require('events');\nconst bus = new EventEmitter();\nmodule.exports = { bus };\n"),
        ("src/service.js", "const { bus } = require('./bus');\nfunction save(doc) { bus.emit('saved', doc); return doc; }\nmodule.exports = { save };\n"),
        ("src/wire.js", "const { bus } = require('./bus');\nconst { record } = require('./handlers');\nbus.on('saved', record);\n"),
        ("src/handlers.js", "function other(x) { return x; }\nmodule.exports = { other };\n"),
    ];
    let edits: &[(&str, &str)] = &[("src/handlers.js", "function other(x) { return x; }\nfunction record(x) { return x; }\nmodule.exports = { other, record };\n")];
    assert_eq!(hops(&sync_matches_fresh_index(before, edits)), ["save@src/service.js -> record@src/handlers.js"]);
}

#[test]
fn a_sync_that_makes_a_barrel_hand_on_the_class_a_parameter_names_links_it() {
    // Two classes named `Server`, so only the barrel says which one `s: Server` is.
    let before: &[(&str, &str)] = &[
        ("src/server.ts", "import { EventEmitter } from 'events';\nexport class Server extends EventEmitter {\n  start() { this.emit('up'); }\n}\n"),
        ("other/server.ts", "import { EventEmitter } from 'events';\nexport class Server extends EventEmitter {\n  boot() { this.emit('up'); }\n}\n"),
        ("src/index.ts", "export const version = 1;\n"),
        ("src/app.ts", "import { Server } from './index';\nexport function onUp() { return 1; }\nexport function watch(s: Server) { s.on('up', onUp); }\n"),
    ];
    let edits: &[(&str, &str)] = &[("src/index.ts", "export const version = 1;\nexport { Server } from './server';\n")];
    assert_eq!(hops(&sync_matches_fresh_index(before, edits)), ["start@src/server.ts -> onUp@src/app.ts"]);
}

#[test]
fn resolves_named_handlers_on_a_script_minified_to_one_line() {
    let mut filler = String::new();
    for i in 0..90 {
        filler.push_str(&format!("function pad{i}(t){{return t+{i}}}"));
    }
    let bundle = format!(
        "import{{onSaved,onGone}}from\"./handlers\";{filler}function onMoved(t){{return t}}function wire(bus){{bus.on(\"saved\",onSaved);bus.on(\"moved\",onMoved);bus.on(\"gone\",onGone);bus.on(\"saved\",onSaved)}}function fire(bus){{bus.emit(\"saved\",1);bus.emit(\"moved\",2);bus.emit(\"gone\",3)}}"
    );
    let edges = edges_of(&[
        ("src/handlers.js", "export function onSaved(doc) { return doc; }\nexport function onGone(doc) { return doc; }\n"),
        ("src/bundle.js", &bundle),
    ]);
    let mut targets: Vec<String> = Vec::new();
    for e in &edges {
        targets.push(format!("{}: {}@{}", e.event, e.to, e.to_file));
    }
    targets.sort();
    assert_eq!(targets, ["gone: onGone@src/handlers.js", "moved: onMoved@src/bundle.js", "saved: onSaved@src/handlers.js"]);
    for e in &edges {
        assert_eq!(e.line, Some(1));
        assert_eq!(e.registered_at, "src/bundle.js:1");
    }
}

#[test]
fn takes_no_handler_from_an_anonymous_inline_function_or_a_word_that_is_no_name() {
    let mut filler = String::new();
    for i in 0..90 {
        filler.push_str(&format!("function pad{i}(t){{return t+{i}}}"));
    }
    let bundle = format!(
        "{filler}function wire(bus){{bus.on(\"saved\",function(doc){{return doc}});bus.on(\"moved\",function (doc){{return doc}});bus.on(\"gone\",null);bus.on(\"lost\",new Listener())}}function fire(bus){{bus.emit(\"saved\",1);bus.emit(\"moved\",2);bus.emit(\"gone\",3);bus.emit(\"lost\",4)}}"
    );
    assert_eq!(edges_of(&[("src/bundle.js", &bundle)]), []);
}

#[test]
fn still_takes_a_this_method_named_like_a_keyword_and_a_named_inline_function() {
    let edges = edges_of(&[
        (
            "lib/ticker.ts",
            "import { EventEmitter } from 'events';\nexport class Ticker extends EventEmitter {\n  fire() { this.emit('tick'); }\n}\nexport class Clock extends Ticker {\n  constructor() { super(); this.on('tick', this.delete); }\n  delete() { return 1; }\n}",
        ),
        (
            "lib/application.js",
            "var app = exports = module.exports = {};\napp.init = function init() {\n  this.on('mount', function onmount(parent) { return parent; });\n};\napp.use = function use(fn) {\n  fn.emit('mount', this);\n};",
        ),
    ]);
    assert_eq!(hops(&edges), ["use@lib/application.js -> onmount@lib/application.js", "fire@lib/ticker.ts -> delete@lib/ticker.ts"]);
}

#[test]
fn indexes_a_minified_event_listener_bundle_without_the_quadratic_stall() {
    let count = 400;
    let mut bundle = String::new();
    for i in 0..count {
        bundle.push_str(&format!(
            "function f{i}(t,e){{var n=this;t.on(\"click\",function(t){{return e(t)}});t.on(\"move\",u);t.on(\"up\",this._end,this);t.on(\"log\",console.log);t.on(\"change\",u);n.emit(\"change\",e)}}"
        ));
    }
    bundle.push_str("function u(t){return t}\n");
    assert_eq!(bundle.matches('\n').count(), 1);
    let started = std::time::Instant::now();
    let (_dir, cg) = index(&[("package.json", "{\"name\":\"big\"}\n"), ("static/lib/bundle.min.js", &bundle)]);
    let elapsed = started.elapsed();
    assert!(elapsed < std::time::Duration::from_secs(20), "minified bundle index took {elapsed:?}");
    let edges = emitter_edges(&cg);
    assert_eq!(edges.len(), 1, "{edges:?}");
    assert_eq!(edges[0].to, "u");
    assert_eq!(edges[0].to_file, "static/lib/bundle.min.js");
    assert_eq!(edges[0].line, Some(1));
    assert_eq!(edges[0].registered_at, "static/lib/bundle.min.js:1");
    assert!(edges[0].from.starts_with('f'), "{edges:?}");
}
