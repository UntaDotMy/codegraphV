//! Synthesized function-value dispatch carries identity only from a matching proven reference.
//! Fallback synthesis remains unproven and cannot launder a handler or field value.
use codegraph_core::CodeGraph;
use codegraph_types::{Edge, EdgeKind};
use std::fs;

struct Fixture {
    cg: CodeGraph,
    _root: tempfile::TempDir,
}

/// @param files: fixture files.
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
    /// @param synthesized_by: synthesis mechanism.
    fn synthesized(&self, synthesized_by: &str) -> Vec<String> {
        self.listed(|edge| {
            edge.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str()) == Some(synthesized_by)
        })
    }

    fn fn_ref_references(&self) -> Vec<String> {
        self.listed(|edge| {
            edge.kind == EdgeKind::References
                && edge.metadata.as_ref().and_then(|m| m.get("fnRef")).and_then(|v| v.as_bool()) == Some(true)
        })
    }

    /// @param keep: edge predicate.
    fn listed(&self, keep: impl Fn(&Edge) -> bool) -> Vec<String> {
        let nodes = self.cg.store().get_all_nodes().unwrap();
        let mut out = Vec::new();
        for node in &nodes {
            for edge in self.cg.get_outgoing_edges(&node.id).unwrap() {
                let Some(metadata) = edge.metadata.as_ref() else { continue };
                if !keep(&edge) {
                    continue;
                }
                let Some(target) = self.cg.get_node(&edge.target).unwrap() else { continue };
                let fn_ref = metadata.get("fnRef").and_then(|v| v.as_bool()) == Some(true);
                let identity = metadata.get("fnRefIdentity").and_then(|v| v.as_str()).unwrap_or("");
                out.push(format!("{}@{} -> {}@{} fnRef={} identity={}", node.name, node.file_path, target.name, target.file_path, fn_ref, identity));
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

#[test]
fn event_emitter_fallback_identity_is_unproven() {
    let fx = index(&[
        ("a.ts", "export function helper() { return 1; }\n"),
        (
            "main.ts",
            "import { helper } from './a';\n\
             export class Bus {\n\
               register() { (this as any).on('ready', helper); (this as any).on('inline', function inline_handler() { return 2; }); }\n\
               fire() { (this as any).emit('ready'); (this as any).emit('inline'); }\n\
             }\n",
        ),
    ]);
    let edges = fx.synthesized("event-emitter");
    assert!(edges.iter().any(|e| e.contains("fire@main.ts -> helper@a.ts fnRef=true identity=unproven")), "event fallback identity missing: {edges:?}");
    assert!(edges.iter().any(|e| e.contains("inline_handler@main.ts fnRef=true identity=unproven")), "inline handler identity laundered: {edges:?}");
    assert!(!edges.iter().any(|e| e.contains("identity=proven")), "event synthesis invented proven identity: {edges:?}");
}

#[test]
fn callback_channel_fallback_identity_is_unproven() {
    let fx = index(&[(
        "main.ts",
        "export function helper() { return 1; }\n\
         export class Scene {\n\
           handlers: Array<() => number> = [];\n\
           onUpdate(cb: () => number) { this.handlers.push(cb); }\n\
           trigger() { this.handlers.forEach(cb => cb()); }\n\
         }\n\
         export function register(scene: Scene) { scene.onUpdate(helper); }\n",
    )]);
    let edges = fx.synthesized("callback");
    assert!(edges.iter().any(|e| e.contains("trigger@main.ts -> helper@main.ts fnRef=true identity=unproven")), "callback fallback identity missing: {edges:?}");
    assert!(!edges.iter().any(|e| e.contains("identity=proven")), "callback synthesis invented proven identity: {edges:?}");
}

#[test]
fn go_func_field_fallback_identity_is_unproven() {
    let fx = index(&[(
        "main.go",
        "package p\n\n\
         type Handler struct { Run func() }\n\n\
         func helper() {}\n\n\
         func wire() Handler { return Handler{Run: helper} }\n\n\
         func dispatch(h Handler) { h.Run() }\n",
    )]);
    let edges = fx.synthesized("go-func-field");
    assert!(edges.iter().any(|e| e.contains("dispatch@main.go -> helper@main.go fnRef=true identity=unproven")), "Go fallback identity missing: {edges:?}");
    assert!(!edges.iter().any(|e| e.contains("identity=proven")), "Go synthesis invented proven identity: {edges:?}");
}

#[test]
fn go_func_field_copy_and_duplicate_wiring_stay_unproven() {
    let fx = index(&[(
        "main.go",
        "package p\n\n         type Options struct { RefreshF func() }\n         type Handler struct { Run func() }\n\n         func helper() {}\n\n         func wire(opts Options) Handler { return Handler{Run: opts.RefreshF} }\n         func seed() Options { return Options{RefreshF: helper} }\n         func duplicate(a Handler, b Handler) { a.Run = helper; b.Run = helper }\n\n         func dispatch(h Handler) { h.Run() }\n",
    )]);
    let edges = fx.synthesized("go-func-field");
    assert!(edges.iter().any(|e| e.contains("dispatch@main.go -> helper@main.go fnRef=true identity=unproven")), "Go copy identity missing: {edges:?}");
    assert!(!edges.iter().any(|e| e.contains("identity=proven")), "Go copy or duplicate wiring invented proven identity: {edges:?}");
}

#[test]
fn unique_this_member_identity_is_proven_and_propagates() {
    let fx = index(&[(
        "main.ts",
        "export class Bus {\n\
           onReady() { return 1; }\n\
           register() { (this as any).on('ready', this.onReady); }\n\
           fire() { (this as any).emit('ready'); }\n\
         }\n",
    )]);
    let refs = fx.fn_ref_references();
    assert!(refs.iter().any(|e| e.contains("register@main.ts -> onReady@main.ts fnRef=true identity=proven")), "unique this.member identity not proven: {refs:?}");
    let edges = fx.synthesized("event-emitter");
    assert!(edges.iter().any(|e| e.contains("fire@main.ts -> onReady@main.ts fnRef=true identity=proven")), "proven identity did not propagate to dispatch: {edges:?}");
}

#[test]
fn unique_accessor_identity_is_proven_and_propagates() {
    let fx = index(&[(
        "main.ts",
        "export class Bus {\n\
           get handler() { return () => 2; }\n\
           register() { (this as any).on('h', this.handler); }\n\
           fire() { (this as any).emit('h'); }\n\
         }\n",
    )]);
    let refs = fx.fn_ref_references();
    assert!(refs.iter().any(|e| e.contains("register@main.ts -> handler@main.ts fnRef=true identity=proven")), "unique accessor identity not proven: {refs:?}");
    let edges = fx.synthesized("event-emitter");
    assert!(edges.iter().any(|e| e.contains("fire@main.ts -> handler@main.ts fnRef=true identity=proven")), "accessor identity did not propagate: {edges:?}");
}

#[test]
fn accessor_duplicate_and_inherited_this_member_stay_unproven() {
    let fx = index(&[(
        "main.ts",
        "export class Dup {\n\
           handle() { return 1; }\n\
           handle(x: number) { return x; }\n\
           register() { (this as any).on('x', this.handle); }\n\
         }\n\
         export class Base {\n\
           onReady() { return 1; }\n\
         }\n\
         export class Child extends Base {\n\
           register() { (this as any).on('ready', this.onReady); }\n\
         }\n",
    )]);
    let refs = fx.fn_ref_references();
    assert!(refs.iter().any(|e| e.contains("-> handle@main.ts")), "duplicate registration missing: {refs:?}");
    assert!(refs.iter().any(|e| e.contains("-> onReady@main.ts")), "inherited registration missing: {refs:?}");
    assert!(!refs.iter().any(|e| e.contains("identity=proven")), "uncertain this.member identity proven: {refs:?}");
    let edges = fx.synthesized("event-emitter");
    assert!(!edges.iter().any(|e| e.contains("identity=proven")), "uncertain identity propagated as proven: {edges:?}");
}

#[test]
fn accessor_setter_overload_and_rebinding_stay_unproven() {
    let fx = index(&[(
        "main.ts",
        "export class Pair {\n\
           get handler() { return () => 1; }\n\
           set handler(v: any) { (this as any).saved = v; }\n\
           register() { (this as any).on('h', this.handler); }\n\
         }\n\
         export class Over {\n\
           get handle() { return () => 1; }\n\
           get handle() { return () => 2; }\n\
           register() { (this as any).on('x', this.handle); }\n\
         }\n\
         export class Rebound {\n\
           get ready() { return () => 3; }\n\
           register() { (this as any).on('r', this.ready); }\n\
           swap() { (this as any).ready = () => 4; }\n\
         }\n",
    )]);
    let refs = fx.fn_ref_references();
    assert!(refs.iter().any(|e| e.contains("-> handler@main.ts")), "setter-pair registration missing: {refs:?}");
    assert!(refs.iter().any(|e| e.contains("-> handle@main.ts")), "overload registration missing: {refs:?}");
    assert!(refs.iter().any(|e| e.contains("-> ready@main.ts")), "rebound registration missing: {refs:?}");
    assert!(!refs.iter().any(|e| e.contains("identity=proven")), "uncertain accessor identity proven: {refs:?}");
}

#[test]
fn accessor_computed_static_override_and_redefine_stay_unproven() {
    let fx = index(&[(
        "main.ts",
        "export class Comp { get alpha() { return () => 1; } get ['alpha']() { return () => 2; } register() { (this as any).on('a', this.alpha); } }\n\
         export class StrSet { get beta() { return () => 1; } set 'beta'(v: any) {} register() { (this as any).on('b', this.beta); } }\n\
         export class SoleSet { set /*x*/ gamma(v: any) {} register() { (this as any).on('g', this.gamma); } }\n\
         export class Stat { static get delta() { return () => 1; } register() { (this as any).on('d', this.delta); } }\n\
         export class Base { get epsilon() { return () => 1; } register() { (this as any).on('e', this.epsilon); } }\n\
         export class Sub extends Base { get epsilon() { return () => 2; } }\n\
         export class Redef { get zeta() { return () => 1; } register() { (this as any).on('z', this.zeta); } swap() { Object.defineProperty(this as any, 'zeta', { value: () => 2 }); } }\n\
         export class Bracket { get eta() { return () => 1; } register() { (this as any).on('h', this.eta); } swap() { (this as any)['eta'] = () => 2; } }\n\
         export class Compound { get theta() { return () => 1; } register() { (this as any).on('t', this.theta); } swap() { (this as any).theta **= 2; } }\n\
         export class Reflective { get iota() { return () => 1; } register() { (this as any).on('i', this.iota); } swap() { Reflect.set(this, 'iota', () => 2); } }\n\
         export class InhBase { get kappa() { return () => 1; } }\n\
         export class InhChild extends InhBase { register() { (this as any).on('k', this.kappa); } }\n",
    )]);
    let refs = fx.fn_ref_references();
    for name in ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa"] {
        assert!(refs.iter().any(|e| e.contains(&format!("-> {name}@main.ts"))), "registration {name} missing: {refs:?}");
    }
    assert!(!refs.iter().any(|e| e.contains("identity=proven")), "uncertain accessor form proven: {refs:?}");
}

#[test]
fn accessor_reflective_field_and_computed_forms_stay_unproven() {
    let fx = index(&[(
        "main.ts",
        "export class Field { lambda = () => 2; get lambda() { return () => 1; } register() { (this as any).on('l', this.lambda); } }\n\
         export class Proto { get mu() { return () => 1; } register() { (this as any).on('m', this.mu); } swap() { Object.setPrototypeOf(this, { mu: () => 2 }); } }\n\
         export class Concat { get nu() { return () => 1; } set ['n' + 'u'](v: any) {} register() { (this as any).on('n', this.nu); } }\n\
         export class Paren { get xi() { return () => 1; } register() { (this as any).on('x', this.xi); } swap() { (this.xi) = () => 2; } }\n",
    )]);
    let refs = fx.fn_ref_references();
    for name in ["lambda", "mu", "nu", "xi"] {
        assert!(refs.iter().any(|e| e.contains(&format!("-> {name}@main.ts"))), "registration {name} missing: {refs:?}");
    }
    assert!(!refs.iter().any(|e| e.contains("identity=proven")), "reflective accessor form proven: {refs:?}");
}

#[test]
fn accessor_isolated_reflective_concat_forms_stay_unproven() {
    let fx = index(&[
        ("a.ts", "export class A { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } swap() { Object['define' + 'Property'](this, 'handler', { value: () => 2 }); } }\n"),
        ("b.ts", "export class B { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } swap() { (B as any).prototype = { handler: () => 2 }; } }\n"),
        ("c.ts", "export class C { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } swap() { (this.handler) = () => 2; } }\n"),
        ("d.ts", "export class D { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } swap() { (this as any)['hand' + 'ler'] = () => 2; } }\n"),
    ]);
    let refs = fx.fn_ref_references();
    assert_eq!(refs.iter().filter(|e| e.contains("-> handler@")).count(), 4, "isolated registrations missing: {refs:?}");
    assert!(!refs.iter().any(|e| e.contains("identity=proven")), "isolated reflective form proven: {refs:?}");
}

#[test]
fn accessor_override_field_and_alias_forms_stay_unproven() {
    let fx = index(&[
        ("a.ts", "export class A { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } } export class B extends A { handler() { return () => 2; } }\n"),
        ("b.ts", "export class A { handler; get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } }\n"),
        ("c.ts", "export class A { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } swap() { (this as any).__defineGetter__('handler', () => () => 2); } }\n"),
        ("d.ts", "export class A { get handler() { return () => 1; } register() { (this as any).on('h', this.handler); } swap() { const k = 'hand' + 'ler'; (this as any)[k] = () => 2; } }\n"),
    ]);
    let refs = fx.fn_ref_references();
    assert_eq!(refs.iter().filter(|e| e.contains("-> handler@")).count(), 4, "isolated registrations missing: {refs:?}");
    assert!(!refs.iter().any(|e| e.contains("identity=proven")), "override accessor form proven: {refs:?}");
}
