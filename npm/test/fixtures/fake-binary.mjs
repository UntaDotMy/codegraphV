#!/usr/bin/env node
const args = process.argv.slice(2);
const command = args[0];
const symbol = args[1] ?? '';

/** @param argv: command-line arguments after the program name; */
function main(argv) {
  void argv;
  /** @param symbol: symbol argument; */
  if (symbol === 'BOOM') {
    console.error('index exploded');
    process.exit(3);
  }
  /** @param command: subcommand argument; */
  if (command === 'version') {
    console.log('codegraphV 0.0.16');
  } else if (command === 'status') {
    console.log(JSON.stringify({ initialized: true, version: '0.0.16', files: 42, symbols: 1337, edges: 2048 }));
  } else if (command === 'query') {
    console.log(JSON.stringify([
      { name: symbol || 'connectDaemon', kind: 'function', file: 'src/daemon.mjs', line: 41, language: 'javascript' },
      { name: 'startViewer', kind: 'function', file: 'src/viewer.mjs', line: 38, language: 'javascript' },
    ]));
  } else if (['callers', 'callees', 'impact', 'implementations', 'files', 'cycles', 'daemon'].includes(command)) {
    console.log(JSON.stringify([{ name: 'main', kind: 'function', file: 'src/main.mjs', line: 7 }]));
  } else if (command === 'context') {
    console.log(JSON.stringify({ task: symbol, nodes: [] }));
  } else if (command === 'explore' || command === 'node') {
    console.log(`source for ${symbol}`);
  } else {
    console.error(`unknown command ${command}`);
    process.exit(2);
  }
}

main(args);
