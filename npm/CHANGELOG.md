# Changelog

All notable changes to the `codegraphv` npm package are documented here. The
package version tracks the native codegraphV release it wraps.

## [Unreleased]

### Added

- First npm package identity for codegraphV (`npm/`): zero-dependency
  JavaScript API over the native executable with TypeScript declarations,
  covering status, query, explore, node, files, callers, callees, impact,
  implementations, cycles, context and daemon status.
- Authenticated daemon client (`codegraphv/daemon`) speaking the native
  HMAC challenge protocol over loopback, with endpoint-file trust checks.
- Loopback viewer (`codegraphv/viewer` and `codegraphv viewer`): index
  status, symbol search and relation browsing, bound to `127.0.0.1` with a
  per-session token, loopback Host and Origin checks, no CORS, a strict
  content security policy and capped request bodies.
- Package tests for the API, daemon handshake (including a squatter that must
  never receive the token) and viewer security boundaries, plus a deep-smoke
  script that exercises the installed tarball.
- Version contract check in CI: `npm/package.json` version must equal the
  root `Cargo.toml` workspace version (both `0.0.16`), a `Cargo.toml`
  change triggers the npm workflow, and CI fails if `private: true` is
  removed before a registry release is approved.

### Fixed

- Viewer and tests now map the native JSON shapes (`query` node/score,
  status counts and index state, relation lists, impact `affected`) instead
  of an invented shape; the fake executable answers in native shape.
- `cycles` returns its parsed JSON when the executable exits 1.
- Daemon client matches concurrent replies by JSON-RPC id, caps a single
  message line at 16 MiB, opens the endpoint record with `O_NOFOLLOW`, and
  refuses an endpoint recorded for a different project.
- Viewer rejects unknown relation kinds (including prototype names) and
  non-object JSON bodies with 400.
- Package exports list `types` first, TypeScript declarations describe the
  native result shapes, and CI runs a TypeScript check.
- Tarball now includes `LICENSE`.
- README states the real binary resolution order: `binary` option, then
  `CODEGRAPHV_BINARY`, then `PATH`.
- CLI usage errors exit 2 with usage on stderr; runtime failures exit 1
  without a stack trace.
