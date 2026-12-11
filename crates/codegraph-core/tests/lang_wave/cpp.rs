//! C++: upstream c12cf610 (a declaration-only C++ header).

/// Upstream c12cf610 (`cpp-declaration-only-headers.test.ts`, #3397): a `.h` of prototypes and
/// `extern` variables that uses C++-only declaration syntax (a template type, a reference
/// parameter, a default argument) is C++. The C that shares those characters stays C. The
/// `findCppDeclarationSyntax` cases name a new function and land with the fix.
mod cpp_declaration_only_headers {
    use crate::*;
    use codegraph_core::IndexOptions;
    use codegraph_extract::languages::detect_language;
    use codegraph_types::{ExtractionResult, Language};

    // The issue's three headers.
    const PDB_DIA_SESSION: &str = "#pragma once\n\nextern CComPtr<IDiaDataSource> g_pDiaDataSource;\nextern CComPtr<IDiaSession> g_pDiaSession;\nextern bool g_dia_available;\n\nbool init_dia_session();\nqstring get_dia_type_declaration(IDiaSymbol* type, int depth = 0);\n";
    const PROGRAM: &str = "#pragma once\n\nHRESULT GetMaxVersionVsInstallationPath(bstr_t& bstrVsInstallationPath, ULONGLONG& ullVersion, qvector<qstring>* installation_paths = nullptr);\n";
    const OLD_PDB: &str = "// helper functions provided by the new pdb plugin\nbool apply_name(ea_t ea, const qstring &name, int maybe_func);\nvoid load_vc_til(void);\n";

    fn crlf(s: &str) -> String {
        s.replace('\n', "\r\n")
    }

    fn detect(name: &str, source: &str) -> String {
        detect_language(name, Some(source), None, None).to_string()
    }

    /// Upstream's `extractFromSource(file, source)`: the language detected from the file, then extracted.
    fn extract(name: &str, source: &str) -> ExtractionResult {
        let language: Language = detect_language(name, Some(source), None, None);
        codegraph_extract::extract_source(name, source, language).expect("extracts")
    }

    fn parse_errors(result: &ExtractionResult) -> Vec<String> {
        result.errors.iter().filter(|e| e.code.as_deref() == Some("parse_error")).map(|e| e.message.clone()).collect()
    }

    #[test]
    fn reads_the_issue_headers_as_cpp_with_lf_or_crlf_line_endings() {
        for (name, source) in [("PdbDiaSession.h", PDB_DIA_SESSION), ("Program.h", PROGRAM), ("oldpdb.h", OLD_PDB)] {
            assert_eq!(detect(name, source), "cpp", "{name}");
            assert_eq!(detect(name, &crlf(source)), "cpp", "{name} (CRLF)");
        }
    }

    #[test]
    fn sees_each_construct_on_its_own() {
        // A template-instantiated type in a declaration.
        assert_eq!(detect("a.h", "extern CComPtr<IDiaDataSource> g_pDiaDataSource;\n"), "cpp");
        assert_eq!(detect("b.h", "typedef std::map<std::string, int> name_map;\n"), "cpp");
        assert_eq!(detect("c.h", "void collect(qvector<qstring>* paths);\n"), "cpp");
        // A reference parameter, spaced either way, or a reference to const.
        assert_eq!(detect("d.h", "HRESULT GetPath(bstr_t& path);\n"), "cpp");
        assert_eq!(detect("e.h", "bool ReadAt(IInStream *stream, UInt64 &pos);\n"), "cpp");
        assert_eq!(detect("f.h", "bool apply_name(ea_t ea, const qstring &name);\n"), "cpp");
        // A default argument.
        assert_eq!(detect("g.h", "qstring describe(IDiaSymbol* type, int depth = 0);\n"), "cpp");
        assert_eq!(detect("h.h", "void PatchClear(const char* module = nullptr);\n"), "cpp");
        // In an inline definition, behind a multi-line comment and a string.
        assert_eq!(
            detect(
                "i.h",
                "/* Reads a whole file.\n   Returns \"\" on failure. */\nstatic qstring read_all(const char* name, size_t& size, const char* mode = \"rb\")\n{\n  return qstring();\n}\n"
            ),
            "cpp"
        );
        // Past the first 8 KB, behind a long C-compatible preamble.
        let preamble = format!("#ifndef BIG_H\n#define BIG_H\n{}", "int value_0(int x);\n".repeat(500));
        assert!(preamble.len() > 8192);
        assert_eq!(detect("big.h", &format!("{preamble}bool ReadAt(UInt64 &pos);\n#endif\n")), "cpp");
    }

    #[test]
    fn keeps_c_headers_c() {
        let controls: &[(&str, &str)] = &[
            // `<` in a macro and in a comparison,
            ("lt.h", "#define MIN(a, b) ((a) < (b) ? (a) : (b))\nstatic inline int in_range(int a, int lo, int hi) { return lo < a && a < hi; }\nstatic inline int both(int a, int b) { if (a<b && b>0) return a; return b; }\n"),
            // `&` in an expression, a macro and an address-of,
            ("amp.h", "#define REF(T) T &\n#define HAS(flags, x) ((flags) & (x))\nstatic inline int masked(int flags) { return check(flags & MASK, &flags); }\nint *addr = &counter;\n"),
            // `=` in a C initializer and a C99 for loop,
            ("eq.h", "int x = 0;\nstatic const char *names[] = { \"a\", \"b\" };\nstatic inline void each(int n) { for (int i = 0, j = n; i < j; i++) step(i, j); }\n"),
            // comments and string literals that mention C++,
            ("text.h", "/* const std::string &name; int f(int &x = 0); */\n// extern CComPtr<IFoo> g_p;\nstatic const char *usage = \"HRESULT f(bstr_t& p, int depth = 0);\";\nint parse(const char *s);\n"),
            // a macro body spanning lines,
            ("macro.h", "#define DECLARE_GETTER(T, name) \\\n  T& get_##name(T& out, int depth = 0)\nint plain(int a);\n"),
            // file-scope macros that declare things, and an array bound,
            ("decl.h", "static DECLARE_BITMAP(map, 1 << 8);\nstatic DEFINE_RATELIMIT_STATE(rs, 5 * HZ, 10);\nvoid fill(int a[N & M], size_t n);\n"),
            // statements that look like heads: `if mi_unlikely(…)`, a statement macro with no `;`,
            ("stmt.h", "static inline void* next(void* p) {\n  if mi_unlikely(p != NULL && q) { return p; }\n  Py_BEGIN_ALLOW_THREADS\n  return load(&self->hash);\n}\n"),
            // a bit-field, a ternary, a function pointer and a cast,
            ("misc.h", "struct S { unsigned a : 3; };\ntypedef void (*handler)(int sig, void *ctx);\nstatic inline long len(const char *s) { return s ? (long)strlen(s) : 0; }\nstatic inline const char *ptr(void) { return (const char *)&buf; }\n"),
            // and the existing controls.
            ("cfoo.h", "#ifndef CFOO_H\nstruct Point { int x; int y; };\nvoid f(struct Point p);\nextern int counter;\n#endif\n"),
        ];
        for (name, source) in controls {
            assert_eq!(detect(name, source), "c", "{name}");
            assert_eq!(detect(name, &crlf(source)), "c", "{name} (CRLF)");
        }
    }

    #[test]
    fn leaves_objective_c_to_its_own_check() {
        assert_eq!(
            detect("Foo.h", "@interface Foo : NSObject\n@property NSArray<NSString *> *names;\n- (void)load:(NSDictionary<NSString *, id> *)options;\n@end\n"),
            "objc"
        );
        assert_eq!(detect("Blocks.h", "#import <Foundation/Foundation.h>\ntypedef void (^Done)(NSArray<NSString *> *items, NSError *error);\n"), "c");
        assert_eq!(detect("Keys.h", "extern NSArray<NSString *> *const kKeys;\nstatic NSString *const kName = @\"name\";\n"), "c");
    }

    #[test]
    fn parses_the_issue_headers_cleanly_and_extracts_their_extern_variables() {
        let result = extract("src/PdbDiaSession.h", PDB_DIA_SESSION);
        let variables: Vec<String> = result.nodes.iter().filter(|n| n.kind == NodeKind::Variable).map(|n| format!("{} {}", n.language, n.name)).collect();
        assert_eq!(variables, strs(&["cpp g_pDiaDataSource", "cpp g_pDiaSession", "cpp g_dia_available"]));
        assert_eq!(parse_errors(&result), Vec::<String>::new());
        // Prototypes alone add no symbols in either grammar, as in a `.hpp`, but the headers no
        // longer parse with errors or warn.
        assert_eq!(parse_errors(&extract("src/Program.h", PROGRAM)), Vec::<String>::new());
        let old = extract("src/oldpdb.h", OLD_PDB);
        assert_eq!(parse_errors(&old), Vec::<String>::new());
        assert_eq!(old.nodes.iter().find(|n| n.kind == NodeKind::File).map(|n| n.language.to_string()).as_deref(), Some("cpp"));
    }

    #[test]
    fn keeps_an_inline_function_the_c_grammar_lost() {
        let source = lines(&[
            "static qstring GetFileContext(const char* pszFileName, size_t& nFileSize, const char* pszMode = \"rb\")",
            "{",
            "  FILE* f = qfopen(pszFileName, pszMode);",
            "  return qstring(f, nFileSize);",
            "}",
            "",
        ]);
        let result = extract("src/misc.h", &source);
        let nodes: Vec<String> = result.nodes.iter().filter(|n| n.kind != NodeKind::File).map(|n| format!("{} {}", n.kind, n.name)).collect();
        assert_eq!(nodes, strs(&["function GetFileContext"]));
    }

    #[test]
    fn indexes_the_issue_headers_as_cpp_with_no_parse_warning_and_a_c_header_as_c() {
        let root = tempfile::tempdir().unwrap();
        write(
            root.path(),
            &[
                ("PdbDiaSession.h", PDB_DIA_SESSION),
                ("Program.h", PROGRAM),
                ("oldpdb.h", OLD_PDB),
                ("plain_c.h", "#include <stdio.h>\nint add(int a, int b);\nextern int counter;\n"),
            ],
        );
        let mut cg = codegraph_core::CodeGraph::init(root.path().to_str().unwrap()).unwrap();
        let result = cg.index_all(&IndexOptions::default(), None, None).unwrap();
        let parse: Vec<_> = result.errors.iter().filter(|e| e.code.as_deref() == Some("parse_error")).collect();
        assert!(parse.is_empty(), "{parse:?}");
        let p = Project { cg, root };
        let language = |rel: &str| p.in_file(rel).into_iter().find(|n| n.kind == NodeKind::File).map(|n| n.language.to_string());
        assert_eq!(language("PdbDiaSession.h").as_deref(), Some("cpp"));
        assert_eq!(language("Program.h").as_deref(), Some("cpp"));
        assert_eq!(language("oldpdb.h").as_deref(), Some("cpp"));
        assert_eq!(language("plain_c.h").as_deref(), Some("c"));
        let mut externs: Vec<String> = p.in_file("PdbDiaSession.h").into_iter().filter(|n| n.kind == NodeKind::Variable).map(|n| n.name).collect();
        externs.sort();
        assert_eq!(externs, strs(&["g_dia_available", "g_pDiaDataSource", "g_pDiaSession"]));
    }
}
