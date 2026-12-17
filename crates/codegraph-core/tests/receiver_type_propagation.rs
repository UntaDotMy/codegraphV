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

/// Function-typed property members and plain aliases type a local by
/// the member's return (upstream 5c902e3e); members that say no one
/// type abstain. Outside library/DOM locals call no project method
/// (upstream 8184f026, 6fcc19ba), while a value the project may have
/// had a hand in keeps the previous reading.
#[test]
fn ts_function_typed_property_alias_and_outside_locals() {
    let fx = index(&[
        (
            "src/shapes.ts",
            "export interface Shape {\n\tarea(): number;\n}\n\
             export class Maker {\n\tmake(): Shape {\n\t\treturn {area: () => 1};\n\t}\n}\n\
             export type MakerFn = {\n\tmake: () => Shape;\n};\n\
             export interface PropApi {\n\tmake: () => Shape;\n}\n\
             export interface SubApi extends PropApi {\n\tother(): void;\n}\n\
             export type MakerAlias = Maker;\n\
             export type ApiAlias = PropApi;\n",
        ),
        (
            "src/other.ts",
            "export class Circle {\n\tarea(): number {\n\t\treturn 1;\n\t}\n}\n",
        ),
        (
            "src/use.ts",
            "import {Maker, type MakerFn, type PropApi, type SubApi, type MakerAlias, type ApiAlias} from './shapes';\n\
             export function viaProperty(m: MakerFn) {\n\tconst s = m.make();\n\treturn s.area();\n}\n\
             export function property(m: PropApi) {\n\tconst s = m.make();\n\treturn s.area();\n}\n\
             export function inheritedProperty(m: SubApi) {\n\tconst s = m.make();\n\treturn s.area();\n}\n\
             export function aliased(m: MakerAlias) {\n\tconst s = m.make();\n\treturn s.area();\n}\n\
             export function apiAliased(m: ApiAlias) {\n\tconst s = m.make();\n\treturn s.area();\n}\n\
             export function chainProperty(m: PropApi) {\n\treturn m.make().area();\n}\n\
             export function multiHop(m: Maker) {\n\tconst s = m.make();\n\treturn s.area();\n}\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is(
        "type-alias function property local",
        fx.callees("viaProperty"),
        &["MakerFn::make", "Shape::area"],
    );
    c.is("interface function property local", fx.callees("property"), &["Shape::area"]);
    c.is(
        "inherited function property local",
        fx.callees("inheritedProperty"),
        &["Shape::area"],
    );
    c.is(
        "plain alias receiver local",
        fx.callees("aliased"),
        &["Maker::make", "Shape::area"],
    );
    c.is("alias to interface property local", fx.callees("apiAliased"), &["Shape::area"]);
    c.is("function property chain", fx.callees("chainProperty"), &["Shape::area"]);
    c.is(
        "member result multi-hop",
        fx.callees("multiHop"),
        &["Maker::make", "Shape::area"],
    );
    c.finish();

    // Members that say no one type: no area guess among three owners.
    let fx = index(&[
        (
            "src/shapes.ts",
            "export interface Shape {\n\tarea(): number;\n}\n\
             export class Circle {\n\tarea(): number { return 1; }\n}\n\
             export class Circle2 {\n\tarea(): number { return 2; }\n}\n\
             export class Loose<T> {\n\
             \tover(): Shape;\n\tover(x: number): Circle2;\n\
             \tover(x?: number): Shape | Circle2 {\n\t\treturn null as any;\n\t}\n\
             \tgeneric<U>(x: U): U {\n\t\treturn x;\n\t}\n\
             \teither(): Shape | Circle2 {\n\t\treturn null as any;\n\t}\n\
             \tmany(): Shape[] {\n\t\treturn [];\n\t}\n\
             \tparameter(): T {\n\t\treturn null as any;\n\t}\n\
             \tget accessor(): Shape {\n\t\treturn null as any;\n\t}\n\
             \tself(): this {\n\t\treturn this;\n\t}\n\
             \tstatic fixed(): Shape {\n\t\treturn null as any;\n\t}\n\
             \tuntyped() {\n\t\treturn null as any;\n\t}\n}\n",
        ),
        (
            "src/use.ts",
            "import {Loose, type Shape} from './shapes';\n\
             export function overloaded(m: Loose<Shape>) {\n\tconst s = m.over();\n\treturn s.area();\n}\n\
             export function generic(m: Loose<Shape>, x: Shape) {\n\tconst s = m.generic(x);\n\treturn s.area();\n}\n\
             export function either(m: Loose<Shape>) {\n\tconst s = m.either();\n\treturn s.area();\n}\n\
             export function many(m: Loose<Shape>) {\n\tconst s = m.many();\n\treturn s.area();\n}\n\
             export function parameter(m: Loose<Shape>) {\n\tconst s = m.parameter();\n\treturn s.area();\n}\n\
             export function accessor(m: Loose<Shape>) {\n\tconst s = m.accessor();\n\treturn s.area();\n}\n\
             export function selfCall(m: Loose<Shape>) {\n\tconst s = m.self();\n\treturn s.area();\n}\n\
             export function fixed(m: Loose<Shape>) {\n\tconst s = m.fixed();\n\treturn s.area();\n}\n\
             export function untyped(m: Loose<Shape>) {\n\tconst s = m.untyped();\n\treturn s.area();\n}\n\
             export function unknownReceiver(m: any) {\n\tconst s = m.make();\n\treturn s.area();\n}\n",
        ),
    ]);
    let mut c = Checks::default();
    for (case, expected) in [
        ("overloaded", &["Loose::over"][..]),
        ("generic", &["Loose::generic"][..]),
        ("either", &["Loose::either"][..]),
        ("many", &["Loose::many"][..]),
        ("parameter", &["Loose::parameter"][..]),
        ("accessor", &["Loose::accessor"][..]),
        ("selfCall", &["Loose::self"][..]),
        ("fixed", &["Loose::fixed"][..]),
        ("untyped", &["Loose::untyped"][..]),
        ("unknownReceiver", &[][..]),
    ] {
        c.is(case, fx.callees(case), expected);
    }
    c.finish();

    // Outside values: library and DOM locals abstain; window, an own
    // `document` parameter and a DI lookup keep the previous guess.
    let fx = index(&[
        (
            "package.json",
            "{\"name\":\"app\",\"dependencies\":{\"react-dom\":\"^18.0.0\",\"some-di\":\"^1.0.0\"}}",
        ),
        (
            "app.ts",
            "export class App { render(): void {} translate(x: number): void {} close(): void {} }\n",
        ),
        (
            "use.ts",
            "import { createRoot } from 'react-dom/client';\n\
             import * as net from 'net';\n\
             import { createServer } from 'net';\n\

             export function a(el: HTMLElement) { const root = createRoot(el); root.render(null); }\n\
             export function b() { const s = net.createServer(); s.close(); }\n\
             export function c() { const s = createServer(); s.close(); }\n\
             export function d(canvas: HTMLCanvasElement) { const ctx = canvas.getContext('2d')!; ctx.translate(1); }\n\
             export function chained() {\n  const context = document.createElement('canvas').getContext('2d')!;\n  context.translate(1, 2);\n}\n\
             export function twoSteps() {\n  const canvas = document.createElement('canvas');\n  const context = canvas.getContext('2d')!;\n  context.translate(1, 2);\n}\n\
             function createCanvas(): HTMLCanvasElement {\n  return document.createElement('canvas');\n}\n\
             export function fromFactory() {\n  const canvas = createCanvas();\n  const context = canvas.getContext('2d')!;\n  context.translate(1, 2);\n}\n\
             export function direct() {\n  const canvas = document.createElement('canvas');\n  canvas.translate(1, 2);\n}\n\
             export function longer() {\n  const context = document\n    .createElement('canvas')\n    .transferControlToOffscreen()\n    .getContext('2d')!;\n  context.translate(1, 2);\n}\n\
             export function threeSteps() {\n  const canvas = createCanvas();\n  const offscreen = canvas.transferControlToOffscreen();\n  const context = offscreen.getContext('2d')!;\n  context.translate(1, 2);\n}\n\
",
        ),
    ]);
    let mut c = Checks::default();
    for case in ["a", "b", "c", "d", "chained", "twoSteps", "direct", "longer"] {
        c.is(case, fx.callees(case), &[]);
    }
    c.is("fromFactory", fx.callees("fromFactory"), &["createCanvas"]);
    c.is("threeSteps", fx.callees("threeSteps"), &["createCanvas"]);
    c.finish();

    let fx = index(&[
        (
            "package.json",
            "{\"name\":\"app\",\"dependencies\":{\"some-di\":\"^1.0.0\"}}",
        ),
        (
            "src/a.ts",
            "export class Viewport {\n  translate(x: number, y: number): number { return x + y; }\n}\n\
             import { container } from 'some-di';\n\
             export function onWindow() {\n  const v = window.makeViewport();\n  v.translate(1, 2);\n}\n\
             export function lookedUp() {\n  const v = container.scope().get(Viewport);\n  v.translate(1, 2);\n}\n",
        ),
        (
            "src/own.ts",
            "export interface Doc {\n  open(): unknown;\n}\n\
             export function ownDocument(document: Doc) {\n  const v = document.open();\n  v.translate(1, 2);\n}\n",
        ),
    ]);
    let mut c = Checks::default();
    c.is("onWindow keeps guess", fx.callees("onWindow"), &["Viewport::translate"]);
    c.is("lookedUp keeps guess", fx.callees("lookedUp"), &["Viewport::translate"]);
    c.is(
        "ownDocument keeps guess",
        fx.callees("ownDocument"),
        &["Doc::open", "Viewport::translate"],
    );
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
