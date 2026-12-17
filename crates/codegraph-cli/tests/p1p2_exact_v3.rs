//! Exact surface v3 (0.0.17 accuracy): canonical kind taxonomy
//! (class/struct/interface/trait/enum/type_alias -> type, component/route
//! -> function), non-definition kinds as context in query, every
//! same-name definition asserted in relations/impact, instantiates asserted
//! as calls, ~at restricted to call-site lines (never import/reference
//! lines), and impact asserting every call edge inside the depth-2 set.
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

#[test]
fn query_exact_uses_canonical_type_kind() {
    let (dir, home) = project(&[
        ("a.ts", "export class Widget {\n  render() { return 1; }\n}\n"),
        ("b.ts", "export interface Shape {\n  area(): number;\n}\n"),
        ("c.ts", "export type Alias = number;\n"),
    ]);
    assert_eq!(run(dir.path(), home.path(), &["query", "Widget", "--exact"]), "type a.ts:1\n");
    assert_eq!(run(dir.path(), home.path(), &["query", "Shape", "--exact"]), "type b.ts:1\n");
    assert_eq!(run(dir.path(), home.path(), &["query", "Alias", "--exact"]), "type c.ts:1\n");
}

#[test]
fn query_exact_variable_is_context_not_assertion() {
    let (dir, home) = project(&[("a.py", "cache_value = 1\n\ndef read_cache():\n    return cache_value\n")]);
    let text = run(dir.path(), home.path(), &["query", "cache_value", "--exact"]);
    assert!(text.contains("~context variable a.py:1"), "{text}");
    assert!(!text.lines().any(|l| l == "variable a.py:1"), "assertion line: {text}");
    assert_ne!(text, "n=0\n", "present symbol must not read absent: {text}");
}

#[test]
fn callers_exact_at_lines_are_call_sites_only() {
    // lib.js line 1 defines helper; main.js imports it on line 1 and
    // calls it on line 3. ~at must list the call site only.
    let (dir, home) = project(&[
        ("lib.js", "export function helper() { return 1; }\n"),
        ("main.js", "import { helper } from './lib.js';\nexport function run_it() {\n  return helper();\n}\n"),
    ]);
    let text = run(dir.path(), home.path(), &["callers", "helper", "--exact"]);
    assert!(text.contains("E run_it -calls-> helper"), "{text}");
    assert!(text.contains("~at main.js:3"), "{text}");
    assert!(!text.contains("~at main.js:1"), "import line asserted as call site: {text}");
}

#[test]
fn callers_exact_same_name_definitions_each_assert() {
    // Three definitions named dup_caller call target_fn; exact asserts
    // every distinct definition, including the test-path one.
    let (dir, home) = project(&[
        ("a.py", "def target_fn():\n    return 1\n\ndef dup_caller():\n    return target_fn()\n"),
        ("b.py", "from a import target_fn\n\ndef dup_caller():\n    return target_fn()\n"),
        ("tests/test_a.py", "from a import target_fn\n\ndef dup_caller():\n    return target_fn()\n"),
    ]);
    let text = run(dir.path(), home.path(), &["callers", "target_fn", "--exact"]);
    assert_eq!(
        text.lines().filter(|l| l.starts_with("S dup_caller ")).count(),
        3,
        "every same-name definition asserted: {text}"
    );
    assert!(text.contains("S dup_caller function a.py:4"), "{text}");
    assert!(text.contains("S dup_caller function b.py:3"), "{text}");
    assert!(text.contains("S dup_caller function tests/test_a.py:3"), "{text}");
    assert!(!text.contains("~also"), "no representative suppression: {text}");
    assert_eq!(
        text.lines().filter(|l| *l == "E dup_caller -calls-> target_fn").count(),
        1,
        "{text}"
    );
}

#[test]
fn impact_exact_asserts_edges_inside_depth_set() {
    // mid_one and mid_two both call base_fn (depth 1); mid_two also
    // calls mid_one, an edge inside the impact set that must be asserted.
    let (dir, home) = project(&[(
        "a.py",
        "def base_fn():\n    return 1\n\ndef mid_one():\n    return base_fn()\n\ndef mid_two():\n    return mid_one() + base_fn()\n",
    )]);
    let text = run(dir.path(), home.path(), &["impact", "base_fn", "-d", "2", "--exact"]);
    assert!(text.contains("E mid_one -calls-> base_fn"), "{text}");
    assert!(text.contains("E mid_two -calls-> base_fn"), "{text}");
    assert!(text.contains("E mid_two -calls-> mid_one"), "depth1->depth1 edge: {text}");
}

#[test]
fn callees_exact_instantiates_is_a_call() {
    let (dir, home) = project(&[(
        "a.py",
        "class Widget:\n    pass\n\ndef make_widget():\n    return Widget()\n",
    )]);
    let text = run(dir.path(), home.path(), &["callees", "make_widget", "--exact"]);
    assert!(text.contains("E make_widget -calls-> Widget"), "{text}");
    assert!(!text.contains("instantiates"), "{text}");
    assert!(text.contains("S Widget type a.py:1"), "{text}");
}
