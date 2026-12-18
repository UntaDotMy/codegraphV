import assert from 'node:assert/strict';
import { createHmac } from 'node:crypto';
import { chmodSync, mkdirSync, mkdtempSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { connectDaemon } from '../src/daemon.mjs';

const token = 'test-token-0123456789abcdef0123456789abcdef';

/** @param label: proof direction; @param nonce: peer challenge; */
function proof(label, nonce) {
  return createHmac('sha256', token).update(`${label}:${nonce}`).digest('hex');
}

/** @param honest: whether the fake daemon proves the real token; @param options: reorder, flood and project override; */
async function fakeDaemon(honest, options = {}) {
  const received = [];
  const heldReplies = [];
  /** @param socket: connected fake daemon socket; */
  function onSocket(socket) {
    socket.setEncoding('utf8');
    let buffer = '';
    let stage = 0;
    /** @param chunk: text received from the client; */
    function onData(chunk) {
      buffer += chunk;
      let index = buffer.indexOf('\n');
      while (index >= 0) {
        const line = buffer.slice(0, index);
        buffer = buffer.slice(index + 1);
        received.push(line);
        const message = JSON.parse(line);
        /** @param stage: handshake stage; */
        if (stage === 0) {
          const nonce = 'a'.repeat(64);
          const serverProof = honest ? proof('server', message.challenge) : 'f'.repeat(64);
          socket.write(`${JSON.stringify({ nonce, proof: serverProof })}\n`);
          stage = 1;
        } else if (stage === 1) {
          assert.equal(message.proof, proof('client', 'a'.repeat(64)));
          socket.write('ok\n');
          stage = 2;
          if (options.flood) socket.write('x'.repeat(17 * 1024 * 1024));
        } else {
          const result = message.method === 'daemon/status' ? { running: true } : { echoed: message.method };
          const reply = `${JSON.stringify({ jsonrpc: '2.0', id: message.id, result })}\n`;
          if (options.reorder) {
            heldReplies.push(reply);
            if (heldReplies.length === 2) {
              socket.write(heldReplies[1]);
              socket.write(heldReplies[0]);
            }
          } else {
            socket.write(reply);
          }
        }
        index = buffer.indexOf('\n');
      }
    }
    socket.on('data', onData);
    /** @param error: client disconnect noise, ignored; */
    function onSocketError(error) {
      void error;
    }
    socket.on('error', onSocketError);
  }
  const server = createServer(onSocket);
  /** @param resolvePromise: settles when listening; @param rejectPromise: settles with the failure; */
  function listenExecutor(resolvePromise, rejectPromise) {
    void rejectPromise;
    server.listen(0, '127.0.0.1', resolvePromise);
  }
  await new Promise(listenExecutor);
  const root = mkdtempSync(join(tmpdir(), 'codegraphv-daemon-'));
  mkdirSync(join(root, '.codegraphV'));
  const endpointPath = join(root, '.codegraphV', 'native-daemon.json');
  writeFileSync(
    endpointPath,
    JSON.stringify({
      pid: 123,
      port: server.address().port,
      token,
      projectPath: options.projectPath ?? root,
      version: '0.0.16',
    }),
  );
  chmodSync(endpointPath, 0o600);
  return { server, root, received, endpointPath };
}

/** @param fake: fake daemon record with received lines; */
function tokenNeverSent(fake) {
  for (const line of fake.received) {
    if (line.includes(token)) return false;
  }
  return true;
}

test('daemon handshake, status and tool call', async () => {
  const fake = await fakeDaemon(true);
  try {
    const daemon = await connectDaemon({ projectPath: fake.root });
    assert.equal((await daemon.status()).running, true);
    assert.equal((await daemon.callTool('codegraphV_search', { query: 'x' })).echoed, 'tools/call');
    daemon.close();
    assert.ok(tokenNeverSent(fake));
  } finally {
    fake.server.close();
  }
});

test('squatter without the token never receives it', async () => {
  const fake = await fakeDaemon(false);
  try {
    await assert.rejects(connectDaemon({ projectPath: fake.root }), /identity proof failed/);
    assert.ok(tokenNeverSent(fake));
  } finally {
    fake.server.close();
  }
});

test('concurrent requests match replies by id out of order', async () => {
  const fake = await fakeDaemon(true, { reorder: true });
  try {
    const daemon = await connectDaemon({ projectPath: fake.root });
    const [first, second] = await Promise.all([daemon.request('first'), daemon.request('second')]);
    assert.equal(first.echoed, 'first');
    assert.equal(second.echoed, 'second');
    daemon.close();
  } finally {
    fake.server.close();
  }
});

test('oversized daemon line is rejected', async () => {
  const fake = await fakeDaemon(true, { flood: true });
  try {
    const daemon = await connectDaemon({ projectPath: fake.root });
    await assert.rejects(daemon.request('ping'), /too large|closed/);
    daemon.close();
  } finally {
    fake.server.close();
  }
});

test('endpoint for another project is refused', async () => {
  const other = mkdtempSync(join(tmpdir(), 'codegraphv-other-'));
  const fake = await fakeDaemon(true, { projectPath: other });
  try {
    await assert.rejects(connectDaemon({ projectPath: fake.root }), /different project/);
  } finally {
    fake.server.close();
  }
});

test('symlinked endpoint file is refused on Unix', async (t) => {
  /** @param t: test context for skipping; */
  if (process.platform === 'win32') {
    t.skip('O_NOFOLLOW check applies on Unix');
    return;
  }
  const fake = await fakeDaemon(true);
  try {
    const { renameSync } = await import('node:fs');
    const realPath = `${fake.endpointPath}.real`;
    renameSync(fake.endpointPath, realPath);
    symlinkSync(realPath, fake.endpointPath);
    await assert.rejects(connectDaemon({ projectPath: fake.root }), /opened safely/);
  } finally {
    fake.server.close();
  }
});
