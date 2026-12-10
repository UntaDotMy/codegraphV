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
use codegraph_extract::extract_source;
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
