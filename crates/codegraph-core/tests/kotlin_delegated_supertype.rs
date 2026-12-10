//! Upstream 0442e322 (their #3474): `class CachedRepo(inner: Repo) : Repo by inner` gave the class
//! no edge to `Repo`: the delegation_specifier's only child is an explicit_delegation, and the
//! supertype reading looked for a direct user_type or constructor_invocation. It now takes the
//! explicit_delegation's user_type, which the resolver promotes to `implements` against an
//! interface. A bare Kotlin supertype name also resolves only to a type the file can see the way
//! Kotlin looks one up, so `List<T> by list` is Kotlin's `List`, not a project's `object List`.
//! Ported from `__tests__/kotlin-delegated-supertype.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_extract::extract_source;
use codegraph_types::{EdgeKind, Language};
use std::fs;

const SOURCE: &str = "package demo\n\nclass Both : Base(), Drawable by Impl(), Sink by sink {\n    fun own() {\n    }\n}\n\nclass DelegatedImpl(d: Drawable) : Drawable by d\n\nclass Qualified(x: api.IFoo) : api.IFoo by x {\n    fun own() {\n    }\n}\n\nclass Generic<E>(c: Channel<E>) : Channel<E> by c\n\nclass FnType(f: (Int) -> Unit) : (Int) -> Unit by f\n\nobject Single : Drawable by Impl() {\n    fun own() {\n    }\n}\n";

/// `kind name line:column` for each supertype reference made from the node named `name`.
fn supertypes_of(name: &str) -> Vec<String> {
    let result = extract_source("src/demo/By.kt", SOURCE, Language::Kotlin).unwrap();
    let node = result.nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("no node named {name}"));
    result
        .unresolved_references
        .iter()
        .filter(|r| r.from_node_id == node.id && matches!(r.reference_kind.as_str(), "extends" | "implements"))
        .map(|r| format!("{} {} {}:{}", r.reference_kind.as_str(), r.reference_name, r.line, r.column))
        .collect()
}

#[test]
fn the_extractor_reads_the_delegated_interface_as_a_supertype() {
    let cases: &[(&str, &[&str])] = &[
        // In source order, beside a constructor call; a delegate that is a call or a name.
        ("Both", &["extends Base 3:13", "extends Drawable 3:21", "extends Sink 3:41"]),
        ("DelegatedImpl", &["extends Drawable 8:35"]),
        // A qualified type keeps its path; a generic one drops its arguments.
        ("Qualified", &["extends api.IFoo 10:31"]),
        ("Generic", &["extends Channel 15:34"]),
        // A function type names no class, so it gives no supertype.
        ("FnType", &[]),
        ("Single", &["extends Drawable 19:16"]),
    ];
    let misses: Vec<String> = cases
        .iter()
        .filter_map(|(name, want)| {
            let got = supertypes_of(name);
            (got != *want).then(|| format!("{name}: got {got:?}, want {want:?}"))
        })
        .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

const FILES: &[(&str, &str)] = &[
    ("src/main/kotlin/app/security/SecureActivityDelegate.kt", "package app.security\n\ninterface SecureActivityDelegate {\n    fun registerSecureActivity()\n}\n\nclass SecureActivityDelegateImpl : SecureActivityDelegate {\n    override fun registerSecureActivity() {\n    }\n}\n"),
    ("src/main/kotlin/app/ui/BaseActivity.kt", "package app.ui\n\nimport app.security.SecureActivityDelegate\nimport app.security.SecureActivityDelegateImpl\n\nopen class Screen\n\nopen class BaseActivity : Screen(), SecureActivityDelegate by SecureActivityDelegateImpl() {\n    fun start() {\n    }\n}\n"),
    ("src/main/kotlin/app/data/Repo.kt", "package app.data\n\ninterface Repo {\n    fun load(): String\n}\n\nclass DbRepo : Repo {\n    override fun load(): String = \"db\"\n}\n\nclass CachedRepo(private val inner: Repo) : Repo by inner {\n    private var cache: String? = null\n\n    override fun load(): String = cache ?: inner.load()\n}\n\nfun use(repo: Repo): String = repo.load()\n"),
    ("src/main/kotlin/app/library/DisplayMode.kt", "package app.library\n\nsealed class DisplayMode {\n    object List : DisplayMode()\n    object Grid : DisplayMode()\n}\n"),
    ("src/main/kotlin/app/source/FilterList.kt", "package app.source\n\nclass FilterList(val list: List<String>) : List<String> by list {\n    fun firstTwo() = list.take(2)\n}\n"),
    ("src/main/kotlin/app/events/Bus.kt", "package app.events\n\nclass Bus {\n    interface Listener {\n        fun on()\n    }\n\n    class Inner(l: Listener) : Listener by l\n}\n"),
    ("src/main/kotlin/app/ui/Relay.kt", "package app.ui\n\nimport app.events.Bus.Listener\n\nclass Relay(l: Listener) : Listener by l\n"),
    ("src/main/kotlin/app/http/Headers.kt", "package app.http\n\ninterface Headers {\n    fun get(name: String): String?\n}\n"),
    ("src/main/kotlin/app/fetch/Headers.kt", "package app.fetch\n\ninterface Headers {\n    fun get(name: String): String?\n}\n"),
    ("src/main/kotlin/app/server/DelegateHeaders.kt", "package app.server\n\nimport app.http.*\n\nclass DelegateHeaders(private val original: Headers) : Headers by original\n\nclass PlainHeaders : Headers {\n    override fun get(name: String): String? = null\n}\n"),
];

fn graph() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        let abs = dir.path().join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

fn node_in(cg: &CodeGraph, file: &str, name: &str) -> String {
    cg.get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.file_path == file && n.name == name)
        .unwrap_or_else(|| panic!("no node named {name} in {file}"))
        .id
}

/// `kind qualifiedName` of each edge out of `id`, containment left out.
fn targets_of(cg: &CodeGraph, id: &str) -> Vec<String> {
    let mut out: Vec<String> = cg
        .get_outgoing_edges(id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind != EdgeKind::Contains)
        .map(|e| format!("{} {}", e.kind.as_str(), cg.get_node(&e.target).unwrap().unwrap().qualified_name))
        .collect();
    out.sort();
    out
}

fn supertype_edges(cg: &CodeGraph, id: &str) -> Vec<String> {
    targets_of(cg, id).into_iter().filter(|t| t.starts_with("extends ") || t.starts_with("implements ")).collect()
}

#[test]
fn beside_a_superclass_with_a_constructor_call_delegate() {
    let (_dir, cg) = graph();
    let t = targets_of(&cg, &node_in(&cg, "src/main/kotlin/app/ui/BaseActivity.kt", "BaseActivity"));
    assert!(t.contains(&"implements app.security::SecureActivityDelegate".to_string()), "{t:?}");
    assert!(t.contains(&"extends app.ui::Screen".to_string()), "{t:?}");
}

#[test]
fn a_decorator_that_delegates_to_the_object_it_wraps() {
    let (_dir, cg) = graph();
    let t = targets_of(&cg, &node_in(&cg, "src/main/kotlin/app/data/Repo.kt", "CachedRepo"));
    assert!(t.contains(&"implements app.data::Repo".to_string()), "{t:?}");
}

#[test]
fn a_by_of_kotlin_s_own_list_is_no_project_type_s_nested_object_list() {
    let (_dir, cg) = graph();
    assert_eq!(supertype_edges(&cg, &node_in(&cg, "src/main/kotlin/app/source/FilterList.kt", "FilterList")), Vec::<String>::new());
}

#[test]
fn a_nested_interface_from_inside_its_owner_or_through_an_import() {
    let (_dir, cg) = graph();
    let inner = targets_of(&cg, &node_in(&cg, "src/main/kotlin/app/events/Bus.kt", "Inner"));
    assert!(inner.contains(&"implements app.events::Bus::Listener".to_string()), "Inner: {inner:?}");
    let relay = targets_of(&cg, &node_in(&cg, "src/main/kotlin/app/ui/Relay.kt", "Relay"));
    assert!(relay.contains(&"implements app.events::Bus::Listener".to_string()), "Relay: {relay:?}");
}

#[test]
fn of_two_same_named_interfaces_the_one_the_file_imports() {
    let (_dir, cg) = graph();
    let file = "src/main/kotlin/app/server/DelegateHeaders.kt";
    for name in ["DelegateHeaders", "PlainHeaders"] {
        assert_eq!(supertype_edges(&cg, &node_in(&cg, file, name)), ["implements app.http::Headers"], "{name}");
    }
}

#[test]
fn a_call_through_the_interface_reaches_the_decorator_s_override() {
    let (_dir, cg) = graph();
    let load = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.file_path == "src/main/kotlin/app/data/Repo.kt" && n.qualified_name == "app.data::Repo::load")
        .unwrap();
    let t = targets_of(&cg, &load.id);
    assert!(t.contains(&"calls app.data::DbRepo::load".to_string()), "{t:?}");
    assert!(t.contains(&"calls app.data::CachedRepo::load".to_string()), "{t:?}");
}
