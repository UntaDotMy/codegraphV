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
