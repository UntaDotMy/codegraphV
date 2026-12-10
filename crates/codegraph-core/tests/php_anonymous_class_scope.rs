//! What `parent::`, `self::`, `static::` and `$this->` mean inside a PHP anonymous class: that
//! class, what it extends and the traits it uses, never the named class whose method holds
//! `new class …` (upstream b0779f76, #3314). As upstream's, our index holds no node for a PHP
//! anonymous class (`extract_anonymous_class` is unreachable on the vendored grammar), so a call in
//! one is the named method's around it.
use codegraph_core::CodeGraph;
use codegraph_types::{EdgeKind, NodeKind};
use std::fs;

fn index() -> (tempfile::TempDir, CodeGraph) {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in files() {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    (root, cg)
}

/// The `calls` edges out of `caller`, as `(line, target qualified name, refName)`, sorted.
fn calls(cg: &CodeGraph, caller: &str) -> Vec<(u32, String, String)> {
    let nodes = cg.store().get_all_nodes().unwrap();
    let source = nodes
        .iter()
        .find(|n| n.qualified_name == caller && matches!(n.kind, NodeKind::Method | NodeKind::Function))
        .unwrap_or_else(|| panic!("missing {caller}"));
    let mut out = Vec::new();
    for edge in cg.get_outgoing_edges(&source.id).unwrap() {
        if edge.kind != EdgeKind::Calls {
            continue;
        }
        let Some(target) = cg.get_node(&edge.target).unwrap() else { continue };
        let ref_name = edge.metadata.as_ref().and_then(|m| m.get("refName")).and_then(|v| v.as_str()).unwrap_or("").to_string();
        out.push((edge.line.unwrap_or(0), target.qualified_name.clone(), ref_name));
    }
    out.sort();
    out
}

fn files() -> Vec<(&'static str, &'static str)> {
    vec![
        ("src/Cache/TaggableStore.php", r#"<?php
namespace Illuminate\Cache;

abstract class TaggableStore
{
    public function tags($names) { return $names; }
}
"#),
        ("src/Cache/RetrievesMultipleKeys.php", r#"<?php
namespace Illuminate\Cache;

trait RetrievesMultipleKeys
{
    public function many(array $keys) { return []; }
}
"#),
        ("src/Support/InteractsWithTime.php", r#"<?php
namespace Illuminate\Support;

trait InteractsWithTime
{
    protected function currentTime() { return 0; }
}
"#),
        ("src/Cache/ArrayStore.php", r#"<?php
namespace Illuminate\Cache;

use Illuminate\Support\InteractsWithTime;

class ArrayStore extends TaggableStore
{
    use InteractsWithTime, RetrievesMultipleKeys;

    public function get($key) { return null; }
}
"#),
        ("src/Cache/RedisStore.php", r#"<?php
namespace Illuminate\Cache;

class RedisStore extends TaggableStore
{
    public function many(array $keys) { return []; }
    public function helper() { return 1; }
}
"#),
        ("src/Cache/Repository.php", r#"<?php
namespace Illuminate\Cache;

class Repository
{
    public function many(array $keys) { return []; }
}
"#),
        ("tests/Queue/QueuePauseResumeTest.php", r#"<?php
namespace Illuminate\Tests\Queue;

use Illuminate\Cache\ArrayStore;
use Illuminate\Cache\RetrievesMultipleKeys;
use Illuminate\Cache\RedisStore;
use PHPUnit\Framework\TestCase;

class QueuePauseResumeTest extends TestCase
{
    public function testParent()
    {
        $store = new class extends ArrayStore {
            public function many(array $keys)
            {
                return parent::many($keys);
            }

            public function stamp()
            {
                return $this->currentTime() . self::get('x') . static::tags([]);
            }
        };

        return $store;
    }

    public function testArguments($prefix)
    {
        return new class($prefix, "{$prefix}}") extends ArrayStore {
            public function __construct($a, $b) {}

            public function many(array $keys)
            {
                return parent::many($keys);
            }
        };
    }

    public function testTraitOnly()
    {
        return new class {
            use RetrievesMultipleKeys;

            public function all()
            {
                return $this->many(['a']);
            }
        };
    }

    public function testOuter()
    {
        $store = new class extends RedisStore {
        };

        return $this->helper() . parent::many([]);
    }

    public function helper() { return ''; }
}
"#),
        ("src/Queue/QueueManager.php", r#"<?php
namespace Illuminate\Queue;

class QueueManager
{
    public function __construct($app) {}
}
"#),
        ("src/Testing/Fakes/QueueFake.php", r#"<?php
namespace Illuminate\Support\Testing\Fakes;

use Illuminate\Queue\QueueManager;

class QueueFake extends QueueManager
{
    public function __construct($app, $jobsToFake = [])
    {
        parent::__construct($app);
    }
}
"#),
        ("tests/Cloud/QueueTest.php", r#"<?php
namespace Illuminate\Tests\Cloud;

use Illuminate\Support\Testing\Fakes\QueueFake;
use PHPUnit\Framework\TestCase;

class QueueTest extends TestCase
{
    public function testFake()
    {
        return new class($this->app) extends QueueFake {
            public function __construct($app)
            {
                parent::__construct($app);
            }

            public function pending()
            {
                return $this->helper();
            }

            public function helper()
            {
                return 2;
            }
        };
    }
}
"#),
        ("src/Cache/NestedStore.php", r#"<?php
namespace Illuminate\Cache;

class NestedStore extends ArrayStore
{
    public function make()
    {
        return new class {
            public function many(array $keys)
            {
                return parent::many($keys);
            }

            public function first()
            {
                return $this->get('first');
            }
        };
    }
}
"#),
    ]
}

/// What `calls` edges from `caller` reach, as `line target`.
fn callees(cg: &CodeGraph, caller: &str) -> Vec<String> {
    calls(cg, caller).into_iter().map(|(line, q, _)| format!("{line} {q}")).collect()
}

const TEST: &str = r"Illuminate\Tests\Queue::QueuePauseResumeTest";

#[test]
fn parent_is_the_nearest_parent_that_declares_it_not_the_one_it_overrides() {
    let (_root, cg) = index();
    assert_eq!(callees(&cg, r"Illuminate\Tests\Cloud::QueueTest::testFake"), [r"14 Illuminate\Support\Testing\Fakes::QueueFake::__construct"]);
    cg.close();
}

#[test]
fn this_on_a_method_the_anonymous_class_declares_itself_links_nothing() {
    // `helper()` is its own, which the index holds no node for; RedisStore has a namesake.
    let (_root, cg) = index();
    let at_19: Vec<String> = callees(&cg, r"Illuminate\Tests\Cloud::QueueTest::testFake").into_iter().filter(|c| c.starts_with("19 ")).collect();
    assert_eq!(at_19, Vec::<String>::new());
    cg.close();
}

#[test]
fn parent_is_what_the_class_extends_through_the_traits_that_parent_uses() {
    let (_root, cg) = index();
    assert_eq!(
        callees(&cg, &format!("{TEST}::testParent")),
        [
            r"16 Illuminate\Cache::RetrievesMultipleKeys::many",
            r"21 Illuminate\Cache::ArrayStore::get",
            r"21 Illuminate\Cache::TaggableStore::tags",
            r"21 Illuminate\Support::InteractsWithTime::currentTime",
        ]
    );
    cg.close();
}

#[test]
fn is_found_past_constructor_arguments_braces_in_a_string_among_them() {
    let (_root, cg) = index();
    assert_eq!(callees(&cg, &format!("{TEST}::testArguments")), [r"35 Illuminate\Cache::RetrievesMultipleKeys::many"]);
    cg.close();
}

#[test]
fn this_reaches_a_trait_the_anonymous_class_uses_itself() {
    let (_root, cg) = index();
    assert_eq!(callees(&cg, &format!("{TEST}::testTraitOnly")), [r"47 Illuminate\Cache::RetrievesMultipleKeys::many"]);
    cg.close();
}

#[test]
fn extends_nothing_the_named_class_around_it_extends() {
    // `new class { … }` has no parent, and none of NestedStore's methods.
    let (_root, cg) = index();
    assert_eq!(callees(&cg, r"Illuminate\Cache::NestedStore::make"), Vec::<String>::new());
    cg.close();
}

#[test]
fn ends_where_its_body_ends_after_it_the_named_class_decides_again() {
    // `$this->helper()` is the test's own; `parent::many()` is TestCase's, from outside.
    let (_root, cg) = index();
    assert_eq!(callees(&cg, &format!("{TEST}::testOuter")), [format!("57 {TEST}::helper")]);
    cg.close();
}
