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

test('version, status and query return native-shaped answers', async () => {
  assert.equal(await client.version(), 'codegraphV 0.0.16');
  const status = await client.status();
  assert.equal(status.nodeCount, 4211);
  assert.equal(status.fileCount, 312);
  assert.equal(status.index.state, 'complete');
  const results = await client.query('connectDaemon');
  assert.equal(results[0].node.name, 'connectDaemon');
  assert.equal(results[0].node.filePath, 'src/daemon.mjs');
  assert.equal(results[0].node.startLine, 41);
  assert.equal(results[0].score, 91.25);
});

test('relations, impact and context return native shapes', async () => {
  const callers = await client.callers('connectDaemon');
  assert.equal(callers.symbol, 'connectDaemon');
  assert.equal(callers.callers[0].name, 'main');
  assert.deepEqual(callers.callers[0].relationships, ['calls']);
  const callees = await client.callees('connectDaemon');
  assert.equal(callees.callees[1].kind, 'file');
  const impact = await client.impact('connectDaemon', { depth: 3 });
  assert.equal(impact.depth, 3);
  assert.equal(impact.affected[1].name, 'main');
  assert.equal(impact.nodeCount, 3);
  const implementations = await client.implementations('Viewer');
  assert.equal(implementations.definitions[0].implementations[0].name, 'SubViewer');
  const files = await client.files();
  assert.equal(files[0].path, 'src/daemon.mjs');
  assert.equal(files[0].isTest, false);
  const daemon = await client.daemonStatus();
  assert.equal(daemon.running, false);
  const context = await client.context('fix viewer');
  assert.equal(context.nodes[0].name, 'connectDaemon');
  assert.match(await client.explore('connectDaemon'), /source for connectDaemon/);
});

test('cycles returns parsed JSON when the binary exits 1', async () => {
  const cycles = await client.cycles();
  assert.equal(cycles.count, 1);
  assert.deepEqual(cycles.cycles, [['src/a.mjs', 'src/b.mjs']]);
});

test('invalid input is rejected before spawning', async () => {
  let caught = 0;
  try { client.query(''); } catch (error) { if (error instanceof TypeError) caught += 1; }
  try { client.query('x', { limit: 0 }); } catch (error) { if (error instanceof TypeError) caught += 1; }
  try { client.explore([]); } catch (error) { if (error instanceof TypeError) caught += 1; }
  try {
    createClient({ binary: process.execPath, projectPath: '/no/such/dir' });
  } catch (error) { if (error instanceof TypeError) caught += 1; }
  assert.equal(caught, 4);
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
