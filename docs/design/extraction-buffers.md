# Extraction buffers

An extractor hands over a file's nodes, edges and references as five flat buffers: meta, nodes, edges, refs and arena. `crates/codegraph-extract/src/buffers.rs` writes them and `decode.rs` reads them. The TypeScript reference has the same layout in `src/extraction/kernel/layout.ts`, and the two must match byte for byte. Any change of the layout raises `KERNEL_ABI_VERSION`; the TypeScript loader refuses a version it does not know.

All rows have a fixed width and are little-endian. Every string (`str` below) is an offset and a length, two `u32`, into the UTF-8 arena. An offset of `NONE` (`0xFFFF_FFFF`) means that the field is absent.

```text
meta (36 bytes):
  0   u8   KERNEL_ABI_VERSION
  1   [3]  pad
  4   u32  node count
  8   u32  edge count
  12  u32  ref count
  16  u32  arena byte length
  20  u32  errors-JSON arena offset (NONE = no errors)
  24  u32  errors-JSON byte length
  28  f64  kernel-side wall duration (ms) — introspection only; the TS
           wrapper measures the ExtractionResult.durationMs it reports

node row (96 bytes):
  0   u8   NodeKind index (NODE_KINDS order)
  1   u8   visibility (0 absent, 1 public, 2 private, 3 protected, 4 internal)
  2   u16  bool flags — bit pairs (present, value):
           0/1 isExported, 2/3 isAsync, 4/5 isStatic, 6/7 isAbstract
  4   u32  startLine (1-based)
  8   u32  endLine
  12  u32  startColumn (0-based)
  16  u32  endColumn
  20  str  name
  28  str  qualifiedName
  36  str  id (kernel-computed: "kind:hash32", or "file:<path>" for the file node)
  44  str  docstring
  52  str  signature
  60  str  decorators (NUL-joined list)
  68  str  typeParameters (NUL-joined list)
  76  str  returnType
  84  str  extraJson (escape hatch: JSON of any extra Node props)
  92  u32  metrics slot (reserved for Arc 3.2 per-node code metrics; 0)

edge row (44 bytes):
  0   u32  source node row index (NONE → use sourceIdStr)
  4   u32  target node row index (NONE → use targetIdStr)
  8   u8   EdgeKind index (EDGE_KINDS order)
  9   u8   provenance (0 absent, 1 tree-sitter, 2 scip, 3 heuristic)
  10  u16  pad
  12  u32  line (NONE absent)
  16  u32  column (NONE absent)
  20  str  metadataJson
  28  str  sourceIdStr
  36  str  targetIdStr

ref row (40 bytes):
  0   u32  fromNode row index (NONE → use fromNodeIdStr)
  4   u8   ReferenceKind (EDGE_KINDS index, or 200 = function_ref)
  5   u8   flags — bit 0: ref carries the extracting file's path (v2; the
           ruby/php visitNode hooks set `filePath: ctx.filePath` on their
           mixin/trait `implements` refs — decode re-attaches the decode
           call's own filePath, which is byte-identical)
  6   [2]  pad
  8   u32  line (1-based)
  12  u32  column (0-based)
  16  str  referenceName
  24  str  candidates (NUL-joined list)
  32  str  fromNodeIdStr
```
