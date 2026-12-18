//! Exact function-value contract: registration is context, not dispatch;
//! direct calls order first and registration never extends impact.
use codegraph_core::{CodeGraph, OpenOptions};
use codegraph_types::{Edge, EdgeKind};
use serde_json::json;
use std::path::Path;
use std::process::{Command, Output};

/// @param root: project root; @param home: isolated home directory.
fn binary(root: &Path, home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .current_dir(root)
        .env_remove("CODEGRAPHV_MCP_TOOLS")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .env("DO_NOT_TRACK", "1");
    for var in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME"] {
        command.env(var, home);
    }
    command
}
/// @param output: command output.
fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
/// @param output: command output.
fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
/// @param files: fixture files.
fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    for (name, body) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let init = binary(dir.path(), home.path()).args(["init", "--yes", "."]).output().unwrap();
    assert!(init.status.success(), "{} {}", out(&init), err(&init));
    (dir, home)
}
/// @param dir: project directory; @param home: isolated home directory; @param args: CLI arguments.
fn run(dir: &Path, home: &Path, args: &[&str]) -> String {
    let result = binary(dir, home).args(args).output().unwrap();
    assert!(result.status.success(), "{} {}", out(&result), err(&result));
    out(&result)
}

fn fixture() -> (tempfile::TempDir, tempfile::TempDir) {
    project(&[
        (
            "a.ts",
            "export function helper() { return 1; }\n\
             export function other() { return 2; }\n",
        ),
        ("b.ts", "export function helper() { return 9; }\n"),
        (
            "main.ts",
            "import { helper as util, other } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function run_it() { return apply_fn(util); }\n\
             export function pick() { return util; }\n\
             export function table() { const fns = [util, other]; return fns[0](); }\n\
             export function mention() { return util.name; }\n\
             export function compare() { return util === other; }\n\
             export function top() { return run_it(); }\n",
        ),
    ])
}

#[test]
fn callers_exact_follows_fnref() {
    let (dir, home) = fixture();
    let text = run(dir.path(), home.path(), &["callers", "helper", "--exact"]);
    assert!(text.contains("~context run_it function main.ts:3"), "{text}");
    assert!(text.contains("~other run_it -references-> helper"), "{text}");
    assert!(text.contains("~other table -references-> helper"), "{text}");
    assert!(!text.contains("E run_it -calls-> helper"), "{text}");
    assert!(!text.contains("E pick -calls-> helper"), "returned name invented: {text}");
    assert!(!text.contains("E mention -calls-> helper"), "{text}");
    assert!(!text.contains("E compare -calls-> helper"), "{text}");
    assert_eq!(
        text.lines().filter(|l| *l == "~other run_it -references-> helper").count(),
        1,
        "duplicate identity asserted twice: {text}"
    );
    assert!(
        !text.contains("~at main.ts:3") && !text.contains("~at main.ts:5"),
        "registration line asserted as a call site: {text}"
    );
}

#[test]
fn callees_exact_follows_fnref() {
    let (dir, home) = fixture();
    let text = run(dir.path(), home.path(), &["callees", "run_it", "--exact"]);
    assert!(text.contains("~other run_it -references-> helper"), "{text}");
    assert!(text.contains("E run_it -calls-> apply_fn"), "{text}");
}

#[test]
fn impact_exact_follows_fnref() {
    let (dir, home) = fixture();
    let text = run(dir.path(), home.path(), &["impact", "helper", "-d", "2", "--exact"]);
    assert!(!text.contains("E run_it -calls-> helper"), "{text}");
    assert!(!text.contains("E top -calls-> run_it"), "fnRef extended impact depth: {text}");
    assert!(!text.contains("E pick -calls-> helper"), "{text}");
}

#[test]
fn explore_exact_follows_fnref() {
    let (dir, home) = fixture();
    let text = run(
        dir.path(),
        home.path(),
        &["explore", "how does top reach helper", "--exact"],
    );
    assert!(text.contains("P[mixed] top -> run_it -> helper"), "{text}");
    assert!(text.contains("E run_it -references-> helper"), "{text}");
    assert!(!text.contains("E run_it -calls-> helper"), "{text}");
}

#[test]
fn exact_unproven_fnref_is_context_on_every_surface() {
    let (dir, home) = project(&[(
        "main.ts",
        "declare function dec(target: any): any;\n\
         export function apply_fn(cb: () => number) { return cb(); }\n\
         export class Service { @dec decorated() { return 1; } run_decorated() { return apply_fn(this.decorated); } }\n\
         export function top_decorated() { const service = new Service(); return service.run_decorated(); }\n",
    )]);
    let callers = run(dir.path(), home.path(), &["callers", "decorated", "--exact"]);
    assert!(!callers.contains("E run_decorated -calls-> decorated"), "{callers}");
    let callees = run(dir.path(), home.path(), &["callees", "run_decorated", "--exact"]);
    assert!(!callees.contains("E run_decorated -calls-> decorated"), "{callees}");
    assert!(callees.contains("~other run_decorated -references-> decorated"), "{callees}");
    let impact = run(dir.path(), home.path(), &["impact", "decorated", "-d", "2", "--exact"]);
    assert!(!impact.contains("E run_decorated -calls-> decorated"), "{impact}");
    assert!(!impact.contains("E top_decorated -calls-> run_decorated"), "{impact}");
    let explore = run(
        dir.path(),
        home.path(),
        &["explore", "how does top_decorated reach decorated", "--exact"],
    );
    assert!(!explore.contains("P[calls] top_decorated -> run_decorated -> decorated"), "{explore}");
    assert!(!explore.contains("E run_decorated -calls-> decorated"), "{explore}");
}

#[test]
fn default_callees_lists_fnref_as_reference() {
    let (dir, home) = fixture();
    let text = run(dir.path(), home.path(), &["callees", "run_it"]);
    let helper_at = text.find("helper").unwrap_or(usize::MAX);
    let references_at = text.find("References (not calls):").unwrap_or(usize::MAX);
    assert!(helper_at > references_at, "{text}");
}

#[test]
fn exact_callers_limit_keeps_direct_callers_over_fnref_rows() {
    let mut registrants = String::from(
        "import { helper } from './target';\nexport function apply_fn(cb: () => number) { return cb(); }\n",
    );
    for i in 0..105 {
        registrants.push_str(&format!(
            "export function register_{i}() {{ return apply_fn(helper); }}\n"
        ));
    }
    let (dir, home) = project(&[
        ("target.ts", "export function helper() { return 1; }\n"),
        ("aaa.ts", &registrants),
        (
            "zzz.ts",
            "import { helper } from './target';\nexport function direct_caller() { return helper(); }\n",
        ),
    ]);
    let text = run(dir.path(), home.path(), &["callers", "helper", "--exact"]);
    assert!(text.contains("S direct_caller function zzz.ts:2"), "{text}");
    assert!(text.contains("E direct_caller -calls-> helper"), "{text}");
}

/// @param dir: project directory.
fn open_graph(dir: &Path) -> CodeGraph {
    CodeGraph::open(
        dir.to_str().unwrap(),
        OpenOptions { sync: false, read_only: false },
    )
    .unwrap()
}
/// @param cg: indexed graph; @param name: symbol name; @param file: defining file.
fn node_id(cg: &CodeGraph, name: &str, file: &str) -> String {
    cg.get_nodes_by_name(name)
        .unwrap()
        .into_iter()
        .find(|n| n.file_path == file)
        .unwrap_or_else(|| panic!("no {name} in {file}"))
        .id
}
/// @param cg: indexed graph; @param source: source node id; @param target: target node id; @param kind: edge kind; @param line: edge line; @param proven: proven identity when true.
fn insert_fnref_edge(cg: &CodeGraph, source: &str, target: &str, kind: EdgeKind, line: u32, proven: bool) {
    let mut edge = Edge::new(source, target, kind);
    edge.line = Some(line);
    edge.metadata = Some(
        if proven {
            json!({"fnRef": true, "fnRefIdentity": "proven"})
        } else {
            json!({"fnRef": true})
        }
        .as_object()
        .unwrap()
        .clone(),
    );
    cg.store().insert_edge(&edge).unwrap();
}

#[test]
fn exact_representative_prefers_direct_over_proven_fnref() {
    let (dir, home) = project(&[
        ("target.ts", "export function helper() { return 1; }\n"),
        ("aaa.ts", "export function worker() { return 1; }\n"),
        (
            "zzz.ts",
            "import { helper } from './target';\nexport function worker() { return helper(); }\n",
        ),
    ]);
    let _home = home;
    let cg = open_graph(dir.path());
    let helper = node_id(&cg, "helper", "target.ts");
    let proven_worker = node_id(&cg, "worker", "aaa.ts");
    insert_fnref_edge(&cg, &proven_worker, &helper, EdgeKind::Calls, 1, true);
    let callers = codegraph_mcp::exact::relations(&cg, &json!({"symbol": "helper"}), true)
        .unwrap()
        .message();
    assert!(callers.contains("S worker function zzz.ts:2"), "direct rep: {callers}");
    assert!(!callers.contains("S worker function aaa.ts:1"), "{callers}");
    assert!(callers.contains("~also n=1"), "{callers}");
    let impact = codegraph_mcp::exact::impact(&cg, &json!({"symbol": "helper", "depth": 2}))
        .unwrap()
        .message();
    assert!(impact.contains("S worker function zzz.ts:2"), "direct rep: {impact}");
    assert!(!impact.contains("S worker function aaa.ts:1"), "{impact}");
    assert!(impact.contains("~also n=1"), "{impact}");
    let expanded = codegraph_mcp::exact::impact(&cg, &json!({"symbol": "helper", "depth": 2, "expand": true}))
        .unwrap()
        .message();
    assert!(expanded.contains("S worker function aaa.ts:1"), "expand: {expanded}");
    assert!(!expanded.contains("~also"), "{expanded}");
    cg.close();
}

#[test]
fn exact_dedup_prefers_direct_over_unproven_fnref_same_pair() {
    let (dir, home) = project(&[
        ("target.ts", "export function helper() { return 1; }\n"),
        (
            "zzz.ts",
            "import { helper } from './target';\nexport function direct_caller() { return helper(); }\n",
        ),
    ]);
    let _home = home;
    let cg = open_graph(dir.path());
    let helper = node_id(&cg, "helper", "target.ts");
    let direct = node_id(&cg, "direct_caller", "zzz.ts");
    insert_fnref_edge(&cg, &direct, &helper, EdgeKind::Calls, 1, false);
    let data = codegraph_mcp::render::relation_data(&cg, &json!({"symbol": "helper"}), true).unwrap();
    assert!(
        data["edges"].as_array().unwrap().iter().any(|e| {
            e["source"] == direct.as_str()
                && e["kind"] == "calls"
                && e["metadata"]["fnRef"].as_bool() != Some(true)
        }),
        "{data}"
    );
    let callers = codegraph_mcp::exact::relations(&cg, &json!({"symbol": "helper"}), true)
        .unwrap()
        .message();
    assert!(callers.contains("S direct_caller function zzz.ts:2"), "{callers}");
    assert!(callers.contains("E direct_caller -calls-> helper"), "{callers}");
    let impact = codegraph_mcp::exact::impact(&cg, &json!({"symbol": "helper", "depth": 2}))
        .unwrap()
        .message();
    assert!(impact.contains("E direct_caller -calls-> helper"), "{impact}");
    cg.close();
}

#[test]
fn relation_union_rows_rank_direct_before_limit() {
    let (dir, home) = project(&[
        ("target.ts", "export function helper() { return 1; }\n"),
        (
            "aaa.ts",
            "import { helper } from './target';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function register_0() { return apply_fn(helper); }\n\
             export function register_1() { return apply_fn(helper); }\n\
             export function register_2() { return apply_fn(helper); }\n",
        ),
        (
            "zzz.ts",
            "import { helper } from './target';\nexport function direct_caller() { return helper(); }\n",
        ),
    ]);
    let _home = home;
    let cg = open_graph(dir.path());
    let data = codegraph_mcp::render::relation_data(
        &cg,
        &json!({"symbol": "helper", "limit": 2}),
        true,
    )
    .unwrap();
    let names: Vec<&str> = data["callers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["name"].as_str())
        .collect();
    assert_eq!(names.len(), 2, "{data}");
    assert!(names.contains(&"direct_caller"), "{data}");
    cg.close();
}

#[test]
fn explore_exact_prefers_instantiates_over_references_hop() {
    let (dir, home) = project(&[(
        "main.ts",
        "export class Mid {}\n\
         export function helper() { return 1; }\n\
         export function start() { return new Mid(); }\n",
    )]);
    let _home = home;
    let cg = open_graph(dir.path());
    let start = node_id(&cg, "start", "main.ts");
    let mid = node_id(&cg, "Mid", "main.ts");
    let helper = node_id(&cg, "helper", "main.ts");
    insert_fnref_edge(&cg, &start, &mid, EdgeKind::References, 1, false);
    insert_fnref_edge(&cg, &mid, &helper, EdgeKind::References, 1, false);
    let text = codegraph_mcp::exact::explore(&cg, "how does start reach helper").unwrap();
    assert!(text.contains("E start -calls-> Mid"), "{text}");
    assert!(!text.contains("E start -references-> Mid"), "{text}");
    assert!(text.contains("E Mid -references-> helper"), "{text}");
    cg.close();
}

#[test]
fn exact_asserts_proven_this_member_dispatch_not_registration() {
    let (dir, home) = project(&[(
        "main.ts",
        "export class Bus {\n\
           onReady() { return 1; }\n\
           register() { (this as any).on('ready', this.onReady); }\n\
           fire() { (this as any).emit('ready'); }\n\
         }\n",
    )]);
    let text = run(dir.path(), home.path(), &["callers", "onReady", "--exact"]);
    assert!(text.contains("E fire -calls-> onReady"), "proven dispatch not asserted: {text}");
    assert!(!text.contains("E register -calls-> onReady"), "registration asserted as call: {text}");
}
