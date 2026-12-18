import { createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import { closeSync, constants, fstatSync, openSync, readFileSync, realpathSync } from 'node:fs';
import { connect as netConnect } from 'node:net';
import { join, resolve } from 'node:path';
import { CodegraphVError } from './index.mjs';

const MAX_LINE_CHARS = 16 * 1024 * 1024;
const MAX_ENDPOINT_BYTES = 64 * 1024;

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

/** @param path: candidate project path; */
function canonical(path) {
  try {
    return realpathSync(path);
  } catch {
    return resolve(path);
  }
}

/** @param projectPath: indexed project root; */
export function readDaemonEndpoint(projectPath) {
  const root = resolve(projectPath ?? '.');
  const path = join(root, '.codegraphV', 'native-daemon.json');
  const noFollow = constants.O_NOFOLLOW ?? 0;
  let fd;
  try {
    fd = openSync(path, constants.O_RDONLY | noFollow);
  } catch (error) {
    throw new CodegraphVError(`daemon endpoint cannot be opened safely: ${path} (${error.code ?? error.message})`);
  }
  let text;
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile()) {
      throw new CodegraphVError(`daemon endpoint is not a regular file: ${path}`);
    }
    if (stat.size > MAX_ENDPOINT_BYTES) {
      throw new CodegraphVError('daemon endpoint record is too large');
    }
    if (process.platform !== 'win32') {
      if (typeof process.getuid === 'function' && stat.uid !== process.getuid()) {
        throw new CodegraphVError('daemon endpoint is owned by another user');
      }
      if ((stat.mode & 0o077) !== 0) {
        throw new CodegraphVError('daemon endpoint permissions are too open');
      }
    }
    text = readFileSync(fd, 'utf8');
  } finally {
    closeSync(fd);
  }
  let endpoint;
  try {
    endpoint = JSON.parse(text);
  } catch {
    throw new CodegraphVError('daemon endpoint record is not valid JSON');
  }
  /** @param endpoint: parsed endpoint record; */
  if (endpoint === null || typeof endpoint !== 'object' || Array.isArray(endpoint)) {
    throw new CodegraphVError('daemon endpoint record must be a JSON object');
  }
  if (!Number.isInteger(endpoint.port) || endpoint.port < 1 || endpoint.port > 65535) {
    throw new CodegraphVError('daemon endpoint has no valid port');
  }
  if (typeof endpoint.token !== 'string' || endpoint.token.length < 16) {
    throw new CodegraphVError('daemon endpoint has no valid token');
  }
  if (typeof endpoint.projectPath !== 'string' || endpoint.projectPath === '') {
    throw new CodegraphVError('daemon endpoint has no project path');
  }
  if (canonical(endpoint.projectPath) !== canonical(root)) {
    throw new CodegraphVError('daemon endpoint belongs to a different project');
  }
  if (endpoint.pid !== undefined && (!Number.isInteger(endpoint.pid) || endpoint.pid < 1)) {
    throw new CodegraphVError('daemon endpoint has no valid pid');
  }
  if (endpoint.version !== undefined && typeof endpoint.version !== 'string') {
    throw new CodegraphVError('daemon endpoint has no valid version');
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
  let handshakeDone = false;
  let closed = false;
  const lineQueue = [];
  const lineWaiters = [];
  const pending = new Map();

  /** @param error: failure to pass to every pending reader and request; */
  function failAll(error) {
    if (closed) return;
    closed = true;
    while (lineWaiters.length > 0) lineWaiters.shift().reject(error);
    for (const entry of pending.values()) {
      clearTimeout(entry.timer);
      entry.reject(error);
    }
    pending.clear();
  }

  /** @param line: one newline-delimited JSON-RPC message from the daemon; */
  function dispatchRpc(line) {
    let reply;
    try {
      reply = JSON.parse(line);
    } catch {
      failAll(new CodegraphVError('daemon sent a non-JSON message'));
      socket.destroy();
      return;
    }
    if (reply === null || typeof reply !== 'object' || !pending.has(reply.id)) return;
    const entry = pending.get(reply.id);
    pending.delete(reply.id);
    clearTimeout(entry.timer);
    if (reply.error) {
      entry.reject(new CodegraphVError(
        `daemon ${entry.method} failed: ${reply.error.message ?? 'unknown error'}`,
      ));
      return;
    }
    entry.resolve(reply.result);
  }

  /** @param line: one newline-delimited message from the daemon; */
  function deliver(line) {
    /** @param handshakeDone: whether RPC dispatch has started; */
    if (handshakeDone) {
      dispatchRpc(line);
      return;
    }
    const waiter = lineWaiters.shift();
    if (waiter) waiter.resolve(line);
    else lineQueue.push(line);
  }

  /** @param chunk: text received from the daemon socket; */
  function onData(chunk) {
    buffer += chunk;
    let index = buffer.indexOf('\n');
    while (index >= 0) {
      if (index > MAX_LINE_CHARS) {
        failAll(new CodegraphVError('daemon message line is too large'));
        socket.destroy();
        return;
      }
      const line = buffer.slice(0, index);
      buffer = buffer.slice(index + 1);
      if (line.trim() !== '') deliver(line);
      index = buffer.indexOf('\n');
    }
    if (buffer.length > MAX_LINE_CHARS) {
      failAll(new CodegraphVError('daemon message line is too large'));
      socket.destroy();
    }
  }
  socket.on('data', onData);
  /** @param error: socket failure to pass to pending readers; */
  function onError(error) {
    failAll(error instanceof CodegraphVError ? error : new CodegraphVError(error.message));
  }
  socket.on('error', onError);
  /** @param hadError: whether the socket closed after an error; */
  function onClose(hadError) {
    void hadError;
    failAll(new CodegraphVError('daemon connection closed'));
  }
  socket.on('close', onClose);

  /** @param waitMs: longest wait for one handshake line; */
  function nextLine(waitMs) {
    if (lineQueue.length > 0) return Promise.resolve(lineQueue.shift());
    /** @param resolvePromise: settles with one line; @param rejectPromise: settles with the failure; */
    function executor(resolvePromise, rejectPromise) {
      const waiter = { resolve: resolvePromise, reject: rejectPromise };
      lineWaiters.push(waiter);
      /** @param timer: timeout handle, unused; */
      function onTimeout(timer) {
        void timer;
        const at = lineWaiters.indexOf(waiter);
        if (at >= 0) {
          lineWaiters.splice(at, 1);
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
  handshakeDone = true;
  while (lineQueue.length > 0) dispatchRpc(lineQueue.shift());

  let nextId = 1;
  /** @param method: JSON-RPC method name; @param params: JSON-RPC parameters object; */
  function request(method, params) {
    if (typeof method !== 'string' || method.trim() === '') {
      return Promise.reject(new TypeError('method must be a non-empty string'));
    }
    if (closed) return Promise.reject(new CodegraphVError('daemon connection closed'));
    const id = nextId;
    nextId += 1;
    const message = { jsonrpc: '2.0', id, method };
    if (params !== undefined) message.params = params;
    /** @param resolvePromise: settles with the result; @param rejectPromise: settles with the failure; */
    function executor(resolvePromise, rejectPromise) {
      const entry = { resolve: resolvePromise, reject: rejectPromise, method, timer: null };
      /** @param timer: timeout handle, unused; */
      function onTimeout(timer) {
        void timer;
        if (pending.delete(id)) {
          rejectPromise(new CodegraphVError(`daemon ${method} timed out`));
        }
      }
      entry.timer = setTimeout(onTimeout, Math.max(timeoutMs, 30000));
      entry.timer.unref();
      pending.set(id, entry);
      socket.write(`${JSON.stringify(message)}\n`, (error) => {
        if (error && pending.delete(id)) {
          clearTimeout(entry.timer);
          rejectPromise(new CodegraphVError(error.message));
        }
      });
    }
    return new Promise(executor);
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
      failAll(new CodegraphVError('daemon connection closed'));
      socket.end();
    },
  };
}
