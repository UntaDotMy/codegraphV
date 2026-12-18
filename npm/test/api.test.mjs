import assert from 'node:assert/strict';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { CodegraphVError, createClient } from '../src/index.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const client = createClient({
  binary: process.execPath,
  binaryArgs: [join(here, 'fixtures', 'fake-binary.mjs')],
  projectPath: here,
});

test('version, status and query return parsed answers', async () => {
  assert.equal(await client.version(), 'codegraphV 0.0.16');
  assert.equal((await client.status()).symbols, 1337);
  const results = await client.query('connectDaemon');
  assert.equal(results[0].name, 'connectDaemon');
  assert.equal(results[0].file, 'src/daemon.mjs');
});

test('relations and context reach the binary', async () => {
  assert.equal((await client.callers('connectDaemon'))[0].name, 'main');
  assert.equal((await client.impact('connectDaemon', { depth: 3 }))[0].name, 'main');
  assert.deepEqual((await client.context('fix viewer')).nodes, []);
  assert.match(await client.explore('connectDaemon'), /source for connectDaemon/);
});

test('invalid input is rejected before spawning', async () => {
  let caught = 0;
  try { client.query(''); } catch (error) { if (error instanceof TypeError) caught += 1; }
  try { client.query('x', { limit: 0 }); } catch (error) { if (error instanceof TypeError) caught += 1; }
  try {
    createClient({ binary: process.execPath, projectPath: '/no/such/dir' });
  } catch (error) { if (error instanceof TypeError) caught += 1; }
  assert.equal(caught, 3);
});

test('binary failure carries exit code and stderr', async () => {
  let failure = null;
  try {
    await client.query('BOOM');
  } catch (error) {
    failure = error;
  }
  assert.ok(failure instanceof CodegraphVError);
  assert.equal(failure.code, 3);
  assert.match(failure.stderr, /index exploded/);
});
