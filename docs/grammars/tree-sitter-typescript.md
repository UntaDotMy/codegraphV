# tree-sitter-typescript — provenance & the syntax the patch adds

The vendored C (`crates/codegraph-extract/grammars/typescript/` and `…/grammars/tsx/`) is generated
from [tree-sitter/tree-sitter-typescript](https://github.com/tree-sitter/tree-sitter-typescript)
(MIT) **0.23.2**, the newest release on npm and crates.io, with `tree-sitter-typescript.patch`
applied to `common/define-grammar.js` and `common/scanner.h`. It extends
tree-sitter-javascript **0.23.1**, the release 0.23.2 itself was generated from.

| file | sha256 as vendored |
|---|---|
| `typescript/parser.c` | `195e6c0780a3429995e6f92b19804e60b4823e8f9d687f53e7dc6c884c797d16` |
| `typescript/scanner.h` (`common/scanner.h`, patched) | `31a9c7b644848144242ad2a23ba3fc051c165630c6d5a792fbc8b409f9ea8ed3` |
| `typescript/scanner.c` (its include path changed) | `3f7e0e14141d91dc5aa4e9b45836daa1fe031594347d9713501d83c9a16de4a9` |
| `tsx/parser.c` | `671d7e2379cc304f5a9e1e8d3baa717a5cd7a971d18be320c83e8154fdcebc63` |
| `tsx/scanner.c` (its include path changed) | `695599d660462e3e6c29e2208a77d708d02f7eaa60fa49fa9163d37c4b777880` |

sha256 of the files with LF line endings, as git stores them. The TypeScript reference's `.wasm`
is still the unpatched 0.23.2, so on the files below the two engines read different trees.

## Why

tree-sitter recovers from syntax it does not know by dropping what is around it, so one unknown
word costs the declarations near it, not only its own. Redux Toolkit's `createSlice.ts` lost most
of its functions to one interface of overloads, and `if` was indexed as a function. Counted on
published sources:

| files read with an error | 0.23.2 | patched |
|---|---:|---:|
| RxJS, Zod, Redux Toolkit, TanStack Query Core, Effect (`src/`, 1,076 files) | 204 | 0 |
| Twenty-one npm packages, sources and declarations (7,005 files) | 480 | 0 |

A tree without an error can still be the wrong one. In the 6,909 files that 0.23.2 reads cleanly,
530 expressions and types are not what TypeScript's own parser says they are:

| read as | is | count |
|---|---|---:|
| `readonly (T[] \| X)`, `(A \| import('x').B)[]` | `(readonly T[]) \| X`, `A \| (import('x').B[])` | 279 |
| `(x as A.B).C`, `(x satisfies A.B).C` | `x as A.B.C`, `x satisfies A.B.C` | 118 |
| `(a - b)!.now()`, `(!a)!`, `(new C)!(u)` | `a - (b!.now())`, `!(a!)`, `new (C!)(u)` | 103 |
| `(await f)<T>(x)`, `(new () => A) & B`, the rest | `await (f<T>(x))`, `new () => (A & B)` | 30 |

The patched grammar was compared with that parser on every call, member access, operator, `as`,
`new`, function, literal, union, array and conditional type of every file it accepts and that is
under 400 KB: 109,237 calls and 302,822 others, and none binds differently. The JavaScript grammar
agrees on the 257,463 calls of the same packages.

## What the patch adds

- Variance on type parameters (`in`, `out`, 4.7) and a parameter or type named `out`.
- Call signatures one after the other when each opens with `<`. The scanner took the line break
  before `<` for part of an expression.
- `using` and `await using` (5.2), also in the head of a `for`. They were read as an assignment.
- `accessor` (4.9) with `static`, `private`, `abstract` and the rest.
- Import attributes on `export … from`, `export type *` (5.0), `import defer * as` (5.9), and
  reserved words as export names.
- `import('x').Y` wherever a type can stand: with type arguments, `[]`, `['key']`, in parentheses.
- A word that TypeScript does not reserve after `typeof` in parentheses: `(typeof global)[K]`.
- A destructured parameter in a function type (`({ a: b }?: X) => void`). Object types end a
  member with a token of their own, given only at a line break, so the closing brace no longer
  decides early that `{ a }` is a type.
- `static` index signatures, `global { … }` inside a declared module, escapes in template literal
  types, and `using`, `defer`, `accessor`, `abstract` and `global` as ordinary names.
- The order in which operators bind, as TypeScript has it: `!` after a name binds tighter than any
  operator before it, `as` and `satisfies` bind as `<` does and take a whole `A.B.C`, `readonly`
  covers one type and not the union it stands in, a constructor type returns the whole of what
  follows `=>`, and what type arguments follow is called before `await` or `!` applies.
  In `class A extends B<T>` the type arguments stay the clause's, as in the published grammar.
- A NUL character inside a template literal or a comment is text, not the end of the file.

`crates/codegraph-extract/tests/typescript_syntax.rs` holds the cases.

## Rebuild

```text
npm pack tree-sitter-typescript@0.23.2 tree-sitter-javascript@0.23.1
# unpack both; put the second at node_modules/tree-sitter-javascript of the first
patch -p1 < docs/grammars/tree-sitter-typescript.patch        # in tree-sitter-typescript
cargo install tree-sitter-cli --version 0.24.7 --locked       # writes ABI 14
(cd typescript && tree-sitter generate) && (cd tsx && tree-sitter generate)
```

Copy each `src/parser.c` and `src/tree_sitter/` here and `common/scanner.h` to `typescript/`, apply
the `typescript` and `tsx` parts of [`compiler-warnings.patch`](compiler-warnings.md), and check the
hashes. `crates/codegraph-extract/build.rs` compiles them as C11.
