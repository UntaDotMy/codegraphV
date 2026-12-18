//! Upstream 3974d58a (#3498): a project that writes `class=` and `for=` in JSX. In a Vue
//! `<script>`, a `.jsx` or a `.js` file the JavaScript grammar refuses a reserved word as a JSX
//! name, and the statement around the element was lost with what it declared and called. Ported
//! from the project cases of `__tests__/jsx-reserved-names.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, Node};
use std::fs;

const PROJECT: &[(&str, &str)] = &[
    ("package.json", r#"{"name":"app","dependencies":{"preact":"^10.0.0","vue":"^3.5.0"}}"#),
    ("src/helper.js", "export function helper(label) { return String(label).trim(); }\nexport function onPick(e) { return e; }\n"),
    ("src/icons.js", "export default function Default() { return null; }\n"),
    (
        "src/Title.jsx",
        r#"import { helper, onPick } from './helper';

export function Title({ label }) {
  const text = helper(label);
  return <div class="title" onClick={onPick}>{text}</div>;
}

export const Fancy = () => <label for="name">{helper('a')}</label>;

export function Other() {
  return <Title label="x" default />;
}
"#,
    ),
    (
        "src/Shell.jsx",
        r#"import { helper } from './helper';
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
"#,
    ),
    // JSX in a `.js` file, as Preact and older React projects write it.
    (
        "src/plain.js",
        r#"import { helper } from './helper';
export function render() {
  return <span class="x">{helper('b')}</span>;
}
export function after() { return helper('c'); }
"#,
    ),
    // The report's file, as it is: a Vue component whose plain <script> renders with JSX.
    (
        "src/components/Title.vue",
        r#"<script>
export default {
  data() {
    return { label: 'Hello' };
  },
  render() {
    return <div class="title">{this.label}</div>;
  }
};
</script>
"#,
    ),
    // The same with something for the element to call.
    (
        "src/components/Label.vue",
        r#"<script>
import { helper } from '../helper';
export default {
  data() {
    return { label: 'Hello' };
  },
  render() {
    return <div class="title">{helper(this.label)}</div>;
  }
};
</script>
"#,
    ),
    // lang="jsx" is read as JavaScript too.
    (
        "src/components/Field.vue",
        r#"<script lang="jsx">
import { helper } from '../helper';
export default {
  render() {
    return <label for="name" class="field">{helper('f')}</label>;
  }
};
</script>
"#,
    ),
    // Nothing that should change: the words as JavaScript's own, and in text.
    (
        "src/keep.js",
        r#"import { helper } from './helper';
export class Keep { for(list) { return new Keep(list); } }
export const html = '<div class="x"></div><label for="y"></label>';
export const page = (name) => `<div class="page" for="${helper(name)}"></div>`;
// <div class="x" />
export const options = { class: 'a', for: 'b', default: helper('d') };
"#,
    ),
];

fn indexed() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in PROJECT {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

fn sources() -> impl Iterator<Item = &'static str> {
    PROJECT.iter().map(|(f, _)| *f).filter(|f| *f != "package.json")
}

fn named(cg: &CodeGraph, file: &str, kind: &str, name: &str) -> Node {
    let nodes = cg.store().get_nodes_by_file(file).unwrap();
    nodes.into_iter().find(|n| n.kind.as_str() == kind && n.name == name).unwrap_or_else(|| panic!("{kind} {name} in {file}"))
}

/// The names of what `node` calls.
fn calls(cg: &CodeGraph, node: &Node) -> Vec<String> {
    let mut out: Vec<String> = cg
        .store()
        .get_outgoing_edges(&node.id, &[EdgeKind::Calls], None)
        .unwrap()
        .into_iter()
        .filter_map(|e| cg.store().get_node_by_id(&e.target).unwrap().map(|n| n.name))
        .collect();
    out.sort();
    out
}

#[test]
fn reports_no_file_as_one_that_could_not_be_parsed() {
    let (_dir, cg) = indexed();
    for file in sources() {
        let record = cg.store().get_file_by_path(file).unwrap().unwrap_or_else(|| panic!("{file} is stored"));
        let errors = record.errors.unwrap_or_default();
        assert!(errors.is_empty(), "{file}: {errors:?}");
    }
}

#[test]
fn links_the_calls_made_in_the_reports_vue_component() {
    let (_dir, cg) = indexed();
    // `data` and `render` were there before, from the options the component declares; the call was not.
    assert_eq!(calls(&cg, &named(&cg, "src/components/Label.vue", "method", "render")), ["helper"]);
    let mut methods: Vec<String> = cg
        .store()
        .get_nodes_by_file("src/components/Title.vue")
        .unwrap()
        .into_iter()
        .filter(|n| n.kind.as_str() == "method")
        .map(|n| n.name)
        .collect();
    methods.sort();
    assert_eq!(methods, ["data", "render"]);
    assert_eq!(calls(&cg, &named(&cg, "src/components/Field.vue", "method", "render")), ["helper"]);
}

#[test]
fn keeps_the_components_and_calls_of_a_jsx_and_a_js_file() {
    let (_dir, cg) = indexed();
    assert_eq!(calls(&cg, &named(&cg, "src/Title.jsx", "function", "Title")), ["helper"]);
    assert_eq!(calls(&cg, &named(&cg, "src/Title.jsx", "function", "Fancy")), ["helper"]);
    assert_eq!(calls(&cg, &named(&cg, "src/Title.jsx", "function", "Other")), ["Title"]);
    assert_eq!(calls(&cg, &named(&cg, "src/plain.js", "function", "render")), ["helper"]);
    assert_eq!(calls(&cg, &named(&cg, "src/plain.js", "function", "after")), ["helper"]);
    // An element named through `this` and through a module's default.
    assert!(calls(&cg, &named(&cg, "src/Shell.jsx", "method", "render")).contains(&"helper".to_string()));
    assert_eq!(calls(&cg, &named(&cg, "src/Shell.jsx", "function", "after")), ["helper"]);
    assert_eq!(named(&cg, "src/Shell.jsx", "constant", "banner").signature.as_deref(), Some("= <div class=\"banner\" for=\"x\">hi</div>"));
}

#[test]
fn stores_no_stand_in_anywhere() {
    let (_dir, cg) = indexed();
    for file in sources() {
        for node in cg.store().get_nodes_by_file(file).unwrap() {
            let text = format!("{} {} {}", node.name, node.qualified_name, node.signature.clone().unwrap_or_default());
            assert!(!text.contains("_$"), "{file}: {text}");
            for edge in cg.store().get_outgoing_edges(&node.id, &[], None).unwrap() {
                assert!(!serde_json::to_string(&edge.metadata).unwrap().contains("_$"), "{file}");
            }
        }
    }
}

#[test]
fn leaves_the_words_where_they_are_javascripts_own_and_in_text() {
    let (_dir, cg) = indexed();
    named(&cg, "src/keep.js", "class", "Keep");
    named(&cg, "src/keep.js", "method", "for");
    assert_eq!(named(&cg, "src/keep.js", "constant", "html").signature.as_deref(), Some(r#"= '<div class="x"></div><label for="y"></label>'"#));
    assert_eq!(calls(&cg, &named(&cg, "src/keep.js", "function", "page")), ["helper"]);
    assert_eq!(named(&cg, "src/keep.js", "constant", "options").signature.as_deref(), Some("= { class: 'a', for: 'b', default: helper('d') }"));
}

/// Preact, Solid and Vue JSX all write `class=` and `for=`; no component or call may be lost.
const FRAMEWORKS: &[(&str, &str)] = &[
    ("package.json", r#"{"name":"app","dependencies":{"preact":"^10.0.0","solid-js":"^1.9.0","vue":"^3.5.0"}}"#),
    ("src/helper.js", "export function helper(label) { return String(label).trim(); }\n"),
    (
        "src/preact/Title.jsx",
        r#"import { h } from 'preact';
import { helper } from '../helper';

export function PreactTitle({ label }) {
  return <div class="title"><label for="name">{helper(label)}</label></div>;
}

export const PreactField = () => <label for="name" class="field">{helper('preact')}</label>;
"#,
    ),
    (
        "src/solid/Title.jsx",
        r#"import { createSignal } from 'solid-js';
import { helper } from '../helper';

export function SolidTitle(props) {
  const label = createSignal(props.label)[0];
  return <div class="title"><label for="name">{helper(props.label)}</label></div>;
}

export const SolidField = () => <label for="name" class="field">{helper('solid')}</label>;
"#,
    ),
    (
        "src/vue/SetupTitle.vue",
        r#"<script setup lang="jsx">
import { helper } from '../helper';

const VueTitle = () => <div class="title"><label for="name">{helper('vue')}</label></div>;
</script>
"#,
    ),
];

#[test]
fn keeps_preact_solid_and_vue_components_that_write_class_and_for() {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in FRAMEWORKS {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    for (file, _) in FRAMEWORKS.iter().filter(|(f, _)| *f != "package.json") {
        let record = cg.store().get_file_by_path(file).unwrap().unwrap_or_else(|| panic!("{file} is stored"));
        let errors = record.errors.unwrap_or_default();
        assert!(errors.is_empty(), "{file}: {errors:?}");
        for node in cg.store().get_nodes_by_file(file).unwrap() {
            let text = format!("{} {} {}", node.name, node.qualified_name, node.signature.clone().unwrap_or_default());
            assert!(!text.contains("_$"), "{file}: {text}");
        }
    }
    for (file, name) in [
        ("src/preact/Title.jsx", "PreactTitle"),
        ("src/preact/Title.jsx", "PreactField"),
        ("src/solid/Title.jsx", "SolidTitle"),
        ("src/solid/Title.jsx", "SolidField"),
        ("src/vue/SetupTitle.vue", "VueTitle"),
    ] {
        assert_eq!(calls(&cg, &named(&cg, file, "function", name)), ["helper"], "{file} {name}");
    }
}
