# tree-sitter-ruby — provenance & the scanner's heredoc fix

The vendored C (`crates/codegraph-extract/grammars/ruby/`) is the `src/` of
the [tree-sitter/tree-sitter-ruby](https://github.com/tree-sitter/tree-sitter-ruby)
(MIT) **0.23.1 crates.io tarball**, with `src/scanner.c` taken from upstream
commit `ad907a69` ("scanner: fix heredoc serialization buffer overflows", in no
release yet). The difference from the tarball's scanner is `tree-sitter-ruby.patch`.
`parser.c` and the `tree_sitter/` headers are the tarball's byte for byte (ABI 14,
never regenerated). `LICENSE` is upstream's at `ad907a69`.

| file | sha256 (the 0.23.1 tarball) | as vendored |
|---|---|---|
| `src/parser.c` | `4ce468358b6f4e25a35c8cf6bc0eaf60665bc22d602f8c939323c2347255cd15` | unchanged |
| `src/scanner.c` | `e7a6196d6e78bf4c6728502e924c867dee5d851c6253e43fcdb8ba169009bc58` | `c1b90ab617d87231675dbe7055d2eb96fb877fc8ceaacd361deea1329939ac4b` |
| `src/tree_sitter/alloc.h` | `b29c1c9fb7cc82f58c84b376df1297d6e2737a1d655fd356db0859e3c29c2fea` | unchanged |
| `src/tree_sitter/array.h` | `4ff743903dc46f5db6aa54f31c6b4d160a8a9779e5b2ab1ee59ae7ebcd850ea1` | unchanged |
| `src/tree_sitter/parser.h` | `a1f6ef161fbaf48a0e10fca90ef5290a062462b307b3898aa562993853b9f80a` | unchanged |
| `LICENSE` | (not in the tarball) | `ee006f02a3d856df282e409be2a86e24a65bb573a98b9c28343771141351bb6b` |

sha256 of the files with LF line endings, as git stores them. The same hashes are in
upstream CodeGraph's `docs/grammars/tree-sitter-ruby.md` (commit `636b6a2c`).

## What the fix does

The external scanner saves each open heredoc's word with its length in one byte. A word of
256 characters or more, such as `out <<"…"` with a long string written straight after `<<`
or a half-typed `SQL = <<'SQL` whose next quote is far away, came back short when its state
was restored. The scanner's own assertion (`scanner.c`, `deserialize`: `size == length`)
then aborted the process: an index ended, and so did a server syncing the file. The fix
writes the length in four bytes and widens the room test to match.

## Rebuild

Unpack `tree-sitter-ruby-0.23.1.crate` from crates.io, copy `src/parser.c` and
`src/tree_sitter/` here, apply `tree-sitter-ruby.patch` to `src/scanner.c`, then the `ruby` part of
[`compiler-warnings.patch`](compiler-warnings.md), and check the hashes above. `crates/codegraph-extract/build.rs` compiles it as C11.
