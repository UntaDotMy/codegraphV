#!/usr/bin/env node
import { createClient } from '../src/index.mjs';
import { startViewer } from '../src/viewer.mjs';

const usage = 'usage: codegraphv <viewer|status|query <symbol>|version> [--path <project>] [--port <port>]';

/** @param message: usage problem to report; */
function usageError(message) {
  console.error(`codegraphv: ${message}`);
  console.error(usage);
  process.exit(2);
}

/** @param argv: command-line arguments after the program name; */
function parseArgs(argv) {
  const parsed = { command: argv[0], positional: [], projectPath: '.', port: 0 };
  for (let at = 1; at < argv.length; at += 1) {
    const arg = argv[at];
    /** @param arg: current option token; */
    if (arg === '--path' || arg === '--port') {
      const value = argv[at + 1];
      if (value === undefined || value.startsWith('--')) usageError(`${arg} needs a value`);
      at += 1;
      /** @param arg: option being assigned; */
      if (arg === '--path') {
        parsed.projectPath = value;
      } else {
        parsed.port = Number(value);
        if (!Number.isInteger(parsed.port) || parsed.port < 0 || parsed.port > 65535) {
          usageError('--port must be an integer between 0 and 65535');
        }
      }
    } else if (arg.startsWith('-')) {
      usageError(`unknown option ${arg}`);
    } else {
      parsed.positional.push(arg);
    }
  }
  return parsed;
}

/** @param argv: command-line arguments after the program name; */
async function main(argv) {
  const { command, positional, projectPath, port } = parseArgs(argv);
  /** @param command: selected subcommand; */
  if (command === 'help' || command === '--help' || command === '-h') {
    console.log(usage);
    return;
  }
  if (command === undefined) usageError('a command is required');
  if (!['viewer', 'status', 'query', 'version'].includes(command)) {
    usageError(`unknown command ${command}`);
  }
  /** @param command: command needing one symbol; */
  if (command === 'query' && positional.length !== 1) {
    usageError('query needs exactly one symbol');
  }
  /** @param command: command taking no arguments; */
  if (command !== 'query' && positional.length > 0) {
    usageError(`${command} takes no arguments`);
  }
  /** @param command: selected subcommand; */
  if (command === 'viewer') {
    const viewer = await startViewer({ projectPath, port });
    console.log(`codegraphV viewer: ${viewer.url}`);
    console.log('Loopback only. Press Ctrl+C to stop.');
  } else if (command === 'status') {
    console.log(JSON.stringify(await createClient({ projectPath }).status(), null, 2));
  } else if (command === 'query') {
    console.log(JSON.stringify(await createClient({ projectPath }).query(positional[0]), null, 2));
  } else if (command === 'version') {
    console.log(await createClient({ projectPath }).version());
  }
}

try {
  await main(process.argv.slice(2));
} catch (error) {
  console.error(`codegraphv: ${error.message ?? error}`);
  process.exit(1);
}
