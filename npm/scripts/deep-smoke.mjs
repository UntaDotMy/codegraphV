import assert from 'node:assert/strict';
import { createClient } from 'codegraphv';
import { startViewer } from 'codegraphv/viewer';

const fakeBinary = process.argv[2];
if (!fakeBinary) throw new Error('usage: node deep-smoke.mjs <fake-binary.mjs>');
const client = createClient({
  binary: process.execPath,
  binaryArgs: [fakeBinary],
  projectPath: process.cwd(),
});
assert.equal(await client.version(), 'codegraphV 0.0.16');
assert.equal((await client.status()).symbols, 1337);
assert.equal((await client.query('connectDaemon'))[0].name, 'connectDaemon');
const viewer = await startViewer({ client });
try {
  const page = await fetch(viewer.url);
  assert.equal(page.status, 200);
  assert.match(await page.text(), /Find a symbol/);
  const cookie = page.headers.get('set-cookie').split(';')[0];
  const status = await fetch(`http://127.0.0.1:${viewer.port}/api/status`, { headers: { cookie } });
  assert.equal((await status.json()).status.files, 42);
  assert.equal((await fetch(`http://127.0.0.1:${viewer.port}/`)).status, 401);
} finally {
  await viewer.close();
}
console.log('deep-smoke: installed package API and viewer OK');
