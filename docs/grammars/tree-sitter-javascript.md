# tree-sitter-javascript — provenance & the syntax the patch adds

The vendored C (`crates/codegraph-extract/grammars/javascript/`) is generated from
[tree-sitter/tree-sitter-javascript](https://github.com/tree-sitter/tree-sitter-javascript) (MIT)
**0.25.0**, the newest release on npm and crates.io, with `tree-sitter-javascript.patch` applied to
`grammar.js` and `src/scanner.c`.

| file | sha256 (0.25.0) | as vendored |
|---|---|---|
| `src/parser.c` | `67209ca7ef6e1a4f74e29e48b5928455f892fe1821a3960fbcd62f4e972f7384` | `e6f1aa07b7dfb50ebb08029dbebca542fef6065f19aba2c57221102720f687af` |
| `src/scanner.c` | `b3d3f64284d97bf80749c026862427782cf7ecc0b7dc094e6698ab311c9a42c7` | `ce23fed60b89b042e1f25cf086ba913fdf3b74b7b406e6da485bded5d853694e` |

sha256 of the files with LF line endings, as git stores them. Generated from the unpatched
`grammar.js`, tree-sitter-cli 0.25.10 gives the published `parser.c` byte for byte apart from the
version in its first line.

## What the patch adds

Of 9,287 JavaScript files in twenty-one npm packages, 0.25.0 read 4 with an error and the patched
grammar reads none.

- Reserved words as export names: `export { block as if, other as await }`, as Svelte writes them.
- Import attributes on `export … from`, `import defer * as` and `import source`.
- `accessor` fields, and `accessor` and `using` as ordinary names.
- `await (…)(…)` awaits a call. It was read as a call to a function named `await`, so
  `await (async () => { … })()` and the `await (0, module.name)(…)` that compilers write lost it.
- A NUL character inside a template literal or a comment is text, not the end of the file. One such
  character in vue-router's bundle cost the whole file.

`crates/codegraph-extract/tests/typescript_syntax.rs` holds the cases.

## Rebuild

```text
npm pack tree-sitter-javascript@0.25.0                        # unpack it
patch -p1 < docs/grammars/tree-sitter-javascript.patch
cargo install tree-sitter-cli --version 0.25.10 --locked      # writes ABI 15
tree-sitter generate
```

Copy `src/parser.c`, `src/scanner.c` and `src/tree_sitter/` here, apply the `javascript` part of
[`compiler-warnings.patch`](compiler-warnings.md) and check the hashes.
`crates/codegraph-extract/build.rs` compiles them as C11.
