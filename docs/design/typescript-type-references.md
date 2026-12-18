# TypeScript type-position references

The TypeScript extractor (`crates/codegraph-extract/src/tsjs/`) emits a
`references` fact for each type name written in a type position: parameter,
return and variable annotations, class and interface members, and type alias
values.

## Contract

- One fact per occurrence, keyed by owning node, name, line and column. The
  same occurrence reached by two walks (a return type that is also the
  declaration's annotation child; a type alias member inside the alias value)
  is emitted once. Distinct occurrences of the same name stay distinct.
- A name bound by a local type parameter is not a reference to a same-name
  definition. Binding scopes are the enclosing function, method, class,
  interface and type alias declarations, nested generic function types,
  mapped-type keys (`{ [K in Real]: K }`) and `infer` names in the true
  branch of a conditional type. An inner declaration shadows an outer one.
- Constraint and default types are type positions of their own:
  `<T extends Real, U = Real>` records `Real` twice, once per occurrence.
  Inside a constraint or default, only type parameters declared earlier in
  the same list are bound.
- A qualified name (`ns.Shape`) keeps its tail name as the reference, as
  before, and is never filtered by a type parameter of the same tail name.
- Builtin type names never become references.

Regression coverage: `crates/codegraph-core/tests/ts_type_ref_dedupe.rs`.
