import { createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import { lstatSync, readFileSync } from 'node:fs';
import { connect as netConnect } from 'node:net';
import { join, resolve } from 'node:path';
import { CodegraphVError } from './index.mjs';

/** @param token: shared daemon secret; @param label: proof direction; @param nonce: peer challenge; */
function proof(token, label, nonce) {
  return createHmac('sha256', token).update(`${label}:${nonce}`).digest('hex');
}

/** @param expected: locally computed proof; @param given: proof received from the peer; */
function proofMatches(expected, given) {
  if (typeof given !== 'string' || given.length !== expected.length) return false;
  return timingSafeEqual(Buffer.from(expected), Buffer.from(given));
}

/** @param value: candidate nonce text; */
function validNonce(value) {
  return typeof value === 'string' && /^[0-9a-fA-F]{64}$/.test(value);
}

/** @param projectPath: indexed project root; */
export function readDaemonEndpoint(projectPath) {
  const root = resolve(projectPath ?? '.');
  const path = join(root, '.codegraphV', 'native-daemon.json');
  const stat = lstatSync(path);
  if (!stat.isFile() || stat.isSymbolicLink()) {
    throw new CodegraphVError(`daemon endpoint is not a regular file: ${path}`);
  }
  if (process.platform !== 'win32') {
    if (typeof process.getuid === 'function' && stat.uid !== process.getuid()) {
      throw new CodegraphVError('daemon endpoint is owned by another user');
    }
    if ((stat.mode & 0o077) !== 0) {
      throw new CodegraphVError('daemon endpoint permissions are too open');
    }
  }
  const endpoint = JSON.parse(readFileSync(path, 'utf8'));
  if (!Number.isInteger(endpoint.port) || endpoint.port < 1 || endpoint.port > 65535) {
    throw new CodegraphVError('daemon endpoint has no valid port');
  }
  if (typeof endpoint.token !== 'string' || endpoint.token.length < 16) {
    throw new CodegraphVError('daemon endpoint has no valid token');
  }
  return endpoint;
}

/** @param options: project path and handshake timeout; */
export async function connectDaemon(options = {}) {
  const endpoint = readDaemonEndpoint(options.projectPath);
  const timeoutMs = options.timeoutMs ?? 5000;
  if (!Number.isInteger(timeoutMs) || timeoutMs < 100 || timeoutMs > 60000) {
    throw new TypeError('timeoutMs must be an integer between 100 and 60000');
  }
  const socket = netConnect({ host: '127.0.0.1', port: endpoint.port });
  socket.setEncoding('utf8');
  let buffer = '';
  const waiters = [];
  /** @param line: one newline-delimited message from the daemon; */
  function deliver(line) {
    const waiter = waiters.shift();
    if (waiter) waiter.resolve(line);
  }
  /** @param chunk: text received from the daemon socket; */
  function onData(chunk) {
    buffer += chunk;
    let index = buffer.indexOf('\n');
    while (index >= 0) {
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      if (line.trim() !== '') deliver(line);
      index = buffer.indexOf('\n');
    }
  }
  socket.on('data', onData);
  /** @param error: socket failure to pass to pending readers; */
  function failAll(error) {
    while (waiters.length > 0) waiters.shift().reject(error);
  }
  socket.on('error', failAll);
    /** @param hadError: whether the socket closed after an error; */
  function onClose(hadError) {
    void hadError;
    failAll(new CodegraphVError('daemon connection closed'));
  }
  socket.on('close', onClose);

  /** @param waitMs: longest wait for one line; */
  function nextLine(waitMs) {
    /** @param resolvePromise: settles with one line; @param rejectPromise: settles with the failure; */
    function executor(resolvePromise, rejectPromise) {
      const waiter = { resolve: resolvePromise, reject: rejectPromise };
      waiters.push(waiter);
      /** @param timer: timeout handle, unused; */
      function onTimeout(timer) {
        void timer;
        const at = waiters.indexOf(waiter);
        if (at >= 0) {
          waiters.splice(at, 1);
          rejectPromise(new CodegraphVError('daemon response timed out'));
        }
      }
      setTimeout(onTimeout, waitMs).unref();
    }
    return new Promise(executor);
  }

  try {
    /** @param resolvePromise: settles when connected; @param rejectPromise: settles with the failure; */
    function connectExecutor(resolvePromise, rejectPromise) {
      socket.once('connect', resolvePromise);
      socket.once('error', rejectPromise);
      /** @param timer: timeout handle, unused; */
      function onConnectTimeout(timer) {
        void timer;
        rejectPromise(new CodegraphVError('daemon connect timed out'));
      }
      setTimeout(onConnectTimeout, timeoutMs).unref();
    }
    await new Promise(connectExecutor);
    const challenge = randomBytes(32).toString('hex');
    socket.write(`${JSON.stringify({ challenge, version: '0.0.16' })}\n`);
    const reply = JSON.parse(await nextLine(timeoutMs));
    if (!validNonce(reply.nonce) || !proofMatches(proof(endpoint.token, 'server', challenge), reply.proof)) {
      throw new CodegraphVError('daemon identity proof failed; token was not sent');
    }
    socket.write(`${JSON.stringify({ proof: proof(endpoint.token, 'client', reply.nonce) })}\n`);
    if ((await nextLine(timeoutMs)).trim() !== 'ok') {
      throw new CodegraphVError('daemon rejected the client proof');
    }
  } catch (error) {
    socket.destroy();
    throw error;
  }

  let nextId = 1;
  /** @param method: JSON-RPC method name; @param params: JSON-RPC parameters object; */
  async function request(method, params) {
    const id = nextId;
    nextId += 1;
    const message = { jsonrpc: '2.0', id, method };
    if (params !== undefined) message.params = params;
    socket.write(`${JSON.stringify(message)}\n`);
    const reply = JSON.parse(await nextLine(Math.max(timeoutMs, 30000)));
    if (reply.id !== id) throw new CodegraphVError('daemon reply id does not match the request');
    if (reply.error) {
      throw new CodegraphVError(`daemon ${method} failed: ${reply.error.message ?? 'unknown error'}`);
    }
    return reply.result;
  }

  return {
    endpoint: { pid: endpoint.pid, port: endpoint.port, version: endpoint.version },
    request,
    /** @param callOptions: no options are required; */
    ping(callOptions = {}) {
      void callOptions;
      return request('ping');
    },
    /** @param callOptions: no options are required; */
    status(callOptions = {}) {
      void callOptions;
      return request('daemon/status');
    },
    /** @param name: MCP tool name; @param args: MCP tool arguments object; */
    callTool(name, args = {}) {
      if (typeof name !== 'string' || name.trim() === '') throw new TypeError('name must be a non-empty string');
      return request('tools/call', { name, arguments: args });
    },
    /** @param callOptions: no options are required; */
    close(callOptions = {}) {
      void callOptions;
      socket.end();
    },
  };
}
