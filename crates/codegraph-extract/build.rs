//! Compiles the vendored tree-sitter grammars that have no usable crate.
//!
//! The C sources live in this crate's `grammars/`, moved unchanged from the napi kernel's
//! `codegraph-kernel/grammars/`. Revision and sha provenance for each is recorded in
//! `codegraph-kernel/build.rs` and `docs/design/rust-kernel-migration-plan.md`, except kotlin:
//! it is fwcd main@d6af96d (upstream 69bbb389), recorded in `docs/grammars/tree-sitter-kotlin.md`;
//! `codegraph-kernel/build.rs` still describes the 0.3.8 sources it replaced.

use std::path::PathBuf;

fn compile(root: &PathBuf, name: &str, c11: bool, silence_unused_function: bool) {
    let dir = root.join(name);
    let mut c = cc::Build::new();
    if c11 {
        c.std("c11");
    }
    c.include(&dir);
    c.file(dir.join("parser.c"));
    // A grammar without external tokens (solidity) ships no scanner.
    let scanner = dir.join("scanner.c");
    if scanner.exists() {
        c.file(scanner);
    }
    c.flag_if_supported("-Wno-unused-parameter");
    c.flag_if_supported("-Wno-unused-but-set-variable");
    c.flag_if_supported("-Wno-trigraphs");
    // Warnings in upstream scanner code that we vendor unchanged: scala's `array_pop` macro
    // (unused-value) and swift's `ws_result` (maybe-uninitialized).
    c.flag_if_supported("-Wno-unused-value");
    c.flag_if_supported("-Wno-maybe-uninitialized");
    if silence_unused_function {
        c.flag_if_supported("-Wno-unused-function");
    }
    c.flag_if_supported("-utf-8"); // msvc
    c.compile(&format!("tree-sitter-{name}"));
    println!("cargo:rerun-if-changed={}", dir.display());
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let root = manifest.join("grammars");
    // kotlin: fwcd main@d6af96d, unpatched (upstream 69bbb389); its scanner has a
    // `_Static_assert`, which MSVC accepts only from /std:c11. lua: v0.4.1; scala: v0.26.2;
    // dart: UserNobody14 d4d8f3e; swift: crate 0.7.4 src/ (upstream 7efa65b6) with
    // docs/grammars/tree-sitter-swift.patch on its scanner.
    compile(&root, "kotlin", true, false);
    compile(&root, "lua", false, false);
    compile(&root, "scala", false, false);
    compile(&root, "dart", false, true);
    compile(&root, "swift", true, false);
    // nix: nix-community 3d0173d regenerated with tree-sitter-cli 0.25.10 (ABI 15).
    compile(&root, "nix", false, false);
    // solidity: JoranHonig b239a95 src/ as published (ABI 14) — the commit tree-sitter-wasms 0.1.13 built.
    compile(&root, "solidity", false, false);
    // objc: amaanq tree-sitter-objc 2.1.0 src/ (ABI 14, no scanner) — the npm release
    // tree-sitter-wasms 0.1.13 built its objc wasm from; parser.c is sha-identical in the npm and
    // crates.io tarballs. Native, because that wasm's old `dylink` section can't be loaded.
    compile(&root, "objc", false, false);
    // ruby: the tree-sitter-ruby 0.23.1 crate tarball's src/ (ABI 14, parser.c and headers byte for
    // byte), with scanner.c from tree-sitter/tree-sitter-ruby ad907a69 ("scanner: fix heredoc
    // serialization buffer overflows", in no release yet): an open heredoc's word length is saved
    // in four bytes, not one, so a word of 256 characters or more no longer aborts the process.
    // The scanner diff from the tarball is docs/grammars/tree-sitter-ruby.patch; hashes and rebuild
    // steps in docs/grammars/tree-sitter-ruby.md. c11 as the crate's own bindings build it.
    compile(&root, "ruby", true, false);
    compile_scripts(&root);
    deflate_wasm_grammars(&manifest);
}

/// JavaScript 0.25.0, and TypeScript 0.23.2 with its TSX, each with the syntax its newest release cannot read; what
/// changed and how to rebuild them is in docs/grammars/tree-sitter-{javascript,typescript}.md. @param root: the grammars' folder.
fn compile_scripts(root: &PathBuf) {
    for name in ["javascript", "typescript", "tsx"] {
        compile(root, name, true, true);
    }
}

/// The grammars the engine loads from `.wasm` files kept in this crate's `wasm/` (see
/// src/wasm_grammars.rs), deflated into OUT_DIR so the binary embeds them small: COBOL's 16 MB
/// table is under 1 MB deflated.
fn deflate_wasm_grammars(manifest: &std::path::Path) {
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let shipped = manifest.join("wasm");
    for (dir, file) in [
        (&shipped, "tree-sitter-arkts.wasm"),
        (&shipped, "tree-sitter-pascal.wasm"),
        (&shipped, "tree-sitter-vbnet.wasm"),
        (&shipped, "tree-sitter-cobol.wasm"),
        (&shipped, "tree-sitter-erlang.wasm"),
        (&shipped, "tree-sitter-terraform.wasm"),
        (&shipped, "tree-sitter-cfml.wasm"),
        (&shipped, "tree-sitter-cfscript.wasm"),
        (&shipped, "tree-sitter-cfquery.wasm"),
    ] {
        let path = dir.join(file);
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        let packed = miniz_oxide::deflate::compress_to_vec(&bytes, 9);
        std::fs::write(out.join(format!("{file}.deflate")), packed).unwrap();
    }
}
