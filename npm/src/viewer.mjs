import { randomBytes, timingSafeEqual } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createClient } from './index.mjs';

const publicDir = join(dirname(fileURLToPath(import.meta.url)), '..', 'public');
const assets = new Map([
  ['/', ['index.html', 'text/html; charset=utf-8']],
  ['/app.js', ['app.js', 'text/javascript; charset=utf-8']],
  ['/styles.css', ['styles.css', 'text/css; charset=utf-8']],
]);

/** @param expected: session token; @param given: token supplied by the request; */
function tokenMatches(expected, given) {
  if (typeof given !== 'string' || given.length !== expected.length) return false;
  return timingSafeEqual(Buffer.from(expected), Buffer.from(given));
}

/** @param request: incoming HTTP request; */
function cookieToken(request) {
  const header = request.headers.cookie ?? '';
  for (const part of header.split(';')) {
    const [name, ...rest] = part.trim().split('=');
    if (name === 'codegraphv_viewer') return rest.join('=');
  }
  return null;
}

/** @param response: HTTP response; @param status: status code; @param body: JSON value to send; */
function sendJson(response, status, body) {
  const text = JSON.stringify(body);
  response.writeHead(status, { 'content-type': 'application/json; charset=utf-8' });
  response.end(text);
}

/** @param request: incoming HTTP request; */
async function readJsonBody(request) {
  const chunks = [];
  let size = 0;
  for await (const chunk of request) {
    size += chunk.length;
    if (size > 16384) throw Object.assign(new Error('request body too large'), { status: 413 });
    chunks.push(chunk);
  }
  try {
    return JSON.parse(Buffer.concat(chunks).toString('utf8') || '{}');
  } catch {
    throw Object.assign(new Error('request body must be JSON'), { status: 400 });
  }
}

/** @param options: client or project settings, port and session token; */
export async function startViewer(options = {}) {
  const client = options.client ?? createClient(options);
  const token = options.token ?? randomBytes(32).toString('hex');
  if (typeof token !== 'string' || token.length < 32) {
    throw new TypeError('token must be at least 32 characters');
  }
  const requestedPort = options.port ?? 0;
  if (!Number.isInteger(requestedPort) || requestedPort < 0 || requestedPort > 65535) {
    throw new TypeError('port must be an integer between 0 and 65535');
  }

  /** @param request: incoming HTTP request; @param response: HTTP response to write; */
  async function onRequest(request, response) {
    const port = server.address().port;
    response.setHeader(
      'content-security-policy',
      "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
    );
    response.setHeader('x-content-type-options', 'nosniff');
    response.setHeader('referrer-policy', 'no-referrer');
    response.setHeader('cache-control', 'no-store');
    try {
      const allowedHosts = new Set([`127.0.0.1:${port}`, `localhost:${port}`, `[::1]:${port}`]);
      if (!allowedHosts.has(request.headers.host ?? '')) {
        sendJson(response, 403, { error: 'host is not this loopback viewer' });
        return;
      }
      const origin = request.headers.origin;
      if (origin && origin !== `http://127.0.0.1:${port}` && origin !== `http://localhost:${port}`) {
        sendJson(response, 403, { error: 'origin is not this loopback viewer' });
        return;
      }
      const url = new URL(request.url ?? '/', `http://127.0.0.1:${port}`);
      const supplied = url.searchParams.get('token') ?? request.headers['x-codegraphv-token'] ?? cookieToken(request);
      if (!tokenMatches(token, supplied)) {
        sendJson(response, 401, { error: 'viewer token required' });
        return;
      }
      if (url.searchParams.has('token')) {
        response.setHeader(
          'set-cookie',
          `codegraphv_viewer=${token}; HttpOnly; SameSite=Strict; Path=/`,
        );
      }
      if (request.method === 'GET' && assets.has(url.pathname)) {
        const [file, type] = assets.get(url.pathname);
        response.writeHead(200, { 'content-type': type });
        response.end(readFileSync(join(publicDir, file)));
        return;
      }
      if (request.method === 'GET' && url.pathname === '/api/status') {
        sendJson(response, 200, { projectPath: client.projectPath, status: await client.status() });
        return;
      }
      if (request.method === 'POST' && url.pathname.startsWith('/api/')) {
        if (request.headers['x-codegraphv-viewer'] !== '1') {
          sendJson(response, 403, { error: 'viewer request header required' });
          return;
        }
        const body = await readJsonBody(request);
        /** @param body: parsed request body; */
        if (body === null || typeof body !== 'object' || Array.isArray(body)) {
          sendJson(response, 400, { error: 'request body must be a JSON object' });
          return;
        }
        if (url.pathname === '/api/query') {
          sendJson(response, 200, { results: await client.query(body.search, { limit: body.limit ?? 20 }) });
          return;
        }
        if (url.pathname === '/api/relation') {
          const kinds = new Set(['callers', 'callees', 'impact']);
          if (!kinds.has(body.kind)) {
            sendJson(response, 400, { error: 'kind must be callers, callees or impact' });
            return;
          }
          const relationOptions = body.kind === 'impact' ? { depth: 2 } : { limit: 50 };
          if (body.file !== undefined) relationOptions.file = body.file;
          sendJson(response, 200, { results: await client[body.kind](body.symbol, relationOptions) });
          return;
        }
      }
      sendJson(response, 404, { error: 'not found' });
    } catch (error) {
      const status = error.status ?? (error instanceof TypeError ? 400 : 500);
      sendJson(response, status, { error: error.message ?? 'viewer error' });
    }
  }
  const server = createServer(onRequest);

  /** @param resolvePromise: settles when listening; @param rejectPromise: settles with the failure; */
  function listenExecutor(resolvePromise, rejectPromise) {
    server.once('error', rejectPromise);
    server.listen(requestedPort, '127.0.0.1', resolvePromise);
  }
  await new Promise(listenExecutor);
  const port = server.address().port;
  return {
    host: '127.0.0.1',
    port,
    url: `http://127.0.0.1:${port}/?token=${token}`,
    /** @param closeOptions: no options are required; */
    close(closeOptions = {}) {
      void closeOptions;
      /** @param resolvePromise: settles when closed; @param rejectPromise: settles with the failure; */
      function closeExecutor(resolvePromise, rejectPromise) {
        void rejectPromise;
        server.close(resolvePromise);
      }
      return new Promise(closeExecutor);
    },
  };
}
