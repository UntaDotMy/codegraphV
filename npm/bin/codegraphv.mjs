#!/usr/bin/env node
import { createClient } from '../src/index.mjs';
import { startViewer } from '../src/viewer.mjs';

const args = process.argv.slice(2);
const command = args[0] ?? 'help';
const projectPath = args.includes('--path') ? args[args.indexOf('--path') + 1] : '.';

/** @param argv: command-line arguments after the program name; */
async function main(argv) {
  void argv;
  /** @param command: selected subcommand; */
  if (command === 'viewer') {
    const portArg = args.includes('--port') ? Number(args[args.indexOf('--port') + 1]) : 0;
    const viewer = await startViewer({ projectPath, port: portArg });
    console.log(`codegraphV viewer: ${viewer.url}`);
    console.log('Loopback only. Press Ctrl+C to stop.');
  } else if (command === 'status') {
    console.log(JSON.stringify(await createClient({ projectPath }).status(), null, 2));
  } else if (command === 'query') {
    const search = args[1];
    if (!search) throw new Error('usage: codegraphv query <symbol> [--path <project>]');
    console.log(JSON.stringify(await createClient({ projectPath }).query(search), null, 2));
  } else if (command === 'version') {
    console.log(await createClient({ projectPath }).version());
  } else {
    console.log('usage: codegraphv <viewer|status|query <symbol>|version> [--path <project>] [--port <port>]');
  }
}

await main(args);
