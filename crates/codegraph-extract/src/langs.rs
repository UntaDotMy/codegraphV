//! Grammar registry: codegraph `Language` string → native tree-sitter grammar.
//!
//! Mirrors the wasm side's `WASM_GRAMMAR_FILES` mapping (src/extraction/
//! grammars.ts): `tsx` and `jsx` reuse another language's grammar exactly the
//! way the wasm map does. The kernel-grammar-parity test asserts each entry is
//! built from the SAME grammar revision as the vendored wasm — bump the crate
//! and the wasm together.
//!
//! (R1 shipped a generic `.scm`-query emitter here; R2 replaced it with the
//! bespoke per-language walker — see tsjs/ and the migration plan §3a — because
//! extraction parity needs logic queries can't express. New languages add a
//! grammar entry + a walker module.)

use tree_sitter::Language;

// Vendored kotlin grammar, fwcd main@d6af96d (build.rs-compiled C — no crate carries it;
// see docs/grammars/tree-sitter-kotlin.md and the kotlin checklist §Grammar prep).
extern "C" {
    fn tree_sitter_kotlin() -> *const ();
}
// Vendored lua grammar (build.rs-compiled C — the wasm's v0.4.1 revision is
// not on crates.io; see grammars/lua and the lua-luau checklist).
extern "C" {
    fn tree_sitter_lua() -> *const ();
}
// Vendored ruby grammar (build.rs-compiled C — the 0.23.1 crate's sources with the
// heredoc-length scanner fix from upstream ad907a69; see grammars/ruby and build.rs).
extern "C" {
    fn tree_sitter_ruby() -> *const ();
}
// Vendored scala grammar (build.rs-compiled C — the wasm and these sources are
// the v0.26.2 release; see grammars/scala and the scala checklist).
extern "C" {
    fn tree_sitter_scala() -> *const ();
}
// Vendored dart grammar (build.rs-compiled C — UserNobody14 d4d8f3e; the
// crates.io crate is a different-lineage fork; see grammars/dart).
extern "C" {
    fn tree_sitter_dart() -> *const ();
}
// Vendored swift grammar (build.rs-compiled C — crate 0.7.4's src/ with the
// scanner patch in docs/grammars/tree-sitter-swift.patch; see grammars/swift
// and docs/grammars/tree-sitter-swift.md).
extern "C" {
    fn tree_sitter_swift() -> *const ();
}
// Vendored nix grammar (build.rs-compiled C — nix-community 3d0173d regenerated
// with tree-sitter-cli 0.25.10, the build the vendored wasm came from).
extern "C" {
    fn tree_sitter_nix() -> *const ();
    // JoranHonig/tree-sitter-solidity b239a95, src/ as published (ABI 14).
    fn tree_sitter_solidity() -> *const ();
    // amaanq/tree-sitter-objc 2.1.0, src/ as published (ABI 14) — what tree-sitter-wasms 0.1.13 built.
    fn tree_sitter_objc() -> *const ();
}
extern "C" {
    /// 0.25.0 with the ES2025 syntax it cannot read (docs/grammars/tree-sitter-javascript.md).
    fn tree_sitter_javascript() -> *const ();
}
extern "C" {
    /// 0.23.2 with the TypeScript 4.7 to 5.9 it cannot read (docs/grammars/tree-sitter-typescript.md).
    fn tree_sitter_typescript() -> *const ();
    /// The same grammar with JSX.
    fn tree_sitter_tsx() -> *const ();
}

/// Languages this kernel binary can extract (reported by contractInfo;
/// TS-side routing policy decides what actually routes).
pub const LANGUAGES: [&str; 32] = [
    "typescript", "tsx", "javascript", "jsx", "java", "python", "go", "c", "cpp", "rust",
    "csharp", "ruby", "php", "swift", "kotlin", "r", "lua", "luau", "scala", "dart",
    "nix", "solidity", "erlang", "terraform", "cobol", "arkts", "objc", "vbnet", "pascal",
    "cfml", "cfscript", "cfquery",
];

/// A language's grammar; none when it has none. @param language: the language's name.
pub fn grammar_for(language: &str) -> Option<Language> {
    match language {
        "typescript" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_typescript) }.into())
        }
        "tsx" => Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_tsx) }.into()),
        "javascript" | "jsx" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_javascript) }.into())
        }
        "java" => Some(tree_sitter_java::LANGUAGE.into()),
        "python" => Some(tree_sitter_python::LANGUAGE.into()),
        "go" => Some(tree_sitter_go::LANGUAGE.into()),
        // `.metal`/`.cu`/`.cuh` map to language 'cpp' at detectLanguage, so the
        // dialects ride this grammar too (their blanking pre-passes stay
        // TS-side — the route point applies preParse before the kernel call).
        "c" => Some(tree_sitter_c::LANGUAGE.into()),
        "cpp" => Some(tree_sitter_cpp::LANGUAGE.into()),
        // R7b: v0.24.2, sha-matched with the vendored wasm (grammars.ts).
        "rust" => Some(tree_sitter_rust::LANGUAGE.into()),
        // R7b: 0.23.5, table-identical to the vendored ABI-15 wasm (#717;
        // verified against the crates.io tarball — csharp checklist header).
        "csharp" => Some(tree_sitter_c_sharp::LANGUAGE.into()),
        // v0.23.1's parser.c with the heredoc scanner fix (grammars/ruby, build.rs).
        "ruby" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_ruby) }.into())
        }
        // R7b: v0.24.2, the full HTML-interleaving variant — LANGUAGE_PHP,
        // NEVER LANGUAGE_PHP_ONLY (which errors on leading HTML).
        "php" => Some(tree_sitter_php::LANGUAGE_PHP.into()),
        // R7b: crate 0.7.4's src/ (upstream 7efa65b6, #3212), compiled in
        // build.rs with docs/grammars/tree-sitter-swift.patch. The TS
        // reference's wasm here is still the 0.7.3 build.
        "swift" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_swift) }.into())
        }
        // R7b: fwcd 0.3.8, vendored C compiled in build.rs (crate unusable).
        "kotlin" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_kotlin) }.into())
        }
        // R7b batch 4: crate =1.2.0, sha-identical to the r-lib v1.2.0 tag
        // the vendored wasm was built from (r checklist §Grammar prep).
        "r" => Some(tree_sitter_r::LANGUAGE.into()),
        // R7b batch 4: v0.4.1 vendored C compiled in build.rs (revision not
        // on crates.io — the wasm is the v0.4.1 tag, table-identical).
        "lua" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_lua) }.into())
        }
        // R7b batch 4: crate =1.2.0, sha-identical to the v1.2.0 tag the
        // vendored wasm was built from (lua-luau checklist §Grammar prep).
        "luau" => Some(tree_sitter_luau::LANGUAGE.into()),
        // R7b batch 4: vendored C compiled in build.rs, now the v0.26.2
        // release (#1823), kept byte-identical with the vendored wasm.
        "scala" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_scala) }.into())
        }
        // R7b batch 4: UserNobody14 d4d8f3e vendored C compiled in build.rs
        // (same commit as the byte-copied tree-sitter-wasms 0.1.13 artifact).
        "dart" => {
            Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_dart) }.into())
        }
        "nix" => Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_nix) }.into()),
        "solidity" => Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_solidity) }.into()),
        "objc" => Some(unsafe { tree_sitter_language::LanguageFn::from_raw(tree_sitter_objc) }.into()),
        // arkts, pascal, vbnet, cobol, erlang, terraform and the CFML grammars: the
        // TypeScript engine's own .wasm files (wasm_grammars.rs).
        other => crate::wasm_grammars::grammar(other),
    }
}
