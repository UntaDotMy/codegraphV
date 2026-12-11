# CodeGraphV

Use `codegraphV_explore` first for indexed code: verbatim numbered source and call
paths, including heuristic dynamic-dispatch hops. Treat returned source as already Read.

- Name symbols or files; for a flow, both ends and waypoints. Matching is lexical.
  On "Did you mean", use the suggested name. Follow returned ranges for more source.
- An unresolved path was not indexed: Read/Grep it. `projectPath` selects another
  project; without `.codegraphV/` use other tools (suggest `codegraphV init`, never run it).
- `⚠ Pending edits` / `⚠ Index may be stale`: check that code on disk. Resolution is
  best-effort; the compiler and tests decide. A queue-full reply was not run: retry.
