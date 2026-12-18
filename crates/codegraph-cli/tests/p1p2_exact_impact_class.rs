//! Exact impact on a container target (0.0.17 accuracy): the blast
//! radius traversal enters a class/interface/... at depth 0 and its
//! contained methods at the same depth, so a caller of a contained
//! method is depth 1 and its caller depth 2. Exact impact must seed
//! those contained children at depth 0 too; otherwise method callers
//! of a class target fall out of the asserted S/E facts into ~context
//! even though the graph holds the call edges. Internal methods stay
//! unasserted (they are part of the target), non-call references stay
//! context, and duplicate/cyclic callers assert once.
use std::collections::HashSet;
use std::path::Path;
use std::process::{Command, Output};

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
fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}
fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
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
fn run(dir: &Path, home: &Path, args: &[&str]) -> String {
    let result = binary(dir, home).args(args).output().unwrap();
    assert!(result.status.success(), "{} {}", out(&result), err(&result));
    out(&result)
}
/// Header n counts the asserted S/E lines exactly, and no assertion
/// line repeats: duplicate edges must not inflate facts or tokens.
fn assert_fact_accounting(text: &str) {
    let header = text.lines().next().unwrap_or_default();
    let n: usize = header
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("n="))
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("no n= in header: {text}"));
    let facts: Vec<&str> = text
        .lines()
        .filter(|l| l.starts_with("S ") || l.starts_with("E "))
        .collect();
    assert_eq!(n, facts.len(), "header n vs S/E lines: {text}");
    let unique: HashSet<&&str> = facts.iter().collect();
    assert_eq!(unique.len(), facts.len(), "duplicate assertion lines: {text}");
}
fn section<'a>(text: &'a str, depth: usize) -> &'a str {
    let marker = format!("~depth {depth}\n");
    let start = text.find(&marker).unwrap_or_else(|| panic!("no {marker:?} section: {text}")) + marker.len();
    let rest = &text[start..];
    let end = rest.find("~depth ").unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn impact_exact_class_target_asserts_method_caller_and_its_caller() {
    let (dir, home) = project(&[(
        "a.ts",
        "export class Engine {\n  start() { return 1; }\n}\ndeclare const shared: Engine;\nexport function boot(e: Engine) { return e.start(); }\nexport function launch() { return boot(shared); }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "Engine", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    let d1 = section(&text, 1);
    assert!(d1.contains("S boot function a.ts:5"), "method caller at depth 1: {text}");
    assert!(d1.contains("E boot -calls-> start"), "method call edge asserted: {text}");
    let d2 = section(&text, 2);
    assert!(d2.contains("S launch function a.ts:6"), "caller-of-caller at depth 2: {text}");
    assert!(d2.contains("E launch -calls-> boot"), "{text}");
    assert!(!text.contains("S start method"), "contained method is the target, not affected: {text}");
}

#[test]
fn impact_exact_class_target_depth_one_excludes_caller_of_caller() {
    let (dir, home) = project(&[(
        "a.ts",
        "export class Engine {\n  start() { return 1; }\n}\ndeclare const shared: Engine;\nexport function boot(e: Engine) { return e.start(); }\nexport function launch() { return boot(shared); }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "Engine", "-d", "1", "--exact"]);
    assert_fact_accounting(&text);
    assert!(text.contains("S boot function a.ts:5"), "{text}");
    assert!(text.contains("E boot -calls-> start"), "{text}");
    assert!(!text.contains("launch"), "depth bound honoured: {text}");
}

#[test]
fn impact_exact_nested_container_seeds_transitively() {
    // Outer -> Inner -> ping: contained children seed depth 0 through
    // nested containers, so ping's caller is depth 1.
    let (dir, home) = project(&[(
        "a.py",
        "class Outer:\n    class Inner:\n        def ping(self):\n            return 1\n\ndef go(inner):\n    return inner.ping()\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "Outer", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    let d1 = section(&text, 1);
    assert!(d1.contains("S go function a.py:6"), "nested method caller at depth 1: {text}");
    assert!(d1.contains("E go -calls-> ping"), "{text}");
    assert!(!text.contains("S ping method"), "contained method unasserted: {text}");
    assert!(!text.contains("S Inner type"), "contained class unasserted: {text}");
}

#[test]
fn impact_exact_class_without_method_callers_asserts_nothing() {
    // Negative: a contained method nobody calls, and a mere reference
    // to it, assert no S/E facts. Seeding children must not invent
    // impact where the graph holds no call edge.
    let (dir, home) = project(&[(
        "a.ts",
        "export class Lonely {\n  idle() { return 1; }\n}\nexport function ref_it(e: Lonely) { return e.idle; }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "Lonely", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    assert!(text.starts_with("!exact impact n=0"), "no callers, no facts: {text}");
    assert!(!text.lines().any(|l| l.starts_with("S ") || l.starts_with("E ")), "{text}");
}

#[test]
fn impact_exact_class_same_name_callers_representative() {
    let (dir, home) = project(&[
        (
            "a.ts",
            "export class Engine {\n  start() { return 1; }\n}\nexport function boot(e: Engine) { return e.start(); }\n",
        ),
        (
            "b.ts",
            "import { Engine } from './a.js';\nexport function boot(e: Engine) { return e.start(); }\n",
        ),
    ]);
    let text = run(dir.path(), home.path(), &["impact", "Engine", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    assert_eq!(
        text.lines().filter(|l| l.starts_with("S boot ")).count(),
        1,
        "one representative per name: {text}"
    );
    assert!(text.contains("S boot function a.ts:4"), "first path rep: {text}");
    assert!(!text.contains("S boot function b.ts:2"), "{text}");
    assert!(text.contains("~also n=1"), "other definition counted: {text}");
    let expanded = run(dir.path(), home.path(), &["impact", "Engine", "-d", "2", "--exact", "--expand"]);
    assert_fact_accounting(&expanded);
    assert!(expanded.contains("S boot function b.ts:2"), "expand: {expanded}");
    assert!(!expanded.contains("~also"), "{expanded}");
    assert_eq!(
        text.lines().filter(|l| *l == "E boot -calls-> start").count(),
        1,
        "duplicate call edge asserted once: {text}"
    );
}

#[test]
fn impact_exact_class_internal_and_external_cycles_terminate_once() {
    // start <-> restart inside the class, boot recursing and cycling
    // with launch outside it. Every external caller asserts once at
    // its shortest depth; internal methods stay part of the target.
    let (dir, home) = project(&[(
        "a.ts",
        "export class Engine {\n  start() { return this.restart(); }\n  restart() { return this.start(); }\n}\ndeclare const shared: Engine;\nexport function boot(e: Engine): number { return e.start() + boot(e); }\nexport function launch(): number { return boot(shared); }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "Engine", "-d", "3", "--exact"]);
    assert_fact_accounting(&text);
    let d1 = section(&text, 1);
    assert!(d1.contains("S boot function a.ts:6"), "external caller depth 1: {text}");
    assert!(d1.contains("E boot -calls-> start"), "{text}");
    let d2 = section(&text, 2);
    assert!(d2.contains("S launch function a.ts:7"), "cycle partner at shortest depth 2: {text}");
    assert!(d2.contains("E launch -calls-> boot"), "{text}");
    assert_eq!(text.lines().filter(|l| l.starts_with("S boot ")).count(), 1, "{text}");
    assert_eq!(text.lines().filter(|l| l.starts_with("S launch ")).count(), 1, "{text}");
    assert!(!text.contains("S start method"), "internal cycle method unasserted: {text}");
    assert!(!text.contains("S restart method"), "internal cycle method unasserted: {text}");
    assert!(!text.contains("E start -calls-> restart"), "internal edge unasserted: {text}");
    assert!(!text.contains("E restart -calls-> start"), "internal edge unasserted: {text}");
}

#[test]
fn impact_exact_method_target_still_asserts_internal_caller() {
    // Seeding is for container targets only: impact on the method
    // itself keeps asserting its sibling-method caller at depth 1.
    let (dir, home) = project(&[(
        "a.ts",
        "export class Engine {\n  start() { return 1; }\n  restart() { return this.start(); }\n}\nexport function boot(e: Engine) { return e.start(); }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "start", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    let d1 = section(&text, 1);
    assert!(d1.contains("S restart method a.ts:3"), "sibling caller depth 1: {text}");
    assert!(d1.contains("E restart -calls-> start"), "{text}");
    assert!(d1.contains("S boot function a.ts:5"), "{text}");
    assert!(d1.contains("E boot -calls-> start"), "{text}");
}

#[test]
fn callers_exact_same_name_callers_representative() {
    let (dir, home) = project(&[
        ("a.ts", "export function target() { return 1; }\nexport function boot() { return target(); }\n"),
        ("b.ts", "import { target } from './a.js';\nexport function boot() { return target(); }\n"),
        ("c.ts", "import { target } from './a.js';\nexport function boot() { return target(); }\n"),
    ]);
    let text = run(dir.path(), home.path(), &["callers", "target", "--exact"]);
    assert_fact_accounting(&text);
    assert!(text.contains("S boot function a.ts:2"), "first path rep: {text}");
    assert!(!text.contains("S boot function b.ts:2"), "{text}");
    assert!(text.contains("~also n=2"), "other definitions counted: {text}");
    let expanded = run(dir.path(), home.path(), &["callers", "target", "--exact", "--expand"]);
    assert_fact_accounting(&expanded);
    for line in ["S boot function a.ts:2", "S boot function b.ts:2", "S boot function c.ts:2"] {
        assert!(expanded.contains(line), "{line}: {expanded}");
    }
    assert!(!expanded.contains("~also"), "{expanded}");
    assert_eq!(
        text.lines().filter(|l| *l == "E boot -calls-> target").count(),
        1,
        "name-pair edge asserted once: {text}"
    );
}

#[test]
fn callees_exact_same_name_callees_representative() {
    let (dir, home) = project(&[
        ("a.ts", "export function dup_target() { return 1; }\nexport function boot() { return dup_target(); }\n"),
        ("b.ts", "export function dup_target() { return 2; }\nexport function boot() { return dup_target(); }\n"),
    ]);
    let text = run(dir.path(), home.path(), &["callees", "boot", "--exact"]);
    assert_fact_accounting(&text);
    assert!(text.contains("S dup_target function a.ts:1"), "first path rep: {text}");
    assert!(!text.contains("S dup_target function b.ts:1"), "{text}");
    assert!(text.contains("~also n=1"), "other definition counted: {text}");
    assert_eq!(
        text.lines().filter(|l| *l == "E boot -calls-> dup_target").count(),
        1,
        "name-pair edge asserted once: {text}"
    );
    let expanded = run(dir.path(), home.path(), &["callees", "boot", "--exact", "--expand"]);
    assert_fact_accounting(&expanded);
    assert!(expanded.contains("S dup_target function b.ts:1"), "expand: {expanded}");
    assert!(!expanded.contains("~also"), "{expanded}");
}

#[test]
fn impact_exact_same_name_edge_asserts() {
    let (dir, home) = project(&[
        ("a.ts", "export function target() { return 1; }\nexport function boot() { return target(); }\n"),
        ("b.ts", "import { boot as boot_a } from './a.js';\nexport function boot() { return boot_a(); }\n"),
    ]);
    let text = run(dir.path(), home.path(), &["impact", "target", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    assert!(text.contains("S boot function a.ts:2"), "first path rep: {text}");
    assert!(!text.contains("S boot function b.ts:2"), "{text}");
    assert!(text.contains("~also n=1"), "other definition counted: {text}");
    assert!(text.contains("E boot -calls-> target"), "{text}");
    assert!(!text.contains("E boot -calls-> boot"), "name-pair edge needs distinct names: {text}");
    let expanded = run(dir.path(), home.path(), &["impact", "target", "-d", "2", "--exact", "--expand"]);
    assert_fact_accounting(&expanded);
    assert!(expanded.contains("S boot function b.ts:2"), "expand: {expanded}");
    assert!(!expanded.contains("~also"), "{expanded}");
}

#[test]
fn impact_exact_boundary_edges_assert() {
    let (dir, home) = project(&[(
        "a.ts",
        "export function target() { return 1; }\nexport function mid() { return target() + right(); }\nexport function right() { return mid(); }\nexport function left(): number { return mid() + right() + left(); }\nexport function peer() { return mid() + (right ? 1 : 0); }\nexport function outside() { return left(); }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "target", "-d", "2", "--exact"]);
    assert_fact_accounting(&text);
    let d2 = section(&text, 2);
    assert!(d2.contains("S left function a.ts:4"), "{text}");
    assert!(d2.contains("S right function a.ts:3"), "{text}");
    assert!(d2.contains("E left -calls-> right"), "boundary-to-boundary edge: {text}");
    assert!(d2.contains("E left -calls-> left"), "boundary self edge: {text}");
    assert!(text.contains("E mid -calls-> right"), "shallower-to-boundary edge: {text}");
    let mut boundary_count = 0;
    for line in text.lines() {
        if line == "E left -calls-> right" {
            boundary_count += 1;
        }
    }
    assert_eq!(boundary_count, 1, "boundary edge asserted once: {text}");
    assert!(d2.contains("S peer function a.ts:5"), "{text}");
    assert!(!text.contains("E peer -calls-> right"), "reference is not dispatch: {text}");
    assert!(!text.contains("outside"), "beyond requested depth: {text}");
}

#[test]
fn impact_exact_boundary_follows_requested_depth() {
    let (dir, home) = project(&[(
        "a.ts",
        "export function target() { return 1; }\nexport function mid() { return target() + right(); }\nexport function right() { return mid(); }\nexport function left() { return mid() + right(); }\nexport function outside() { return left(); }\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "target", "-d", "1", "--exact"]);
    assert_fact_accounting(&text);
    assert!(text.contains("S mid function a.ts:2"), "{text}");
    assert!(text.contains("E mid -calls-> target"), "{text}");
    assert!(!text.contains("right"), "outside depth 1 radius: {text}");
    assert!(!text.contains("left"), "outside depth 1 radius: {text}");
    let text = run(dir.path(), home.path(), &["impact", "target", "-d", "3", "--exact"]);
    assert_fact_accounting(&text);
    let d3 = section(&text, 3);
    assert!(d3.contains("S outside function a.ts:5"), "{text}");
    assert!(d3.contains("E outside -calls-> left"), "new boundary edge: {text}");
    assert!(text.contains("E left -calls-> right"), "{text}");
}
