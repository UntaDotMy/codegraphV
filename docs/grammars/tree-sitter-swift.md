# tree-sitter-swift — provenance & the scanner patch

The vendored C (`crates/codegraph-extract/grammars/swift/`) is the `src/` of
the [alex-pinkus/tree-sitter-swift](https://github.com/alex-pinkus/tree-sitter-swift)
(MIT) **0.7.4 crates.io tarball** — the same files
`src/extraction/wasm/tree-sitter-swift.wasm` is built from (see
`docs/design/swift-kernel-port-checklist.md` §Grammar prep for why the
tarball and not the tag) — with the patch in `tree-sitter-swift.patch`
applied to `src/scanner.c` (upstream 7efa65b6). The TS reference's wasm in
this repository (`src/extraction/wasm/tree-sitter-swift.wasm`) is still the
0.7.3 build and was not rebuilt here, so the two can parse some Swift
differently; upstream rebuilt its wasm from the patched 0.7.4 tarball.

| file | upstream sha256 | patched sha256 |
|---|---|---|
| `src/parser.c` | `1d332e60ec28e6b398db36e06bf05414061dfbbd3e981b33ff1edfd5159e3e08` | unchanged |
| `src/scanner.c` | `b0abca0bb8d9e34da210ef0fac14f67c4fb40cb2625c4e51bd42ea80ac59d1b1` | `c75e5045cf2c23bb85c8aecab8ecba485ef5bbea7be8a9eb3124cf3c1c787a66` |

(sha256 of the files as the tarball ships them, LF line endings.)

## Why 0.7.4

0.7.3 read the `{` that opens the body of `if try await f() {` (and
`while try await …`, `if let v = try await f(x) {`) as a trailing closure on
`f`, so the condition became an `ERROR` node (upstream #3212): a method's range
could run past its own closing brace, the next member of its type was indexed
as a local function, and calls were recorded under names made of source text.
Upstream tree-sitter-swift fixed it in commit `28fe3a8a85`, released in 0.7.4.
0.7.4 also writes `1ULL << FAKE_TRY_BANG` in the scanner, the fix the previous
patch here carried for MSVC (below).

What else 0.7.4 changes that the extractor reads: `nil` is a named
`nil_literal` node (a literal receiver, as `nil` was), and Swift 6.2's strict
memory safety adds an `unsafe` expression wrapper (`unsafe_expression`, a call
wrapper like `try` and `await`). `crates/codegraph-extract/src/swift.rs`
handles both.

## What the patch changes

0.7.4's `tree_sitter_swift_external_scanner_create` reports a failed `calloc`
with `fprintf(stderr, …)` and `exit(1)`. A wasm parser has no stdio, so the
patch returns `calloc`'s result, as 0.7.3 did. Upstream builds its wasm and
its native copy from that one patched scanner; this repository vendors the
same patched scanner for its native build.

## The `try!` fix 0.7.4 now ships (history)

The external scanner produces its own `!` token, and steps aside for a `!`
written straight after `try` so the parser can read `try!`. It finds those
positions through a 64-bit mask whose entry for `!` is built as
`1UL << FAKE_TRY_BANG`, bit 32. Where `unsigned long` is 32 bits that shift
overflows, and each compiler folds it differently:

- **MSVC** — both Windows kernels (`x86_64`/`aarch64-pc-windows-msvc`) — folds
  it to 0 (warning C4293). The scanner never steps aside, so
  `try! Message2(data: d)` parsed as `try` followed by a call of `!Message2`:
  the call was named `! Message2` and linked nothing, and a call through a
  type, `try! Settings.Defaults.load()`, lost its receiver.
- **clang for wasm32** (the wasm) folds it to bit 31, `_directive_endif`,
  which is valid at every expression start — right after `try` too — so the
  wasm reads `try!` correctly. Its one other effect: a prefix `!` at an
  expression start is lexed by the parser's own lexer, which leaves an
  anonymous `!` token under `bang` where the scanner's token is hidden. No
  walker reads it.
- **macOS and Linux** kernels (64-bit `unsigned long`) were always correct.

The previous patch was upstream 0.7.4's one-line fix, `1ULL`. Measured on 2026-10-09
over 1,172 Swift files (Alamofire, SDWebImage, protobuf, realm-swift,
swift-nio, vapor and six smaller projects): the patched native build parses
every error-free file to the same tree as the wasm, apart from that anonymous
`!`. The 8 files that differ have parse errors on both, and the kernel defers
a file with parse errors to the wasm. The unpatched MSVC build misparsed 157
error-free files, every one at a `try!`.

## Rebuild

```
curl -sL https://crates.io/api/v1/crates/tree-sitter-swift/0.7.4/download -o ts-swift-0.7.4.crate
tar xzf ts-swift-0.7.4.crate && cd tree-sitter-swift-0.7.4
git apply /path/to/codegraph/docs/grammars/tree-sitter-swift.patch
cp src/parser.c src/scanner.c /path/to/codegraph/crates/codegraph-extract/grammars/swift/
cp src/tree_sitter/*.h /path/to/codegraph/crates/codegraph-extract/grammars/swift/tree_sitter/
```

Then apply the `swift` part of [`compiler-warnings.patch`](compiler-warnings.md).

Then rebuild (`cargo build -p codegraph-extract`) and run
`cargo test --locked -p codegraph-core --test lang_wave swift`, whose cases
parse each sample and fail on any error node.
