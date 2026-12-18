export type JsonValue = string | number | boolean | null | JsonValue[] | { [key: string]: JsonValue };

export interface ClientOptions {
  binary?: string;
  binaryArgs?: string[];
  projectPath?: string;
  timeoutMs?: number;
  env?: Record<string, string>;
}

export interface RelationOptions {
  file?: string;
  limit?: number;
  offset?: number;
}

export interface SymbolNode {
  id: string;
  kind: string;
  name: string;
  qualifiedName: string;
  filePath: string;
  language: string;
  startLine: number;
  endLine: number;
  startColumn: number;
  endColumn: number;
  signature?: string;
  isExported: boolean;
  isAsync: boolean;
  isStatic: boolean;
  isAbstract: boolean;
  updatedAt: number;
  [key: string]: JsonValue | undefined;
}

export interface QueryResultItem {
  node: SymbolNode;
  score: number;
}

export interface IndexState {
  builtWithVersion: string;
  builtWithExtractionVersion: number;
  currentExtractionVersion: number;
  reindexRecommended: boolean;
  state: string;
  pendingRefs: number;
  [key: string]: JsonValue;
}

export interface StatusResult {
  initialized: boolean;
  version: string;
  projectPath: string;
  nodeCount: number;
  edgeCount: number;
  fileCount: number;
  nodesByKind: Record<string, number>;
  edgesByKind: Record<string, number>;
  filesByLanguage: Record<string, number>;
  dbSizeBytes: number;
  walSizeBytes: number;
  lastUpdated: number;
  index: IndexState;
  [key: string]: JsonValue;
}

export interface RelationEntry {
  name: string;
  kind: string;
  filePath: string;
  startLine: number;
  lines: number[];
  recursive: boolean;
  relationships: string[];
  [key: string]: JsonValue;
}

export interface CallersResult {
  symbol: string;
  total: number;
  limit: number;
  truncated: boolean;
  callers: RelationEntry[];
  [key: string]: JsonValue;
}

export interface CalleesResult {
  symbol: string;
  total: number;
  limit: number;
  truncated: boolean;
  callees: RelationEntry[];
  [key: string]: JsonValue;
}

export interface AffectedEntry {
  name: string;
  kind: string;
  filePath: string;
  startLine: number;
  [key: string]: JsonValue;
}

export interface ImpactResult {
  symbol: string;
  depth: number;
  nodeCount: number;
  edgeCount: number;
  affected: AffectedEntry[];
  [key: string]: JsonValue;
}

export interface ImplementationEntry {
  name: string;
  kind: string;
  filePath: string;
  startLine: number;
  qualifiedName: string;
  language: string;
  relation: string;
  depth: number;
  test: boolean;
  synthesized: boolean;
  [key: string]: JsonValue;
}

export interface ImplementationsResult {
  symbol: string;
  depth: number;
  definitions: Array<{
    directSubtypes: number;
    bounded: boolean;
    implementations: ImplementationEntry[];
    [key: string]: JsonValue;
  }>;
}

export interface FileEntry {
  path: string;
  isTest: boolean;
  language: string;
  nodeCount: number;
  size: number;
  errors: JsonValue[];
  [key: string]: JsonValue;
}

export interface CyclesResult {
  count: number;
  cycles: string[][];
}

export interface ContextResult {
  query: string;
  entryPoints: number[];
  nodes: Array<{
    kind: string;
    name: string;
    filePath: string;
    startLine: number;
    endLine: number;
    signature?: string;
    [key: string]: JsonValue | undefined;
  }>;
  edges: Array<[number, number, string, number]>;
  codeBlocks: Array<{ node: number; content: string }>;
}

export interface DaemonStatusResult {
  running: boolean;
  projectPath: string;
  [key: string]: JsonValue;
}

export declare class CodegraphVError extends Error {
  /** @param message: failure summary; @param details: exit code and captured output; */
  constructor(
    message: string,
    details?: { code?: number | string | null; stdout?: string; stderr?: string },
  );
  code: number | string | null;
  stdout: string;
  stderr: string;
}

export interface CodegraphVClient {
  binary: string;
  projectPath: string;
  /** @param args: argument vector; @param options: per-call settings; */
  run(args: string[], options?: { timeoutMs?: number }): Promise<string>;
  /** @param options: per-call settings; */
  version(options?: { timeoutMs?: number }): Promise<string>;
  /** @param options: strict health gate flag; */
  status(options?: { strict?: boolean }): Promise<StatusResult>;
  /** @param search: symbol search text; @param options: limit, offset and kind filters; */
  query(search: string, options?: { limit?: number; offset?: number; kind?: string }): Promise<QueryResultItem[]>;
  /** @param query: explore question; @param options: maximum files; */
  explore(query: string | string[], options?: { maxFiles?: number }): Promise<string>;
  /** @param name: symbol name; @param options: file and paging settings; */
  node(name?: string, options?: { file?: string; offset?: number; limit?: number; symbolsOnly?: boolean }): Promise<string>;
  /** @param options: file listing filters; */
  files(options?: { filter?: string; pattern?: string; tests?: boolean; noTests?: boolean; format?: 'tree' | 'flat' | 'grouped' | 'package'; maxDepth?: number }): Promise<FileEntry[]>;
  /** @param symbol: symbol name; @param options: relation filters; */
  callers(symbol: string, options?: RelationOptions): Promise<CallersResult>;
  /** @param symbol: symbol name; @param options: relation filters; */
  callees(symbol: string, options?: RelationOptions): Promise<CalleesResult>;
  /** @param symbol: symbol name; @param options: file and depth; */
  impact(symbol: string, options?: { file?: string; depth?: number }): Promise<ImpactResult>;
  /** @param symbol: type name; @param options: file and depth; */
  implementations(symbol: string, options?: { file?: string; depth?: number }): Promise<ImplementationsResult>;
  /** @param options: no options are required; */
  cycles(options?: Record<string, never>): Promise<CyclesResult>;
  /** @param task: task description; @param options: format and node cap; */
  context(task: string | string[], options: { format: 'markdown'; maxNodes?: number; noCode?: boolean }): Promise<string>;
  /** @param task: task description; @param options: format and node cap; */
  context(task: string | string[], options?: { format?: 'json'; maxNodes?: number; noCode?: boolean }): Promise<ContextResult>;
  /** @param options: no options are required; */
  daemonStatus(options?: Record<string, never>): Promise<DaemonStatusResult>;
}

/** @param options: binary override and environment; */
export declare function resolveBinary(options?: ClientOptions): string;
/** @param options: client settings; */
export declare function createClient(options?: ClientOptions): CodegraphVClient;
