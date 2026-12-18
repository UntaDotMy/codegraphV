# codegraphv (npm)

JavaScript and TypeScript API plus a loopback viewer for the native
[codegraphV](https://github.com/UntaDotMy/codegraphV) executable. 100% local:
no telemetry, no network calls beyond `127.0.0.1`.

This package is a thin, zero-dependency wrapper. It does not bundle the native
executable and it does not reimplement the index. Install codegraphV first,
index a project with `codegraphV init`, then use this package from Node 20 or
newer. The package is marked `private` until the first registry release is
approved, so nothing here can be published by accident.

## API

```js
import { createClient } from 'codegraphv';

const client = createClient({ projectPath: '/path/to/project' });
console.log(await client.version());
console.log(await client.status());
console.log(await client.query('connectDaemon', { limit: 10 }));
console.log(await client.callers('connectDaemon'));
console.log(await client.impact('connectDaemon', { depth: 2 }));
console.log(await client.explore('how does the daemon authenticate'));
```

The executable is resolved from `CODEGRAPHV_BINARY`, the `binary` option, or
`codegraphV` on `PATH`, in that order. Every call uses an argument vector
without a shell, a timeout, and an output cap. Failures raise
`CodegraphVError` with the exit code and captured output. JSON answers are
returned as parsed values; their shape is the native executable's own JSON.

Methods: `version`, `status`, `query`, `explore`, `node`, `files`, `callers`,
`callees`, `impact`, `implementations`, `cycles`, `context`, `daemonStatus`,
and the low-level `run` escape hatch. TypeScript declarations ship in
`src/index.d.ts`.

## Daemon

When the native daemon is serving a project, `codegraphv/daemon` speaks its
authenticated loopback protocol directly:

```js
import { connectDaemon } from 'codegraphv/daemon';

const daemon = await connectDaemon({ projectPath: '/path/to/project' });
console.log(await daemon.status());
console.log(await daemon.callTool('codegraphV_search', { query: 'viewer' }));
daemon.close();
```

The endpoint record (`.codegraphV/native-daemon.json`) is trusted only when it
is a regular file owned by the current user with owner-only permissions. The
daemon must prove it holds the token with an HMAC challenge before the client
sends its own proof; the token itself never crosses the wire.

## Viewer

```js
import { startViewer } from 'codegraphv/viewer';

const viewer = await startViewer({ projectPath: '/path/to/project' });
console.log(viewer.url);
```

Or from the command line: `codegraphv viewer --path /path/to/project`.

The viewer binds `127.0.0.1` only, on a random port unless one is given. The
printed URL carries a per-session token that is exchanged for an `HttpOnly`,
`SameSite=Strict` cookie. Requests must present a loopback `Host`, a loopback
`Origin` when one is sent, and a custom header for API posts. There are no
CORS headers, a strict content security policy is set, request bodies are
capped, static files are an allowlist, and the project path is fixed at
startup. The page shows index status, symbol search, and callers, callees and
impact for a result.

## Limits

- The native executable must be installed and the project indexed first.
- JSON result shapes follow the native executable and may grow new fields.
- The viewer is a local inspection tool, not a hosted service. Do not expose
  it through a proxy or port forward.
- Windows endpoint-file permission checks rely on the user profile ACL; the
  owner and mode checks apply on Unix.

## Development

`npm test` runs the unit and security tests against a fake executable and a
fake daemon. `npm pack --dry-run` lists the published file set. See
`CHANGELOG.md` for package changes.
