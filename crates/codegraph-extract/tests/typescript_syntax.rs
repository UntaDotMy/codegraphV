//! The TypeScript that the grammar's last release cannot read (docs/grammars/tree-sitter-typescript.md).
//! A statement it does not know costs every declaration around it, not only its own.

use codegraph_extract::{extract_file, grammar_for, ts, with_error_tolerance};
use codegraph_types::{EdgeKind, Language, NodeKind};

/// The part of `source` the grammar cannot read, if any. @param language: the grammar's name; @param source: the text.
fn refused(language: &str, source: &str) -> Option<String> {
    let tree = with_error_tolerance(true, || ts::parse(&grammar_for(language).unwrap(), language, source)).unwrap();
    tree.root_node().has_error().then(|| source.to_string())
}

#[test]
fn typescript_of_every_release_up_to_5_9_is_read() {
    let sources = [
        ("4.7: variance; 5.0: const type parameters", "interface Box<in out T> { get(): T }"),
        ("4.7: variance; 5.0: const type parameters", "type Of<out T, in U = never> = (u: U) => T; function f<const T extends readonly unknown[]>(x: T): T { return x }"),
        ("4.7: variance; 5.0: const type parameters", "class out<out> {} type T<out> = out"),
        ("Overloads one after the other, each with type parameters of its own", "interface Create {\n  <A>(a: A): A\n  <A, B>(a: A, b: B): B\n  <A>(\n    a: A,\n  ): void\n}"),
        ("Overloads one after the other, each with type parameters of its own", "type Fn = {\n  name: string\n  <T>(x: T): T\n  [key: string]: unknown\n  (y: number): void\n}"),
        ("4.9: accessor, satisfies", "class A { accessor x = 1; static accessor y: string; private accessor #z = 2; accessor() {} abstract: 4; static static() {} }"),
        ("4.9: accessor, satisfies", "abstract class B { abstract accessor z: number; protected abstract readonly m: string; abstract override get y(): number }"),
        ("5.2: using", "function f() { using a = g(), b = h(); for (using c of d) { c.x() } }"),
        ("5.2: using", "async function f() { await using a = g(); for (await using c of d) {} for await (using c of d) {} }"),
        ("5.2: using", "using(2); defer(3); const using = 1, accessor = 2, abstract = 3; using.x; out(); accessor(1); abstract(); global.x = 1"),
        ("5.0 to 5.9: what is imported and exported", "export type * from 'a'; export type * as ns from 'b'; export * as z from 'c' with { type: 'json' }"),
        ("5.0 to 5.9: what is imported and exported", "import x from 'y' with { type: 'json' }; import 'z' with { type: 'css' }; import defer * as later from 'm'; import defer from 'n'"),
        ("5.0 to 5.9: what is imported and exported", "export { a as await, b as let, c as if, d as default, e as 'any name' }"),
        ("Types written as `import(…)`", "let a: import('x').Y<string>[]; type B = import('x').Y['z']; let c: (import('x').Y | undefined)[]; type D = keyof import('x').Y"),
        ("Types written as `import(…)`", "type E = () => (import('x').Y); let f: typeof import('x'); let g: import('x')"),
        ("Any name after `typeof` in parentheses", "let a: (typeof global)[K]; let b = <N extends 'A',>(n: N): (typeof global)[N] | R<string, never> => global[n]"),
        ("Any name after `typeof` in parentheses", "class A implements B<(typeof get)[K]> {} let c: (typeof module.x) | (typeof async)[]; let d = (async) => 1"),
        ("A destructured parameter in a function type", "declare const f: ({ a, b: { c } }?: X, [d]?: Y) => void; type G = ({ a: b, ...rest }: X) => void"),
        ("The rest", "class A { static [key: string]: number; declare readonly x: string }"),
        ("The rest", "type M = `a \\`b\\` ${string & {}} \\u0041`"),
        ("The rest", "declare module 'node:buffer' { global { interface A {} var process: X } }"),
        ("The rest", "let v = f(a < b, c > d); let w = (a.b as z.core.J.O).q!; let x = a < b || c > d"),
        ("The rest", "const o = { global: 1, using: 2, accessor() {}, abstract: 3, defer: 4 }; o.global; o.using"),
    ];
    for language in ["typescript", "tsx"] {
        let left: Vec<(&str, String)> = sources.iter().filter_map(|(what, s)| Some((*what, refused(language, s)?))).collect();
        assert_eq!(left, [], "{language}");
    }
    assert_eq!(refused("tsx", "const F = <T,>(p: { x: T }) => <A.B<T> x={p.x} {...p}>{p.x}<></></A.B>"), None);
}

/// One interface of overloads used to take the rest of its file with it.
#[test]
fn the_declarations_after_an_overload_list_keep_their_names() {
    let source = "export interface CreateThunk<Extra> {\n  <Id extends string>(id: Id): Extra\n  <Id extends string, S>(\n    id: Id,\n    state: S,\n  ): Extra\n}\n\nexport class Slice<in out State> {\n  run(state: State) {\n    if (state) return build(state)\n  }\n}\n\nfunction build<T>(state: T) {\n  return state\n}\n";
    let result = extract_file("src/slice.ts", source, Language::TypeScript).unwrap();
    let mut names: Vec<(NodeKind, &str)> = result.nodes.iter().filter(|n| n.kind != NodeKind::File).map(|n| (n.kind, n.name.as_str())).collect();
    names.sort_by_key(|(kind, name)| (kind.as_str(), *name));
    assert_eq!(names, [(NodeKind::Class, "Slice"), (NodeKind::Function, "build"), (NodeKind::Interface, "CreateThunk"), (NodeKind::Method, "run")]);
    assert_eq!(result.errors.len(), 0);
}

/// `using` declares a constant, in JavaScript as in TypeScript. A NUL written inside a template is
/// not the end of the file.
#[test]
fn javascript_of_2025_is_read_and_its_names_are_found() {
    let sources = [
        "export * from 'a' with { type: 'json' }; export * as b from 'c' with { type: 'json' }; export { d } from 'e' with { type: 'json' }",
        "export { a as await, b as let, c as const, d as var, e as if, f as default }; import { if as q, await as r } from 'm'",
        "import defer * as ns from 'm'; import source wasm from './x.wasm'; import defer from 'n'; import source from 'o'",
        "class A { accessor x = 1; static accessor #y; accessor() {} }",
        "using a = f(); using.x; accessor(1); for (using b of c) {} for (using of c) {}",
        "const id = `^\0${prefix}\0$`; function after() {}",
    ];
    let left: Vec<String> = sources.iter().filter_map(|s| refused("javascript", s)).collect();
    assert_eq!(left, Vec::<String>::new());
    assert_eq!(refused("typescript", sources[5]), None);
    for language in [Language::JavaScript, Language::TypeScript] {
        let result = extract_file("src/a.js", "using handle = open()\nfunction open() {}\n", language).unwrap();
        let kinds: Vec<(NodeKind, &str)> = result.nodes.iter().filter(|n| n.kind != NodeKind::File).map(|n| (n.kind, n.name.as_str())).collect();
        assert_eq!(kinds, [(NodeKind::Constant, "handle"), (NodeKind::Function, "open")], "{language:?}");
    }
}

/// The texts of the nodes of one kind in `source`. @param language: the grammar's name; @param source: the text; @param kind: the node's kind.
fn texts(language: &str, source: &str, kind: &str) -> Vec<String> {
    let tree = with_error_tolerance(false, || ts::parse(&grammar_for(language).unwrap(), language, source)).unwrap();
    let mut found = Vec::new();
    let mut left = vec![tree.root_node()];
    while let Some(node) = left.pop() {
        if node.kind() == kind {
            found.push(source[node.start_byte()..node.end_byte()].to_string());
        }
        left.extend((0..node.child_count()).rev().filter_map(|i| node.child(i as _)));
    }
    found
}

/// The published grammar read these without an error, as something else.
#[test]
fn what_binds_to_what_is_what_typescript_says() {
    let cases: [(&str, &str, &[&str]); 23] = [
        ("start = now - clock!.now()", "call_expression", &["clock!.now()"]),
        ("ok = !queue!.idle", "non_null_expression", &["queue!"]),
        ("a = b || c!", "non_null_expression", &["c!"]),
        ("new Ctor!(url)", "new_expression", &["new Ctor!(url)"]),
        ("a = b as A.B.C", "as_expression", &["b as A.B.C"]),
        ("a = z.string() satisfies z.core.Of<string>[]", "satisfies_expression", &["z.string() satisfies z.core.Of<string>[]"]),
        ("a = b || c as D", "as_expression", &["c as D"]),
        ("a = b === c as D", "as_expression", &["c as D"]),
        ("a = b + c as D", "as_expression", &["b + c as D"]),
        ("a = await b as D", "as_expression", &["await b as D"]),
        ("a = await s.f<T>('a')", "call_expression", &["s.f<T>('a')"]),
        ("a = !f<T>(b)", "call_expression", &["f<T>(b)"]),
        ("a = await (0, b.c)(d)", "call_expression", &["(0, b.c)(d)"]),
        ("new A<B>(c).d<E>()", "new_expression", &["new A<B>(c)"]),
        ("a = b < c && d > e", "binary_expression", &["b < c && d > e", "b < c", "d > e"]),
        ("a = b++ < c", "binary_expression", &["b++ < c"]),
        ("let a: readonly T[] | X", "readonly_type", &["readonly T[]"]),
        ("let a: readonly [b, c] & D", "intersection_type", &["readonly [b, c] & D"]),
        ("let a: new () => B & C", "intersection_type", &["B & C"]),
        ("type A = abstract new (b: C) => D | E", "constructor_type", &["abstract new (b: C) => D | E"]),
        ("let a: () => B | C", "union_type", &["B | C"]),
        ("let a: keyof T | X", "index_type_query", &["keyof T"]),
        ("let a: A | import('x').B[]", "array_type", &["import('x').B[]"]),
    ];
    for language in ["typescript", "tsx"] {
        for (source, kind, expected) in cases {
            assert_eq!(texts(language, source, kind), expected, "{language}: {source}");
        }
    }
    assert_eq!(texts("typescript", "a = <A>b < c", "type_assertion"), ["<A>b"]);
    assert_eq!(texts("typescript", "a = <A>b<C>(d)", "call_expression"), ["b<C>(d)"]);
    for source in ["await (async () => {})()", "await (0, b.c)(d)"] {
        assert_eq!(texts("javascript", source, "call_expression"), [source.trim_start_matches("await ")], "{source}");
    }
}

/// What a class extends keeps its name whatever type arguments follow it.
#[test]
fn a_class_extends_a_generic_one_by_its_name() {
    let cases = [
        ("class A<T> extends C<T['a'] | undefined, D<T>, E> { }", "C"),
        ("class A extends a.C<T> implements I<T> { }", "a.C"),
        ("class A extends C<T>\n{ b: 1 }", "C"),
        ("abstract class A extends C<{\n  readonly d: E\n}> { }", "C"),
        ("class A extends C { }", "C"),
    ];
    for (path, language) in [("a.ts", Language::TypeScript), ("a.tsx", Language::Tsx)] {
        for (source, base) in cases {
            let result = extract_file(path, source, language).unwrap();
            let bases: Vec<&str> = result.unresolved_references.iter().filter(|r| r.reference_kind == EdgeKind::Extends.into()).map(|r| r.reference_name.as_str()).collect();
            assert_eq!(bases, [base], "{path}: {source}");
        }
    }
    for source in ["class A extends C<T> { }", "class A extends f(a)<T, U<V>> { }"] {
        assert_eq!(texts("typescript", source, "instantiation_expression"), [""; 0], "{source}");
    }
    assert_eq!(texts("typescript", "class A extends C<T>.b { }", "instantiation_expression"), ["C<T>"]);
}
