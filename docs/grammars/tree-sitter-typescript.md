# tree-sitter-typescript — provenance & the syntax the patch adds

The vendored C (`crates/codegraph-extract/grammars/typescript/` and `…/grammars/tsx/`) is generated
from [tree-sitter/tree-sitter-typescript](https://github.com/tree-sitter/tree-sitter-typescript)
(MIT) **0.23.2**, the newest release on npm and crates.io, with `tree-sitter-typescript.patch`
applied to `common/define-grammar.js` and `common/scanner.h`. It extends
tree-sitter-javascript **0.23.1**, the release 0.23.2 itself was generated from.

| file | sha256 as vendored |
|---|---|
| `typescript/parser.c` | `6b0d8b1310411319b355752ee2115f6dcb3ca39128ec3d1a4d51f682262822f7` |
| `typescript/scanner.h` (`common/scanner.h`, patched) | `46cb33e560c44170df820e9fa449bb48b6be20e47cd1d0d935bda39ae46bcc27` |
| `typescript/scanner.c` (its include path changed) | `130693070291aa35649133e35e813a975668a65d6f093b8098b97e4b1bad80ec` |
| `tsx/parser.c` | `c7c53d201f8859047790d4753f73d4d32a3bab5ab8eb4396ddaf54bc745661cf` |
| `tsx/scanner.c` (its include path changed) | `8d2e0ca55da91efba830c18e78edc3b2dc2e77649ced139f86ec2375299fa629` |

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

The files that both read without an error (6,909) give the same trees, except where `using` was
read as an assignment and where `A | import('x').B[]` was read as an array of the union.

## What the patch adds

- Variance on type parameters (`in`, `out`, 4.7) and a parameter or type named `out`.
- Call signatures one after the other when each opens with `<`. The scanner took the line break
  before `<` for part of an expression.
- `using` and `await using` (5.2), also in the head of a `for`. They were read as an assignment.
- `accessor` (4.9) with `static`, `private`, `abstract` and the rest.
- Import attributes on `export … from`, `export type *` (5.0), `import defer * as` (5.9), and
  reserved words as export names.
- `import('x').Y` wherever a type can stand: with type arguments, `[]`, `['key']`, in parentheses.
- A destructured parameter in a function type (`({ a: b }?: X) => void`). Object types end a
  member with a token of their own, given only at a line break, so the closing brace no longer
  decides early that `{ a }` is a type.
- `static` index signatures, `global { … }` inside a declared module, escapes in template literal
  types, and `using`, `defer`, `accessor`, `abstract` and `global` as ordinary names.
- A NUL character inside a template literal or a comment is text, not the end of the file.

`crates/codegraph-extract/tests/typescript_syntax.rs` holds one case for each.

## Rebuild

```text
npm pack tree-sitter-typescript@0.23.2 tree-sitter-javascript@0.23.1
# unpack both; put the second at node_modules/tree-sitter-javascript of the first
patch -p1 < docs/grammars/tree-sitter-typescript.patch        # in tree-sitter-typescript
cargo install tree-sitter-cli --version 0.24.7 --locked       # writes ABI 14
(cd typescript && tree-sitter generate) && (cd tsx && tree-sitter generate)
```

Copy each `src/parser.c` and `src/tree_sitter/` here, `common/scanner.h` to `typescript/`, and
check the hashes. `crates/codegraph-extract/build.rs` compiles them as C11.
