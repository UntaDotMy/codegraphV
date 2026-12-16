//! Exact function-value traversal: proven identity is registration context, unproven
//! identity is context, and shadowed identity abstains.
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
fn exact_abstains_on_outer_shadow_identity() {
    let (dir, home) = project(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function outer_param(helper: () => number) {\n\
               function inner_param() { return apply_fn(helper); }\n\
               return inner_param();\n\
             }\n",
        ),
    ]);
    let callers = run(dir.path(), home.path(), &["callers", "helper", "--exact"]);
    assert!(
        !callers.contains("E inner_param -calls-> helper"),
        "shadowed identity asserted by callers: {callers}"
    );
    let callees = run(dir.path(), home.path(), &["callees", "inner_param", "--exact"]);
    assert!(
        !callees.contains("E inner_param -calls-> helper"),
        "shadowed identity asserted by callees: {callees}"
    );
    let impact = run(dir.path(), home.path(), &["impact", "helper", "-d", "2", "--exact"]);
    assert!(
        !impact.contains("E inner_param -calls-> helper"),
        "shadowed identity asserted by impact: {impact}"
    );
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
fn exact_proven_fnref_is_registration_context() {
    let (dir, home) = project(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export const box = { helper };\n\
             export function run_both() { apply_fn(box.helper); return apply_fn(helper); }\n",
        ),
    ]);
    let callees = run(dir.path(), home.path(), &["callees", "run_both", "--exact"]);
    assert!(!callees.contains("E run_both -calls-> helper"), "{callees}");
    assert!(
        callees.contains("~other run_both -references-> helper"),
        "{callees}"
    );
    let explore = run(
        dir.path(),
        home.path(),
        &["explore", "how does run_both reach helper", "--exact"],
    );
    assert!(!explore.contains("E run_both -calls-> helper"), "{explore}");
    assert!(explore.contains("E run_both -references-> helper"), "{explore}");
}

#[test]
fn default_callees_lists_proven_fnref_as_reference() {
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

#[test]
fn exact_impact_fnref_edge_must_point_toward_target() {
    let (dir, home) = project(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export function apply_fn(cb: () => number) { return cb(); }\n\
             export function peer() { return helper(); }\n\
             export function registrar() { apply_fn(peer); return helper(); }\n",
        ),
    ]);
    let text = run(dir.path(), home.path(), &["impact", "helper", "-d", "2", "--exact"]);
    assert!(text.contains("E registrar -calls-> helper"), "{text}");
    assert!(
        !text.contains("E registrar -calls-> peer"),
        "same-depth registration asserted as impact dispatch: {text}"
    );
}
