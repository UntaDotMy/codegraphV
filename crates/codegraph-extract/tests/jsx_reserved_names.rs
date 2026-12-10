//! Upstream 3974d58a (#3498): a reserved word as a JSX name.
//!
//! ```text
//! <div class="title">            Preact, Solid, Qwik, Vue's JSX
//! <label for="name">
//! <NotFound default />           preact-router
//! <this.props.component />       a React class component
//! ```
//!
//! tree-sitter-javascript reserves the language's keywords everywhere but in a property's
//! position, and a JSX name is not one to it. Each of those is a parse error: the statement around
//! the element is lost, with the component it declared and the calls it made. The TSX grammar
//! reads them all, so `.tsx` never had the fault. Ported from `__tests__/jsx-reserved-names.test.ts`.
use codegraph_extract::{extract_source, rename_reserved_jsx_names, JSX_RESERVED_WORDS};
use codegraph_types::{ExtractionResult, Language};

// Reserved words only as attribute names inside function bodies: nothing stored holds one.
const IN_BODIES: &str = r#"import { helper, onPick } from './helper';

export function Title({ label }) {
  const text = helper(label);
  return <div class="title" onClick={onPick}>{text}</div>;
}

export const Fancy = () => <label for="name">{helper('a')}</label>;

export function Other() {
  return <Title label="x" default />;
}
"#;

// A reserved word in text the graph stores: a constant's value, and an element's own name.
const IN_STORED_TEXT: &str = r#"import { helper } from './helper';
import * as Icons from './icons';

export const banner = <div class="banner" for="x">hi</div>;

export class Shell extends Component {
  render() {
    return <this.props.as class="shell"><Icons.default />{helper(this.props.label)}</this.props.as>;
  }
}

export function after() {
  return helper('z');
}
"#;

const FILES: [(&str, Language); 2] = [("src/Title.jsx", Language::Jsx), ("src/title.js", Language::JavaScript)];

fn extract(file: &str, source: &str, language: Language) -> ExtractionResult {
    extract_source(file, source, language).expect("extract")
}

/// `kind name@line` of every symbol but the file and its imports.
fn symbols(r: &ExtractionResult) -> Vec<String> {
    r.nodes
        .iter()
        .filter(|n| n.kind.as_str() != "file" && n.kind.as_str() != "import")
        .map(|n| format!("{} {}@{}", n.kind.as_str(), n.name, n.start_line))
        .collect()
}

/// `kind name@line:column` of every reference, in the extractor's order.
fn references(r: &ExtractionResult) -> Vec<String> {
    r.unresolved_references.iter().map(|x| format!("{} {}@{}:{}", x.reference_kind.as_str(), x.reference_name, x.line, x.column)).collect()
}

/// Every node (without its timestamp) and reference, as sorted JSON.
fn canon(r: &ExtractionResult) -> Vec<String> {
    let mut nodes: Vec<String> = r
        .nodes
        .iter()
        .map(|n| {
            let mut v = serde_json::to_value(n).unwrap();
            v.as_object_mut().unwrap().remove("updatedAt");
            v.to_string()
        })
        .collect();
    let mut refs: Vec<String> = r.unresolved_references.iter().map(|x| serde_json::to_string(x).unwrap()).collect();
    nodes.sort();
    refs.sort();
    nodes.into_iter().chain(refs).collect()
}

#[test]
fn keeps_the_component_an_element_with_class_declares_and_the_calls_it_makes() {
    for (file, language) in FILES {
        let result = extract(file, IN_BODIES, language);
        assert!(result.errors.is_empty(), "{file}: {:?}", result.errors);
        assert_eq!(symbols(&result), ["function Title@3", "function Fancy@8", "function Other@10"], "{file}");
        let from = |name: &str| -> Vec<String> {
            let id = &result.nodes.iter().find(|n| n.name == name).unwrap().id;
            result.unresolved_references.iter().filter(|r| &r.from_node_id == id).map(|r| format!("{} {}", r.reference_kind.as_str(), r.reference_name)).collect()
        };
        let title = from("Title");
        assert!(title.contains(&"calls helper".to_string()) && title.contains(&"function_ref onPick".to_string()), "{file}: {title:?}");
        // The arrow component whose whole body is the element was lost with it.
        assert!(from("Fancy").contains(&"calls helper".to_string()), "{file}");
    }
}

#[test]
fn records_what_the_same_file_records_with_ordinary_names() {
    // Names of the same length, so every position is the same too.
    let plain = IN_BODIES.replace("class=\"title\"", "klass=\"title\"").replace("for=\"name\"", "fur=\"name\"").replace("default />", "defaulx />");
    assert_eq!(plain.len(), IN_BODIES.len());
    for (file, language) in FILES {
        assert_eq!(canon(&extract(file, IN_BODIES, language)), canon(&extract(file, &plain, language)), "{file}");
    }
}

#[test]
fn stores_the_files_own_words_never_a_stand_in() {
    for (file, language) in FILES {
        for source in [IN_BODIES, IN_STORED_TEXT] {
            let result = extract(file, source, language);
            assert!(result.errors.is_empty(), "{file}: {:?}", result.errors);
            let stored = serde_json::to_string(&(&result.nodes, &result.unresolved_references, &result.edges)).unwrap();
            assert!(!stored.contains("_$"), "{file}: a stand-in was stored");
        }
        let stored = extract(file, IN_STORED_TEXT, language);
        assert_eq!(symbols(&stored), ["constant banner@4", "class Shell@6", "method render@7", "function after@12"], "{file}");
        let banner = stored.nodes.iter().find(|n| n.name == "banner").unwrap();
        assert_eq!(banner.signature.as_deref(), Some("= <div class=\"banner\" for=\"x\">hi</div>"), "{file}");
        // An element named through `this` or a module's default is read as the TSX grammar reads it.
        let tsx = extract(&file.replace(".jsx", ".tsx").replace(".js", ".tsx"), IN_STORED_TEXT, Language::Tsx);
        assert_eq!(references(&stored), references(&tsx), "{file}");
        for want in ["extends Component@6:27", "calls helper@8:58", "calls helper@13:9"] {
            assert!(references(&stored).contains(&want.to_string()), "{file}: {want}");
        }
    }
}

#[test]
fn a_name_of_the_files_own_that_ends_like_a_stand_in_changes_nothing() {
    let source = format!("{IN_BODIES}\nexport const keep_$ = helper('k');\n");
    for (file, language) in FILES {
        let result = extract(file, &source, language);
        assert!(result.errors.is_empty(), "{file}: {:?}", result.errors);
        assert_eq!(symbols(&result), ["function Title@3", "function Fancy@8", "function Other@10", "constant keep_$@14"], "{file}");
    }
}

#[test]
fn reads_a_tsx_file_as_before_its_grammar_takes_the_words() {
    assert_eq!(symbols(&extract("src/Title.tsx", IN_BODIES, Language::Tsx)), ["function Title@3", "function Fancy@8", "function Other@10"]);
}

// -- The renaming itself (arrives with the fix, so never red first) --------------------------------

// Generated from upstream's __tests__/jsx-reserved-names.test.ts at 3974d58a.
const RENAMED: &[(&str, &str)] = &[
    ("const el = <div class=\"title\">{this.label}</div>;", "const el = <div $___$=\"title\">{this.label}</div>;"),
    ("const el = <label for=\"name\" />;", "const el = <label $_$=\"name\" />;"),
    ("const el = <Cell in={x} do=\"y\" />;", "const el = <Cell _$={x} _$=\"y\" />;"),
    ("const el = <NotFound default />;", "const el = <NotFound $_____$ />;"),
    ("const el = <Home default path=\"/\" />;", "const el = <Home $_____$ path=\"/\" />;"),
    ("const el = <Tab new {...rest}>x</Tab>;", "const el = <Tab $_$ {...rest}>x</Tab>;"),
    ("const el = <div a=\"1\"class=\"x\" />;", "const el = <div a=\"1\"$___$=\"x\" />;"),
    ("const el = (\n  <label\n    for=\"name\"\r\n    class={styles.label}\n  >\n    {text}\n  </label>\n);", "const el = (\n  <label\n    $_$=\"name\"\r\n    $___$={styles.label}\n  >\n    {text}\n  </label>\n);"),
    ("const el = <ul class=\"l\">{items.map((i) => <li class={i.c} for={i.f}>{i.t}</li>)}</ul>;", "const el = <ul $___$=\"l\">{items.map((i) => <li $___$={i.c} $_$={i.f}>{i.t}</li>)}</ul>;"),
    ("const el = <A icon=<b class=\"x\" /> />;", "const el = <A icon=<b $___$=\"x\" /> />;"),
    ("const el = <div attr:class=\"x\" class:on={y} xlink:href=\"z\" />;", "const el = <div attr:$___$=\"x\" $___$:on={y} xlink:href=\"z\" />;"),
    ("const el = <this.props.as size=\"s\" />;", "const el = <$__$.props.as size=\"s\" />;"),
    ("const el = <this.Wrapper>x</this.Wrapper>;", "const el = <$__$.Wrapper>x</$__$.Wrapper>;"),
    ("const el = <Icons.default class=\"i\" />;", "const el = <Icons.$_____$ $___$=\"i\" />;"),
    ("const el = <div /* a */ class=\"x\" // b\n for=\"y\" />;", "const el = <div /* a */ $___$=\"x\" // b\n $_$=\"y\" />;"),
    ("function f() { return <div class=\"a\" />; }", "function f() { return <div $___$=\"a\" />; }"),
    ("const f = () => <div class=\"a\" />;", "const f = () => <div $___$=\"a\" />;"),
    ("const el = ok ? <a class=\"a\" /> : <b class=\"b\" />;", "const el = ok ? <a $___$=\"a\" /> : <b $___$=\"b\" />;"),
    ("const el = ok && <a class=\"a\" />;", "const el = ok && <a $___$=\"a\" />;"),
    ("render(<a class=\"a\" />, [<b for=\"b\" />]);", "render(<a $___$=\"a\" />, [<b $_$=\"b\" />]);"),
    ("const s = `a ${<b class=\"x\" />} c`;", "const s = `a ${<b $___$=\"x\" />} c`;"),
    ("function* g() { yield <a class=\"a\" />; }", "function* g() { yield <a $___$=\"a\" />; }"),
    ("export default <div class=\"a\" />;", "export default <div $___$=\"a\" />;"),
    ("const re = /<\\/?[a-z]+ class=\"/; const half = (a + b) / 2; if (a < b) {}\nconst el = <i class=\"x\" />;", "const re = /<\\/?[a-z]+ class=\"/; const half = (a + b) / 2; if (a < b) {}\nconst el = <i $___$=\"x\" />;"),
    ("const mask = 1<<bits, low = n<<=shift; const el = <i class=\"x\" />;", "const mask = 1<<bits, low = n<<=shift; const el = <i $___$=\"x\" />;"),
    ("const a = \"x\\\"y\\\\\", b = 'it\\'s', c = \"one \\\n two\", d = \"three \\\r\n four\";\nconst el = <i class=\"x\" />;", "const a = \"x\\\"y\\\\\", b = 'it\\'s', c = \"one \\\n two\", d = \"three \\\r\n four\";\nconst el = <i $___$=\"x\" />;"),
    ("const quoted = (s) => /\"/.test(s); // don't\n/* \" */ const half = a / b, q = \"/\";\nconst el = <i class=\"x\" />;", "const quoted = (s) => /\"/.test(s); // don't\n/* \" */ const half = a / b, q = \"/\";\nconst el = <i $___$=\"x\" />;"),
    ("const t = `cost: $5 \\` ${<b for=\"y\" />} \"`;\nconst el = <i class=\"x\" />;", "const t = `cost: $5 \\` ${<b $_$=\"y\" />} \"`;\nconst el = <i $___$=\"x\" />;"),
    ("const el = <p class=\"a\">Don't \"quote\" me</p>;\nconst b = <i for=\"x\" />;", "const el = <p $___$=\"a\">Don't \"quote\" me</p>;\nconst b = <i $_$=\"x\" />;"),
    ("export default {\n  render() {\n    return <div class=\"title\">{this.label}</div>;\n  }\n};", "export default {\n  render() {\n    return <div $___$=\"title\">{this.label}</div>;\n  }\n};"),
];
const LEFT_ALONE: &[&str] = &[
    "class Foo { for() { return new Foo(); } }",
    "class Foo {}\nconst o = { class: 1, for: 2, default: 3, new: 4 };\no.class = o.for in o;\nconst el = <div id=\"a\" />;",
    "const html = '<div class=\"x\"></div>' + \"<label for=\\\"y\\\"></label>\";",
    "const t = html`<div class=\"x\" for=\"y\">${name}</div>`;",
    "// <div class=\"x\" />\n/* <label for=\"y\" /> */\nconst el = <div id=\"a\" />;",
    "const re = /<div class=\"x\"><\\/div>/g;",
    "const el = <p>class = \"x\", for = y, default</p>;",
    "if (a <b && c > d) { s = \"</\"; }",
    "for (i = 0; i <n; i++) s += \"/>\";",
    "while (i++ <n) s += \"/>\";",
    "var n=1<<a;s+=\"/>\";class b{}",
    "const more = mod.default <limit ? \"</\" : 1;",
    "const el = <div className=\"a\" htmlFor=\"b\" data-for=\"c\" aria-in=\"d\">{x}</div>;",
];
const GIVEN_UP: &[&str] = &[
    "const el = <div class=\"x\">;",
    "const el = <div class=\"x\" />;\nconst s = \"oops;\n",
    "const el = <div class=\"x\" />;\nconst s = `oops;\n",
    "const el = <div class=\"x\" 5 />;",
    "const el = <div class=\"x\" />; }",
];
const ORDINARY_NAMES: &[&str] = &["className", "htmlFor", "id", "await", "yield", "let", "static", "async", "of", "get", "set", "enum", "data-for", "aria-in", "class-name", "classes", "forId", "isNew"];

/// Every character but a line break, as a dot: the same lines.
fn lines_of(s: &str) -> String {
    s.chars().map(|c| if c == '\n' || c == '\r' { c } else { '.' }).collect()
}

#[test]
fn gives_a_reserved_word_in_a_jsx_name_a_stand_in_of_its_length() {
    for (source, expected) in RENAMED {
        let renamed = rename_reserved_jsx_names(source);
        assert_eq!(&renamed, expected, "{source}");
        assert_eq!(renamed.len(), source.len(), "{source}");
        // The same lines: nothing but the letters of a name changed.
        assert_eq!(lines_of(&renamed), lines_of(source), "{source}");
    }
}

#[test]
fn renames_every_reserved_word_and_no_other() {
    for word in JSX_RESERVED_WORDS {
        let source = format!("const el = <div {word}=\"x\" a />;");
        let renamed = rename_reserved_jsx_names(&source);
        assert!(!renamed.contains(&format!(" {word}=")), "{word}");
        assert_eq!(renamed.len(), source.len(), "{word}");
    }
    for word in ORDINARY_NAMES {
        let source = format!("const el = <div {word}=\"x\" />;");
        assert_eq!(rename_reserved_jsx_names(&source), source, "{word}");
    }
}

#[test]
fn leaves_the_word_alone_wherever_it_is_not_a_jsx_name() {
    for source in LEFT_ALONE {
        assert_eq!(rename_reserved_jsx_names(source), *source);
    }
}

#[test]
fn renames_nothing_in_a_file_it_cannot_read_to_the_end() {
    for source in GIVEN_UP {
        assert_eq!(rename_reserved_jsx_names(source), *source);
    }
}

#[test]
fn reads_a_long_file_once_and_a_deep_one_without_overflowing() {
    // A script on one line, as a bundler writes it.
    let unit = "function f(a,b){return a<b?<i class=\"x\" for={b}>{a}</i>:<b default/>}";
    let long = unit.repeat(40_000);
    let started = std::time::Instant::now();
    let renamed = rename_reserved_jsx_names(&long);
    assert_eq!(renamed.len(), long.len());
    assert!(renamed.starts_with("function f(a,b){return a<b?<i $___$=\"x\" $_$={b}>{a}</i>:<b $_____$/>}"));
    assert!(renamed.ends_with("<b $_____$/>}"));
    // 2.8 MB: a linear pass takes a few hundredths of a second.
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    // Elements nested past any real file: given up on, not a stack overflow.
    let deep = format!("const el = {}{};", "<a class=\"x\">".repeat(20_000), "</a>".repeat(20_000));
    assert_eq!(rename_reserved_jsx_names(&deep), deep);
}

/// The scan reads past nothing: cut anywhere, every case still ends, and keeps its length.
#[test]
fn every_prefix_of_a_case_ends_with_its_length_kept() {
    let all = RENAMED.iter().map(|(s, _)| *s).chain(LEFT_ALONE.iter().copied()).chain(GIVEN_UP.iter().copied());
    for source in all {
        for cut in source.char_indices().map(|(i, _)| i).chain(std::iter::once(source.len())) {
            let prefix = &source[..cut];
            assert_eq!(rename_reserved_jsx_names(prefix).len(), prefix.len(), "{prefix:?}");
        }
    }
}

/// A non-ASCII character is part of a name, as a unit past 127 is upstream: `é` before `class`
/// makes one name, which is no reserved word.
#[test]
fn reads_a_non_ascii_name_as_one_name() {
    assert_eq!(rename_reserved_jsx_names("const el = <div éclass=\"x\" for=\"y\" />;"), "const el = <div éclass=\"x\" $_$=\"y\" />;");
    assert_eq!(rename_reserved_jsx_names("const é = 1; const el = <p class=\"π\">ü</p>;"), "const é = 1; const el = <p $___$=\"π\">ü</p>;");
}

// -- The grammar the list is read from -----------------------------------------------------------

/// Whether the bundled JavaScript grammar reads `source` without an error.
fn parses_cleanly(source: &str) -> bool {
    let grammar = codegraph_extract::grammar_for("javascript").expect("javascript grammar");
    let tree = codegraph_extract::with_error_tolerance(true, || codegraph_extract::ts::parse(&grammar, "javascript", source)).expect("parse");
    !tree.root_node().has_error()
}

#[test]
fn the_grammar_refuses_exactly_the_words_the_list_holds() {
    // Every word the language reserves or gives a meaning somewhere. When this fails after a
    // grammar bump, the list (or the whole renaming) is out of date.
    let words = "abstract accessor arguments as async await boolean break byte case catch char class const continue debugger \
        default delete do double else enum eval export extends false final finally float for from function get goto \
        if implements import in instanceof int interface let long meta native new null of package private protected \
        public return satisfies set short static super switch synchronized target this throw throws transient true \
        try typeof undefined using var void volatile while with yield";
    let mut refused: Vec<&str> = words.split_whitespace().filter(|w| !parses_cleanly(&format!("const el = <div {w}=\"x\" />;"))).collect();
    refused.sort();
    let mut listed = JSX_RESERVED_WORDS.to_vec();
    listed.sort();
    assert_eq!(refused, listed);
}

#[test]
fn reads_each_of_them_under_its_stand_in_as_an_attribute_a_namespace_and_a_link_of_an_element_name() {
    for word in JSX_RESERVED_WORDS {
        for source in [
            format!("const el = <div {word}=\"x\" />;"),
            format!("const el = <div {word} />;"),
            format!("const el = <div a:{word}=\"x\" {word}:b={{y}} />;"),
            format!("const el = <Mod.{word} a=\"1\">x</Mod.{word}>;"),
        ] {
            assert!(!parses_cleanly(&source), "{source}");
            assert!(parses_cleanly(&rename_reserved_jsx_names(&source)), "{source}");
        }
    }
}

#[test]
fn the_grammar_still_refuses_the_words_in_the_files_and_reads_their_stand_ins() {
    // When the first assertion fails, the grammar reads them and the renaming can go.
    for source in [IN_BODIES, IN_STORED_TEXT] {
        assert!(!parses_cleanly(source));
        assert!(parses_cleanly(&rename_reserved_jsx_names(source)));
    }
}
