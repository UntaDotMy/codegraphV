# npm API and loopback viewer

Status: draft for review
Owner role: Engineering
Review date: 18 December 2026

codegraphV ships as one native executable. The `npm/` package adds a second,
optional surface for JavaScript and TypeScript programs: a zero-dependency
API that drives the installed executable, an authenticated client for the
native daemon, and a local viewer page. It bundles no executable, opens no
non-loopback socket, and sends no telemetry.

## Package identity

- Name: `codegraphv`, version tracking the native release (`0.0.16`).
- Version contract: `npm/package.json` `version` must equal the
  `[workspace.package]` version in the root `Cargo.toml` (both `0.0.16`
  today, the latest native release). The npm PR workflow fails when they
  differ, and a `Cargo.toml` change triggers that workflow, so a native
  version bump cannot silently leave the package behind. The package
  version moves only together with the native workspace version.
- `private: true` until a registry release is explicitly approved; the
  tarball is the testable artifact in the meantime. CI also fails if
  `private` is removed before that approval.
- Entry points: `codegraphv` (API), `codegraphv/daemon`, `codegraphv/viewer`,
  plus the `codegraphv` command for `viewer`, `status`, `query` and `version`.
- Node 20 or newer. No runtime dependencies.

## API contract

`createClient({ projectPath, binary, timeoutMs, env })` resolves the
executable from the `binary` option, `CODEGRAPHV_BINARY`, or `codegraphV` on
`PATH`. Calls run without a shell, with a timeout and a 16 MiB output cap.
Inputs are validated before spawning. JSON subcommands return parsed values in
the native executable's own shape (`query` items carry `node` and `score`,
relations carry `callers`/`callees`, impact carries `affected`); text
subcommands return strings. Failures raise `CodegraphVError` carrying exit
code, stdout and stderr, except `cycles`, whose exit-1 answer is still
returned as parsed `{ count, cycles }` JSON. The TypeScript declarations
describe these native shapes and are checked in CI through the package
exports, with the `types` condition listed first.

Covered subcommands: `version`, `status`, `query`, `explore`, `node`,
`files`, `callers`, `callees`, `impact`, `implementations`, `cycles`,
`context` and `daemon` status. Index-changing commands (`init`, `index`,
`sync`, `uninit`, `install`, `uninstall`, `upgrade`) stay CLI-only in this
slice.

## Daemon client

`connectDaemon({ projectPath })` opens `.codegraphV/native-daemon.json`
without following symlinks (`O_NOFOLLOW` on Unix), trusting it only when it
is a regular file owned by the current user with owner-only permissions
(Unix) whose recorded project path matches the requested project. It then
runs the native HMAC-SHA256 challenge: the daemon proves it holds the token
first, the client answers with its own proof, and the token never crosses
the wire. Requests are newline-delimited JSON-RPC (`ping`, `daemon/status`,
`tools/call`); concurrent requests are matched to replies by id in any
order, and a single message line is capped at 16 MiB.

## Viewer security model

`startViewer({ projectPath, port })` binds `127.0.0.1` only. The startup URL
carries a random per-session token, exchanged for an `HttpOnly`,
`SameSite=Strict` cookie. Every request must present a loopback `Host`
matching the bound port and, when sent, a loopback `Origin`. API posts also
require a custom header, so cross-site forms cannot drive them. Responses set
a strict content security policy, `nosniff`, `no-referrer` and `no-store`;
no CORS headers are emitted. Bodies are capped at 16 KiB, static files are a
three-file allowlist, and the project path is fixed at startup, so the viewer
cannot be pointed at another directory by a request.

The page itself is a ledger, not a dashboard: index status as a definition
grid, one search field, results as rows with callers, callees and impact
actions. Square corners, hairline rules, mono metadata, no capsule
components.

## Verification

- `npm test`: API behaviour and failure shape against a fake executable with
  native-shaped answers (including `cycles` exit 1), daemon handshake,
  squatter refusal, concurrent id matching, line cap, project mismatch and
  symlinked-endpoint refusal against a fake daemon, viewer token, Host,
  Origin, header, traversal, body-cap, bad-kind and non-object-body
  boundaries, and CLI usage exit codes.
- `npm run typecheck`: TypeScript declarations checked through the package
  exports.
- CI (`npm-pr` workflow): typecheck and tests on Linux with Node 20 and 22
  and on Windows with Node 22, then `npm pack` with a `LICENSE` presence
  check, installation of the tarball into an empty directory, and the
  deep-smoke script against the installed package. The tarball is uploaded
  as a workflow artifact for independent deep-testing.
- The root changelog entry and any registry publication are separate,
  explicitly approved steps; this slice changes no existing file.

## Limits

- The native executable and an indexed project are prerequisites.
- JSON shapes follow the native executable and may gain fields.
- The viewer must not be proxied or port-forwarded; its security model
  assumes a loopback browser.
- Windows endpoint trust relies on profile ACLs rather than mode bits.
