//! One sample file per supported language, indexed through the built binary: each must be stored
//! under its language with at least one symbol besides its file node, so a grammar that fails to
//! build, embed or load shows up here. Ported from the former `scripts/bench/lang_probe.py`.
use codegraph_core::{CodeGraph, OpenOptions};
use codegraph_types::NodeKind;
use std::collections::HashMap;
use std::process::{Command, Stdio};

const COBOL: &str = "       IDENTIFICATION DIVISION.
       PROGRAM-ID. GREET.
       PROCEDURE DIVISION.
       MAIN-PARA.
           DISPLAY \"HI\".
           STOP RUN.
";

/// File name, the language it must be stored under, and its source.
const SAMPLES: &[(&str, &str, &str)] = &[
    ("a.ts", "typescript", "export function greet(n: string): string { return n; }\n"),
    ("a.js", "javascript", "function greet(n) { return n; }\n"),
    ("a.ets", "arkts", "export function greet(): void {}\n"),
    ("a.py", "python", "def greet(n):\n    return n\n"),
    ("a.go", "go", "package main\n\nfunc Greet() {}\n"),
    ("a.rs", "rust", "pub fn greet() {}\n"),
    ("Greeter.java", "java", "class Greeter { void greet() {} }\n"),
    ("a.cs", "csharp", "class Greeter { void Greet() {} }\n"),
    ("a.php", "php", "<?php\nfunction greet() {}\n"),
    ("a.rb", "ruby", "def greet\nend\n"),
    ("a.c", "c", "int greet(void) { return 0; }\n"),
    ("a.cpp", "cpp", "class Greeter { public: void greet(); };\n"),
    ("a.m", "objc", "@interface Greeter : NSObject\n- (void)greet;\n@end\n"),
    ("a.metal", "cpp", "kernel void add(device float* a [[buffer(0)]]) {}\n"),
    ("a.cu", "cpp", "__global__ void add(float* a) {}\n"),
    ("a.swift", "swift", "func greet() {}\n"),
    ("a.kt", "kotlin", "fun greet() {}\n"),
    ("a.scala", "scala", "object Greeter { def greet(): Unit = {} }\n"),
    ("a.dart", "dart", "void greet() {}\n"),
    (
        "A.svelte",
        "svelte",
        "<script>\n  function greet() {}\n</script>\n<button on:click={greet}>hi</button>\n",
    ),
    ("A.vue", "vue", "<template><div /></template>\n<script setup>\nfunction greet() {}\n</script>\n"),
    ("A.astro", "astro", "---\nfunction greet() {}\n---\n<div>{greet()}</div>\n"),
    ("a.liquid", "liquid", "{% render 'card' %}\n{% assign title = 'x' %}\n"),
    (
        "Greet.pas",
        "pascal",
        "unit Greet;\ninterface\nprocedure Hello;\nimplementation\nprocedure Hello;\nbegin\nend;\nend.\n",
    ),
    ("a.lua", "lua", "function greet() end\n"),
    ("a.R", "r", "greet <- function() {}\n"),
    ("a.luau", "luau", "function greet() end\n"),
    ("Greeter.cfc", "cfml", "component {\n  function greet() {}\n}\n"),
    ("greet.cbl", "cobol", COBOL),
    ("a.vb", "vbnet", "Public Class Greeter\n  Public Sub Greet()\n  End Sub\nEnd Class\n"),
    ("greet.erl", "erlang", "-module(greet).\n-export([hi/0]).\nhi() -> ok.\n"),
    ("a.sol", "solidity", "pragma solidity ^0.8.0;\ncontract Greeter { function greet() public {} }\n"),
    ("a.tf", "terraform", "resource \"aws_s3_bucket\" \"b\" {\n  bucket = \"x\"\n}\n"),
    ("a.nix", "nix", "{ greet = x: x; }\n"),
];

#[test]
fn every_language_sample_is_indexed_with_symbols() {
    let dir = tempfile::tempdir().unwrap();
    for (name, _, source) in SAMPLES {
        std::fs::write(dir.path().join(name), source).unwrap();
    }
    let init = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(["init", "."])
        .current_dir(dir.path())
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("DO_NOT_TRACK", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let root = dir.path().to_string_lossy().into_owned();
    let graph = CodeGraph::open(
        &root,
        OpenOptions {
            read_only: true,
            ..Default::default()
        },
    )
    .unwrap();
    let languages: HashMap<String, String> = graph
        .get_files()
        .unwrap()
        .into_iter()
        .map(|file| (file.path, file.language.as_str().to_string()))
        .collect();
    let mut failures = Vec::new();
    for (name, language, _) in SAMPLES {
        let stored = languages.get(*name).map(String::as_str);
        let symbols = graph
            .store()
            .get_nodes_by_file(name)
            .unwrap()
            .iter()
            .filter(|node| node.kind != NodeKind::File)
            .count();
        if stored != Some(*language) || symbols == 0 {
            failures.push(format!(
                "{name}: stored as {stored:?} with {symbols} symbol(s), expected {language}"
            ));
        }
    }
    graph.close();
    assert!(
        failures.is_empty(),
        "{} of {} samples failed:\n{}",
        failures.len(),
        SAMPLES.len(),
        failures.join("\n")
    );
}
