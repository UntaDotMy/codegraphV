//! Language detection — port of the extension map and `detectLanguage` family in
//! `src/extraction/grammars.ts`.
//!
//! JavaScript regexes are rewritten with explicit ASCII classes (`\w` is
//! ASCII-only in JS, Unicode in the `regex` crate) and the ECMAScript space set
//! (`jscompat::JS_SPACE_CLASS`) wherever the original relied on `\s`.

use codegraph_types::jscompat::{utf16_prefix, JS_SPACE_CLASS};
use codegraph_types::Language;
use regex::Regex;
use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

/// File extension (lower-cased, with the dot) → language.
const EXTENSIONS: &[(&str, &str)] = &[
    (".ts", "typescript"),
    (".tsx", "tsx"),
    // ESM/CJS TypeScript module extensions — parsed as TS (no JSX). (#366)
    (".mts", "typescript"),
    (".cts", "typescript"),
    // ArkTS (HarmonyOS / OpenHarmony) — a TypeScript superset with declarative UI. (#648)
    (".ets", "arkts"),
    (".js", "javascript"),
    (".mjs", "javascript"),
    (".cjs", "javascript"),
    // SAP HANA XS Classic server-side JavaScript. (#556)
    (".xsjs", "javascript"),
    (".xsjslib", "javascript"),
    (".jsx", "jsx"),
    (".py", "python"),
    (".pyw", "python"),
    (".go", "go"),
    (".rs", "rust"),
    (".java", "java"),
    (".c", "c"),
    (".h", "c"), // Could also be C++, defaulting to C
    (".cpp", "cpp"),
    (".cc", "cpp"),
    (".cxx", "cpp"),
    (".hpp", "cpp"),
    (".hxx", "cpp"),
    (".cs", "csharp"),
    // ASP.NET Razor / Blazor markup — custom RazorExtractor.
    (".cshtml", "razor"),
    (".razor", "razor"),
    (".php", "php"),
    // Drupal-specific PHP file extensions
    (".module", "php"),
    (".install", "php"),
    (".theme", "php"),
    (".inc", "php"),
    // YAML (Drupal routing files; no symbol extraction, file-level tracking only)
    (".yml", "yaml"),
    (".yaml", "yaml"),
    // Twig templates (file-level tracking only, no symbol extraction)
    (".twig", "twig"),
    (".rb", "ruby"),
    (".rake", "ruby"),
    (".swift", "swift"),
    (".kt", "kotlin"),
    (".kts", "kotlin"),
    (".dart", "dart"),
    (".liquid", "liquid"),
    (".svelte", "svelte"),
    (".vue", "vue"),
    (".astro", "astro"),
    (".r", "r"),
    (".pas", "pascal"),
    (".dpr", "pascal"),
    (".dpk", "pascal"),
    (".lpr", "pascal"),
    (".dfm", "pascal"),
    (".fmx", "pascal"),
    (".scala", "scala"),
    (".sc", "scala"),
    (".lua", "lua"),
    (".luau", "luau"),
    (".m", "objc"),
    (".mm", "objc"),
    (".sol", "solidity"),
    // CFML: .cfc/.cfm parse with the tag-aware `cfml` grammar; .cfs is pure CFScript.
    (".cfc", "cfml"),
    (".cfm", "cfml"),
    (".cfs", "cfscript"),
    // Metal Shading Language ≈ C++14 (#1121); CUDA ≈ C++ plus execution-space specifiers (#387).
    (".metal", "cpp"),
    (".cu", "cpp"),
    (".cuh", "cpp"),
    (".nix", "nix"),
    // XML: file-level tracking; the MyBatis extractor emits SQL-statement nodes.
    (".xml", "xml"),
    // COBOL: programs (.cbl/.cob) and copybooks (.cpy).
    (".cbl", "cobol"),
    (".cob", "cobol"),
    (".cobol", "cobol"),
    (".cpy", "cobol"),
    (".vb", "vbnet"),
    // Erlang: modules (.erl), header files (.hrl), escripts.
    (".erl", "erlang"),
    (".hrl", "erlang"),
    (".escript", "erlang"),
    // Spring config: `application.properties` / `application-*.properties`.
    (".properties", "properties"),
    // Terraform / OpenTofu / HCL config.
    (".tf", "terraform"),
    (".tfvars", "terraform"),
    (".tofu", "terraform"),
];

static EXTENSION_MAP: LazyLock<HashMap<&'static str, Language>> = LazyLock::new(|| {
    EXTENSIONS.iter().map(|(ext, lang)| (*ext, Language::parse(lang).expect("language in EXTENSIONS"))).collect()
});

/// The language an extension maps to, if any (the built-in map only).
pub fn language_for_extension(ext: &str) -> Option<Language> {
    EXTENSION_MAP.get(ext).copied()
}

/// All built-in extensions.
pub fn known_extensions() -> impl Iterator<Item = &'static str> {
    EXTENSIONS.iter().map(|(e, _)| *e)
}

const MPEG_TS_PACKET_SIZE: usize = 188;
const MPEG_TS_SYNC_BYTE: u8 = 0x47;
const MPEG_TS_MIN_PACKETS: usize = 16;
/// How many bytes of a file's head [`is_mpeg_transport_stream`] needs.
pub const MPEG_TS_SNIFF_BYTES: usize = MPEG_TS_PACKET_SIZE * MPEG_TS_MIN_PACKETS;

/// Whether these leading bytes are an MPEG transport stream — the other thing a
/// `.ts` file can be (#1910). The sync byte must sit at every packet boundary of
/// the first 16 packets, and the head must be binary (≥ 1/64 control bytes).
pub fn is_mpeg_transport_stream(head: &[u8]) -> bool {
    let last_sync = MPEG_TS_PACKET_SIZE * (MPEG_TS_MIN_PACKETS - 1);
    if head.len() <= last_sync {
        return false;
    }
    let mut off = 0;
    while off <= last_sync {
        if head[off] != MPEG_TS_SYNC_BYTE {
            return false;
        }
        off += MPEG_TS_PACKET_SIZE;
    }
    // Tab, newline, vertical tab, form feed and carriage return are text.
    let control = head.iter().filter(|&&b| b < 0x20 && !(0x09..=0x0d).contains(&b)).count();
    control as f64 >= head.len() as f64 * (1.0 / 64.0)
}

/// Whether `file_path` carries the one extension MPEG-TS shares with a language.
pub fn has_mpeg_ts_extension(file_path: &str) -> bool {
    file_path.len() > 3 && file_path.is_char_boundary(file_path.len() - 3) && file_path[file_path.len() - 3..].eq_ignore_ascii_case(".ts")
}

/// Play Framework routes file: the extensionless `conf/routes` (and `conf/*.routes`).
pub fn is_play_routes_file(file_path: &str) -> bool {
    file_path == "conf/routes" || file_path.ends_with("/conf/routes") || file_path.ends_with(".routes")
}

/// OTP application resource file: `<app>.app.src` or its compiled `<app>.app`.
pub fn is_erlang_app_file(file_path: &str) -> bool {
    let lower = file_path.to_ascii_lowercase();
    lower.ends_with(".app") || lower.ends_with(".app.src")
}

const SHOPIFY_THEME_MARKERS: [&str; 2] = ["layout/theme.liquid", "config/settings_schema.json"];

static SHOPIFY_TEMPLATE_FOLDERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(templates|sections)$").unwrap());
static SHOPIFY_JSON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)(^|/)(templates|sections)/.+\.json$").unwrap());

/// The root of the Shopify theme `file_path` is in, when one of its parent theme
/// folders sits beside a theme marker. Project-relative, `/`-separated, `""` for
/// the project root.
pub fn shopify_theme_root(file_path: &str, exists: &dyn Fn(&str) -> bool, folders: &Regex) -> Option<String> {
    let segments: Vec<&str> = file_path.split('/').collect();
    if segments.len() < 2 {
        return None;
    }
    for i in (0..=segments.len() - 2).rev() {
        if !folders.is_match(segments[i]) {
            continue;
        }
        let theme_dir = segments[..i].join("/");
        let found = SHOPIFY_THEME_MARKERS.iter().any(|marker| {
            if theme_dir.is_empty() {
                exists(marker)
            } else {
                exists(&format!("{theme_dir}/{marker}"))
            }
        });
        if found {
            return Some(theme_dir);
        }
    }
    None
}

/// Shopify OS 2.0 JSON template (`templates/*.json`) or section group — only
/// inside a Shopify theme, and only with a project root to look for the theme in.
pub fn is_shopify_liquid_json(file_path: &str, root_dir: Option<&Path>) -> bool {
    let Some(root) = root_dir else { return false };
    if !SHOPIFY_JSON.is_match(file_path) {
        return false;
    }
    let exists = |rel: &str| root.join(rel).exists();
    shopify_theme_root(file_path, &exists, &SHOPIFY_TEMPLATE_FOLDERS).is_some()
}

/// Whether a file is one CodeGraph can parse, based purely on its extension —
/// the single source of truth for "should we index this file".
pub fn is_source_file(file_path: &str, overrides: Option<&HashMap<String, Language>>, root_dir: Option<&Path>) -> bool {
    if is_play_routes_file(file_path) || is_shopify_liquid_json(file_path, root_dir) || is_erlang_app_file(file_path) {
        return true;
    }
    let Some(dot) = file_path.rfind('.') else { return false };
    let ext = file_path[dot..].to_lowercase();
    EXTENSION_MAP.contains_key(ext.as_str()) || overrides.is_some_and(|o| o.contains_key(&ext))
}

/// A PHP open tag: `<?php` in any case, or the short echo `<?=` (never `<?xml`).
static PHP_OPEN_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<\?(?:php|=)").unwrap());

// Building blocks for the Pascal line shapes below. A line start allows
// indentation and the BOM Windows editors write.
const W: &str = "[A-Za-z0-9_]";
fn pas_name() -> String {
    format!(r"[a-z_]{W}*(?:<[^>\n]*>)?")
}
fn pas_qname() -> String {
    format!(r"[a-z_][{W_INNER}.]*(?:<[^>\n]*>)?", W_INNER = "A-Za-z0-9_")
}
fn pas_comment() -> String {
    r"(?:\/\/[^\n]*|\{[^$}\n][^}\n]*\}[ \t]*)?".to_string()
}
fn pas_section_break() -> String {
    let c = pas_comment();
    format!(r"[ \t]*{c}(?:\r?\n[ \t]*{c})+")
}
fn pascal_line(shape: &str) -> Regex {
    // `R`: CRLF mode, so `$` ends a line before `\r\n` as JavaScript's multiline `$` does.
    Regex::new(&format!(r"(?imR)^[ \t\u{{FEFF}}]*{shape}")).expect("pascal include signal")
}

static PASCAL_INCLUDE_SIGNALS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    let name = pas_name();
    let qname = pas_qname();
    let brk = pas_section_break();
    let s = format!("[{JS_SPACE_CLASS}]");
    vec![
        // A compiler directive, a bare `{$ELSE}` / `{$ENDIF}` / `{$IFEND}`, a switch
        // (`{$R-}`), or Lazarus's `{%MainUnit x.pp}` line.
        pascal_line(&format!(
            r"\{{(?:\$(?:[a-z]{W}*[ \t]+[^{JS_SPACE_CLASS}}}]|(?:else|endif|ifend)[ \t]*\}}|[a-z][+-][,}}])|%MainUnit\b)"
        )),
        // A routine header, closed by `;`.
        pascal_line(&format!(
            r"(?:class[ \t]+)?(?:(?:procedure|constructor|destructor)[ \t]+{qname}[ \t]*(?:\([^()]*\)[ \t]*)?|function[ \t]+{qname}[ \t]*(?:(?:\([^()]*\)[ \t]*)?:[ \t]*[A-Za-z0-9_.]+(?:<[^>\n]*>)?[ \t]*)?);"
        )),
        // `unit Foo;` and a `uses A, B;` clause.
        pascal_line(r"unit[ \t]+[a-z_][A-Za-z0-9_.]*[ \t]*;"),
        pascal_line(&format!(
            r"uses{s}+[a-z_][A-Za-z0-9_.]*(?:{s}*,{s}*[a-z_][A-Za-z0-9_.]*)*{s}*;"
        )),
        // A `const` section, then `X = …` / `X: T = …`; or a typed constant on one line.
        pascal_line(&format!(
            r"(?:const|resourcestring)(?:{brk}[a-z_]{W}*[ \t]*(?::[^=;:\n]+)?=|[ \t]+[a-z_]{W}*[ \t]*:[^=;:\n]+=)"
        )),
        // A `var` section: `G, H: Integer;`, on the keyword's line or below it.
        pascal_line(&format!(
            r"(?:var|threadvar)(?:{brk}|[ \t]+)[a-z_]{W}*(?:[ \t]*,[ \t]*[a-z_]{W}*)*[ \t]*:(?:;|[^:;\n][^;\n]*;)"
        )),
        // A `type` section, then `TFoo =`; or `type TFoo = class…` on one line.
        pascal_line(&format!(
            r"type(?:{brk}{name}[ \t]*=|[ \t]+{name}[ \t]*=[ \t]*(?:packed[ \t]+)?(?:class|record|object|interface|dispinterface|set[ \t]+of|array|reference[ \t]+to|procedure|function)\b)"
        )),
    ]
});

static PASCAL_BEGIN: LazyLock<Regex> = LazyLock::new(|| pascal_line(r"begin\b"));
static PASCAL_END: LazyLock<Regex> = LazyLock::new(|| pascal_line(r"end[ \t]*[;.][ \t]*$"));

/// Whether an `.inc` file is a Pascal include rather than a PHP one (#2279).
fn looks_like_pascal_include(source: &str) -> bool {
    if PHP_OPEN_TAG.is_match(source) {
        return false;
    }
    if PASCAL_INCLUDE_SIGNALS.iter().any(|re| re.is_match(source)) {
        return true;
    }
    PASCAL_BEGIN.is_match(source) && PASCAL_END.is_match(source)
}

static FLAG_LEAD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"^(?:[{JS_SPACE_CLASS}]*(?://[^\n]*|/\*(?s:.*?)\*/))*")).unwrap()
});
static FLAG_PRAGMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@flow\b").unwrap());
static NOFLOW_PRAGMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@noflow\b").unwrap());

/// Whether a JavaScript file's leading comments carry Flow's `@flow` pragma
/// (and not `@noflow`).
pub fn has_flow_pragma(source: &str) -> bool {
    let head = utf16_prefix(source, 4096);
    // `replace(/^#![^\n]*\n/, '')`
    let head = match head.strip_prefix("#!").and_then(|rest| rest.find('\n').map(|i| &rest[i + 1..])) {
        Some(rest) => rest,
        None => head,
    };
    let lead = FLAG_LEAD.find(head).map(|m| m.as_str()).unwrap_or("");
    FLAG_PRAGMA.is_match(lead) && !NOFLOW_PRAGMA.is_match(lead)
}

/// A class/struct BASE CLAUSE — never valid C.
static CPP_BASE_CLAUSE: LazyLock<Regex> = LazyLock::new(|| {
    let s = format!("[{JS_SPACE_CLASS}]");
    Regex::new(&format!(
        r"\b(?:class|struct){s}+[A-Za-z0-9_]+{s}*(?:final{s}*)?:{s}*(?:(?:public|protected|private|virtual){s}+)*[A-Za-z_][A-Za-z0-9_:]*(?:{s}*<[^{{}};]*>)?{s}*[{{,]"
    ))
    .unwrap()
});
static C_COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/\*(?s:.*?)\*/|//[^\n]*").unwrap());

static CPP_SIGNALS: LazyLock<Regex> = LazyLock::new(|| {
    let s = format!("[{JS_SPACE_CLASS}]");
    Regex::new(&format!(
        r"\bnamespace\b|\bclass{s}+[A-Za-z0-9_]+{s}*[:{{]|\b(?:class|struct){s}+[A-Z][A-Z0-9_]+{s}+[A-Za-z0-9_]+{s}*(?:final{s}*)?[:{{]|\btemplate{s}*<|\b(?:public|private|protected){s}*:|\bvirtual\b|\busing{s}+(?:namespace\b|[A-Za-z0-9_]+{s}*=)"
    ))
    .unwrap()
});

/// Heuristic: does a `.h` file contain C++ constructs? The first ~8 KB is checked
/// for patterns unique to C++; the whole source is then scanned for a class/struct
/// base clause (#1592).
fn looks_like_cpp(source: &str) -> bool {
    let sample = utf16_prefix(source, 8192);
    if CPP_SIGNALS.is_match(sample) {
        return true;
    }
    CPP_BASE_CLAUSE.is_match(&C_COMMENT.replace_all(source, " "))
}

static OBJC_SIGNALS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@(?:interface|implementation|protocol|synthesize)\b").unwrap());

// -- Declaration-only C++ headers (upstream c12cf610, #3397) ------------------------------------
// The patterns are JavaScript regexes (lookaheads, JS `\w`/`\s`), so they run on codegraph_jsre.

/// A possibly scoped name: `qstring`, `std::string`. Written without spaces or a leading `::`, so a
/// run of names splits into tokens one way only — with either, `a :: b :: c …` splits
/// combinatorially and the scan never ends.
const CPP_ID: &str = r"[A-Za-z_]\w*";
fn cpp_qid() -> String {
    format!(r"{CPP_ID}(?:::{CPP_ID})*")
}
/// A template argument list of type-like tokens, nested one level: `<IDiaDataSource>`,
/// `<std::string, int>`, `<std::vector<int>>`. No operators but `*` — a comparison chain such as
/// `a < b && c > d` can't be one.
const CPP_TEMPLATE_ARGS: &str = r"<[\w\s:*,]*(?:<[\w\s:*,]*>[\w\s:*,]*)*>";
/// Where a declaration can begin: the start of the code, or after the `;`, `{` or `}` that ends
/// what came before. A line that merely continues an expression (`return a +⏎ b * f(c & d);`)
/// never follows one.
const C_STATEMENT_START: &str = r"(?:^|[;{}])\s*";

/// `const T &` / `T const &` — a reference to const, anywhere. In C, `const` is followed by a type
/// and then a declarator, never by `&` (a cast's `)` or a pointer's `*` always comes between:
/// `(const char *)&x`).
static CPP_CONST_REF: LazyLock<codegraph_jsre::Re> = LazyLock::new(|| {
    codegraph_jsre::Re::new(
        &format!(
            r"\bconst\s+(?:(?:unsigned|signed|short|long|struct|union|enum|class|typename)\s+)*{}(?:{CPP_TEMPLATE_ARGS})?(?:\s*\*)*\s*&(?![&=])|\bconst\s*&(?![&=])",
            cpp_qid()
        ),
        "",
    )
});

/// A declaration whose type is a template instantiation, at the start of a declaration: `extern
/// CComPtr<IDiaDataSource> g_pDiaDataSource;`, `std::vector<int> &items();`. The `<` touches its
/// name, and a declarator name follows the `>` — `a < b > c;` is no C statement anyone writes.
static CPP_TEMPLATE_DECLARATION: LazyLock<codegraph_jsre::Re> = LazyLock::new(|| {
    codegraph_jsre::Re::new(
        &format!(
            r"{C_STATEMENT_START}(?:(?:extern|static|inline|const|volatile|typedef|constexpr|thread_local|mutable)\s+)*{}{CPP_TEMPLATE_ARGS}[\s*&]*(?:const\b[\s*&]*)?{CPP_ID}\s*[;=(\[{{]",
            cpp_qid()
        ),
        "",
    )
});

/// The head of a function declaration or definition: return-type tokens, then the declarator name
/// and its `(`, at the start of a declaration (`HRESULT GetPath(`, `static qstring
/// GetFileContext(`, `char *dup(`). Group 1 is the type tokens, group 2 the name.
static CPP_FUNCTION_HEAD: LazyLock<codegraph_jsre::Re> = LazyLock::new(|| {
    codegraph_jsre::Re::new(&format!(r"{C_STATEMENT_START}((?:{}(?:{CPP_TEMPLATE_ARGS})?[\s*&]+){{1,8}})({CPP_ID})\s*\(", cpp_qid()), "g")
});

/// Words of a statement, never of a declaration's type: `return f(a & b);`, `else g(x = 1);`,
/// mimalloc's `if mi_unlikely(p != NULL)`, or a statement macro with no `;` before the next line's
/// `return f(&x);`.
const C_STATEMENT_KEYWORDS: &[&str] =
    &["return", "else", "if", "while", "for", "switch", "do", "case", "default", "goto", "break", "continue", "sizeof", "asm", "__asm", "__asm__"];
/// Specifiers and qualifiers. A function head needs a type besides these, so a function-like macro
/// declaring something (`static DECLARE_BITMAP(map, 1 << N);`) is not one.
const C_DECL_SPECIFIERS: &[&str] = &[
    "extern", "static", "inline", "__inline", "__inline__", "const", "volatile", "register", "typedef", "restrict", "__restrict", "__extension__", "thread_local",
    "_Thread_local", "__thread", "constexpr",
];
/// Names that a `(` follows without being a function's: keywords, operators and builtins.
const C_NOT_FUNCTION_NAMES: &[&str] = &[
    "if", "while", "for", "switch", "return", "sizeof", "typeof", "__typeof", "__typeof__", "typeof_unqual", "_Alignof", "alignof", "__alignof__", "_Alignas",
    "alignas", "_Atomic", "_Generic", "_Static_assert", "static_assert", "__attribute", "__attribute__", "__declspec", "asm", "__asm", "__asm__", "volatile",
    "__volatile__", "decltype", "noexcept", "throw", "defined", "__builtin_offsetof", "__builtin_va_arg",
];

/// A code-only view of a header for `find_cpp_declaration_syntax`: each comment and string or
/// character literal becomes one space, and preprocessor directives — continuation lines included
/// — are dropped, so prose, a format string or a macro body (`#define MIN(a, b) ((a) < (b) ? …)`,
/// `#define REF(T) T &`) never reads as a declaration. One left-to-right pass over comments and
/// literals, so a `//` in a string or a quote in a comment can't open the other. A comment is one
/// space to the preprocessor too, so a block comment's newlines go with it. A backslash continues a
/// line before `\n` or `\r\n`.
fn c_declaration_view(source: &str) -> String {
    let noise = codegraph_jsre::re!(r#"\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(?:[^"\\\n]|\\(?:\r\n|[\s\S]))*"|'(?:[^'\\\n]|\\(?:\r\n|[\s\S]))*'"#, "g");
    let directive = codegraph_jsre::re!(r"^[ \t]*#(?:[^\\\n]|\\(?:\r\n|[\s\S]))*", "gm");
    directive.replace_all_str(&noise.replace_all_str(source, " "), "")
}

/// What a parameter list holds at its top level — outside nested parentheses and brackets, so an
/// array bound (`int a[N & M]`), an attribute or a function pointer's own parameters drop out.
/// `open` is the list's `(` (a byte offset). None when the list doesn't close within a few
/// thousand characters or runs into a `;`, `{` or `}` — no C parameter list holds one, and stopping
/// there means no stretch of the code is scanned twice — or when it holds none of the characters
/// `has_cpp_parameter_syntax` looks for: the common case, kept to one scan with no string built.
fn top_level_parameters(code: &str, open: usize) -> Option<String> {
    let bytes = code.as_bytes();
    let mut depth = 0;
    let mut nested = false;
    let mut close = None;
    let end = bytes.len().min(open + 4000);
    for (i, &ch) in bytes.iter().enumerate().take(end).skip(open + 1) {
        match ch {
            b';' | b'{' | b'}' => return None,
            b'(' | b'[' => {
                depth += 1;
                nested = true;
            }
            b')' | b']' => {
                if depth == 0 {
                    if ch != b')' {
                        return None;
                    }
                    close = Some(i);
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let mut params = code[open + 1..close?].to_string();
    if !params.contains(['&', '=', '<']) {
        return None;
    }
    // Innermost groups first, until none is left.
    while nested && params.contains(['(', '[']) {
        let flat = codegraph_jsre::re!(r"\([^()[\]]*\)|\[[^()[\]]*\]", "g").replace_all_str(&params, " ");
        if flat == params {
            return None;
        }
        params = flat;
    }
    Some(params)
}

/// Whether a function's top-level parameters use syntax only C++ has: a reference, a default
/// argument or a template-instantiated type. A C parameter is a declaration — specifiers and a
/// declarator — so none of these can appear in one.
fn has_cpp_parameter_syntax(params: &str) -> bool {
    // A reference declarator after its type, spaced the way references are and bitwise `&` isn't:
    // `bstr_t& path`, `UInt64 &resPos`, `T*&`, unnamed `Foo&`. An address-of (`f(&x)`, `f(a,
    // &b)`) has no type before it, and an operand pair spaced evenly (`x & mask`, `x&mask`) is
    // left alone.
    static REFERENCE: LazyLock<codegraph_jsre::Re> =
        LazyLock::new(|| codegraph_jsre::Re::new(r"[\w>*]&(?=[\s,]|$)|[\w>*]\s+&(?=[A-Za-z_])|[\w>*]\s*&\s*(?:,|$)", ""));
    // A default argument: a type, a name, then `=` (`int depth = 0`, `qvector<qstring>* p = nullptr`).
    static DEFAULT_ARGUMENT: LazyLock<codegraph_jsre::Re> =
        LazyLock::new(|| codegraph_jsre::Re::new(&format!(r"(?:^|,)\s*(?:{}(?:{CPP_TEMPLATE_ARGS})?[\s*&]+)+{CPP_ID}\s*=(?!=)", cpp_qid()), ""));
    // A parameter of template-instantiated type: `qvector<qstring>* paths`, `const std::map<K, V> &m`.
    static TEMPLATE_PARAMETER: LazyLock<codegraph_jsre::Re> = LazyLock::new(|| {
        codegraph_jsre::Re::new(&format!(r"(?:^|,)\s*(?:(?:const|volatile|struct|class|typename|enum)\s+)*{}{CPP_TEMPLATE_ARGS}", cpp_qid()), "")
    });
    REFERENCE.is_match(params) || DEFAULT_ARGUMENT.is_match(params) || TEMPLATE_PARAMETER.is_match(params)
}

/// Heuristic: does a `.h` file declare something with syntax that only C++ has (upstream #3397)? A
/// declaration-only C++ header — free function prototypes and `extern` variables, no `class`,
/// `namespace` or `template` — gives `looks_like_cpp` nothing to see, so it went to the C grammar,
/// whose error recovery dropped every symbol. Returns the declaration that decides it, for tests
/// and diagnostics, or None.
///
/// Three shapes, read from a code-only view (`c_declaration_view`) of the whole file:
/// - a reference to const (`const qstring &name`);
/// - a declaration whose type is a template instantiation (`extern CComPtr<IDiaDataSource> g_p;`);
/// - a function whose parameters hold a reference, a default argument or a template type
///   (`HRESULT f(bstr_t& p, T *q = nullptr);`). The function head is held to what a C declaration
///   looks like, so a call or an expression can't stand in for one: it begins a declaration,
///   carries a type besides specifiers and qualifiers, and its name is neither a keyword (`if`,
///   `sizeof`, `__attribute__`) nor an ALL-CAPS macro (`static DEFINE_SPINLOCK(x);`).
///
/// An Objective-C header — an `#import`, or an `@` anywhere in its code (`@interface`, `@"…"`,
/// `@[…]`) — is left alone: its generics and block parameters look like C++, and
/// `looks_like_objc` only samples the head of the file. A C header that declares C++ this way in
/// an `#ifdef __cplusplus` section reads as C++, as one with a class or a template there already
/// does.
pub fn find_cpp_declaration_syntax(source: &str) -> Option<String> {
    if codegraph_jsre::re!(r"^[ \t]*#[ \t]*import\b", "m").is_match(source) {
        return None;
    }
    let code = c_declaration_view(source);
    if code.contains('@') {
        return None;
    }
    if let Some(m) = CPP_CONST_REF.find(&code) {
        return Some(m.as_str().trim().to_string());
    }
    let lead = |s: &str| s.strip_prefix([';', '{', '}']).unwrap_or(s).trim().to_string();
    if let Some(m) = CPP_TEMPLATE_DECLARATION.find(&code) {
        return Some(lead(m.as_str()));
    }
    for m in CPP_FUNCTION_HEAD.captures_iter(&code) {
        let (Some(whole), Some(name)) = (m.get(0), m.text(2)) else { continue };
        if C_NOT_FUNCTION_NAMES.contains(&name) || codegraph_jsre::re!(r"^_*[A-Z][A-Z0-9_]*$").is_match(name) {
            continue;
        }
        let types = codegraph_jsre::re!(r"<[^<>]*(?:<[^<>]*>[^<>]*)*>", "g").replace_all_str(m.text(1).unwrap_or(""), " ");
        let words: Vec<&str> = codegraph_jsre::re!(r"[A-Za-z_]\w*", "g").captures_iter(&types).filter_map(|w| w.text(0)).collect();
        if words.iter().any(|w| C_STATEMENT_KEYWORDS.contains(w)) || words.iter().all(|w| C_DECL_SPECIFIERS.contains(w)) {
            continue;
        }
        let open = whole.end() - 1;
        if let Some(params) = top_level_parameters(&code, open) {
            if has_cpp_parameter_syntax(&params) {
                return Some(format!("{}{params})", lead(whole.as_str())));
            }
        }
    }
    None
}

/// Heuristic: does a `.h` file contain Objective-C constructs?
fn looks_like_objc(source: &str) -> bool {
    OBJC_SIGNALS.is_match(utf16_prefix(source, 8192))
}

/// Detect a file's language from its path (and content, where the extension is
/// ambiguous).
///
/// `overrides` is the project's validated custom extension → language map (from
/// `codegraph.json`); its mappings take precedence over the built-ins.
/// `root_dir` is the project root `file_path` is relative to: a Shopify theme's
/// JSON templates are Liquid only with it.
pub fn detect_language(
    file_path: &str,
    source: Option<&str>,
    overrides: Option<&HashMap<String, Language>>,
    root_dir: Option<&Path>,
) -> Language {
    let unknown = Language::Unknown;
    // Play `conf/routes` has no grammar — route through the no-symbol path.
    if is_play_routes_file(file_path) {
        return Language::parse("yaml").unwrap();
    }
    // `filePath.substring(filePath.lastIndexOf('.'))`: with no dot that is the whole path.
    let ext = match file_path.rfind('.') {
        Some(i) => file_path[i..].to_lowercase(),
        None => file_path.to_lowercase(),
    };
    if is_shopify_liquid_json(file_path, root_dir) {
        return Language::parse("liquid").unwrap();
    }
    if is_erlang_app_file(file_path) {
        return Language::parse("erlang").unwrap();
    }
    let lang = overrides
        .and_then(|o| o.get(&ext).copied())
        .or_else(|| EXTENSION_MAP.get(ext.as_str()).copied())
        .unwrap_or(unknown);
    let name = lang.as_str();

    let non_empty = source.filter(|s| !s.is_empty());

    // A Flow-typed `.js` (`// @flow`) parses as TSX.
    if matches!(name, "javascript" | "jsx") {
        if let Some(src) = non_empty {
            if has_flow_pragma(src) {
                return Language::parse("tsx").unwrap();
            }
        }
    }
    // .h files could be C, C++, or Objective-C — check source content.
    if name == "c" && ext == ".h" {
        if let Some(src) = non_empty {
            if looks_like_cpp(src) {
                return Language::parse("cpp").unwrap();
            }
            if looks_like_objc(src) {
                return Language::parse("objc").unwrap();
            }
            // A declaration-only C++ header (upstream #3397) — checked after Objective-C, whose
            // `NSArray<NSString *> *` generics and block parameter lists share its shapes.
            if find_cpp_declaration_syntax(src).is_some() {
                return Language::parse("cpp").unwrap();
            }
        }
    }
    // `.inc` is PHP's include extension and Pascal/Delphi's too (#2279).
    if name == "php" && ext == ".inc" && !overrides.is_some_and(|o| o.contains_key(&ext)) {
        if let Some(src) = non_empty {
            if looks_like_pascal_include(src) {
                return Language::parse("pascal").unwrap();
            }
        }
    }
    lang
}

/// Languages tracked at the file-record level only: parsing emits zero symbol
/// nodes, but the file is still stored (`xml` is excluded: its MyBatis extractor
/// emits a file node).
pub fn is_file_level_only_language(language: Language) -> bool {
    matches!(language.as_str(), "yaml" | "twig" | "properties")
}

/// Whether files of this language are expected to yield symbols, so that a language with none is
/// news (upstream 7889da66). Not so for the file-level languages, nor for `xml`, where only
/// MyBatis mappers yield anything.
pub fn yields_symbols(language: Language) -> bool {
    !is_file_level_only_language(language) && !matches!(language.as_str(), "xml" | "unknown")
}

/// Whether a language has a tree-sitter grammar of its own (narrower than
/// [`is_language_supported`], which also answers true for custom-extractor formats).
pub fn has_tree_sitter_grammar(language: &str) -> bool {
    matches!(
        language,
        "typescript" | "tsx" | "javascript" | "jsx" | "python" | "go" | "rust" | "java" | "c" | "cpp" | "csharp" | "php"
            | "ruby" | "swift" | "kotlin" | "dart" | "pascal" | "scala" | "lua" | "r" | "luau" | "objc" | "cfml"
            | "cfscript" | "cfquery" | "cobol" | "vbnet" | "erlang" | "solidity" | "terraform" | "arkts" | "nix"
    )
}

/// Whether a language is supported (has a grammar or a custom extractor).
pub fn is_language_supported(language: Language) -> bool {
    let name = language.as_str();
    match name {
        "svelte" | "vue" | "astro" | "liquid" | "razor" | "yaml" | "twig" | "xml" | "properties" => true,
        "unknown" => false,
        _ => has_tree_sitter_grammar(name),
    }
}

/// Human-readable language name.
pub fn language_display_name(language: Language) -> &'static str {
    match language.as_str() {
        "typescript" => "TypeScript",
        "javascript" => "JavaScript",
        "tsx" => "TypeScript (TSX)",
        "jsx" => "JavaScript (JSX)",
        "python" => "Python",
        "go" => "Go",
        "rust" => "Rust",
        "r" => "R",
        "java" => "Java",
        "c" => "C",
        "cpp" => "C++",
        "csharp" => "C#",
        "razor" => "Razor/Blazor",
        "php" => "PHP",
        "ruby" => "Ruby",
        "swift" => "Swift",
        "kotlin" => "Kotlin",
        "dart" => "Dart",
        "svelte" => "Svelte",
        "vue" => "Vue",
        "astro" => "Astro",
        "liquid" => "Liquid",
        "pascal" => "Pascal / Delphi",
        "scala" => "Scala",
        "lua" => "Lua",
        "luau" => "Luau",
        "objc" => "Objective-C",
        "solidity" => "Solidity",
        "nix" => "Nix",
        "yaml" => "YAML",
        "twig" => "Twig",
        "xml" => "XML",
        "properties" => "Java properties",
        "cfml" => "CFML",
        "cfscript" => "CFScript",
        "cfquery" => "CFQuery (SQL)",
        "cobol" => "COBOL",
        "vbnet" => "Visual Basic .NET",
        "erlang" => "Erlang",
        "terraform" => "Terraform",
        "arkts" => "ArkTS",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(path: &str, src: Option<&str>) -> &'static str {
        detect_language(path, src, None, None).as_str()
    }

    /// Upstream c12cf610 (`cpp-declaration-only-headers.test.ts`): what decides each of the issue's
    /// three headers (#3397).
    #[test]
    fn the_declaration_that_makes_a_header_cpp() {
        let pdb = "#pragma once\n\nextern CComPtr<IDiaDataSource> g_pDiaDataSource;\nextern CComPtr<IDiaSession> g_pDiaSession;\nextern bool g_dia_available;\n\nbool init_dia_session();\nqstring get_dia_type_declaration(IDiaSymbol* type, int depth = 0);\n";
        let program = "#pragma once\n\nHRESULT GetMaxVersionVsInstallationPath(bstr_t& bstrVsInstallationPath, ULONGLONG& ullVersion, qvector<qstring>* installation_paths = nullptr);\n";
        let old_pdb = "// helper functions provided by the new pdb plugin\nbool apply_name(ea_t ea, const qstring &name, int maybe_func);\nvoid load_vc_til(void);\n";
        assert_eq!(find_cpp_declaration_syntax(pdb).as_deref(), Some("extern CComPtr<IDiaDataSource> g_pDiaDataSource;"));
        assert_eq!(
            find_cpp_declaration_syntax(program).as_deref(),
            Some("HRESULT GetMaxVersionVsInstallationPath(bstr_t& bstrVsInstallationPath, ULONGLONG& ullVersion, qvector<qstring>* installation_paths = nullptr)")
        );
        assert_eq!(find_cpp_declaration_syntax(old_pdb).as_deref(), Some("const qstring &"));
        // Plain C and Objective-C stay as they were.
        assert_eq!(find_cpp_declaration_syntax("int f(int a, int b);\nint g(void) { return a & b; }\n"), None);
        assert_eq!(find_cpp_declaration_syntax("#import <Foundation/Foundation.h>\nvoid f(const NSString &s);\n"), None);
    }

    #[test]
    fn extension_mapping() {
        assert_eq!(d("src/a.ts", None), "typescript");
        assert_eq!(d("src/A.TSX", None), "tsx");
        assert_eq!(d("x.R", None), "r");
        assert_eq!(d("Makefile", None), "unknown");
        assert_eq!(d("conf/routes", None), "yaml");
        assert_eq!(d("rel/my_app.app.src", None), "erlang");
        assert_eq!(d("a/b.metal", None), "cpp");
    }

    #[test]
    fn header_sniffing() {
        assert_eq!(d("a.h", Some("int f(void);\n")), "c");
        assert_eq!(d("a.h", Some("namespace x { }\n")), "cpp");
        assert_eq!(d("a.h", Some("struct D : public B {\n};\n")), "cpp");
        assert_eq!(d("a.h", Some("/* struct foo: x, y */\nint a;\n")), "c");
        assert_eq!(d("a.h", Some("@interface Foo : NSObject\n@end\n")), "objc");
        assert_eq!(d("a.h", None), "c");
    }

    #[test]
    fn flow_pragma_makes_js_tsx() {
        assert_eq!(d("a.js", Some("// @flow\nconst a = 1;\n")), "tsx");
        assert_eq!(d("a.js", Some("/* @flow */\n")), "tsx");
        assert_eq!(d("a.js", Some("// @noflow @flow\n")), "javascript");
        assert_eq!(d("a.js", Some("const a = 1; // @flow\n")), "javascript");
        assert_eq!(d("a.js", Some("#!/usr/bin/env node\n// @flow\n")), "tsx");
    }

    #[test]
    fn inc_is_php_unless_pascal() {
        assert_eq!(d("a.inc", Some("<?php echo 1;")), "php");
        assert_eq!(d("a.inc", Some("{$IFDEF X}\nprocedure Foo;\n")), "pascal");
        assert_eq!(d("a.inc", Some("unit Foo;\n")), "pascal");
        assert_eq!(d("a.inc", Some("just text\n")), "php");
        assert_eq!(d("a.inc", Some("begin\n  x;\nend;\n")), "pascal");
    }

    #[test]
    fn source_file_detection() {
        assert!(is_source_file("a/b.go", None, None));
        assert!(!is_source_file("a/b.txt", None, None));
        assert!(!is_source_file("Makefile", None, None));
        assert!(is_source_file("conf/routes", None, None));
        let mut o = HashMap::new();
        o.insert(".foo".to_string(), Language::parse("python").unwrap());
        assert!(is_source_file("a.foo", Some(&o), None));
    }
}
