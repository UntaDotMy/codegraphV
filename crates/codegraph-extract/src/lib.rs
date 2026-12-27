//! Tree-sitter extraction, the port of `src/extraction/*`: each per-language walker (`tsjs`, `python`, `java`, …) parses a file with its grammar and writes the file's nodes,
//! edges and unresolved references into the flat tables of `buffers`, which `decode` turns into the `codegraph_types::ExtractionResult` the rest of the engine consumes.

#![deny(clippy::all)]

/// First statement of every recursive walker function (see stack.rs, #1581):
/// once the stack pointer is inside the red zone, stop descending — the
/// latched flag makes `stack::run_guarded` discard the walk and report the file
/// as too deeply nested. `Default::default()` covers every walker return type
/// in use (`()`, `bool`, `Option<_>`, `String`); a hook returning `false` just
/// sends its caller down the generic child walk, whose own guard returns at once.
macro_rules! stack_guard {
    () => {
        if $crate::stack::exhausted() {
            return ::core::default::Default::default();
        }
    };
}

mod buffers;
pub mod commonjs;
/// Kept at this path for the resolver, which imports
/// `codegraph_extract::strip_comments`; the implementation lives in
/// `codegraph-text` so query-time crates can share it without the parser.
pub use codegraph_text as strip_comments;
mod ccpp;
mod cfml;
pub mod cfnptr;
mod csharp;
mod dart;
mod decode;
mod docstring;
mod go;
mod ids;
mod java;
mod kotlin;
pub mod languages;
mod langs;
mod lua;
mod nix;
mod solidity;
mod php;
mod preparse;
mod python;
mod rlang;
mod ruby;
pub mod rust;
mod rustlang;
mod scala;
pub mod sfc;
pub mod scan;
mod stack;
mod source;
pub mod templates;
pub mod ts;
pub mod declared;
pub mod shape;
pub mod jsdoc;
pub mod pyast;
pub mod pyshape;
pub mod rsshape;
pub mod table;
pub mod tsast;
mod swift;
mod textutil;
pub use textutil::mask_js_noncode;
mod tsjs;
use table::Table;
mod wasm_grammars;
mod erlang;
mod terraform;
mod cobol;
mod vbnet;
mod pascal;

pub use decode::decode_tables;
pub use pascal::is_system_name as is_pascal_system_name;
pub use preparse::rust_source_for_walk;
pub use preparse::jsx_reserved::{rename_reserved_jsx_names, JSX_RESERVED_WORDS};
pub use langs::{grammar_for, LANGUAGES as NATIVE_LANGUAGES};
pub use stack::{exhausted, with_error_tolerance};

use codegraph_types::{ExtractionError, ExtractionResult, Language, NodeKind, Severity};

/// Languages with a native walker.
pub fn has_native_walker(language: Language) -> bool {
    langs::LANGUAGES.contains(&language.as_str())
}

/// Extracts one file with its native walker. Errs with a `defer:` message only when error-tolerance is off and the tree has parse errors, or when the file nests deeper than the walker's stack allows.
/// @param file_path: the file; @param source: its text, already blanked by its language's `preParse` where there is one; @param language: its language.
pub fn extract_file(file_path: &str, source: &str, language: Language) -> Result<ExtractionResult, String> {
    let pre = pre_parse(file_path, source, language);
    let walk_source = walk_source_for(&pre, language);
    extract_file_with(file_path, &walk_source, source, language).map(|(result, _)| result)
}

/// The text a language's walker parses, given its `preParse` output. Rust's walker gets the
/// item-position macros blanked out, so the declarations inside them are seen (`rustmac.rs`);
/// every other walker parses the `preParse` text itself. `pre_parse` has no Rust arm, so this is
/// where Rust's one pre-parse pass lives.
fn walk_source_for(pre: &str, language: Language) -> String {
    if matches!(language, Language::Rust) {
        preparse::rust_source_for_walk(pre)
    } else {
        pre.to_string()
    }
}

/// [`extract_file`] with the file as written beside its pre-parsed `source`, for what is read as written: Pascal signatures and everything the JavaScript walker stores. With a script or a Python file comes its table, if that is of the file as written.
/// @param file_path: the file; @param source: its text to parse; @param as_written: its text; @param language: its language.
fn extract_file_with(file_path: &str, source: &str, as_written: &str, language: Language) -> Result<(ExtractionResult, Option<Table>), String> {
    let lang = language.as_str();
    let started = std::time::Instant::now();
    let out = stack::run_guarded(|| match lang {
        "java" => java::extract(file_path, source),
        "python" => python::extract(file_path, source),
        "go" => go::extract(file_path, source),
        "c" | "cpp" | "objc" => ccpp::extract(file_path, source, lang),
        "rust" => rustlang::extract_with_text(file_path, source, as_written),
        "csharp" => csharp::extract(file_path, source),
        "ruby" => ruby::extract(file_path, source),
        "php" => php::extract(file_path, source),
        "swift" => swift::extract(file_path, source),
        "kotlin" => kotlin::extract(file_path, source),
        "r" => rlang::extract(file_path, source),
        "lua" | "luau" => lua::extract(file_path, source, lang),
        "scala" => scala::extract(file_path, source),
        "dart" => dart::extract(file_path, source),
        "nix" => nix::extract(file_path, source),
        "solidity" => solidity::extract(file_path, source),
        "erlang" => erlang::extract(file_path, source),
        "terraform" => terraform::extract(file_path, source),
        "cobol" => cobol::extract(file_path, source),
        "vbnet" => vbnet::extract(file_path, source),
        "pascal" => pascal::extract(file_path, source, as_written),
        // JavaScript's preParse renames at the same length; the walker reads the file as written.
        "javascript" | "jsx" => tsjs::extract_with_text(file_path, source, as_written, lang),
        "typescript" | "tsx" | "arkts" | "cfscript" | "cfquery" => tsjs::extract(file_path, source, lang),
        other => Err(format!("no native walker for language {other}")),
    })?;
    let mut result = decode::decode_tables(&out, file_path, language)?;
    result.shape = out.table.as_ref().map(Table::shape).unwrap_or_default();
    result.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    warn_if_parse_left_nothing(&mut result, file_path);
    let is_as_written = matches!(language, Language::JavaScript | Language::Jsx) || source == as_written;
    Ok((result, out.table.filter(|_| is_as_written)))
}

/// `hasError` is routine for several grammars; warn only when no symbols
/// survived. (A re-export's import of its module is none: a barrel whose other
/// lines failed to parse has lost what it passes on.)
fn warn_if_parse_left_nothing(result: &mut ExtractionResult, file_path: &str) {
    let (tree_has_error, re_export_imports) = stack::parse_notes();
    let own_symbols = result.nodes.iter().filter(|n| n.kind != NodeKind::File).count() as i64 - i64::from(re_export_imports);
    if tree_has_error && own_symbols == 0 {
        result.errors.push(ExtractionError {
            message: format!(
                "{file_path}: parse produced no symbols (tree has errors) — the file is indexed but contributes nothing to the graph"
            ),
            file_path: None,
            line: None,
            column: None,
            severity: Severity::Warning,
            code: Some("parse_error".to_string()),
        });
    }
}

/// Extracts one source file for a language with a native walker: its offset-preserving `preParse` blanking, the walker, then the references read beside the tables (a CommonJS `require`).
/// @param file_path: the file; @param source: its text; @param language: its language.
pub fn extract_source(file_path: &str, source: &str, language: Language) -> Result<ExtractionResult, String> {
    extract_source_with_table(file_path, source, language).map(|(result, _)| result)
}

/// [`extract_source`], with the table of a script or a Python file. @param file_path: the file; @param source: its text; @param language: its language.
pub fn extract_source_with_table(file_path: &str, source: &str, language: Language) -> Result<(ExtractionResult, Option<Table>), String> {
    if matches!(language, Language::Svelte | Language::Astro | Language::Vue) {
        return Ok((sfc::extract_component(file_path, source, language), None));
    }
    match language {
        Language::Liquid => return Ok((templates::extract_liquid(file_path, source), None)),
        Language::Razor => return Ok((templates::extract_razor(file_path, source), None)),
        Language::Xml => return Ok((templates::extract_mybatis(file_path, source), None)),
        Language::Yaml | Language::Twig | Language::Properties => return Ok((ExtractionResult::default(), None)),
        Language::Pascal if matches!(codegraph_types::nodepath::extname(file_path).to_lowercase().as_str(), ".dfm" | ".fmx") => return Ok((templates::extract_dfm(file_path, source), None)),
        // CFML dialect-switches between the tag grammar and bare cfscript (CfmlExtractor); a
        // `.cfs` goes the same way so its unnamed component takes the file's name.
        Language::Cfml | Language::CfScript => return cfml::extract(file_path, source, language).map(|result| (result, None)),
        _ => {}
    }
    // An Objective-C++ file's C++ is read with the C++ grammar and the rest with
    // the Objective-C one (ccpp/objcpp_extract.rs), each pass as any file of its
    // language is read; none when it has no C++ in it, and it is read as
    // Objective-C alone, like a `.m` file.
    if language == Language::ObjC && codegraph_types::nodepath::extname(file_path).eq_ignore_ascii_case(".mm") {
        // @param text: the text; @param language: its language.
        let run = |text: &str, language: Language| {
            let pre = pre_parse(file_path, text, language);
            extract_file_with(file_path, &walk_source_for(&pre, language), text, language).map(|(result, _)| result)
        };
        if let Some(result) = ccpp::extract_objcpp(file_path, source, run) {
            return Ok((result, None));
        }
    }
    let pre = pre_parse(file_path, source, language);
    let walk_source = walk_source_for(&pre, language);
    let (mut result, script) = extract_file_with(file_path, &walk_source, source, language)?;
    if matches!(language, Language::TypeScript | Language::Tsx | Language::ArkTs) && pre != source && preparse::blanks_export_type_star(source) {
        restore_re_export_signatures(&mut result, source);
    }
    result.unresolved_references.extend(commonjs::commonjs_require_refs(file_path, source, language));
    // C++ methods the file's own macros define, read from the original source
    // after the walker so every file mints them (ccpp/macro_methods.rs).
    if language.as_str() == "cpp" {
        ccpp::append_cpp_macro_methods(&mut result, file_path, source, &pre);
    }
    Ok((result, script))
}

/// Each re-export import node's signature, read from `source` (the file as written) by the node's
/// span: a file whose `export type *` the preParse blanked keeps its statements as the file writes
/// them, `type` included (`restoreReExportSignatures`, #2474).
fn restore_re_export_signatures(result: &mut ExtractionResult, source: &str) {
    let mut line_starts: Option<Vec<usize>> = None;
    for node in result.nodes.iter_mut() {
        if node.kind != NodeKind::Import || !node.signature.as_deref().is_some_and(|s| s.starts_with("export")) {
            continue;
        }
        let starts = line_starts.get_or_insert_with(|| std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect());
        let line = |n: u32| (n as usize).checked_sub(1).and_then(|i| starts.get(i).copied());
        let (Some(ls), Some(le)) = (line(node.start_line), line(node.end_line)) else { continue };
        let start = ls + codegraph_types::jscompat::utf16_byte_index(&source[ls..], node.start_column as usize);
        let end = le + codegraph_types::jscompat::utf16_byte_index(&source[le..], node.end_column as usize);
        node.signature = Some(codegraph_types::jscompat::js_trim(source.get(start..end.max(start)).unwrap_or("")).to_string());
    }
}

pub use preparse::{enable_stage_timing as enable_preparse_stage_timing, mask_cpp_raw_strings_source, pre_parse, stage_timings as preparse_stage_timings};
