//! Explore's branch guards read a file the way extraction parses it. Extraction runs each
//! language's pre-parse first (`codegraph_extract::pre_parse`), which keeps every offset and
//! rewrites what the grammar would otherwise misread; the guard reader parsed the text as written.
//! Each case is a shape one of those passes exists for, with a call inside an `if`: the call must
//! keep the guard of that `if`.
use codegraph_graph::branch_guards::{guards_for_file, guards_in_source, site_key, CallSite};

/// (label, language, source, the call's 1-based line, the `if`'s 1-based line)
const CASES: &[(&str, &str, &str, u32, u32)] = &[
    (
        "kotlin: a fun interface above swallows the next function",
        "kotlin",
        "fun interface Reply { fun reply(): Int }\nfun go(ok: Boolean) {\n    if (ok) {\n        run()\n    }\n}\n",
        4,
        3,
    ),
    (
        "swift: a protocol composition continued with a line-leading &",
        "swift",
        "protocol A {}\nprotocol B {}\ntypealias AB = A\n    & B\nfunc go(ok: Bool) {\n    if ok {\n        run()\n    }\n}\n",
        7,
        6,
    ),
    (
        "csharp: a directive inside the condition",
        "csharp",
        "class C {\n    void M(bool ok, bool dbg) {\n        if (ok\n#if DEBUG\n            && dbg\n#endif\n        ) {\n            Run();\n        }\n    }\n}\n",
        8,
        3,
    ),
    // Extraction keeps a feature test's `#else` branch, the build without the feature
    // (`blank_c_unbalanced_conditional_branches`), so the call's guard is that branch's `if (ok)`.
    (
        "c: an #ifdef/#else pair that opens the if in each branch",
        "c",
        "void go(int ok, int dbg) {\n#ifdef DEBUG\n    if (ok && dbg) {\n#else\n    if (ok) {\n#endif\n        run();\n    }\n}\n",
        7,
        5,
    ),
    (
        "c: a lone macro statement before the if",
        "c",
        "void go(int ok) {\n    LOG_ENTRY\n    if (ok) {\n        run();\n    }\n}\n",
        4,
        3,
    ),
    (
        "cpp: a directive inside the condition",
        "cpp",
        "void go(bool ok, bool dbg) {\n    if (ok\n#ifdef DEBUG\n        && dbg\n#endif\n    ) {\n        run();\n    }\n}\n",
        7,
        2,
    ),
    (
        "objc: a lone macro statement before the if",
        "objc",
        "void go(int ok) {\n    LOG_ENTRY\n    if (ok) {\n        run();\n    }\n}\n",
        4,
        3,
    ),
    (
        "typescript: export type * above",
        "typescript",
        "export type * from './types';\nexport function go(ok: boolean) {\n  if (ok) {\n    run();\n  }\n}\n",
        4,
        3,
    ),
];

#[test]
fn a_call_keeps_its_guard_where_a_pre_parse_rewrites_the_file() {
    let mut misses = Vec::new();
    for (label, language, source, call, guard) in CASES {
        let guards = guards_in_source(source, language, *call, None);
        if !guards.iter().any(|g| g.line == *guard) {
            misses.push(format!("{label}: {:?}", guards.iter().map(|g| (g.line, g.text.clone())).collect::<Vec<_>>()));
        }
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

/// Flow's pass runs only for a `.js` file with an `@flow` pragma, so this case goes through a file.
#[test]
fn a_call_in_a_flow_file_keeps_its_guard() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("go.js");
    std::fs::write(&path, "// @flow\ntype T = {| a: number |};\nfunction go(ok: boolean) {\n  if (ok) {\n    run();\n  }\n}\n").unwrap();
    let site = CallSite { line: 5, column: None, callee: Some("run".to_string()) };
    let guards = guards_for_file(path.to_str().unwrap(), "typescript", std::slice::from_ref(&site));
    let got = guards.get(&site_key(&site)).cloned().unwrap_or_default();
    assert!(got.iter().any(|g| g.line == 4), "{:?}", got.iter().map(|g| (g.line, g.text.clone())).collect::<Vec<_>>());
}
