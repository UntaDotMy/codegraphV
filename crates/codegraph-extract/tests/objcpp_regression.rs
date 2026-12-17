//! Objective-C++ regression: a `.mm` file maps to Objective-C, and the C++
//! outside its Objective-C blocks is read as C++ (upstream 1.6.6, #3505).
use codegraph_extract::extract_source;
use codegraph_extract::languages::detect_language;
use codegraph_types::{Language, NodeKind};

const CPP: &str = "template <class T, int N> struct Block { T values[N]; };\nstruct Counter { int increment(); };\nint prepare() { Block<int, 2> b{1, 2}; return b.values[1]; }\nint Counter::increment() { return 1; }\nint poll(Counter* c) { return c->increment(); }\n";
const OBJC: &str = "#import <Foundation/Foundation.h>\n@interface Greeter : NSObject\n- (NSString *)greet:(NSString *)name;\n@end\n@implementation Greeter\n- (NSString *)greet:(NSString *)name { return name; }\n@end\n";

/// Symbols as "kind qualified-name language", in file order. @param file path. @param source text.
/// @param language grammar to read with.
fn symbols(file: &str, source: &str, language: Language) -> Vec<String> {
    let result = extract_source(file, source, language).unwrap();
    let mut nodes: Vec<_> =
        result.nodes.iter().filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import)).collect();
    nodes.sort_by_key(|n| (n.start_line, n.start_column));
    nodes.iter().map(|n| format!("{} {} {}", n.kind, n.qualified_name, n.language)).collect()
}

#[test]
fn mm_and_m_map_to_objective_c_and_cpp_maps_to_cpp() {
    assert_eq!(detect_language("View.mm", None, None, None), Language::ObjC);
    assert_eq!(detect_language("View.MM", None, None, None), Language::ObjC);
    assert_eq!(detect_language("View.m", None, None, None), Language::ObjC);
    assert_eq!(detect_language("View.cpp", None, None, None), Language::Cpp);
}

#[test]
fn cpp_outside_objc_blocks_in_mm_is_read_as_cpp() {
    let mixed = format!("{OBJC}\nnamespace app {{\nstruct Counter {{ int increment(); }};\nint Counter::increment() {{ return 1; }}\n}}\nint poll(app::Counter* c) {{ return c->increment(); }}\n");
    let found = symbols("Mixed.mm", &mixed, Language::ObjC);
    for want in ["class Greeter objc", "method Greeter::greet: objc", "method app::Counter::increment cpp", "function poll cpp"] {
        assert!(found.iter().any(|s| s == want), "{want} in {found:?}");
    }
    assert!(!found.iter().any(|s| s.contains(" namespace ") || s.contains(" template ")), "{found:?}");
}

#[test]
fn objc_only_mm_reads_the_same_as_m() {
    assert_eq!(symbols("Plain.mm", OBJC, Language::ObjC), symbols("Plain.m", OBJC, Language::ObjC));
    assert!(symbols("Plain.mm", OBJC, Language::ObjC).iter().all(|s| s.ends_with(" objc")));
}

#[test]
fn cpp_in_mm_gives_the_same_symbols_as_cpp() {
    assert_eq!(symbols("repro.mm", CPP, Language::ObjC), symbols("repro.cpp", CPP, Language::Cpp));
    assert!(symbols("repro.mm", CPP, Language::ObjC).contains(&"method Counter::increment cpp".to_string()));
}
