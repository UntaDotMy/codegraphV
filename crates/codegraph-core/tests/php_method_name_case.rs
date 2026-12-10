//! Upstream 7e57aa16 (their #3297/#3361): PHP method names ignore case, as its function and
//! class names do: a call spelled `PriceConverter::CalcBasePrice(1)` or `$c->GetRate()` runs
//! `calcBasePrice()` / `getRate()`. The method lookups compared names exactly, so every call written
//! in another case linked nothing. A spelling that matches exactly still wins over another case.
//! Ported from `__tests__/php-method-name-case.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("lib.php", "<?php\nclass PriceConverter\n{\n    public static function calcBasePrice($amount)\n    {\n        return $amount * 2;\n    }\n\n    public function getRate()\n    {\n        return 1;\n    }\n\n    public function viaThis()\n    {\n        return $this->GETRATE() + self::CALCBASEPRICE(1) + static::calcbaseprice(2);\n    }\n}\n\nclass ChildConverter extends PriceConverter\n{\n}\n"),
    ("case.php", "<?php\nrequire_once 'lib.php';\n\nfunction exact_case()\n{\n    $c = new PriceConverter();\n    return $c->getRate() + PriceConverter::calcBasePrice(1);\n}\n\nfunction static_other_case()\n{\n    return PriceConverter::CalcBasePrice(1);\n}\n\nfunction instance_other_case()\n{\n    $c = new PriceConverter();\n    return $c->GetRate();\n}\n\nfunction class_other_case()\n{\n    return priceconverter::calcBasePrice(1);\n}\n\nfunction inherited_other_case()\n{\n    $c = new ChildConverter();\n    return $c->GetRATE() + ChildConverter::CalcBasePrice(3);\n}\n"),
    ("pair.php", "<?php\nclass Lower { public function run() { return 1; } }\nclass Upper { public function RUN() { return 2; } }\nfunction pair() { $l = new Lower(); $u = new Upper(); return $l->RUN() + $u->run(); }\n"),
    // Not upstream's: one file spells a name two ways, and a third class owns neither spelling.
    // Upstream's findOwnMethod recurses between the spellings without end here.
    ("spellings.php", "<?php\nclass Lower2 { public function run() { return 1; } }\nclass Upper2 { public function RUN() { return 2; } }\nclass Third\n{\n    public function go() { return $this->Run(); }\n}\nfunction third_exact() { $t = new Third(); return $t->run(); }\nfunction third_other() { $t = new Third(); return $t->Run(); }\n"),
    ("src/Money/Conv.php", "<?php\nnamespace App\\Money;\n\nclass Conv\n{\n    public static function toCents($amount) { return $amount * 100; }\n}\n"),
    ("src/Shop/Cart.php", "<?php\nnamespace App\\Shop;\n\nuse App\\Money\\Conv;\n\nclass Cart\n{\n    public function imported() { return Conv::TOCENTS(1); }\n    public function qualified() { return \\App\\Money\\Conv::ToCents(2); }\n}\n"),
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
fn the_issue_s_repro_all_four_functions_call_the_methods() {
    check(&[
        ("exact_case", &["PriceConverter::calcBasePrice", "PriceConverter::getRate"]),
        ("static_other_case", &["PriceConverter::calcBasePrice"]),
        ("instance_other_case", &["PriceConverter::getRate"]),
        ("class_other_case", &["PriceConverter::calcBasePrice"]),
    ]);
}

#[test]
fn an_inherited_method_and_this_self_and_static_in_another_case() {
    check(&[
        ("inherited_other_case", &["PriceConverter::calcBasePrice", "PriceConverter::getRate"]),
        ("PriceConverter::viaThis", &["PriceConverter::calcBasePrice", "PriceConverter::calcBasePrice", "PriceConverter::getRate"]),
        ("pair", &["Lower::run", "Upper::RUN"]),
    ]);
}

#[test]
fn a_static_call_through_a_use_import_or_a_fully_qualified_class_name_in_another_case() {
    check(&[
        ("App\\Shop::Cart::imported", &["App\\Money::Conv::toCents"]),
        ("App\\Shop::Cart::qualified", &["App\\Money::Conv::toCents"]),
    ]);
}

/// Not upstream's: the lookup finishes when a file spells a method two ways and the class called
/// on owns neither, and links neither class's method to it.
#[test]
fn a_class_owning_no_spelling_of_a_name_the_file_spells_two_ways_links_nothing() {
    check(&[("third_exact", &[]), ("third_other", &[]), ("Third::go", &[])]);
}
