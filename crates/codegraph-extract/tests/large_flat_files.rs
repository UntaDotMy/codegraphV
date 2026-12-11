//! A file of many declarations side by side is read in the time its size asks
//! for. Per-declaration work that walks the declaration's parent (the whole
//! file, for a top-level one) made a few thousand C++ functions cost minutes.

use codegraph_extract::extract_file;
use codegraph_types::Language;
use std::sync::Mutex;
use std::time::Instant;

/// One measurement at a time. The tests of this file run on parallel threads, and a language
/// timed while another is extracted gets the CPU in turns: on a 4-core CI runner that made
/// Rust and Python read 3.00x and 3.01x on main 79337fc4, while timed alone at 1k-8k every
/// language grew 2.01-2.12x per doubling on both runners (probe PR #197).
static TIMING: Mutex<()> = Mutex::new(());

/// Extracts `count` declarations and `2 * count`, and returns the time ratio.
/// Linear work doubles; per-declaration walks of the file quadruple or worse.
fn growth(file: &str, language: Language, (head, tail): (&str, &str), declaration: impl Fn(usize) -> String, count: usize) -> f64 {
    let source = |n: usize| format!("{head}{}{tail}", (0..n).map(&declaration).collect::<String>());
    let time = |n: usize| {
        let text = source(n);
        let started = Instant::now();
        let result = extract_file(file, &text, language).unwrap();
        let took = started.elapsed().as_secs_f64();
        assert!(result.nodes.len() > n, "{file}: {} nodes for {n} declarations", result.nodes.len());
        took
    };
    let _alone = TIMING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // A warm-up run keeps grammar loading out of the first measurement.
    time(count / 10);
    let small = time(count);
    let large = time(2 * count);
    eprintln!("{file}: {count} in {small:.3}s, {} in {large:.3}s", 2 * count);
    large / small.max(1e-3)
}

/// Twice the declarations may cost up to three times as long (noise on a loaded
/// runner); a walk of the file per declaration costs four times or more.
const MAX_GROWTH: f64 = 3.0;

#[test]
fn cpp_top_level_functions() {
    check("big.cpp", Language::Cpp, ("", ""), |k| format!("int label{k}(int count) {{\n  return count;\n}}\n\n"));
}

/// 2000 and 4000 declarations side by side between `head` and `tail`.
fn check(file: &str, language: Language, wrap: (&str, &str), declaration: impl Fn(usize) -> String) {
    let ratio = growth(file, language, wrap, declaration, 2000);
    assert!(ratio < MAX_GROWTH, "{file}: {ratio:.2}x");
}

// The languages below read a declaration's decorators or annotations from its
// siblings, as C++ read its access specifier.

#[test]
fn java_methods_of_one_class() {
    check("Big.java", Language::Java, ("class Big {\n", "}\n"), |k| format!("  int label{k}(int count) {{\n    return count;\n  }}\n\n"));
}

#[test]
fn python_top_level_functions() {
    check("big.py", Language::Python, ("", ""), |k| format!("def label{k}(count):\n    return count\n\n"));
}

#[test]
fn kotlin_top_level_functions() {
    check("big.kt", Language::Kotlin, ("", ""), |k| format!("fun label{k}(count: Int): Int {{\n    return count\n}}\n\n"));
}

#[test]
fn swift_top_level_functions() {
    check("big.swift", Language::Swift, ("", ""), |k| format!("func label{k}(count: Int) -> Int {{\n    return count\n}}\n\n"));
}

#[test]
fn dart_top_level_functions() {
    check("big.dart", Language::Dart, ("", ""), |k| format!("int label{k}(int count) {{\n  return count;\n}}\n\n"));
}

#[test]
fn scala_top_level_functions() {
    check("big.scala", Language::Scala, ("", ""), |k| format!("def label{k}(count: Int): Int = count\n\n"));
}

#[test]
fn typescript_top_level_functions() {
    check("big.ts", Language::TypeScript, ("", ""), |k| format!("export function label{k}(count: number): number {{\n  return count;\n}}\n\n"));
}

#[test]
fn javascript_top_level_functions() {
    check("big.js", Language::JavaScript, ("", ""), |k| format!("export function label{k}(count) {{\n  return count;\n}}\n\n"));
}

#[test]
fn go_top_level_types() {
    check("big.go", Language::Go, ("", ""), |k| format!("type Label{k} struct {{\n\tCount int\n}}\n\n"));
}

#[test]
fn typescript_top_level_classes() {
    check("classes.ts", Language::TypeScript, ("", ""), |k| format!("export class Label{k} {{\n  count = {k};\n}}\n\n"));
}

#[test]
fn javascript_top_level_classes() {
    check("classes.js", Language::JavaScript, ("", ""), |k| format!("export class Label{k} {{\n  count() {{ return {k}; }}\n}}\n\n"));
}

// The languages below have no such sibling walk; their tests keep it that way.

#[test]
fn c_top_level_functions() {
    check("big.c", Language::C, ("", ""), |k| format!("int label{k}(int count) {{\n  return count;\n}}\n\n"));
}

#[test]
fn csharp_methods_of_one_class() {
    check("Big.cs", Language::CSharp, ("class Big {\n", "}\n"), |k| format!("  int Label{k}(int count) {{\n    return count;\n  }}\n\n"));
}

#[test]
fn php_top_level_functions() {
    check("big.php", Language::Php, ("<?php\n", ""), |k| format!("function label{k}($count) {{\n  return $count;\n}}\n\n"));
}

#[test]
fn ruby_top_level_methods() {
    check("big.rb", Language::Ruby, ("", ""), |k| format!("def label{k}(count)\n  count\nend\n\n"));
}

#[test]
fn rust_top_level_functions() {
    check("big.rs", Language::Rust, ("", ""), |k| format!("fn label{k}(count: u32) -> u32 {{\n    count\n}}\n\n"));
}
