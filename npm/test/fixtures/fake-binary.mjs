#!/usr/bin/env node
const args = process.argv.slice(2);
const command = args[0];
const symbol = args[1] ?? '';

/** @param name: symbol name; @param filePath: indexed file; @param startLine: first line; */
function node(name, filePath, startLine) {
  return {
    id: `function:${name}`,
    kind: 'function',
    name,
    qualifiedName: name,
    filePath,
    language: 'javascript',
    startLine,
    endLine: startLine + 4,
    startColumn: 0,
    endColumn: 1,
    signature: '()',
    isExported: true,
    isAsync: false,
    isStatic: false,
    isAbstract: false,
    updatedAt: 1797613987829,
  };
}

/** @param name: symbol name; @param filePath: indexed file; @param startLine: first line; */
function target(name, filePath, startLine) {
  return {
    name,
    kind: 'function',
    filePath,
    startLine,
    id: `function:${name}`,
    qualifiedName: name,
    language: 'javascript',
  };
}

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
    console.log(JSON.stringify({
      nodeCount: 4211,
      edgeCount: 9876,
      fileCount: 312,
      nodesByKind: { file: 312, function: 2890, class: 214, import: 795 },
      edgesByKind: { calls: 4102, contains: 3900, imports: 1874 },
      filesByLanguage: { javascript: 201, typescript: 111 },
      dbSizeBytes: 8388608,
      walSizeBytes: 0,
      lastUpdated: 1797613997266,
      initialized: true,
      version: '0.0.16',
      projectPath: process.cwd(),
      indexPath: `${process.cwd()}/.codegraphV`,
      backend: 'rusqlite-bundled',
      journalMode: 'wal',
      parsedFilesByLanguage: { javascript: 201, typescript: 111 },
      unparsedLanguages: [],
      index: {
        builtWithVersion: '0.0.16',
        builtWithExtractionVersion: 29,
        currentExtractionVersion: 29,
        reindexRecommended: false,
        frameworksChangedSinceIndex: null,
        state: 'complete',
        pendingRefs: 0,
        filesNeedingReindex: [],
        filesWithParseErrors: [],
        changedSinceSync: { added: 0, modified: 0, removed: 0, files: [] },
      },
    }));
  } else if (command === 'query') {
    console.log(JSON.stringify([
      { node: node(symbol || 'connectDaemon', 'src/daemon.mjs', 41), score: 91.25 },
      { node: node('startViewer', 'src/viewer.mjs', 38), score: 42.5 },
    ]));
  } else if (command === 'callers' || command === 'callees') {
    const list = [
      {
        name: 'main',
        kind: 'function',
        filePath: 'src/main.mjs',
        startLine: 7,
        id: 'function:main',
        lines: [12],
        recursive: false,
        relationships: ['calls'],
      },
      {
        name: 'viewer.mjs',
        kind: 'file',
        filePath: 'src/viewer.mjs',
        startLine: 1,
        id: 'file:src/viewer.mjs',
        lines: [3],
        recursive: false,
        relationships: ['imports'],
      },
    ];
    console.log(JSON.stringify({
      symbol,
      targets: [target(symbol, 'src/daemon.mjs', 41)],
      ambiguous: false,
      aggregation: 'definition',
      filteredOut: false,
      definitions: [{
        definition: target(symbol, 'src/daemon.mjs', 41),
        roots: [`function:${symbol}`],
        edges: [],
        total: list.length,
        limit: 20,
        truncated: false,
        [command]: list,
      }],
      total: list.length,
      limit: 20,
      truncated: false,
      [command]: list.map(
        /** @param entry: relation entry with id; */
        (entry) => {
          const { id, ...rest } = entry;
          void id;
          return rest;
        },
      ),
    }));
  } else if (command === 'impact') {
    const depthAt = args.indexOf('--depth');
    const affected = [
      { name: symbol, kind: 'function', filePath: 'src/daemon.mjs', startLine: 41 },
      { name: 'main', kind: 'function', filePath: 'src/main.mjs', startLine: 7 },
      { name: 'viewer.mjs', kind: 'file', filePath: 'src/viewer.mjs', startLine: 1 },
    ];
    console.log(JSON.stringify({
      symbol,
      depth: depthAt >= 0 ? Number(args[depthAt + 1]) : 2,
      targets: [target(symbol, 'src/daemon.mjs', 41)],
      ambiguous: false,
      aggregation: 'definition',
      filteredOut: false,
      definitions: [{
        definition: target(symbol, 'src/daemon.mjs', 41),
        roots: [`function:${symbol}`],
        nodeCount: affected.length,
        edgeCount: 2,
        affected: affected.map(
          /** @param item: affected entry; */
          (item) => ({ ...item, id: `function:${item.name}` }),
        ),
        edges: [],
      }],
      nodeCount: affected.length,
      edgeCount: 2,
      affected,
    }));
  } else if (command === 'implementations') {
    console.log(JSON.stringify({
      symbol,
      depth: 1,
      targets: [{ ...target(symbol, 'src/viewer.mjs', 10), kind: 'class' }],
      ambiguous: false,
      filteredOut: false,
      definitions: [{
        definition: { ...target(symbol, 'src/viewer.mjs', 10), kind: 'class' },
        directSubtypes: 1,
        bounded: false,
        implementations: [{
          name: 'SubViewer',
          kind: 'class',
          filePath: 'src/sub-viewer.mjs',
          startLine: 3,
          qualifiedName: 'SubViewer',
          language: 'javascript',
          relation: 'extends',
          depth: 1,
          test: false,
          synthesized: false,
        }],
      }],
    }));
  } else if (command === 'files') {
    console.log(JSON.stringify([
      { path: 'src/daemon.mjs', isTest: false, language: 'javascript', nodeCount: 24, size: 6100, errors: [] },
      { path: 'src/viewer.mjs', isTest: false, language: 'javascript', nodeCount: 18, size: 6570, errors: [] },
    ]));
  } else if (command === 'cycles') {
    console.log(JSON.stringify({ count: 1, cycles: [['src/a.mjs', 'src/b.mjs']] }));
    process.exit(1);
  } else if (command === 'daemon') {
    const pathAt = args.indexOf('--path');
    console.log(JSON.stringify({
      running: false,
      projectPath: pathAt >= 0 ? args[pathAt + 1] : process.cwd(),
    }));
  } else if (command === 'context') {
    console.log(JSON.stringify({
      query: symbol,
      entryPoints: [0],
      nodes: [
        { kind: 'function', name: 'connectDaemon', filePath: 'src/daemon.mjs', startLine: 41, endLine: 45, signature: '()' },
        { kind: 'function', name: 'main', filePath: 'src/main.mjs', startLine: 7, endLine: 11, signature: '()' },
      ],
      edges: [[0, 1, 'calls', 12]],
      codeBlocks: [{ node: 0, content: 'export async function connectDaemon() {}' }],
    }));
  } else if (command === 'explore' || command === 'node') {
    console.log(`source for ${symbol}`);
  } else {
    console.error(`unknown command ${command}`);
    process.exit(2);
  }
}

main(args);
