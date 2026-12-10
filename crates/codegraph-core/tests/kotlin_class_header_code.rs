//! Upstream 358c2734 (their #3469, issue #3410): the code a Kotlin class or object writes in its
//! header is the class's own: a constructor parameter's default value, the arguments of the
//! superclass constructor it calls, and the expression after `by` it delegates an interface to
//! (`class BaseActivity : AppCompatActivity(), SecureActivityDelegate by SecureActivityDelegateImpl() {`).
//! A bodiless class always walked its header as its body; a class with a body walked only the
//! body, so those calls linked nowhere. Ported from `__tests__/kotlin-class-header-code.test.ts`
//! (one engine here).
use codegraph_core::CodeGraph;
use codegraph_extract::extract_source;
use codegraph_types::{EdgeKind, Language};
use std::fs;

const SOURCE: &str = r#"package demo

class HeaderCode(
    val a: WidgetK = WidgetK(1),
    b: Int = 2,
    val cb: () -> Unit = { helper() },
    val d: Repo = Repo.create(),
) : OpenBase(compute(3), ::topLevel), Drawable by makeDrawable(seed()) {
    fun own() {
        helper()
    }
}

object HeaderObject : OpenBase(objArg()), Drawable by Defaults.INSTANCE {
    fun own() {
        helper()
    }
}

class AnonDelegate : Runnable by object : Runnable {
    override fun run() {
        helper()
    }
} {
    fun own() {
    }
}

enum class EnumHeader(val v: Int = enumDefault()) {
    A, B;
    fun own() {
    }
}

class Outer {
    companion object : Factory by factoryOf(companionArg()) {
        fun c() {
        }
    }
}

class Bodiless(val b: Int = initB()) : OpenBase(readCfg2())

fun topLevel() {}
"#;

/// `kind name line:column` for each reference made from the node named `name`.
fn refs_from(result: &codegraph_types::ExtractionResult, name: &str) -> Vec<String> {
    let node = result.nodes.iter().find(|n| n.name == name).unwrap_or_else(|| panic!("no node named {name}"));
    let mut out: Vec<String> = result
        .unresolved_references
        .iter()
        .filter(|r| r.from_node_id == node.id)
        .map(|r| format!("{} {} {}:{}", r.reference_kind.as_str(), r.reference_name, r.line, r.column))
        .collect();
    out.sort();
    out
}

#[test]
fn the_extractor_walks_a_bodied_class_header_as_the_class() {
    let result = extract_source("src/demo/Header.kt", SOURCE, Language::Kotlin).unwrap();
    // Defaults (a call, a lambda's call, a qualified call), the superclass constructor's arguments
    // (a call, a function reference), the delegate (a call and the call in its arguments). `own`'s
    // call stays its own. The delegated interface is a supertype (kotlin_delegated_supertype.rs).
    assert_eq!(
        refs_from(&result, "HeaderCode"),
        [
            "calls Repo.create 7:18",
            "calls WidgetK 4:21",
            "calls compute 8:13",
            "calls helper 6:27",
            "calls makeDrawable 8:50",
            "calls seed 8:63",
            "extends Drawable 8:38",
            "extends OpenBase 8:4",
            "function_ref topLevel 8:27",
        ]
    );
    assert!(refs_from(&result, "own").contains(&"calls helper 10:8".to_string()));

    // An object: its superclass constructor's arguments. A property read as the delegate links
    // nothing, as it doesn't in a bodiless header.
    assert_eq!(refs_from(&result, "HeaderObject"), ["calls objArg 14:31", "extends Drawable 14:42", "extends OpenBase 14:22"]);

    // An object expression as the delegate is an anonymous class like any other.
    assert_eq!(refs_from(&result, "AnonDelegate"), ["extends Runnable 20:21", "instantiates Runnable 20:42"]);
    let anon = result.nodes.iter().find(|n| n.name == "<Runnable$anon@20>").expect("the anonymous class");
    assert_eq!(anon.kind.as_str(), "class");
    let run = result.nodes.iter().find(|n| n.name == "run").expect("run");
    assert_eq!(run.kind.as_str(), "method");
    assert_eq!(refs_from(&result, "run"), ["calls helper 22:8"]);

    // An enum class's constructor defaults.
    assert_eq!(refs_from(&result, "EnumHeader"), ["calls enumDefault 29:35"]);

    // Unchanged: a companion object's header was always walked (for the class around it), and so
    // was a bodiless class's.
    assert_eq!(refs_from(&result, "Outer"), ["calls companionArg 36:44", "calls factoryOf 36:34"]);
    assert_eq!(refs_from(&result, "Bodiless"), ["calls initB 42:28", "calls readCfg2 42:48", "extends OpenBase 42:39"]);
}

const FILES: &[(&str, &str)] = &[
    (
        "src/main/kotlin/app/security/SecureActivityDelegate.kt",
        "package app.security\n\ninterface SecureActivityDelegate {\n    fun registerSecureActivity()\n}\n\nclass SecureActivityDelegateImpl : SecureActivityDelegate {\n    override fun registerSecureActivity() {\n    }\n}\n",
    ),
    (
        "src/main/kotlin/app/ui/BaseActivity.kt",
        "package app.ui\n\nimport app.security.SecureActivityDelegate\nimport app.security.SecureActivityDelegateImpl\n\nopen class Screen(val title: String)\n\nfun screenTitle(): String = \"home\"\n\nopen class BaseActivity : Screen(screenTitle()), SecureActivityDelegate by SecureActivityDelegateImpl() {\n    fun start() {\n        registerSecureActivity()\n    }\n}\n",
    ),
    (
        "src/main/kotlin/app/data/Repo.kt",
        "package app.data\n\ninterface Clock {\n    fun now(): Long\n}\n\nclass SystemClock : Clock {\n    override fun now(): Long = 0\n}\n\nclass Repo(private val clock: Clock = SystemClock()) {\n    fun stamp() = clock.now()\n}\n\nopen class Loader(val seed: Int)\n\nfun loadDefaults(): Int = 1\n\nobject Registry : Loader(loadDefaults()) {\n    fun get() {\n    }\n}\n",
    ),
];

fn index() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// `kind qualified_name` of what the class or object named `name` in `file` links to.
fn targets_of(cg: &CodeGraph, file: &str, name: &str) -> Vec<String> {
    let node = cg
        .get_nodes_by_file(file)
        .unwrap()
        .into_iter()
        .find(|n| n.name == name)
        .unwrap_or_else(|| panic!("no node named {name} in {file}"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&node.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind != EdgeKind::Contains)
        .filter_map(|e| cg.get_node(&e.target).unwrap().map(|t| format!("{} {}", e.kind.as_str(), t.qualified_name)))
        .collect();
    out.sort();
    out
}

// A call that names a class resolves to it as an instantiation.
#[test]
fn a_by_delegate_and_a_superclass_constructor_argument_link_from_the_class() {
    let (_dir, cg) = index();
    let targets = targets_of(&cg, "src/main/kotlin/app/ui/BaseActivity.kt", "BaseActivity");
    assert!(targets.contains(&"instantiates app.security::SecureActivityDelegateImpl".to_string()), "{targets:?}");
    assert!(targets.contains(&"calls app.ui::screenTitle".to_string()), "{targets:?}");
}

#[test]
fn a_constructor_parameter_default_links_from_the_class() {
    let (_dir, cg) = index();
    let targets = targets_of(&cg, "src/main/kotlin/app/data/Repo.kt", "Repo");
    assert!(targets.contains(&"instantiates app.data::SystemClock".to_string()), "{targets:?}");
}

#[test]
fn an_object_s_superclass_constructor_argument_links_from_the_object() {
    let (_dir, cg) = index();
    let targets = targets_of(&cg, "src/main/kotlin/app/data/Repo.kt", "Registry");
    assert!(targets.contains(&"calls app.data::loadDefaults".to_string()), "{targets:?}");
}
