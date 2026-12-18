import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const bin = join(here, '..', 'bin', 'codegraphv.mjs');

/** @param args: CLI arguments to run; */
function runCli(args) {
  /** @param resolvePromise: settles with exit code and output; */
  function executor(resolvePromise) {
    /** @param error: process failure, when any; @param stdout: captured output; @param stderr: captured errors; */
    function onDone(error, stdout, stderr) {
      resolvePromise({ code: error ? error.code : 0, stdout, stderr });
    }
    execFile(process.execPath, [bin, ...args], { timeout: 15000 }, onDone);
  }
  return new Promise(executor);
}

test('usage errors exit 2 with usage on stderr', async () => {
  for (const args of [[], ['bogus'], ['query'], ['query', 'a', 'b'], ['status', 'extra'], ['viewer', '--port', 'nope'], ['viewer', '--path'], ['status', '--bogus']]) {
    const result = await runCli(args);
    assert.equal(result.code, 2, `args ${JSON.stringify(args)}`);
    assert.match(result.stderr, /usage: codegraphv/);
    assert.equal(result.stdout, '');
  }
});

test('help exits 0 with usage on stdout', async () => {
  const result = await runCli(['--help']);
  assert.equal(result.code, 0);
  assert.match(result.stdout, /usage: codegraphv/);
});

test('runtime failure exits 1 without a stack trace', async () => {
  const result = await runCli(['status', '--path', '/no/such/project']);
  assert.equal(result.code, 1);
  assert.match(result.stderr, /^codegraphv: /);
  assert.doesNotMatch(result.stderr, /\n\s+at /);
});
