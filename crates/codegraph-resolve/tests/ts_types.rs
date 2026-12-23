//! The TypeScript and JavaScript type reader on code that refers to itself, goes very deep, or both.
use codegraph_db::Store;
use codegraph_extract::tsast::{Id, K};
use codegraph_resolve::ctx::Ctx;
use codegraph_resolve::ts_types::check::{Checker, Look, Place};
use codegraph_resolve::ts_types::{callee, names::At};
use std::rc::Rc;

/// What every call of a file reaches, asked in the file's order, backwards, and each with nothing known yet.
/// @param name: the file; @param source: its text.
fn reached(name: &str, source: &str) -> [Vec<String>; 3] {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(name), source).unwrap();
    let store = Store::initialize(dir.path().join("index.db")).unwrap();
    let ctx = Ctx::new(dir.path().to_str().unwrap(), Rc::new(store));
    let first = Checker::new(&ctx);
    let id = first.file_id(name);
    let ast = first.file(id).unwrap();
    let calls: Vec<Id> = (0..ast.ast.len() as Id).filter(|n| matches!(ast.ast.kind(*n), K::Call | K::New)).collect();
    // @param node: a call; @param cold: whether what was worked out before is forgotten.
    let ask = |node: &Id, cold: bool| {
        let checker = Checker::new(&ctx);
        if cold {
            checker.forget();
        }
        // @param at: a declaration.
        let line = |at: &At| checker.file(at.file).map_or(0, |f| f.ast.line_of(f.ast.range(at.node).0));
        match checker.ask(|| callee(&checker, At { file: id, node: *node })) {
            Look::Found(places) => format!("{:?}", places.iter().map(|p| match p {
                Place::Name(at) | Place::Expr(at) | Place::Member(at, _) => (at.file, line(at)),
                Place::Module(file) => (*file, 0),
            }).collect::<Vec<_>>()),
            other => format!("{other:?}"),
        }
    };
    ask(&calls[0], true);
    let forth = calls.iter().map(|n| ask(n, false)).collect();
    ask(&calls[0], true);
    let mut back: Vec<String> = calls.iter().rev().map(|n| ask(n, false)).collect();
    back.reverse();
    [forth, back, calls.iter().map(|n| ask(n, true)).collect()]
}

/// The answer to a file's last call, after checking that no order of asking changes any answer. @param name: the file; @param source: its text.
fn last(name: &str, source: &str) -> String {
    let [forth, back, alone] = reached(name, source);
    assert_eq!(forth, back, "{name}: backwards");
    assert_eq!(forth, alone, "{name}: alone");
    forth.last().unwrap().clone()
}

const CHAIN: &str = "class A {\n  one(): B { return new B() }\n  end() {}\n}\nclass B {\n  two(): A { return new A() }\n  end() {}\n}\n";

#[test]
fn a_chain_of_any_length_is_followed_to_its_end() {
    for (links, line) in [(3, 7), (200, 3), (501, 7)] {
        let chain: String = (0..links).map(|i| if i % 2 == 0 { "\n  .one()" } else { "\n  .two()" }).collect();
        let calls = reached("chain.ts", &format!("{CHAIN}new A(){chain}\n  .end()\n"));
        for (order, calls) in ["forth", "back", "alone"].iter().zip(calls) {
            assert!(calls.contains(&format!("[(1, {line})]")), "{links} links, {order}");
            assert!(!calls.contains(&"Unknown".to_string()), "{links} links, {order}: {calls:?}");
        }
    }
}

#[test]
fn a_value_handed_on_through_many_constants_keeps_its_type() {
    let steps: String = (1..=200).map(|i| format!("  const a{i} = same(a{}.two().one())\n", i - 1)).collect();
    let source = format!("{CHAIN}function same<T>(x: T): T {{ return x }}\nfunction steps() {{\n  const a0 = new B()\n{steps}  a200.end()\n}}\n");
    assert_eq!(last("steps.ts", &source), "[(1, 7)]");
}

#[test]
fn functions_that_return_each_other_give_what_one_of_them_makes() {
    let ring: String = (0..200).map(|i| format!("function f{i}(n: number): number {{ return n ? f{}(n - 1) : 1 }}\n", (i + 1) % 200)).collect();
    assert_eq!(last("ring.ts", &format!("{CHAIN}{ring}function make() {{ return f0(3) ? new A() : new A() }}\nconst made = make()\nmade.end()\n")), "[(1, 3)]");
}

/// Types and values that are made of themselves, most of them mistakes a file being edited goes through.
const RINGS: [(&str, &str); 2] = [
    (
        "rings.ts",
        "interface A<T = A> { next: T; end(): void }
interface B extends C {}
interface C extends B {}
class D extends E { d() {} }
class E extends D { e() {} }
type F = F
type G = G | G[]
type H<T> = T extends any ? H<T[]> : H<T>
type I<T> = { [K in keyof T]: I<T[K]> }
type J<T extends J<T>> = T
type K1<T> = K1<K1<T>>
interface L<T> extends L<L<T>> {}
class M<T = M<M>> extends M<M<T>> { m() {} }
type N = N['x']
type O = typeof o
const o: O = o
const p = p
let q = r, r = q
function s() { return s() }
function t(x = t()) { return x }
type U<T = U> = T
type V<T = V<V>> = T | V<T>
type W<T> = T extends [infer X, ...infer R] ? [X, ...W<R>] : W<[T]>
declare const all: { a: A; b: B; d: D; f: F; g: G; h: H<string>; i: I<A>; j: J<any>; k: K1<string>; l: L<string>; m: M; n: N; u: U; v: V; w: W<string> }
all.a.next.next.next.end(); all.b.x(); all.d.d(); all.d.z(); all.f.x(); all.g[0][0].x(); all.h.x(); all.i.next.next.end(); all.j.x()
all.k.x(); all.l.x(); all.m.m(); all.m.zz(); all.n.x(); all.u.x(); all.v.x(); all.w[0].x()
o.x(); p.x(); q.x(); s().x(); t().x()
for (const x of all.b) x.y()
for (const x of all.d) x.y()
for (const x of all.g) x.y()
for (const x of all.h) x.y()
for (const x of all.l) x.y()
for (const x of all.m) x.y()
for (const x of all.w) x.y()
async function w() { (await all.b).x(); (await all.d).x(); (await all.g).x(); (await all.h).x(); (await all.m).x() }
function* y() { const z = yield* all.b; z.x(); const zz = yield* all.m; zz.x() }
const spread = { ...spread2 }, spread2 = { ...spread }
spread.x()
all.b().c(); new all.m().d(); all.l().e(); new (all.d)().f()
const [a1, b1] = [b1, a1]
a1.x()
const { c1 = d1, d1 = c1 } = all.i
c1.x(); d1.x()
new M().m()
",
    ),
    (
        "rings.js",
        "class P extends P { constructor(...args) { super(...args); this.fn = (...rest) => this.fn(...rest) } go() { this.fn(1).x() } }
const fn = (...a) => fn(...a)
fn(1).x()
function dec(f) { return (...args) => f(...args) }
const self = dec((...args) => self(...args))
self(1).x()
module.exports = module.exports
const users = []
users.push(users)
users.filter(x => x.y())
users[0][0].z()
const obj = { a: () => obj.b(), b: () => obj.c(), c: (...r) => obj.a(...r) }
obj.a().x()
exports.z = (...args) => exports.z(...args)
exports.z(1).k()
const stack = []
stack.push(stack.pop())
stack.push(stack.pop()[0])
stack.pop().x()
new P().go()
",
    ),
];

#[test]
fn what_is_made_of_itself_neither_hangs_nor_ends_the_process() {
    let ends = RINGS.map(|(name, source)| last(name, source));
    assert_eq!(ends, ["[(1, 13)]", "[(1, 1)]"]);
}

#[test]
fn a_small_stack_is_enough_for_all_of_it() {
    let small = std::thread::Builder::new().stack_size(1 << 20);
    let work = small.spawn(|| {
        let steps: String = (0..150).map(|_| "\n  .one()\n  .two()").collect();
        (last("chain.ts", &format!("{CHAIN}new A(){steps}")), RINGS.map(|(name, source)| last(name, source)))
    });
    let (_, rings) = work.unwrap().join().unwrap();
    assert_eq!(rings, ["[(1, 13)]", "[(1, 1)]"]);
}
