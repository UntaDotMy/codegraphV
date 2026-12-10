//! Upstream adad3152 (their #3244/#3332): a PHP call on a freshly built object,
//! `(new SettingClient())->getSet(1)`, reaches the method of the class the written name means where
//! the call is written: through the file's namespace and `use` imports, or the class around the call
//! for `new self` / `new static` / `new parent`, its own method or one it inherits. Before, such a
//! call linked nothing at all, even with one class of the name. Ported from
//! `__tests__/php-new-object-receiver.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

const FILES: &[(&str, &str)] = &[
    // Not upstream's: `new self` inside an anonymous class is that class, never the named class
    // whose method writes `new class`.
    ("anon.php", "<?php\nclass Outer\n{\n    public function fresh() { return 1; }\n    public function make()\n    {\n        (new self)->fresh();\n        return new class {\n            public function go() { return (new self)->fresh(); }\n        };\n    }\n}\n"),
    ("src/A/Client/SettingClient.php", "<?php\nnamespace App\\A\\Client;\n\nclass SettingClient\n{\n    public function getSet($id) { return $id; }\n}\n"),
    ("src/B/Client/SettingClient.php", "<?php\nnamespace App\\B\\Client;\n\nclass SettingClient\n{\n    public function getSet($id) { return $id; }\n}\n"),
    ("src/C/Client/SettingClient.php", "<?php\nnamespace App\\C\\Client;\n\nclass SettingClient\n{\n    public function getSet($id) { return $id; }\n}\n"),
    ("src/A/Api/FooApi.php", "<?php\nnamespace App\\A\\Api;\nuse App\\A\\Client\\SettingClient;\nclass FooApi { public function run() { return (new SettingClient())->getSet(1); } }\n"),
    ("src/B/Api/BarApi.php", "<?php\nnamespace App\\B\\Api;\nuse App\\B\\Client\\SettingClient;\nclass BarApi { public function run() { $client = new SettingClient(); return $client->getSet(2); } }\n"),
    ("src/C/Api/BazApi.php", "<?php\nnamespace App\\C\\Api;\nuse App\\C\\Client\\SettingClient;\nclass BazApi {\n    private $client;\n    public function __construct() { $this->client = new SettingClient(); }\n    public function run() { return $this->client->getSet(3); }\n}\n"),
    ("src/B/Api/Forms.php", "<?php\nnamespace App\\B\\Api;\nuse App\\B\\Client\\SettingClient;\nclass Forms\n{\n    public function bare() { return (new SettingClient)->getSet(1); }\n    public function withArgs($x) { return (new SettingClient($x, 'a(b'))->getSet(1); }\n    public function qualified() { return (new \\App\\C\\Client\\SettingClient())->getSet(1); }\n}\nfunction helper() { return (new SettingClient())->getSet(1); }\n"),
    ("src/A/Client/BaseClient.php", "<?php\nnamespace App\\A\\Client;\n\nabstract class BaseClient\n{\n    public function ping() { return true; }\n}\n"),
    ("src/A/Client/ChildClient.php", "<?php\nnamespace App\\A\\Client;\n\nclass ChildClient extends BaseClient\n{\n}\n"),
    ("src/A/Client/Builder.php", "<?php\nnamespace App\\A\\Client;\n\nclass Builder\n{\n    public function make() { return (new static)->fresh(); }\n    public function again() { return (new self())->fresh(); }\n    public function fresh() { return $this; }\n}\n"),
    ("src/A/Client/ChildBuilder.php", "<?php\nnamespace App\\A\\Client;\n\nclass ChildBuilder extends Builder\n{\n    public function up() { return (new parent())->fresh(); }\n    public function down() { return (new static())->fresh(); }\n    public function fresh() { return $this; }\n}\n"),
    ("src/C/Client/Other.php", "<?php\nnamespace App\\C\\Client;\n\nclass Other\n{\n    public function fresh() { return $this; }\n    public function getParameters() { return []; }\n}\n"),
    ("src/A/Api/Inherited.php", "<?php\nnamespace App\\A\\Api;\nuse App\\A\\Client\\ChildClient;\nclass Inherited\n{\n    public function run() { return (new ChildClient())->ping(); }\n    // A class from outside the project: no project method is it.\n    public function reflect($f) { return (new \\ReflectionFunction($f))->getParameters(); }\n}\n"),
];

/// The project indexed in a fresh directory, as upstream's `beforeAll` (one per test: a
/// `CodeGraph` is not `Send`, so tests can't share one).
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

/// The qualified names of what `calls` edges from `caller` reach, sorted.
fn callees(cg: &CodeGraph, caller: &str) -> Vec<String> {
    let mut out: Vec<String> = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .filter(|n| n.qualified_name == caller)
        .flat_map(|n| cg.get_outgoing_edges(&n.id).unwrap())
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| cg.get_node(&e.target).unwrap().unwrap().qualified_name)
        .collect();
    out.sort();
    out
}

/// Every caller whose callees differ, reported together.
fn check(cases: &[(&str, &[&str])]) {
    let (_dir, cg) = graph();
    let misses: Vec<String> = cases
        .iter()
        .filter_map(|(caller, want)| {
            let got = callees(&cg, caller);
            (got != *want).then(|| format!("{caller}: got {got:?}, want {want:?}"))
        })
        .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn the_issue_s_repro_each_caller_reaches_the_client_its_file_imports() {
    check(&[
        ("App\\A\\Api::FooApi::run", &["App\\A\\Client::SettingClient::getSet"]),
        ("App\\B\\Api::BarApi::run", &["App\\B\\Client::SettingClient::getSet"]),
        ("App\\C\\Api::BazApi::run", &["App\\C\\Client::SettingClient::getSet"]),
    ]);
}

#[test]
fn links_the_construction_without_parentheses_with_arguments_fully_qualified_and_in_a_function() {
    check(&[
        ("App\\B\\Api::Forms::bare", &["App\\B\\Client::SettingClient::getSet"]),
        ("App\\B\\Api::Forms::withArgs", &["App\\B\\Client::SettingClient::getSet"]),
        ("App\\B\\Api::Forms::qualified", &["App\\C\\Client::SettingClient::getSet"]),
        ("App\\B\\Api::helper", &["App\\B\\Client::SettingClient::getSet"]),
    ]);
}

#[test]
fn reaches_a_method_the_class_inherits_and_the_class_around_the_call_for_new_self_and_new_static() {
    check(&[
        ("App\\A\\Api::Inherited::run", &["App\\A\\Client::BaseClient::ping"]),
        ("App\\A\\Client::Builder::make", &["App\\A\\Client::Builder::fresh"]),
        ("App\\A\\Client::Builder::again", &["App\\A\\Client::Builder::fresh"]),
        ("App\\A\\Client::ChildBuilder::up", &["App\\A\\Client::Builder::fresh"]),
        ("App\\A\\Client::ChildBuilder::down", &["App\\A\\Client::ChildBuilder::fresh"]),
    ]);
}

#[test]
fn links_nothing_for_a_class_from_outside_the_project() {
    check(&[
        ("App\\A\\Api::Inherited::reflect", &[]),
    ]);
}

/// Not upstream's: of the two `(new self)->fresh()` calls, only the one in `Outer::make` reaches
/// `Outer::fresh`; the one inside the anonymous class means that class, which has no `fresh`.
#[test]
fn new_self_inside_an_anonymous_class_is_not_the_class_around_it() {
    let (_dir, cg) = graph();
    let fresh = cg.get_all_nodes().unwrap().into_iter().find(|n| n.qualified_name == "Outer::fresh").expect("Outer::fresh");
    let callers: Vec<String> = cg
        .get_incoming_edges(&fresh.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .map(|e| format!("{}@{}", cg.get_node(&e.source).unwrap().unwrap().qualified_name, e.line.unwrap_or(0)))
        .collect();
    assert_eq!(callers, ["Outer::make@7"]);
}
