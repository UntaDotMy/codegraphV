import { execFile } from 'node:child_process';
import { existsSync, statSync } from 'node:fs';
import { delimiter, isAbsolute, join, resolve } from 'node:path';

export class CodegraphVError extends Error {
  /** @param message: failure summary; @param details: exit code and captured output; */
  constructor(message, details = {}) {
    super(message);
    this.name = 'CodegraphVError';
    this.code = details.code ?? null;
    this.stdout = details.stdout ?? '';
    this.stderr = details.stderr ?? '';
  }
}

/** @param value: candidate text; @param label: field name for the error; */
function requireText(value, label) {
  if (typeof value !== 'string' || value.trim() === '' || value.length > 512) {
    throw new TypeError(`${label} must be a non-empty string of at most 512 characters`);
  }
  return value;
}

/** @param value: candidate integer; @param label: field name; @param min: smallest accepted value; @param max: largest accepted value; */
function requireInt(value, label, min, max) {
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new TypeError(`${label} must be an integer between ${min} and ${max}`);
  }
  return value;
}

/** @param value: text or list of text parts; @param label: field name for the error; */
function requireTextList(value, label) {
  const parts = Array.isArray(value) ? value : [value];
  if (parts.length === 0) throw new TypeError(`${label} must not be empty`);
  const checked = [];
  for (const part of parts) checked.push(requireText(part, label));
  return checked;
}

/** @param value: candidate project path; */
function requireProject(value) {
  const path = resolve(requireText(value ?? '.', 'projectPath'));
  if (!existsSync(path) || !statSync(path).isDirectory()) {
    throw new TypeError(`projectPath is not an existing directory: ${path}`);
  }
  return path;
}

/** @param name: executable file name to find on PATH; @param env: environment holding PATH; */
function findOnPath(name, env) {
  const dirs = (env.PATH ?? '').split(delimiter).filter(Boolean);
  for (const dir of dirs) {
    const candidate = join(dir, name);
    if (existsSync(candidate)) return candidate;
  }
  return null;
}

/** @param options: binary override and environment; */
export function resolveBinary(options = {}) {
  const env = options.env ?? process.env;
  const override = options.binary ?? env.CODEGRAPHV_BINARY;
  if (override) return isAbsolute(override) ? override : resolve(override);
  const names = process.platform === 'win32' ? ['codegraphV.exe', 'codegraphV'] : ['codegraphV'];
  for (const name of names) {
    const found = findOnPath(name, env);
    if (found) return found;
  }
  throw new CodegraphVError(
    'codegraphV executable not found on PATH; install codegraphV or set CODEGRAPHV_BINARY',
  );
}

/** @param options: client binary, project, timeout and environment settings; */
export function createClient(options = {}) {
  const binary = resolveBinary(options);
  const binaryArgs = options.binaryArgs ?? [];
  if (!Array.isArray(binaryArgs)) throw new TypeError('binaryArgs must be an array of strings');
  for (const arg of binaryArgs) {
    if (typeof arg !== 'string') throw new TypeError('binaryArgs must be an array of strings');
  }
  const projectPath = requireProject(options.projectPath);
  const timeoutMs = requireInt(options.timeoutMs ?? 120000, 'timeoutMs', 100, 3600000);
  const env = { ...process.env, ...(options.env ?? {}), CODEGRAPHV_NO_UPDATE_CHECK: '1' };

  /** @param args: argument vector passed without a shell; @param runOptions: per-call timeout override; */
  function run(args, runOptions = {}) {
    const limit = requireInt(runOptions.timeoutMs ?? timeoutMs, 'timeoutMs', 100, 3600000);
    /** @param resolvePromise: settles with stdout; @param rejectPromise: settles with the failure; */
    function executor(resolvePromise, rejectPromise) {
      /** @param error: process failure, when any; @param stdout: captured standard output; @param stderr: captured standard error; */
      function onDone(error, stdout, stderr) {
        /** @param error: process failure, when any; */
        if (error) {
          rejectPromise(
            new CodegraphVError(
              `codegraphV ${args[0] ?? ''} failed: ${String(stderr).trim() || error.message}`,
              { code: error.code ?? null, stdout: String(stdout), stderr: String(stderr) },
            ),
          );
          return;
        }
        resolvePromise(String(stdout));
      }
      execFile(
        binary,
        [...binaryArgs, ...args],
        { cwd: projectPath, env, timeout: limit, maxBuffer: 16 * 1024 * 1024, windowsHide: true },
        onDone,
      );
    }
    return new Promise(executor);
  }

  /** @param args: argument vector whose stdout must be JSON; */
  async function runJson(args) {
    const stdout = await run(args);
    try {
      return JSON.parse(stdout);
    } catch {
      throw new CodegraphVError(`codegraphV ${args[0]} returned non-JSON output`, { stdout });
    }
  }

  /** @param symbol: symbol name; @param relationOptions: file, limit and offset filters; @param command: relation subcommand name; */
  function relation(command, symbol, relationOptions = {}) {
    const args = [command, requireText(symbol, 'symbol'), '--path', projectPath, '--json'];
    if (relationOptions.file) args.push('--file', requireText(relationOptions.file, 'file'));
    if (relationOptions.limit !== undefined) {
      args.push('--limit', String(requireInt(relationOptions.limit, 'limit', 1, 1000)));
    }
    if (relationOptions.offset !== undefined) {
      args.push('--offset', String(requireInt(relationOptions.offset, 'offset', 0, 100000)));
    }
    return runJson(args);
  }

  return {
    binary,
    projectPath,
    run,
    /** @param callOptions: per-call timeout override; */
    async version(callOptions = {}) {
      return (await run(['version'], callOptions)).trim();
    },
    /** @param statusOptions: strict health gate flag; */
    status(statusOptions = {}) {
      const args = ['status', projectPath, '--json'];
      if (statusOptions.strict) args.push('--strict');
      return runJson(args);
    },
    /** @param search: symbol search text; @param queryOptions: limit, offset and kind filters; */
    query(search, queryOptions = {}) {
      const args = ['query', requireText(search, 'search'), '--path', projectPath, '--json'];
      args.push('--limit', String(requireInt(queryOptions.limit ?? 10, 'limit', 1, 1000)));
      if (queryOptions.offset !== undefined) {
        args.push('--offset', String(requireInt(queryOptions.offset, 'offset', 0, 100000)));
      }
      if (queryOptions.kind) args.push('--kind', requireText(queryOptions.kind, 'kind'));
      return runJson(args);
    },
    /** @param query: explore question or symbol names; @param exploreOptions: maximum files to read; */
    explore(query, exploreOptions = {}) {
      const text = requireTextList(query, 'query');
      const args = ['explore', ...text, '--path', projectPath];
      if (exploreOptions.maxFiles !== undefined) {
        args.push('--max-files', String(requireInt(exploreOptions.maxFiles, 'maxFiles', 1, 200)));
      }
      return run(args);
    },
    /** @param name: symbol name, optional when a file is given; @param nodeOptions: file, offset, limit and symbols-only flags; */
    node(name, nodeOptions = {}) {
      const args = ['node'];
      if (name) args.push(requireText(name, 'name'));
      args.push('--path', projectPath);
      if (nodeOptions.file) args.push('--file', requireText(nodeOptions.file, 'file'));
      if (nodeOptions.offset !== undefined) {
        args.push('--offset', String(requireInt(nodeOptions.offset, 'offset', 0, 1000000)));
      }
      if (nodeOptions.limit !== undefined) {
        args.push('--limit', String(requireInt(nodeOptions.limit, 'limit', 1, 100000)));
      }
      if (nodeOptions.symbolsOnly) args.push('--symbols-only');
      return run(args);
    },
    /** @param filesOptions: filter, pattern, test selection, format and depth; */
    files(filesOptions = {}) {
      const args = ['files', '--path', projectPath, '--json'];
      if (filesOptions.filter) args.push('--filter', requireText(filesOptions.filter, 'filter'));
      if (filesOptions.pattern) args.push('--pattern', requireText(filesOptions.pattern, 'pattern'));
      if (filesOptions.tests) args.push('--tests');
      if (filesOptions.noTests) args.push('--no-tests');
      if (filesOptions.format) {
        if (!['tree', 'flat', 'grouped', 'package'].includes(filesOptions.format)) {
          throw new TypeError('format must be tree, flat, grouped or package');
        }
        args.push('--format', filesOptions.format);
      }
      if (filesOptions.maxDepth !== undefined) {
        args.push('--max-depth', String(requireInt(filesOptions.maxDepth, 'maxDepth', 0, 100)));
      }
      return runJson(args);
    },
    /** @param symbol: symbol name; @param relationOptions: file, limit and offset filters; */
    callers(symbol, relationOptions = {}) {
      return relation('callers', symbol, relationOptions);
    },
    /** @param symbol: symbol name; @param relationOptions: file, limit and offset filters; */
    callees(symbol, relationOptions = {}) {
      return relation('callees', symbol, relationOptions);
    },
    /** @param symbol: symbol name; @param impactOptions: file and traversal depth; */
    impact(symbol, impactOptions = {}) {
      const args = ['impact', requireText(symbol, 'symbol'), '--path', projectPath, '--json'];
      if (impactOptions.file) args.push('--file', requireText(impactOptions.file, 'file'));
      args.push('--depth', String(requireInt(impactOptions.depth ?? 2, 'depth', 1, 20)));
      return runJson(args);
    },
    /** @param symbol: type name; @param implOptions: file filter and subtype depth; */
    implementations(symbol, implOptions = {}) {
      const args = ['implementations', requireText(symbol, 'symbol'), '--path', projectPath, '--json'];
      if (implOptions.file) args.push('--file', requireText(implOptions.file, 'file'));
      args.push('--depth', String(requireInt(implOptions.depth ?? 1, 'depth', 1, 20)));
      return runJson(args);
    },
    /** @param cyclesOptions: no options are required; */
    async cycles(cyclesOptions = {}) {
      void cyclesOptions;
      try {
        return await runJson(['cycles', projectPath, '--json']);
      } catch (error) {
        if (error instanceof CodegraphVError && error.code === 1 && error.stdout) {
          try {
            const parsed = JSON.parse(error.stdout);
            if (parsed && Number.isInteger(parsed.count) && Array.isArray(parsed.cycles)) {
              return parsed;
            }
          } catch {
            throw error;
          }
        }
        throw error;
      }
    },
    /** @param task: task description; @param contextOptions: format, node cap and code toggle; */
    async context(task, contextOptions = {}) {
      const text = requireTextList(task, 'task');
      const format = contextOptions.format ?? 'json';
      if (!['json', 'markdown'].includes(format)) throw new TypeError('format must be json or markdown');
      const args = ['context', ...text, '--path', projectPath, '--format', format];
      if (contextOptions.maxNodes !== undefined) {
        args.push('-n', String(requireInt(contextOptions.maxNodes, 'maxNodes', 1, 10000)));
      }
      if (contextOptions.noCode) args.push('--no-code');
      const stdout = await run(args);
      if (format !== 'json') return stdout;
      try {
        return JSON.parse(stdout);
      } catch {
        throw new CodegraphVError('codegraphV context returned non-JSON output', { stdout });
      }
    },
    /** @param daemonOptions: no options are required; */
    daemonStatus(daemonOptions = {}) {
      void daemonOptions;
      return runJson(['daemon', '--path', projectPath, '--json']);
    },
  };
}
