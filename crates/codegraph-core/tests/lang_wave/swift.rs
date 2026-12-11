//! Swift and Objective-C: upstream 99014e22, 7efa65b6 (its tests only; the grammar bump is its own
//! PR, needed only if these fail on the vendored 0.7.3), 09eaa78d and f84c70ad.

/// Upstream 99014e22 (`swift-type-visibility.test.ts`, the two cases it adds, #3213): a type's
/// supertypes are the ones its own header names, not a nested type's.
mod type_visibility {
    use crate::*;

    /// Every non-`contains` edge as `kind source -> target (file:line)`, sorted.
    fn edges(p: &Project) -> Vec<String> {
        let mut out = Vec::new();
        for file in p.cg.get_files().unwrap() {
            for node in p.in_file(&file.path) {
                for c in p.cg.get_callees(&node.id, 1).unwrap() {
                    let base = c.node.file_path.rsplit('/').next().unwrap_or("").to_string();
                    out.push(format!("{} {} -> {} ({base}:{})", c.edge.kind, node.qualified_name, c.node.qualified_name, c.node.start_line));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn reads_a_types_own_inheritance_clause_not_one_a_nested_type_declares() {
        let p = index(&[(
            "Sources/Scope.swift",
            "class Base {\n    enum State { case idle }\n}\n\nstruct Screen {\n    class Helper: Base {}\n\n    var state: State\n}\n\nstruct Plain {\n    class Helper {}\n\n    var state: State\n}\n\nfinal class Panel: Base {\n    struct Row: Hashable {}\n    var state: State?\n}\n",
        )]);
        let to_state: Vec<String> = edges(&p).into_iter().filter(|e| e.contains(" -> Base::State ")).collect();
        assert_eq!(to_state, strs(&["references Panel -> Base::State (Scope.swift:2)"]));
        let state = p.in_file("Sources/Scope.swift").into_iter().find(|n| n.qualified_name == "Base::State").unwrap();
        let affected: Vec<String> = p.cg.get_impact_radius(&state.id, 2).unwrap().nodes.values().map(|n| n.qualified_name.clone()).collect();
        assert!(!affected.contains(&"Screen".to_string()), "{affected:?}");
        assert!(affected.contains(&"Panel".to_string()), "{affected:?}");
    }

    #[test]
    fn skips_type_keywords_colons_and_braces_in_comments_and_attribute_strings_before_the_header() {
        let p = index(&[(
            "Sources/Kinds.swift",
            r####"class Base {
    enum State { case idle }
}
class Other {
    enum State { case idle }
}
// struct Decoy: Base {
@available(*, deprecated) /* enum Decoy: Base { /* nested */ } */
struct LineComment {
    var state: State?
}
@available(*, deprecated, message: """
    use class Decoy: Base {
    """)
struct MultilineMessage {
    var state: State?
}
@available(*, deprecated, message: #"class Decoy: Base { \"#)
struct RawMessage {
    var state: State?
}
@available(*, deprecated, message: "a \"class Decoy: Other {\" b") // class Decoy: Other {
final class Child<T>:
    Base
where T: Equatable {
    class Helper: Other {}
    var state: State?
}
"####,
        )]);
        // Only Child's own header names a supertype, Base.
        let to_state: Vec<String> = edges(&p).into_iter().filter(|e| e.contains("::State ")).collect();
        assert_eq!(to_state, strs(&["references Child -> Base::State (Kinds.swift:2)"]));
    }
}

/// Upstream 7efa65b6 (`swift-try-await-condition.test.ts`, #3212): `if try await f() {` parses;
/// upstream needed tree-sitter-swift 0.7.4 for it. Rust vendors 0.7.3 with a local `try!` scanner
/// fix, so these decide whether the bump is needed. Upstream runs them on its two engines; Rust
/// has one. "Parses without an error" is read as `extract_file` not deferring, which it does
/// only for a tree with errors.
mod try_await_condition {
    use crate::*;
    use codegraph_types::{Language, ReferenceKind};

    /// The issue's larger sample: the condition spans two lines.
    const KIT: &str = "struct Kit {\n    func restore() {\n        for d in ds {\n            if try await best(h, s: s,\n                              n: n) { r += 1 }\n        }\n        _ = try await cas(p: a)\n    }\n    func received() {\n    }\n}\n";

    /// The issue's smaller sample.
    const SMALL: &str = "struct Kit {\n    func restore() {\n        if try await best(h) { r += 1 }\n        try await cas()\n    }\n    func received() {\n    }\n}\n";

    /// The other conditions the issue names, and a call wrapped in Swift 6.2's `unsafe`.
    const OTHERS: &str = "func load() async throws {\n    if try await fetch() { go() }\n    while try await next() { step() }\n    if let v = try await load(x) { use(v) }\n    let p = unsafe pointer.advanced(by: 1)\n    unsafe Foo.make().bar()\n}\n";

    fn calls(source: &str) -> Vec<String> {
        let result = codegraph_extract::extract_source("Kit.swift", source, Language::Swift).expect("extracts");
        let mut out: Vec<String> = result
            .unresolved_references
            .iter()
            .filter(|r| r.reference_kind == ReferenceKind::from(EdgeKind::Calls))
            .map(|r| r.reference_name.clone())
            .collect();
        out.sort();
        out
    }

    #[test]
    fn parses_every_sample_without_an_error() {
        // As upstream asks: the tree itself has no error anywhere.
        let grammar = codegraph_extract::grammar_for("swift").expect("the swift grammar");
        let mut failures = Vec::new();
        for source in [KIT, SMALL, OTHERS] {
            let tree = codegraph_extract::ts::parse(&grammar, "swift", source).expect("a parse");
            if tree.root_node().has_error() {
                failures.push(source);
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn keeps_each_method_to_its_own_lines_and_the_calls_to_their_names() {
        let mut failures = Vec::new();
        for (source, restore_end, received) in [(KIT, 8, (9, 10)), (SMALL, 5, (6, 7))] {
            let result = codegraph_extract::extract_source("Kit.swift", source, Language::Swift).expect("extracts");
            let mut methods: Vec<String> = result
                .nodes
                .iter()
                .filter(|n| matches!(n.kind, NodeKind::Method | NodeKind::Function))
                .map(|n| format!("{} {} {}-{}", n.kind, n.qualified_name, n.start_line, n.end_line))
                .collect();
            methods.sort();
            let want = vec![format!("method Kit::received {}-{}", received.0, received.1), format!("method Kit::restore 2-{restore_end}")];
            if methods != want {
                failures.push(format!("methods {methods:?}, want {want:?}"));
            }
            let got = calls(source);
            if got != strs(&["best", "cas"]) {
                failures.push(format!("calls {got:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn reads_the_calls_in_the_other_conditions_and_through_unsafe() {
        // `unsafe Foo.make().bar()` is `(unsafe Foo.make()).bar()`: the chain is read through the wrapper.
        assert_eq!(
            calls(OTHERS),
            strs(&["Foo.make", "Foo.make().bar", "fetch", "go", "load", "next", "pointer.advanced", "step", "use"])
        );
    }
}

/// Upstream 09eaa78d (`objcpp-cpp-items.test.ts`, #3505): the C++ in an Objective-C++ file is read
/// with the C++ grammar. The `splitObjcpp` / `withoutObjcppItems` cases need the splitter, new
/// API, so they land with the fix as unit tests in codegraph-extract.
mod objcpp_cpp_items {
    use crate::*;
    use codegraph_core::IndexOptions;
    use std::collections::HashMap;

    /// The issue's file, as reported.
    const ISSUE: &str = "template <class T, int N> struct Block { T values[N]; };\nstruct Counter { int increment(); };\nint prepare() { Block<int, 2> b{1, 2}; return b.values[1]; }\nint Counter::increment() { return 1; }\nint poll(Counter* c) { return c->increment(); }\n";

    /// The issue's note: the same with the body of `prepare` in an `@autoreleasepool`.
    const POOLED: &str = "template <class T, int N> struct Block { T values[N]; };\nstruct Counter { int increment(); };\nint prepare() { @autoreleasepool { Block<int, 2> b{1, 2}; return b.values[1]; } }\nint Counter::increment() { return 1; }\nint poll(Counter* c) { return c->increment(); }\n";

    /// C++ and Objective-C side by side.
    const MIXED: &str = r#"#import <Foundation/Foundation.h>
#include <vector>

@interface Greeter : NSObject
- (NSString *)greet:(NSString *)name;
+ (instancetype)shared;
@end

namespace app {

struct Point { int x; int y; };

class Tracker {
 public:
  explicit Tracker(int start);
  int bump();
  int total() const { return total_; }
 private:
  int total_;
};

Tracker::Tracker(int start) : total_{start} {}

int Tracker::bump() {
  Point p{1, 2};
  total_ += p.x;
  return total_;
}

static NSString *describe(Tracker *tracker) {
  NSString *name = [[Greeter shared] greet:@"tracker"];
  std::vector<int> seen{tracker->bump(), tracker->total()};
  return [name stringByAppendingFormat:@"%d", seen.front()];
}

}  // namespace app

@implementation Greeter
+ (instancetype)shared {
  static Greeter *g;
  return g;
}
- (NSString *)greet:(NSString *)name {
  return [@"hello " stringByAppendingString:name];
}
- (int)run:(app::Tracker *)tracker {
  return after(tracker);
}
@end

int after(app::Tracker *t) { return t->bump(); }
"#;

    /// What only Objective-C writes, inside C++ functions.
    const SYNTAX: &str = r#"#import <Foundation/Foundation.h>
#include <string>

@interface Logger : NSObject
+ (void)log:(NSString *)line;
- (NSArray *)lines;
@end

@implementation Logger
+ (void)log:(NSString *)line {
}
- (NSArray *)lines {
  return nil;
}
@end

static int helper(int value) { return value + 1; }

static void later(const std::string &name) {
  dispatch_async(dispatch_get_main_queue(), ^{
    helper(1);
    [Logger log:@(name.c_str())];
  });
}

static int walk(Logger *logger, const std::string &prefix) {
  int count = 0;
  for (NSString *line in [logger lines]) {
    @try {
      count += helper((int)line.length);
    } @catch (NSException *error) {
      [Logger log:error.reason];
    } @finally {
      count++;
    }
  }
  @synchronized (logger) {
    SEL selector = @selector(lines);
    NSDictionary *seen = @{ @"count" : @(count), @"all" : @[ @1, @2 ] };
    __weak typeof(logger) weak = logger;
    count += helper((int)seen.count) + (weak != nil && [logger respondsToSelector:selector]);
  }
  return count;
}

static std::string last() { return std::string("end"); }
"#;

    const CONSTANTS: &str = "#import <Foundation/Foundation.h>\n#include <string>\n\nusing namespace std;\nusing std::string;\nclass Later;\n\nconstexpr NSInteger kLimit = 3;\nstatic NSString *const kName = @\"name\";\nstatic int kCount = 0;\n\nstatic std::string title() { return std::string(\"t\"); }\n";

    const BESIDE: &str = r#"#import <Foundation/Foundation.h>
#include <string>

@interface Store : NSObject
- (id)objectForKey:(NSString *)key;
@end

@implementation Store
- (id)objectForKey:(NSString *)key {
  return nil;
}
@end

static id lookup(Store *store, NSString *key) {
  return [store objectForKey:key];
}

static std::string spell(const std::string &word) { return word; }

static id both(Store *store) {
  return lookup(store, @(spell("k").c_str()));
}
"#;

    const OBJC_ONLY: &str = r#"#import <Foundation/Foundation.h>

@interface Plain : NSObject
- (int)size;
@end

static int twice(int value) { return value * 2; }

@implementation Plain
- (int)size {
  return twice(2);
}
- (NSString *)name {
  return [NSString stringWithFormat:@"%d", [self size]];
}
@end

int total(Plain *plain) { return [plain size] + twice(1); }
"#;

    const BROKEN: &str = r#"#import <Foundation/Foundation.h>

@interface Holder : NSObject
- (int)count;
@end

@implementation Holder

- (int)count {
  return [self bonus] + 1;
}

- (void)finalize:(int)mask
{
  if (mask & 1) {
    const auto &props = static_cast<const app::Props &>(*_props);
    for (const auto &item : props.items) {
      [self use:item.name];
    }
  }
}

- (int)bonus {
  return 2;
}

@end
"#;

    const CONDITIONAL: &str = r#"#import <Foundation/Foundation.h>
#include <string>

#if DEBUG
static std::string mode() { return std::string("debug"); }
#else
static std::string mode() { return std::string("release"); }
#endif

static std::string pick(bool flag) {
#if DEBUG
  if (flag) { return mode(); }
#endif
  return std::string("none");
}

#if DEBUG
static int split(int a) {
#else
static int split(int a, int b = std::max(1, 2)) {
#endif
  return a;
}

static std::string tail() { return pick(true); }
"#;

    /// A file's symbols: "kind qualified-name first-last", in the file's order.
    fn symbols(p: &Project, file: &str) -> Vec<String> {
        let mut nodes: Vec<Node> = p.in_file(file).into_iter().filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import)).collect();
        nodes.sort_by_key(|n| (n.start_line, n.start_column));
        nodes.iter().map(|n| format!("{} {} {}-{}", n.kind, n.qualified_name, n.start_line, n.end_line)).collect()
    }

    /// What a file's symbols call, reference and instantiate: "from -kind-> to", sorted, once each.
    fn links(p: &Project, file: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for from in p.in_file(file).into_iter().filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import)) {
            for e in p.cg.get_outgoing_edges(&from.id).unwrap() {
                if e.kind == EdgeKind::Contains {
                    continue;
                }
                out.push(format!("{} -{}-> {}", from.qualified_name, e.kind, p.node_of(&e.target).qualified_name));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// The language each named symbol of a file was read as.
    fn languages(p: &Project, file: &str) -> HashMap<String, String> {
        p.in_file(file)
            .into_iter()
            .filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import))
            .map(|n| (n.qualified_name.clone(), n.language.to_string()))
            .collect()
    }

    fn one(file: &str, source: &str) -> Project {
        index(&[(file, source)])
    }

    #[test]
    fn the_issues_file_gives_the_symbols_and_the_links_the_same_lines_give_as_cpp() {
        let (mm, cpp) = (one("repro.mm", ISSUE), one("repro.cpp", ISSUE));
        assert_eq!(symbols(&mm, "repro.mm"), symbols(&cpp, "repro.cpp"));
        assert_eq!(links(&mm, "repro.mm"), links(&cpp, "repro.cpp"));
    }

    #[test]
    fn the_issues_file_keeps_the_method_its_class_and_its_caller() {
        let mm = one("repro.mm", ISSUE);
        assert_eq!(
            symbols(&mm, "repro.mm"),
            strs(&["struct Block 1-1", "struct Counter 2-2", "function prepare 3-3", "method Counter::increment 4-4", "function poll 5-5"])
        );
        assert!(links(&mm, "repro.mm").contains(&"poll -calls-> Counter::increment".to_string()));
    }

    #[test]
    fn the_issues_file_reads_the_same_with_windows_line_endings_and_in_an_autoreleasepool() {
        let cpp = one("repro.cpp", ISSUE);
        let crlf = one("repro.mm", &ISSUE.replace('\n', "\r\n"));
        let pooled = one("repro.mm", POOLED);
        for (label, p) in [("crlf", &crlf), ("pooled", &pooled)] {
            assert_eq!(symbols(p, "repro.mm"), symbols(&cpp, "repro.cpp"), "{label}");
            assert_eq!(links(p, "repro.mm"), links(&cpp, "repro.cpp"), "{label}");
        }
    }

    #[test]
    fn mixed_reads_a_namespace_a_class_and_its_out_of_line_methods_as_cpp_and_the_objc_class_as_before() {
        let p = one("Mixed.mm", MIXED);
        assert_eq!(
            symbols(&p, "Mixed.mm"),
            strs(&[
                "class Greeter 4-7",
                "struct app::Point 11-11",
                "class app::Tracker 13-20",
                "method app::Tracker::Tracker 15-15",
                "method app::Tracker::total 17-17",
                "method app::Tracker::Tracker 22-22",
                "method app::Tracker::bump 24-28",
                "function app::describe 30-34",
                "method Greeter::shared 39-42",
                "method Greeter::greet: 43-45",
                "method Greeter::run: 46-48",
                "function after 51-51",
            ])
        );
        let lang = languages(&p, "Mixed.mm");
        for (name, want) in [("app::Tracker::bump", "cpp"), ("app::describe", "cpp"), ("after", "cpp"), ("Greeter", "objc"), ("Greeter::greet:", "objc")] {
            assert_eq!(lang.get(name).map(String::as_str), Some(want), "{name}");
        }
        let all = links(&p, "Mixed.mm");
        let describe: Vec<String> = all.iter().filter(|l| l.starts_with("app::describe ")).cloned().collect();
        assert_eq!(
            describe,
            strs(&[
                "app::describe -calls-> Greeter::greet:",
                "app::describe -calls-> Greeter::shared",
                "app::describe -calls-> app::Tracker::bump",
                "app::describe -calls-> app::Tracker::total",
                "app::describe -references-> Greeter",
            ])
        );
        for want in ["Greeter::run: -calls-> after", "after -calls-> app::Tracker::bump", "app::Tracker::bump -instantiates-> app::Point"] {
            assert!(all.contains(&want.to_string()), "{want}: {all:#?}");
        }
    }

    #[test]
    fn objc_syntax_inside_a_cpp_function_ends_each_function_at_its_own_brace_and_keeps_its_calls() {
        let p = one("Syntax.mm", SYNTAX);
        assert_eq!(
            symbols(&p, "Syntax.mm"),
            strs(&[
                "class Logger 4-7",
                "method Logger::log: 10-11",
                "method Logger::lines 12-14",
                "function helper 17-17",
                "function later 19-24",
                "function walk 26-44",
                "function last 46-46",
            ])
        );
        let all = links(&p, "Syntax.mm");
        for want in ["later -calls-> helper", "later -calls-> Logger::log:", "walk -calls-> helper", "walk -calls-> Logger::lines", "walk -calls-> Logger::log:"] {
            assert!(all.contains(&want.to_string()), "{want}: {all:#?}");
        }
    }

    #[test]
    fn leaves_a_file_scope_constant_where_the_objc_grammar_finds_it() {
        let p = one("Constants.mm", CONSTANTS);
        let syms = symbols(&p, "Constants.mm");
        assert_eq!(syms, strs(&["variable kLimit 8-8", "variable kName 9-9", "variable kCount 10-10", "function title 12-12"]));
        // Before, `using namespace std;` was a variable named `namespace`, and `class Later;` one named `Later`.
        assert!(!syms.iter().any(|s| s.contains("namespace") || s.contains("string") || s.contains("Later")), "{syms:?}");
    }

    #[test]
    fn reads_a_plain_c_function_as_before_and_the_cpp_one_beside_it_as_cpp() {
        let p = one("Beside.mm", BESIDE);
        assert_eq!(
            symbols(&p, "Beside.mm"),
            strs(&["class Store 4-6", "method Store::objectForKey: 9-11", "function lookup 14-16", "function spell 18-18", "function both 20-22"])
        );
        let lang = languages(&p, "Beside.mm");
        assert_eq!(lang.get("lookup").map(String::as_str), Some("objc"));
        assert_eq!(lang.get("spell").map(String::as_str), Some("cpp"));
        assert_eq!(links(&p, "Beside.mm"), strs(&["both -calls-> lookup", "both -calls-> spell", "lookup -calls-> Store::objectForKey:"]));
    }

    #[test]
    fn a_file_with_no_cpp_is_read_as_the_same_file_named_m_is() {
        let (mm, m) = (one("Plain.mm", OBJC_ONLY), one("Plain.m", OBJC_ONLY));
        assert_eq!(symbols(&mm, "Plain.mm"), symbols(&m, "Plain.m"));
        assert_eq!(links(&mm, "Plain.mm"), links(&m, "Plain.m"));
        assert!(languages(&mm, "Plain.mm").values().all(|l| l == "objc"));
    }

    #[test]
    fn an_implementation_the_parser_gives_up_on_still_gives_its_methods_to_the_class_in_objcpp() {
        let mm = symbols(&one("Holder.mm", BROKEN), "Holder.mm");
        assert!(mm.contains(&"method Holder::count 9-11".to_string()), "{mm:?}");
        assert!(!mm.contains(&"function count 9-11".to_string()), "{mm:?}");
        // A .m file is left as it was read.
        let m = symbols(&one("Holder.m", BROKEN), "Holder.m");
        assert!(m.contains(&"function count 9-11".to_string()), "{m:?}");
    }

    #[test]
    fn reads_each_branch_of_an_if_around_whole_functions_and_an_if_inside_one() {
        let p = one("Conditional.mm", CONDITIONAL);
        let all = symbols(&p, "Conditional.mm");
        for want in ["function mode 5-5", "function mode 7-7", "function pick 10-15", "function tail 25-25"] {
            assert!(all.contains(&want.to_string()), "{want}: {all:?}");
        }
        assert!(links(&p, "Conditional.mm").contains(&"tail -calls-> pick".to_string()));
        let lang = languages(&p, "Conditional.mm");
        assert_eq!(lang.get("tail").map(String::as_str), Some("cpp"));
        assert_eq!(lang.get("pick").map(String::as_str), Some("cpp"));
        // The split head is not C++'s to read.
        assert_eq!(lang.get("split").map(String::as_str).unwrap_or("objc"), "objc");
    }

    #[test]
    fn reads_a_cpp_method_added_to_the_file_on_the_next_sync() {
        let mut p = one("repro.mm", ISSUE);
        write(p.root.path(), &[("repro.mm", &format!("{ISSUE}int Counter::reset() {{ return 0; }}\nint again(Counter* c) {{ return c->reset(); }}\n"))]);
        p.cg.sync(&IndexOptions::default(), None).unwrap();
        assert!(symbols(&p, "repro.mm").contains(&"method Counter::reset 6-6".to_string()));
        assert!(links(&p, "repro.mm").contains(&"again -calls-> Counter::reset".to_string()));
    }

    #[test]
    fn indexes_a_megabyte_of_such_functions_in_seconds_each_one_a_cpp_function_of_its_namespace() {
        let mut text = String::from("#import <Foundation/Foundation.h>\n#include <vector>\n\nnamespace app {\n");
        let mut functions = 0;
        while text.len() < 1024 * 1024 {
            text.push_str(&format!("static NSString *label{functions}(const std::string &name, int count) {{\n  std::vector<int> seen{{count, {functions}}};\n  NSString *text = [NSString stringWithUTF8String:name.c_str()];\n  return [text stringByAppendingFormat:@\"%d\", seen.front()];\n}}\n\n"));
            functions += 1;
        }
        text.push_str("}\n");
        let started = std::time::Instant::now();
        let p = one("Big.mm", &text);
        let took = started.elapsed().as_millis();
        let found: Vec<Node> = p.in_file("Big.mm").into_iter().filter(|n| n.kind == NodeKind::Function).collect();
        assert_eq!(found.len(), functions);
        assert!(found.iter().all(|n| n.language.to_string() == "cpp" && n.qualified_name == format!("app::{}", n.name)));
        // Generous for a loaded machine, as upstream's bound is.
        assert!(took < 60_000, "{took} ms");
    }
}

/// Upstream f84c70ad (`objc-rn-extern-shims.test.ts`, #3506): React Native's Objective-C shim for
/// a Swift module (`@interface RCT_EXTERN_MODULE(Name, Super)`) is read as the implementation its
/// macros expand to. The cases on the rewrite itself (`rewriteRctExternShims`) are new API and land
/// with the fix as unit tests in codegraph-extract. Its edit of `large-file-frameworks.test.ts` is
/// a timing case for 03383f9d's large-file work and goes with that port.
mod objc_rn_extern_shims {
    use crate::*;
    use codegraph_types::{Language, ReferenceKind};

    const MODULE_SHIM: &str = "#import <React/RCTBridgeModule.h>\n#import <React/RCTEventEmitter.h>\n\n@interface RCT_EXTERN_MODULE(CaptureView, RCTEventEmitter)\n\nRCT_EXTERN_METHOD(start:(NSString *)name\n                  resolver:(RCTPromiseResolveBlock)resolve\n                  rejecter:(RCTPromiseRejectBlock)reject)\nRCT_EXTERN_METHOD(stop)\nRCT_EXTERN__BLOCKING_SYNCHRONOUS_METHOD(getValue)\nRCT_EXTERN_METHOD(configure:(NSDictionary *)options);\n\n+ (BOOL)requiresMainQueueSetup\n{\n  return NO;\n}\n\n@end\n";

    const VIEW_MANAGER_SHIM: &str = "#import <React/RCTViewManager.h>\n\n@interface RCT_EXTERN_REMAP_MODULE (CameraView, CameraViewManager, RCTViewManager)\n\n// Module Functions\nRCT_EXTERN_METHOD(getCameraPermissionStatus : (RCTPromiseResolveBlock)resolve reject : (RCTPromiseRejectBlock)reject);\n\n// Camera View Properties\nRCT_EXPORT_VIEW_PROPERTY(isActive, BOOL);\nRCT_EXPORT_VIEW_PROPERTY(onError, RCTDirectEventBlock);\nRCT_REMAP_VIEW_PROPERTY(zoom, zoomFactor, NSNumber)\n\nRCT_EXTERN_METHOD(startRecording : (nonnull NSNumber*)node options : (NSDictionary*)options);\n\n@end\n";

    /// What the extractor reads: "kind qualified first-last[ static]", and "call line N".
    fn read(file: &str, source: &str) -> (Vec<String>, Vec<String>) {
        let result = codegraph_extract::extract_source(file, source, Language::ObjC).expect("extracts");
        let nodes = result
            .nodes
            .iter()
            .filter(|n| !matches!(n.kind, NodeKind::File | NodeKind::Import))
            .map(|n| {
                let st = if n.is_static == Some(true) { " static" } else { "" };
                format!("{} {} {}-{}{st}", n.kind, n.qualified_name, n.start_line, n.end_line)
            })
            .collect();
        let calls = result
            .unresolved_references
            .iter()
            .filter(|r| r.reference_kind == ReferenceKind::from(EdgeKind::Calls))
            .map(|r| format!("{} line {}", r.reference_name, r.line))
            .collect();
        (nodes, calls)
    }

    #[test]
    fn the_class_by_its_own_name_and_the_method_under_the_macros_on_its_own_lines() {
        for crlf in [false, true] {
            let src = if crlf { MODULE_SHIM.replace('\n', "\r\n") } else { MODULE_SHIM.to_string() };
            assert_eq!(
                read("CaptureView.m", &src).0,
                strs(&["class CaptureView 4-18", "method CaptureView::requiresMainQueueSetup 13-16 static"]),
                "crlf {crlf}"
            );
        }
    }

    #[test]
    fn the_native_class_of_a_view_managers_shim_and_nothing_for_its_macros() {
        for crlf in [false, true] {
            let src = if crlf { VIEW_MANAGER_SHIM.replace('\n', "\r\n") } else { VIEW_MANAGER_SHIM.to_string() };
            assert_eq!(read("CameraViewManager.m", &src).0, strs(&["class CameraViewManager 3-15"]), "crlf {crlf}");
        }
    }

    #[test]
    fn every_method_written_in_the_shim_with_what_its_body_calls() {
        let source = lines(&[
            "#import \"React/RCTEventEmitter.h\"",
            "",
            "static NSString *const kEvent = @\"onCount\";",
            "",
            "@interface RCT_EXTERN_MODULE(Counter, RCTEventEmitter)",
            "RCT_EXTERN_METHOD(increment)",
            "RCT_EXTERN_METHOD(decrement:(RCTPromiseResolveBlock)resolve rejecter:(RCTPromiseRejectBlock)reject)",
            "- (dispatch_queue_t)methodQueue",
            "{",
            "  return dispatch_get_main_queue();",
            "}",
            "+ (BOOL)requiresMainQueueSetup",
            "{",
            "  return YES;",
            "}",
            "- (NSDictionary *)constantsToExport",
            "{",
            "  return @{ @\"event\": kEvent };",
            "}",
            "@end",
            "",
            "@interface Helper : NSObject",
            "- (void)help;",
            "@end",
            "",
            "@implementation Helper",
            "- (void)help { NSLog(@\"x\"); }",
            "@end",
            "",
        ]);
        let (nodes, calls) = read("Counter.m", &source);
        assert_eq!(
            nodes,
            strs(&[
                "variable kEvent 3-3",
                "class Counter 5-20",
                "method Counter::methodQueue 8-11",
                "method Counter::requiresMainQueueSetup 12-15 static",
                "method Counter::constantsToExport 16-19",
                "class Helper 22-24",
                "method Helper::help 27-27",
            ])
        );
        assert_eq!(calls, strs(&["dispatch_get_main_queue line 10", "NSLog line 27"]));
    }

    #[test]
    fn each_of_two_shims_in_one_file() {
        let source = "@interface RCT_EXTERN_MODULE(First, NSObject)\nRCT_EXTERN_METHOD(one)\n@end\n\n@interface RCT_EXTERN_MODULE(Second, NSObject)\nRCT_EXTERN_METHOD(two:(NSString *)x)\n+ (BOOL)requiresMainQueueSetup { return NO; }\n@end\n";
        assert_eq!(read("Both.m", source).0, strs(&["class First 1-3", "class Second 5-8", "method Second::requiresMainQueueSetup 7-7 static"]));
    }

    #[test]
    fn no_class_named_for_the_macro_in_a_mm_file_as_in_a_m_one() {
        for file in ["Shim.m", "Shim.mm"] {
            let names: Vec<String> = codegraph_extract::extract_source(file, MODULE_SHIM, Language::ObjC)
                .expect("extracts")
                .nodes
                .into_iter()
                .map(|n| n.name)
                .collect();
            assert!(names.contains(&"CaptureView".to_string()), "{file}: {names:?}");
            assert!(!names.iter().any(|n| n.starts_with("RCT_")), "{file}: {names:?}");
        }
    }

    #[test]
    fn javascript_still_reaches_the_swift_methods_the_shim_exposes() {
        let swift_capture = lines(&[
            "import Foundation",
            "",
            "@objc(CaptureView)",
            "class CaptureView: RCTEventEmitter {",
            "  @objc func start(_ name: String, resolver resolve: RCTPromiseResolveBlock, rejecter reject: RCTPromiseRejectBlock) {",
            "  }",
            "",
            "  @objc func stop() {",
            "  }",
            "}",
            "",
        ]);
        let swift_player = lines(&[
            "import Foundation",
            "",
            "@objc(RNTrackPlayer)",
            "public class RNTrackPlayer: NSObject {",
            "  @objc func begin(_ resolve: RCTPromiseResolveBlock, rejecter reject: RCTPromiseRejectBlock) {",
            "  }",
            "}",
            "",
        ]);
        let bridge = lines(&[
            "#import <React/RCTBridgeModule.h>",
            "",
            "@interface RCT_EXTERN_REMAP_MODULE(TrackPlayerModule, RNTrackPlayer, NSObject)",
            "RCT_EXTERN_REMAP_METHOD(play, begin:(RCTPromiseResolveBlock)resolve rejecter:(RCTPromiseRejectBlock)reject);",
            "+ (BOOL)requiresMainQueueSetup { return YES; }",
            "@end",
            "",
        ]);
        let usage = lines(&[
            "import { NativeModules } from 'react-native';",
            "",
            "export async function capture() {",
            "  await NativeModules.CaptureView.start('x');",
            "  NativeModules.CaptureView.stop();",
            "}",
            "",
            "export function play() {",
            "  NativeModules.TrackPlayerModule.play();",
            "}",
            "",
        ]);
        let p = index(&[
            ("package.json", "{\"name\":\"app\",\"dependencies\":{\"react-native\":\"^0.74.0\"}}\n"),
            ("ios/CaptureView.swift", &swift_capture),
            ("ios/CaptureView.m", MODULE_SHIM),
            ("ios/RNTrackPlayer.swift", &swift_player),
            ("ios/RNTrackPlayerBridge.m", &bridge),
            ("src/use.ts", &usage),
        ]);
        let in_file = |file: &str, name: &str| -> Vec<Node> { p.in_file(file).into_iter().filter(|n| n.name == name).collect() };
        let callers = |n: &Node| -> Vec<String> {
            let mut out: Vec<String> = p.incoming(&n.id, &[EdgeKind::Calls]).iter().map(|e| p.node_of(&e.source).name).collect();
            out.sort();
            out
        };
        // The calls arrive at Swift: the bridge reads the shim as it is written.
        assert_eq!(callers(&in_file("ios/CaptureView.swift", "start")[0]), strs(&["capture"]));
        assert_eq!(callers(&in_file("ios/CaptureView.swift", "stop")[0]), strs(&["capture"]));
        assert_eq!(callers(&in_file("ios/RNTrackPlayer.swift", "begin")[0]), strs(&["play"]));
        // The shims hold the class by its name and the method written in them.
        let kinds = |file: &str, name: &str| -> Vec<(NodeKind, u32)> { in_file(file, name).iter().map(|n| (n.kind, n.start_line)).collect() };
        assert_eq!(in_file("ios/CaptureView.m", "CaptureView").iter().map(|n| n.kind).collect::<Vec<_>>(), vec![NodeKind::Class]);
        assert_eq!(kinds("ios/CaptureView.m", "requiresMainQueueSetup"), vec![(NodeKind::Method, 13)]);
        assert_eq!(in_file("ios/RNTrackPlayerBridge.m", "RNTrackPlayer").iter().map(|n| n.kind).collect::<Vec<_>>(), vec![NodeKind::Class]);
        assert_eq!(kinds("ios/RNTrackPlayerBridge.m", "requiresMainQueueSetup"), vec![(NodeKind::Method, 5)]);
        for file in ["ios/CaptureView.m", "ios/RNTrackPlayerBridge.m"] {
            let rct: Vec<String> = p.in_file(file).into_iter().map(|n| n.name).filter(|n| n.starts_with("RCT_")).collect();
            assert!(rct.is_empty(), "{file}: {rct:?}");
        }
    }
}
