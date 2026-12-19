import assert from 'node:assert/strict';
import { request } from 'node:http';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { createClient } from '../src/index.mjs';
import { startViewer } from '../src/viewer.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const token = 'viewer-test-token-0123456789abcdef0123';

/** @param viewer: running viewer handle; */
function base(viewer) {
  return `http://127.0.0.1:${viewer.port}`;
}

test('viewer serves the page and API only with the session token', async () => {
  const client = createClient({
    binary: process.execPath,
    binaryArgs: [join(here, 'fixtures', 'fake-binary.mjs')],
    projectPath: here,
  });
  const viewer = await startViewer({ client, token });
  try {
    assert.equal(viewer.host, '127.0.0.1');
    assert.equal((await fetch(`${base(viewer)}/`)).status, 401);
    const page = await fetch(viewer.url);
    assert.equal(page.status, 200);
    assert.match(await page.text(), /codegraphV/);
    assert.match(page.headers.get('content-security-policy'), /frame-ancestors 'none'/);
    assert.equal(page.headers.get('x-content-type-options'), 'nosniff');
    const cookie = page.headers.get('set-cookie').split(';')[0];
    const status = await fetch(`${base(viewer)}/api/status`, { headers: { cookie } });
    assert.equal((await status.json()).status.nodeCount, 4211);
    const query = await fetch(`${base(viewer)}/api/query`, {
      method: 'POST',
      headers: { cookie, 'content-type': 'application/json', 'x-codegraphv-viewer': '1' },
      body: JSON.stringify({ search: 'connectDaemon' }),
    });
    assert.equal((await query.json()).results[0].node.name, 'connectDaemon');
  } finally {
    await viewer.close();
  }
});

test('viewer rejects foreign host, origin, missing header and traversal', async () => {
  const client = createClient({
    binary: process.execPath,
    binaryArgs: [join(here, 'fixtures', 'fake-binary.mjs')],
    projectPath: here,
  });
  const viewer = await startViewer({ client, token });
  try {
    /** @param resolvePromise: settles with the status code; @param rejectPromise: settles with the failure; */
    function foreignHostExecutor(resolvePromise, rejectPromise) {
      /** @param res: HTTP response from the viewer; */
      function onResponse(res) {
        res.resume();
        /** @param chunk: final response chunk, unused; */
        function onEnd(chunk) {
          void chunk;
          resolvePromise(res.statusCode);
        }
        res.on('end', onEnd);
      }
      const req = request(
        { host: '127.0.0.1', port: viewer.port, path: `/?token=${token}`, headers: { host: 'evil.example' } },
        onResponse,
      );
      req.on('error', rejectPromise);
      req.end();
    }
    const foreignHostStatus = await new Promise(foreignHostExecutor);
    assert.equal(foreignHostStatus, 403);
    const foreignOrigin = await fetch(`${base(viewer)}/api/query`, {
      method: 'POST',
      headers: {
        'x-codegraphv-token': token,
        'x-codegraphv-viewer': '1',
        origin: 'https://evil.example',
        'content-type': 'application/json',
      },
      body: JSON.stringify({ search: 'x' }),
    });
    assert.equal(foreignOrigin.status, 403);
    const noHeader = await fetch(`${base(viewer)}/api/query`, {
      method: 'POST',
      headers: { 'x-codegraphv-token': token, 'content-type': 'application/json' },
      body: JSON.stringify({ search: 'x' }),
    });
    assert.equal(noHeader.status, 403);
    const traversal = await fetch(`${base(viewer)}/..%2fpackage.json?token=${token}`);
    assert.equal(traversal.status, 404);
    const oversized = await fetch(`${base(viewer)}/api/query`, {
      method: 'POST',
      headers: {
        'x-codegraphv-token': token,
        'x-codegraphv-viewer': '1',
        'content-type': 'application/json',
      },
      body: JSON.stringify({ search: 'x'.repeat(20000) }),
    });
    assert.equal(oversized.status, 413);
  } finally {
    await viewer.close();
  }
});

test('viewer relation returns native shapes and rejects bad kind and body', async () => {
  const client = createClient({
    binary: process.execPath,
    binaryArgs: [join(here, 'fixtures', 'fake-binary.mjs')],
    projectPath: here,
  });
  const viewer = await startViewer({ client, token });
  const headers = {
    'x-codegraphv-token': token,
    'x-codegraphv-viewer': '1',
    'content-type': 'application/json',
  };
  try {
    const callers = await fetch(`${base(viewer)}/api/relation`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ kind: 'callers', symbol: 'connectDaemon', file: 'src/daemon.mjs' }),
    });
    assert.equal(callers.status, 200);
    assert.equal((await callers.json()).results.callers[0].name, 'main');
    const impact = await fetch(`${base(viewer)}/api/relation`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ kind: 'impact', symbol: 'connectDaemon' }),
    });
    assert.equal((await impact.json()).results.affected[1].name, 'main');
    for (const body of [
      JSON.stringify({ kind: 'constructor', symbol: 'x' }),
      JSON.stringify({ kind: 'toString', symbol: 'x' }),
      'null',
      '[]',
      '"text"',
    ]) {
      const bad = await fetch(`${base(viewer)}/api/relation`, { method: 'POST', headers, body });
      assert.equal(bad.status, 400, `body ${body}`);
    }
    const nullQuery = await fetch(`${base(viewer)}/api/query`, { method: 'POST', headers, body: 'null' });
    assert.equal(nullQuery.status, 400);
    const badLimit = await fetch(`${base(viewer)}/api/query`, {
      method: 'POST',
      headers,
      body: JSON.stringify({ search: 'x', limit: 'many' }),
    });
    assert.equal(badLimit.status, 400);
  } finally {
    await viewer.close();
  }
});
