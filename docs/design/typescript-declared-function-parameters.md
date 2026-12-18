# TypeScript declared function parameters

A TypeScript function value written with a function type gives its
parameters the types that function type declares, even when the
parameters carry no annotation of their own:

```ts
type OnChange = (props: { scene: Scene }) => void;
const onChange: OnChange = ({ scene }) => scene.mutateElement(1);
```

The receiver reader in
`crates/codegraph-resolve/src/name_matcher/receiver_chain.rs` reads that
declaration where it is exact:

- the function is the whole value of a `const`/`let`/`var` written with
  a type;
- the type is a function type written there, or one type alias of one
  that the file imports or declares, optionally unioned with
  `null`/`undefined`; an alias re-exported through a barrel
  (`export type { OnScene } from './types'`, a renamed re-export, or
  `export * from`) is followed to the file that declares it;
- the parameter is a plain name typed at its position, or a name an
  object pattern takes from a property of an object type written out at
  that position;
- the receiver type's identity is pinned by the file the alias is
  declared in and that file's imports, so a same-named type elsewhere
  does not claim the call;
- the method is validated on that type, including interface and
  overloaded methods; a method the type provably lacks links nothing.

Anything else is read as before: a union of real types, `any`,
`unknown`, an array, a rest parameter, a nested pattern, a named props
type, a generic parameter typed by the alias's own type parameter, a
union or intersection of function types, an interface with a call
signature, a type from a package, and a parameter shadowed or
reassigned before the call.

The last by-name fallback in
`crates/codegraph-resolve/src/name_matcher/method.rs` scores the
sibling script kind together with the caller's own (`.ts` with `.tsx`,
`.js` with `.jsx`) whenever the caller's kind has a method of the name,
so `x.mutateElement()` in a `.tsx` file no longer takes the one `.tsx`
method while a `.ts` class has the same name; a receiver named for that
class (`scene.mutateElement()`) still links it.

Regression coverage:
`crates/codegraph-core/tests/ts_declared_function_parameters.rs`.
