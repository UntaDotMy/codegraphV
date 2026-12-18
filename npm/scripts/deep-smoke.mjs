import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { createClient } from 'codegraphv';
import { startViewer } from 'codegraphv/viewer';

const fakeBinary = process.argv[2];
if (!fakeBinary) throw new Error('usage: node deep-smoke.mjs <fake-binary.mjs>');
const packageDir = dirname(createRequire(import.meta.url).resolve('codegraphv/package.json'));
assert.ok(existsSync(join(packageDir, 'LICENSE')), 'installed package must carry LICENSE');
const client = createClient({
  binary: process.execPath,
  binaryArgs: [fakeBinary],
  projectPath: process.cwd(),
});
assert.equal(await client.version(), 'codegraphV 0.0.16');
assert.equal((await client.status()).nodeCount, 4211);
assert.equal((await client.query('connectDaemon'))[0].node.name, 'connectDaemon');
assert.equal((await client.callers('connectDaemon')).callers[0].name, 'main');
assert.equal((await client.impact('connectDaemon')).affected[1].name, 'main');
assert.equal((await client.cycles()).count, 1);
const viewer = await startViewer({ client });
try {
  const page = await fetch(viewer.url);
  assert.equal(page.status, 200);
  assert.match(await page.text(), /Find a symbol/);
  const cookie = page.headers.get('set-cookie').split(';')[0];
  const status = await fetch(`http://127.0.0.1:${viewer.port}/api/status`, { headers: { cookie } });
  assert.equal((await status.json()).status.fileCount, 312);
  assert.equal((await fetch(`http://127.0.0.1:${viewer.port}/`)).status, 401);
} finally {
  await viewer.close();
}
console.log('deep-smoke: installed package API and viewer OK');
