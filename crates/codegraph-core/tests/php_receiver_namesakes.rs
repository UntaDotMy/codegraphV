//! A PHP variable named after a class is guessed to hold one, by its name. A name the file's `use`
//! imports means that class there, so a namesake with another fully qualified name is none:
//! Drupal's `$url` under `use Drupal\Core\Url;` (a class outside a sparse checkout) is no views
//! field plugin `Url`, and so reaches no `HandlerBase::access` three classes up. Nor does a variable
//! named after the class around the call take what that class inherits, as `$this` would: `$view`
//! inside the views area plugin `View` holds the `ViewExecutable` it was handed (upstream b0779f76,
//! #3314).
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
        ("core/lib/Drupal/Core/Entity/EntityBase.php", r#"<?php
namespace Drupal\Core\Entity;

abstract class EntityBase
{
    public function access($operation) { return TRUE; }
}
"#),
        ("core/modules/views/src/Plugin/views/HandlerBase.php", r#"<?php
namespace Drupal\views\Plugin\views;

abstract class HandlerBase
{
    public function access($account) { return TRUE; }
}
"#),
        ("core/modules/views/src/Plugin/views/field/FieldPluginBase.php", r#"<?php
namespace Drupal\views\Plugin\views\field;

use Drupal\views\Plugin\views\HandlerBase;

abstract class FieldPluginBase extends HandlerBase
{
    public function label() { return 'x'; }
}
"#),
        ("core/modules/views/src/Plugin/views/field/Url.php", r#"<?php
namespace Drupal\views\Plugin\views\field;

class Url extends FieldPluginBase
{
    public function render($values) { return $values; }
}
"#),
        ("core/modules/node/src/Hook/NodeRequirements.php", r#"<?php
namespace Drupal\node\Hook;

use Drupal\Core\Url;
use function Drupal\node\helper;

class NodeRequirements
{
    public function runtime()
    {
        $url = Url::fromRoute('system.status');
        if ($url->access()) {
            return 1;
        }
        return 0;
    }
}
"#),
        ("core/modules/views/src/Plugin/views/field/LinkBase.php", r#"<?php
namespace Drupal\views\Plugin\views\field;

use Drupal\views\Plugin\views\field\Url as UrlField;
use function Drupal\views\url;

class LinkBase
{
    public function check()
    {
        $url = $this->makeUrl();
        return $url->access(1);
    }
}
"#),
        ("core/modules/views/src/ViewExecutable.php", r#"<?php
namespace Drupal\views;

class ViewExecutable
{
    public function access($displays = NULL) { return TRUE; }
}
"#),
        ("core/modules/views/src/Plugin/views/area/AreaPluginBase.php", r#"<?php
namespace Drupal\views\Plugin\views\area;

use Drupal\views\Plugin\views\HandlerBase;

abstract class AreaPluginBase extends HandlerBase
{
}
"#),
        ("core/modules/views/src/Plugin/views/area/View.php", r#"<?php
namespace Drupal\views\Plugin\views\area;

class View extends AreaPluginBase
{
    protected $viewStorage;

    public function render($empty = FALSE)
    {
        $view = $this->viewStorage->load('x')->getExecutable();
        if (empty($view) || !$view->access(1)) {
            return [];
        }
        return [];
    }

    public function own()
    {
        return $this->access(1);
    }
}
"#),
        ("src/Support/Facades/Facade.php", r#"<?php
namespace Illuminate\Support\Facades;

abstract class Facade
{
}
"#),
        ("src/Support/Facades/Validator.php", r#"<?php
namespace Illuminate\Support\Facades;

class Validator extends Facade
{
    protected static function getFacadeAccessor() { return 'validator'; }
}
"#),
        ("src/Validation/Validator.php", r#"<?php
namespace Illuminate\Validation;

class Validator
{
    public function fails() { return false; }
}
"#),
        ("src/Validation/Rules/Email.php", r#"<?php
namespace Illuminate\Validation\Rules;

use Illuminate\Support\Facades\Validator;

class Email
{
    public function passes($value)
    {
        $validator = Validator::make(['value' => $value]);
        return ! $validator->fails();
    }
}
"#),
        ("src/Database/Model.php", r#"<?php
namespace Illuminate\Database\Eloquent;

abstract class Model
{
    public function fill(array $attributes) { return $this; }

    public function replicate()
    {
        $model = $this->newInstance();
        return $model->fill([]);
    }
}
"#),
    ]
}

/// The qualified names `calls` edges from `caller` reach for `reference`.
fn callees(cg: &CodeGraph, caller: &str, reference: &str) -> Vec<String> {
    calls(cg, caller).into_iter().filter(|(_, _, r)| r == reference).map(|(_, q, _)| q).collect()
}

#[test]
fn is_the_class_its_file_imports_not_a_namesake_the_index_holds() {
    let (_root, cg) = index();
    assert_eq!(callees(&cg, r"Drupal\node\Hook::NodeRequirements::runtime", "url.access"), Vec::<String>::new());
    cg.close();
}

#[test]
fn is_what_a_laravel_facade_the_file_imports_hands_out_not_the_facade() {
    let (_root, cg) = index();
    assert_eq!(callees(&cg, r"Illuminate\Validation\Rules::Email::passes", "validator.fails"), [r"Illuminate\Validation::Validator::fails"]);
    cg.close();
}

#[test]
fn is_still_the_one_class_of_the_name_when_the_file_imports_none_of_it() {
    // `Url as UrlField` gives the name `UrlField`, and `use function` names no class.
    let (_root, cg) = index();
    assert_eq!(
        callees(&cg, r"Drupal\views\Plugin\views\field::LinkBase::check", "url.access"),
        [r"Drupal\views\Plugin\views::HandlerBase::access"]
    );
    cg.close();
}

#[test]
fn inside_the_class_it_is_named_after_reaches_what_that_class_declares_not_what_it_inherits() {
    let (_root, cg) = index();
    assert_eq!(callees(&cg, r"Drupal\views\Plugin\views\area::View::render", "view.access"), [r"Drupal\views::ViewExecutable::access"]);
    assert_eq!(callees(&cg, r"Drupal\views\Plugin\views\area::View::own", "access"), [r"Drupal\views\Plugin\views::HandlerBase::access"]);
    assert_eq!(callees(&cg, r"Illuminate\Database\Eloquent::Model::replicate", "model.fill"), [r"Illuminate\Database\Eloquent::Model::fill"]);
    cg.close();
}
