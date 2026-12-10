//! Upstream a7fb6d89 (their #3352): a bare JS/TS call links the declaration in scope where it is
//! written.
//! - A helper declared inside an anonymous callback (`setup()` in each of two `describe(…)`
//!   blocks) has no container node, so the nearer, or else the first, block's helper took both
//!   blocks' calls (#2944).
//! - `{...register('email')}` read the spread's last dot as a member access, so the destructured
//!   local that shadows every other file's `register` was never checked (#2962).
//!
//! Ported from `__tests__/js-bare-call-scope.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

fn index(files: &[(&str, &str)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// Every call out of `file`, as `line -> qualifiedName@file:startLine`, by line.
fn calls_in(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut out: Vec<(u32, String)> = Vec::new();
    for n in cg.get_nodes_by_file(file).unwrap() {
        for e in cg.get_outgoing_edges(&n.id).unwrap() {
            if e.kind != EdgeKind::Calls {
                continue;
            }
            let t = cg.get_node(&e.target).unwrap().unwrap();
            let line = e.line.unwrap_or(0);
            out.push((line, format!("{line} -> {}@{}:{}", t.qualified_name, t.file_path, t.start_line)));
        }
    }
    out.sort();
    out.into_iter().map(|(_, s)| s).collect()
}

fn containing(calls: Vec<String>, needle: &str) -> Vec<String> {
    calls.into_iter().filter(|c| c.contains(needle)).collect()
}

const GLOBALS: &str = "declare function describe(name: string, fn: () => void): void;\ndeclare function it(name: string, fn: () => void): void;\n";

/// Lines 3 to 22 of a test file: 20 lines that keep the first block's helper far from its call.
fn pad() -> String {
    (3..23).map(|i| format!("  // pad {i}\n")).collect()
}

// --- same-named functions in two describe() callbacks (#2944) ----------------------------------

#[test]
fn links_each_call_to_the_function_its_own_block_declares() {
    let file = format!(
        "describe('first', () => {{\n  function setup(): number {{ return 1; }}\n{}  it('uses first', () => {{ setup(); }});\n}});\ndescribe('second', () => {{\n  function setup(): number {{ return 2; }}\n  it('uses second', () => {{ setup(); }});\n}});\n",
        pad()
    );
    let (_dir, cg) = index(&[("globals.d.ts", GLOBALS), ("a.test.ts", &file)]);
    assert_eq!(containing(calls_in(&cg, "a.test.ts"), "setup"), ["23 -> setup@a.test.ts:2", "27 -> setup@a.test.ts:26"]);
}

#[test]
fn does_the_same_for_arrow_function_helpers() {
    let file = format!(
        "describe('first', () => {{\n  const setup = (): number => 1;\n{}  it('uses first', () => {{ setup(); }});\n}});\ndescribe('second', () => {{\n  const setup = (): number => 2;\n  it('uses second', () => {{ setup(); }});\n}});\n",
        pad()
    );
    let (_dir, cg) = index(&[("globals.d.ts", GLOBALS), ("b.test.ts", &file)]);
    assert_eq!(containing(calls_in(&cg, "b.test.ts"), "setup"), ["23 -> setup@b.test.ts:2", "27 -> setup@b.test.ts:26"]);
}

#[test]
fn keeps_a_top_level_function_for_a_call_outside_the_block_that_hides_it() {
    let (_dir, cg) = index(&[
        ("globals.d.ts", GLOBALS),
        (
            "c.test.ts",
            "function setup(): number { return 0; }\n\
             describe('inner', () => {\n\
             \x20 function setup(): number { return 1; }\n\
             \x20 it('uses inner', () => { setup(); });\n\
             });\n\
             describe('outer', () => {\n\
             \x20 it('uses top', () => { setup(); });\n\
             });\n",
        ),
    ]);
    assert_eq!(containing(calls_in(&cg, "c.test.ts"), "setup"), ["4 -> setup@c.test.ts:3", "7 -> setup@c.test.ts:1"]);
}

// --- a call after a spread is a bare call (#2962) ----------------------------------------------

#[test]
fn links_no_other_files_function_to_a_destructured_local_called_in_a_spread() {
    let (_dir, cg) = index(&[
        ("auth.ts", "export function register(email: string): Promise<void> { return Promise.resolve(); }\n"),
        (
            "use.tsx",
            "import { useForm } from 'react-hook-form';\n\
             declare function f(...a: unknown[]): void;\n\
             export function objSpread() {\n\
             \x20 const { register } = useForm();\n\
             \x20 const props = { ...register('email') };\n\
             \x20 return props;\n\
             }\n\
             export function jsxSpread() {\n\
             \x20 const { register } = useForm();\n\
             \x20 return <input {...register('email')} />;\n\
             }\n\
             export function jsxSpreadNested() {\n\
             \x20 const { register } = useForm();\n\
             \x20 return <form><input {...register('email')} /></form>;\n\
             }\n\
             export function aliased() {\n\
             \x20 const { reg: register } = useForm();\n\
             \x20 return <input {...register('email')} />;\n\
             }\n\
             export function arraySpread() {\n\
             \x20 const { register } = useForm();\n\
             \x20 return [...register('x')];\n\
             }\n\
             export function argSpread() {\n\
             \x20 const { register } = useForm();\n\
             \x20 f(...register('x'));\n\
             }\n",
        ),
    ]);
    assert_eq!(containing(calls_in(&cg, "use.tsx"), "auth.ts"), Vec::<String>::new());
}

#[test]
fn still_links_a_spread_call_of_an_imported_or_a_local_function() {
    let (_dir, cg) = index(&[
        ("props.ts", "export function makeProps(): object { return {}; }\n"),
        (
            "use.ts",
            "import { makeProps } from './props';\n\
             function local(): object { return {}; }\n\
             export function build() {\n\
             \x20 return { ...makeProps(), ...local() };\n\
             }\n",
        ),
    ]);
    assert_eq!(calls_in(&cg, "use.ts"), ["4 -> local@use.ts:2", "4 -> makeProps@props.ts:1"]);
}
