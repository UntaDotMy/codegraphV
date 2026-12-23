//! A parameter typed by its function's declared type calls that type's method (upstream 9d798f01).
//! Ambiguous, `any`/`unknown`, shadowed and reassigned parameters abstain.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

struct Fixture {
    cg: CodeGraph,
    _root: tempfile::TempDir,
}

/// Index fixture files in a temporary project.
/// @param files: relative paths and contents.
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
    /// Qualified names of the call targets of `qualified`, sorted.
    /// @param qualified: caller function name.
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
    /// Record one case against its expected callees.
    /// @param case: case name; @param actual: callees found; @param expected: callees wanted.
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

const SCENE: &str = "\
export class Scene {
  mutateElement(id: number): number;
  mutateElement(id: string): number;
  mutateElement(id: number | string): number { return 1; }
  onlyScene(): void {}
}
export interface Shape {
  area(): number;
}
";
const APP: &str = "\
export class App {
  mutateElement(id: number): number { return -id; }
}
export class Circle {
  area(): number { return 2; }
}
";
const TYPES: &str = "\
import type { Scene, Shape } from './scene';
export type OnChange = (props: { scene: Scene; value: number }) => void;
export type OnScene = (scene: Scene) => void;
export type OnShape = (shape: Shape) => void;
export type Second = (value: number, target?: Scene) => void;
export type Drag<P> = (props: {
  property: P;
  scene: Scene;
  count?: number;
}) => void;
export type Maybe = ((scene: Scene) => void) | undefined;
";

#[test]
fn declared_function_type_types_its_parameters() {
    let fx = index(&[
        ("src/scene.ts", SCENE),
        ("src/app.tsx", APP),
        ("src/types.ts", TYPES),
        ("src/barrel.ts", "export type { OnScene } from './types';"),
        (
            "src/use.tsx",
            "\
import type { Scene } from './scene';
import type { OnChange, OnScene, OnShape, Second, Drag, Maybe } from './types';
import type { OnScene as BarrelOnScene } from './barrel';
type Local = (thing: Scene) => void;
export const destructured: OnChange = ({ scene, value }) => {
  scene.mutateElement(value);
};
export const renamed: OnChange = ({ scene: thing, value }) => {
  thing.mutateElement(value);
};
export const defaulted: OnChange = ({ value, scene: thing = null as any }) => {
  thing.mutateElement(value);
};
export const plain: OnScene = (x) => {
  x.mutateElement(1);
};
export const lone: OnScene = x => {
  x.mutateElement(1);
};
export const expression: OnScene = function (x) {
  x.mutateElement(1);
};
export const later: OnScene = async (x) => {
  x.mutateElement(1);
};
export const second: Second = (value, x) => {
  x!.mutateElement(value);
};
export const generic: Drag<'angle'> = ({ scene: thing, count }) => {
  thing.mutateElement(count ?? 0);
};
export const optional: Maybe = (x) => {
  x.mutateElement(1);
};
export const local: Local = (x) => {
  x.mutateElement(1);
};
export const inline: (thing: Scene) => void = (x) => {
  x.mutateElement(1);
};
export const shaped: OnShape = (x) => {
  x.area();
};
export const barrel: BarrelOnScene = (x) => { x.mutateElement(1); };
export const multiline: OnScene =
  (x) => {
    x.mutateElement(1);
  };
",
        ),
    ]);
    let mut c = Checks::default();
    for case in [
        "destructured",
        "renamed",
        "defaulted",
        "plain",
        "lone",
        "expression",
        "later",
        "second",
        "generic",
        "optional",
        "local",
        "inline",
        "barrel",
        "multiline",
    ] {
        c.is(case, fx.callees(case), &["Scene::mutateElement"]);
    }
    c.is("interface method", fx.callees("shaped"), &["Shape::area"]);
    c.finish();
}

#[test]
fn a_parameter_is_what_its_function_type_says_and_any_says_nothing() {
    let fx = index(&[
        ("package.json", "{\"name\":\"app\",\"dependencies\":{\"some-ui\":\"^1.0.0\"}}"),
        ("src/scene.ts", SCENE),
        ("src/app.ts", APP),
        (
            "src/types.ts",
            "\
import type { Scene } from './scene';
import type { App } from './app';
export type Either = (thing: Scene | App) => void;
export type AnyFn = (thing: any) => void;
export type UnknownFn = (thing: unknown) => void;
export type Many = (things: Scene[]) => void;
export type Generic = <T>(thing: T) => void;
export type Of<T> = (thing: T, props: { item: T; nested: { scene: Scene } }) => void;
export type Named = (props: Props) => void;
export interface Props {
  scene: Scene;
}
export type Rest = (...things: Scene[]) => void;
export type Two = ((thing: Scene) => void) | ((thing: App) => void);
export interface Callable {
  (thing: Scene): void;
}
export type Short = () => void;
export type OnScene = (scene: Scene) => void;
",
        ),
        (
            "src/use.ts",
            "\
import type { Either, AnyFn, UnknownFn, Many, Generic, Of, Named, Rest, Two, Callable, Short, OnScene } from './types';
import type { Handler } from 'some-ui';
declare function other(): any;
export const either: Either = (x) => {
  x.mutateElement(1);
};
export const anyFn: AnyFn = (x) => {
  x.mutateElement(1);
};
export const unknownFn: UnknownFn = (x) => {
  x.mutateElement(1);
};
export const many: Many = (x) => {
  x.mutateElement(1);
};
export const generic: Generic = (x) => {
  x.mutateElement(1);
};
export const parameter: Of<Scene> = (x) => {
  x.mutateElement(1);
};
export const parameterProperty: Of<Scene> = (first, { item: x }) => {
  x.mutateElement(1);
};
export const nested: Of<Scene> = (first, { nested: { scene: x } }) => {
  x.mutateElement(1);
};
export const named: Named = ({ scene: x }) => {
  x.mutateElement(1);
};
export const rest: Rest = (...x) => {
  x[0].mutateElement(1);
};
export const afterRest: Rest = (first, x) => {
  x.mutateElement(1);
};
export const two: Two = (x) => {
  x.mutateElement(1);
};
export const callable: Callable = (x) => {
  x.mutateElement(1);
};
export const beyond: Short = (x?: any) => {
  x.mutateElement(1);
};
export const outside: Handler = (x) => {
  x.mutateElement(1);
};
export const untyped = (x: any) => {
  x.mutateElement(1);
};
export const reassigned: OnScene = (x) => {
  x = other();
  x.mutateElement(1);
};
export const shadowed: OnScene = (x) => {
  const x2 = other();
  if (x2) {
    const x = other();
    x.mutateElement(1);
  }
};
export const missing: OnScene = (x) => {
  x.area();
};
",
        ),
    ]);
    let mut c = Checks::default();
    c.is("either", fx.callees("either"), &["App::mutateElement", "Scene::mutateElement"]);
    for case in ["nested", "named", "rest", "afterRest", "callable"] {
        c.is(case, fx.callees(case), &["Scene::mutateElement"]);
    }
    for case in [
        "anyFn",
        "unknownFn",
        "many",
        "generic",
        "parameter",
        "parameterProperty",
        "two",
        "beyond",
        "outside",
        "untyped",
        "missing",
    ] {
        c.is(case, fx.callees(case), &[]);
    }
    c.is("a parameter keeps its type when any is put in it", fx.callees("reassigned"), &["Scene::mutateElement", "other"]);
    c.is("shadowed", fx.callees("shadowed"), &["other"]);
    c.finish();
}

#[test]
fn duplicate_type_identity_is_pinned_by_the_alias_file() {
    let fx = index(&[
        ("src/one/scene.ts", SCENE),
        ("src/two/scene.ts", SCENE),
        ("src/app.ts", APP),
        (
            "src/two/types.ts",
            "\
import type { Scene } from './scene';
export type OnScene = (scene: Scene) => void;
",
        ),
        (
            "src/use.ts",
            "\
import type { OnScene } from './two/types';
export const plain: OnScene = (x) => {
  x.mutateElement(1);
};
",
        ),
    ]);
    let nodes = fx.cg.store().get_all_nodes().unwrap();
    let plain = nodes.iter().find(|n| n.qualified_name == "plain").unwrap();
    let targets: Vec<String> = fx
        .cg
        .get_outgoing_edges(&plain.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| fx.cg.get_node(&e.target).unwrap())
        .map(|n| format!("{} {}", n.qualified_name, n.file_path.replace('\\', "/")))
        .collect();
    assert_eq!(targets, vec!["Scene::mutateElement src/two/scene.ts".to_string()]);
}

#[test]
fn tsx_by_name_fallback_sees_ts_methods() {
    let fx = index(&[
        (
            "src/scene.ts",
            "export class Scene { mutateElement(id: number) { return id; } }",
        ),
        (
            "src/app.tsx",
            "export class App { mutateElement(id: number) { return -id; } }",
        ),
        (
            "src/types.ts",
            "import type { Scene } from './scene'; import type { App } from './app'; export type Either = (thing: Scene | App) => void; export type OnScene = (scene: Scene) => void;",
        ),
        (
            "src/use.tsx",
            "import type { Either, OnScene } from './types'; declare function other(): any; export const named = (scene: any) => { scene.mutateElement(1); }; export const unnamed = (x: any) => { x.mutateElement(1); }; export const either: Either = (x) => { x.mutateElement(1); }; export const reassigned: OnScene = (x) => { x = other(); x.mutateElement(1); }; export const shadowed: OnScene = (x) => { if (other()) { const x = other(); x.mutateElement(1); } };",
        ),
    ]);
    assert_eq!(fx.callees("named"), vec!["Scene::mutateElement"]);
    for (name, reached) in [
        ("unnamed", &[][..]),
        ("either", &["App::mutateElement", "Scene::mutateElement"]),
        ("reassigned", &["Scene::mutateElement", "other"]),
        ("shadowed", &["other"]),
    ] {
        assert_eq!(fx.callees(name), reached, "{name}");
    }
}
