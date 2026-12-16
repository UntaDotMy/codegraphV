//! Receiver type propagation (0.0.17 accuracy): a call on a value whose
//! type is only known through another hop — a call result
//! (`m.make().run()`), a property (`h.alpha.run()`, `this.h.alpha.run()`),
//! a container element (`list.get(0).run()`, `list[0].run()`), a local set
//! from a call result, a for-of element, an optional parameter
//! (`a?: Alpha`, `a?.run()`), or a cast — resolves on the propagated type,
//! validated against that type, never by method name alone. Same-named
//! methods on unrelated classes are present in every fixture so a
//! name-only guess lands visibly wrong.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

struct Fixture {
    cg: CodeGraph,
    _root: tempfile::TempDir,
}

fn index(files: &[(&str, &str)]) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    for (relative, content) in files {
        let path = root.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    Fixture { cg, _root: root }
}

impl Fixture {
    /// Qualified names of the call targets of the node named `qualified`
    /// (a function name or `Owner::method`), sorted.
    fn callees(&self, qualified: &str) -> Vec<String> {
        let nodes = self.cg.store().get_all_nodes().unwrap();
        let node = nodes
            .iter()
            .find(|n| n.qualified_name == qualified)
            .unwrap_or_else(|| panic!("no node {qualified}"));
        let mut out: Vec<String> = self
            .cg
            .get_outgoing_edges(&node.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == EdgeKind::Calls)
            .filter_map(|e| self.cg.get_node(&e.target).unwrap())
            .map(|n| n.qualified_name)
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

#[derive(Default)]
struct Checks(Vec<String>);

impl Checks {
    fn is(&mut self, case: &str, actual: Vec<String>, expected: &[&str]) {
        if actual != expected {
            self.0.push(format!(
                "{case}\n    expected {expected:?}\n    actual   {actual:?}"
            ));
        }
    }
    fn finish(self) {
        assert!(
            self.0.is_empty(),
            "{} case(s) failed:\n  {}",
            self.0.len(),
            self.0.join("\n  ")
        );
    }
}

const TS_TYPES: &str = "\
export class Alpha { run() { return 1; } }
export class Beta { run() { return 2; } missing() { return 3; } }
export class Maker {
  make(): Alpha { return new Alpha(); }
  static create(): Alpha { return new Alpha(); }
}
export class Holder { alpha: Alpha; }
export class GetterHolder { get alpha(): Alpha { return new Alpha(); } }
export class Fluent { step(): Fluent { return this; } run() { return 1; } }
";

#[test]
fn ts_receiver_type_propagation() {
    let main = format!(
        "{TS_TYPES}\
export function opt_param(a?: Alpha) {{ return a?.run(); }}
export function nonnull_param(a?: Alpha) {{ return a!.run(); }}
export function instance_chain(m: Maker) {{ return m.make().run(); }}
export function static_chain() {{ return Maker.create().run(); }}
export function fluent_chain(f: Fluent) {{ return f.step().run(); }}
export function property_chain(h: Holder) {{ return h.alpha.run(); }}
export function getter_chain(h: GetterHolder) {{ return h.alpha.run(); }}
export class Gamma {{ private h: Holder; go() {{ return this.h.alpha.run(); }} }}
export function local_from_return(m: Maker) {{ const a = m.make(); return a.run(); }}
export function for_of(list: Alpha[]) {{ let s = 0; for (const a of list) {{ s += a.run(); }} return s; }}
export function for_of_generic(list: Array<Alpha>) {{ for (const a of list) {{ a.run(); }} }}
export function as_cast(x: unknown) {{ return (x as Alpha).run(); }}
export function map_get(m: Map<string, Alpha>) {{ return m.get('x')?.run(); }}
export function element(list: Alpha[]) {{ return list[0].run(); }}
export function map_callback(list: Alpha[]) {{ return list.map(a => a.run()); }}
export function unknown_chain(z: any) {{ return z.frobnicate().run(); }}
export function missing_on_type(m: Maker) {{ return m.make().missing(); }}
"
    );
    let fx = index(&[("a.ts", &main)]);
    let mut c = Checks::default();
    c.is("optional param a?.run()", fx.callees("opt_param"), &["Alpha::run"]);
    c.is("non-null a!.run()", fx.callees("nonnull_param"), &["Alpha::run"]);
    c.is(
        "instance chain m.make().run()",
        fx.callees("instance_chain"),
        &["Alpha::run", "Maker::make"],
    );
    c.is(
        "static chain Maker.create().run()",
        fx.callees("static_chain"),
        &["Alpha::run", "Maker::create"],
    );
    c.is(
        "fluent chain f.step().run()",
        fx.callees("fluent_chain"),
        &["Fluent::run", "Fluent::step"],
    );
    c.is("property chain h.alpha.run()", fx.callees("property_chain"), &["Alpha::run"]);
    c.is("getter chain h.alpha.run()", fx.callees("getter_chain"), &["Alpha::run"]);
    c.is("this property chain", fx.callees("Gamma::go"), &["Alpha::run"]);
    c.is(
        "local from return",
        fx.callees("local_from_return"),
        &["Alpha::run", "Maker::make"],
    );
    c.is("for-of element", fx.callees("for_of"), &["Alpha::run"]);
    c.is("for-of generic element", fx.callees("for_of_generic"), &["Alpha::run"]);
    c.is("as cast receiver", fx.callees("as_cast"), &["Alpha::run"]);
    c.is("map get element", fx.callees("map_get"), &["Alpha::run"]);
    c.is("array element list[0].run()", fx.callees("element"), &["Alpha::run"]);
    c.is("array map callback element", fx.callees("map_callback"), &["Alpha::run"]);
    c.is("unknown receiver: no guess", fx.callees("unknown_chain"), &[]);
    c.is(
        "method absent on propagated type: no guess",
        fx.callees("missing_on_type"),
        &["Maker::make"],
    );
    c.finish();
}

#[test]
fn ts_imported_receiver_chain() {
    let fx = index(&[
        (
            "types.ts",
            "export class Alpha { run() { return 1; } }\n\
             export class Beta { run() { return 2; } }\n\
             export class Maker { make(): Alpha { return new Alpha(); } }\n",
        ),
        (
            "main.ts",
            "import { Maker } from './types';\n\
             export function go(m: Maker) { return m.make().run(); }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is(
        "imported maker chain",
        fx.callees("go"),
        &["Alpha::run", "Maker::make"],
    );
    c.finish();
}

#[test]
fn java_receiver_type_propagation() {
    let fx = index(&[
        ("Alpha.java", "public class Alpha { public int run() { return 1; } }\n"),
        (
            "Beta.java",
            "public class Beta { public int run() { return 2; } public int missing() { return 3; } }\n",
        ),
        (
            "Maker.java",
            "public class Maker { public Alpha make() { return new Alpha(); } }\n",
        ),
        ("Holder.java", "public class Holder { public Alpha alpha; }\n"),
        (
            "Main.java",
            "import java.util.List;\n\
             public class Main {\n\
             \x20 public int instanceChain(Maker m) { return m.make().run(); }\n\
             \x20 public int propertyChain(Holder h) { return h.alpha.run(); }\n\
             \x20 public int listGet(List<Alpha> list) { return list.get(0).run(); }\n\
             \x20 public int arrayElement(Alpha[] list) { return list[0].run(); }\n\
             \x20 public int castReceiver(Object o) { return ((Alpha) o).run(); }\n\
             \x20 public int missingOnType(Maker m) { return m.make().missing(); }\n\
             }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is(
        "instance chain m.make().run()",
        fx.callees("Main::instanceChain"),
        &["Alpha::run", "Maker::make"],
    );
    c.is(
        "property chain h.alpha.run()",
        fx.callees("Main::propertyChain"),
        &["Alpha::run"],
    );
    c.is("list get element", fx.callees("Main::listGet"), &["Alpha::run"]);
    c.is("array element", fx.callees("Main::arrayElement"), &["Alpha::run"]);
    c.is("cast receiver", fx.callees("Main::castReceiver"), &["Alpha::run"]);
    c.is(
        "method absent on propagated type: no guess",
        fx.callees("Main::missingOnType"),
        &["Maker::make"],
    );
    c.finish();
}

/// A local reassigned from a call on itself (`source = source.toJSON()`)
/// must not recurse forever while its type is propagated; indexing
/// completes and no edge is guessed from the method name alone.
#[test]
fn ts_self_referential_local_does_not_recurse() {
    let fx = index(&[(
        "a.ts",
        "\
export class Alpha { run() { return 1; } toJSON() { return {}; } }
export class Beta { run() { return 2; } }
export function go(source: any) {
  source = source.toJSON();
  return source.run();
}
export function cycle(a: any, b: any) {
  a = b.make();
  b = a.make();
  return a.run() + b.run();
}
",
    )]);
    let mut c = Checks::default();
    // `source.toJSON()` keeps its pre-existing unique-name edge; the
    // propagated `source.run()` must not guess Alpha::run or Beta::run.
    c.is(
        "self-referential local: no run guess",
        fx.callees("go"),
        &["Alpha::toJSON"],
    );
    c.finish();
}

/// Peer-audit P1 fixtures: duplicate identity, scope shadowing and
/// reassignment, values() negative, same-line casts, import alias,
/// multi-hop call chain, mutual cycle, duplicate edges.
#[test]
fn ts_peer_audit_p1_identity_scope() {
    // Duplicate Maker/Alpha identity: the imported Maker (b.ts) wins.
    let fx = index(&[
        (
            "a.ts",
            "export class Alpha { run() { return 1; } }\n\
             export class Maker { make(): Alpha { return new Alpha(); } }\n",
        ),
        (
            "b.ts",
            "export class Beta { run() { return 2; } }\n\
             export class Maker { make(): Beta { return new Beta(); } }\n",
        ),
        (
            "main.ts",
            "import { Maker } from './b';\n\
             export function go(m: Maker) { return m.make().run(); }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is(
        "duplicate Maker identity pinned by import",
        fx.callees("go"),
        &["Beta::run", "Maker::make"],
    );
    // No duplicate Calls edges from the chain resolution.
    let nodes = fx.cg.store().get_all_nodes().unwrap();
    let go = nodes.iter().find(|n| n.qualified_name == "go").unwrap();
    let raw_calls = fx
        .cg
        .get_outgoing_edges(&go.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .count();
    if raw_calls != 2 {
        c.0.push(format!("duplicate edges: expected 2 raw calls, got {raw_calls}"));
    }
    c.finish();

    let fx = index(&[(
        "a.ts",
        "\
export class Alpha { run() { return 1; } }
export class Beta { run() { return 2; } }
export class Maker {
  make(): Alpha { return new Alpha(); }
  build(): Alpha { return new Alpha(); }
  self(): Maker { return this; }
}
declare function other(): any;
export function shadow(m: Maker, a: any) {
  if (a) { const a = m.make(); }
  return a.run();
}
export function reassign(m: Maker) {
  let a = m.make();
  a = other();
  return a.run();
}
export function valuesNeg(map: Map<string, Alpha>) { return map.values().run(); }
export function keysNeg(map: Map<string, Alpha>) { return map.keys().run(); }
export function castSameLine(x: any) { (x as Beta).run(); return (x as Alpha).run(); }
export function multiHop(m: Maker) { return m.self().build().run(); }
export function cycle(a: any, b: any) {
  a = b.make();
  b = a.make();
  return a.run() + b.run();
}
export function callbackLeak(list: Alpha[], a: any) {
  list.map(a => a.run());
  return a.run();
}
",
    )]);
    let mut c = Checks::default();
    c.is("block shadow does not leak", fx.callees("shadow"), &["Maker::make"]);
    c.is(
        "untyped reassignment invalidates",
        fx.callees("reassign"),
        &["Maker::make", "other"],
    );
    c.is("values() is a sequence, not an element", fx.callees("valuesNeg"), &[]);
    c.is("keys() is a sequence, not an element", fx.callees("keysNeg"), &[]);
    c.is(
        "same-line casts resolve by column",
        fx.callees("castSameLine"),
        &["Alpha::run", "Beta::run"],
    );
    c.is(
        "multi-hop call chain",
        fx.callees("multiHop"),
        &["Alpha::run", "Maker::build", "Maker::self"],
    );
    // `b.make()`/`a.make()` keep their pre-existing unique-name edge;
    // the propagated run() calls must not guess Alpha/Beta.
    c.is("mutual cycle: no run guess", fx.callees("cycle"), &["Maker::make"]);
    c.is(
        "callback element does not leak",
        fx.callees("callbackLeak"),
        &["Alpha::run"],
    );
    c.finish();

    // Import alias identity.
    let fx = index(&[
        (
            "a.ts",
            "export class Alpha { run() { return 1; } }\n\
             export class Maker { make(): Alpha { return new Alpha(); } }\n",
        ),
        (
            "main.ts",
            "import { Maker as M } from './a';\n\
             export function go(m: M) { return m.make().run(); }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is(
        "import alias receiver",
        fx.callees("go"),
        &["Alpha::run", "Maker::make"],
    );
    c.finish();
}

/// Java generic field: `Holder { List<Alpha> items }` element chain.
#[test]
fn java_generic_field_element_chain() {
    let fx = index(&[
        (
            "Alpha.java",
            "public class Alpha { public int run() { return 1; } }\n",
        ),
        (
            "Beta.java",
            "public class Beta { public int run() { return 2; } }\n",
        ),
        (
            "Holder.java",
            "import java.util.List;\n\
             public class Holder { public List<Alpha> items; }\n",
        ),
        (
            "Main.java",
            "public class Main {\n\
             \x20 public int go(Holder h) { return h.items.get(0).run(); }\n\
             }\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is("java generic field element", fx.callees("Main::go"), &["Alpha::run"]);
    c.finish();
}

/// A multi-byte character before the call on its line must not panic
/// the scope-depth reader (column units vs byte slicing).
#[test]
fn ts_unicode_before_call_does_not_panic() {
    let fx = index(&[(
        "a.ts",
        "\
export class Alpha { run() { return 1; } }
export class Maker { make(): Alpha { return new Alpha(); } }
export function go(m: Maker) {
  const a = m.make();
  const label = 'x\u{2013}y\u{2013}z'; return a.run();
}
",
    )]);
    let mut c = Checks::default();
    c.is("unicode before call", fx.callees("go"), &["Alpha::run", "Maker::make"]);
    c.finish();
}
