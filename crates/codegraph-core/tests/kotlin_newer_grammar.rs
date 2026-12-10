//! Upstream 69bbb389 (their #3419, issue #3410): both engines build fwcd/tree-sitter-kotlin
//! main@d6af96d instead of the 0.3.8 tag. 0.3.8 lexed a modifier keyword as a modifier wherever one
//! could start a declaration, so a call named after one at the start of a statement was a parse
//! error (Gradle's `allOpen { annotation(…) }`, a class's own `open()`). The newer grammar also
//! reads an explicit backing field (`field = MutableStateFlow(S())`, Kotlin 2.x) and a
//! multi-dollar string, whose `$$` the pre-parse no longer strips. Ported from upstream's
//! `__tests__/kotlin-modifier-named-calls.test.ts`, `__tests__/kotlin-backing-field.test.ts` and the
//! case `__tests__/kotlin-newer-syntax.test.ts` gained (one engine here).
use codegraph_core::CodeGraph;
use codegraph_extract::extract_source;
use codegraph_types::{EdgeKind, ExtractionResult, Language};
use std::fs;

const GRADLE: &str = "plugins {\n    kotlin(\"plugin.jpa\") version \"2.1.0\"\n}\n\nallOpen {\n    annotation(\"jakarta.persistence.Entity\")\n    annotation(\"jakarta.persistence.MappedSuperclass\")\n}\n\nnoArg {\n    annotation(\"jakarta.persistence.Entity\")\n}\n";

const DOOR: &str = "package com.example\n\nimport com.example.support.Lock\n\nclass Door {\n    fun open() {}\n    fun close() {}\n    fun inline(x: Int): Int = x\n\n    fun reopen() {\n        open()\n    }\n\n    fun toggle(isOpen: Boolean) {\n        if (isOpen) close() else open()\n    }\n\n    fun widen(): Int {\n        inline(1)\n        return 0\n    }\n}\n";

const MODIFIERS: &str = "package com.example\n\nimport com.example.support.Lock\n\nactual open class Lockable {\n    internal val lock = Lock()\n}\n\ninternal sealed interface Argument {\n    fun render(): String\n}\n\nclass Holder(\n    @JvmField @Transient internal val coroutine: Any?,\n    private vararg val tables: String\n)\n";

const BACKING: &str = "package app\n\nclass StatsViewModel : ViewModel() {\n    val state: StateFlow<State>\n        field = MutableStateFlow(State())\n\n    val refreshing: StateFlow<Boolean>\n        field: MutableStateFlow<Boolean> = MutableStateFlow(loading())\n\n    fun loading(): Boolean = false\n}\n\nclass State\n";

fn parse_errors(result: &ExtractionResult) -> Vec<String> {
    result.errors.iter().filter(|e| e.code.as_deref() == Some("parse_error")).map(|e| e.message.clone()).collect()
}

fn call_names(result: &ExtractionResult) -> Vec<String> {
    result.unresolved_references.iter().filter(|r| r.reference_kind.as_str() == "calls").map(|r| r.reference_name.clone()).collect()
}

#[test]
fn a_gradle_script_calling_annotation_in_all_open_and_no_arg_parses_clean_and_keeps_the_calls() {
    let result = extract_source("build.gradle.kts", GRADLE, Language::Kotlin).unwrap();
    assert_eq!(parse_errors(&result), Vec::<String>::new());
    let calls = call_names(&result);
    assert_eq!(calls.iter().filter(|n| *n == "annotation").count(), 3, "{calls:?}");
    for name in ["allOpen", "noArg", "plugins"] {
        assert!(calls.iter().any(|n| n == name), "{name} in {calls:?}");
    }
}

#[test]
fn a_statement_start_open_or_inline_parses_as_a_call_also_after_else() {
    let result = extract_source("src/Door.kt", DOOR, Language::Kotlin).unwrap();
    assert_eq!(parse_errors(&result), Vec::<String>::new());
    let calls = call_names(&result);
    assert_eq!(calls.iter().filter(|n| *n == "open").count(), 2, "{calls:?}");
    assert!(calls.iter().any(|n| n == "inline"), "{calls:?}");
}

#[test]
fn a_run_of_modifiers_before_a_declaration_stays_modifiers() {
    // `actual open class` read as two infix calls, or `@Transient internal` ending the modifier
    // run so `internal` names the parameter, would be a parse error or a lost class here.
    let result = extract_source("src/Lockable.kt", MODIFIERS, Language::Kotlin).unwrap();
    assert_eq!(parse_errors(&result), Vec::<String>::new());
    let kind = |name: &str| result.nodes.iter().find(|n| n.name == name).map(|n| n.kind.as_str().to_string());
    assert_eq!(kind("Lockable").as_deref(), Some("class"));
    assert_eq!(kind("lock").as_deref(), Some("field"));
    assert_eq!(kind("Argument").as_deref(), Some("interface"));
    assert_eq!(kind("render").as_deref(), Some("method"));
    assert_eq!(kind("Holder").as_deref(), Some("class"));
}

#[test]
fn reopen_and_toggle_call_the_class_s_own_open_and_widen_its_inline() {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in [("build.gradle.kts", GRADLE), ("src/main/kotlin/com/example/Door.kt", DOOR)] {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let nodes = cg.get_nodes_by_file("src/main/kotlin/com/example/Door.kt").unwrap();
    let id = |name: &str| nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("{name}")).id.clone();
    let callees = |name: &str| -> Vec<String> {
        cg.get_outgoing_edges(&id(name)).unwrap().into_iter().filter(|e| e.kind == EdgeKind::Calls).map(|e| e.target).collect()
    };
    assert!(callees("reopen").contains(&id("open")), "reopen");
    assert!(callees("toggle").contains(&id("open")), "toggle open");
    assert!(callees("toggle").contains(&id("close")), "toggle close");
    assert!(callees("widen").contains(&id("inline")), "widen");
}

/// `kind name` of each reference the property named `name` makes.
fn refs_from(result: &ExtractionResult, name: &str) -> Vec<String> {
    let Some(property) = result.nodes.iter().find(|n| n.name == name) else { return Vec::new() };
    result
        .unresolved_references
        .iter()
        .filter(|r| r.from_node_id == property.id)
        .map(|r| format!("{} {}", r.reference_kind.as_str(), r.reference_name))
        .collect()
}

#[test]
fn an_explicit_backing_field_s_initializer_calls_belong_to_the_property_and_mint_no_field() {
    let result = extract_source("src/StatsViewModel.kt", BACKING, Language::Kotlin).unwrap();
    assert_eq!(parse_errors(&result), Vec::<String>::new());
    assert!(!result.nodes.iter().any(|n| n.name == "field"));
    let state = refs_from(&result, "state");
    for want in ["calls MutableStateFlow", "calls State"] {
        assert!(state.iter().any(|r| r == want), "state: {want} in {state:?}");
    }
    let refreshing = refs_from(&result, "refreshing");
    for want in ["calls MutableStateFlow", "calls loading"] {
        assert!(refreshing.iter().any(|r| r == want), "refreshing: {want} in {refreshing:?}");
    }
}

#[test]
fn a_multi_dollar_string_whose_interpolation_is_literal_text_parses_clean() {
    // Without its `$$`, `${spring.exposed.show-sql:false}` is an interpolation that is no
    // expression, and the file stopped parsing (#3410).
    let src = "package app\n\nclass Config {\n    @Value($$\"${spring.exposed.show-sql:false}\")\n    var showSql: Boolean = false\n\n    fun after(): Int = 1\n}\n";
    let result = extract_source("src/Config.kt", src, Language::Kotlin).unwrap();
    assert_eq!(parse_errors(&result), Vec::<String>::new());
    assert_eq!(result.nodes.iter().find(|n| n.name == "after").map(|n| n.kind.as_str()), Some("method"));
}
