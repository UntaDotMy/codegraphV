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

export declare class CodegraphVError extends Error {
  code: number | string | null;
  stdout: string;
  stderr: string;
}

export interface CodegraphVClient {
  binary: string;
  projectPath: string;
  run(args: string[], options?: { timeoutMs?: number }): Promise<string>;
  version(options?: { timeoutMs?: number }): Promise<string>;
  status(options?: { strict?: boolean }): Promise<JsonValue>;
  query(search: string, options?: { limit?: number; offset?: number; kind?: string }): Promise<JsonValue>;
  explore(query: string | string[], options?: { maxFiles?: number }): Promise<string>;
  node(name?: string, options?: { file?: string; offset?: number; limit?: number; symbolsOnly?: boolean }): Promise<string>;
  files(options?: { filter?: string; pattern?: string; tests?: boolean; noTests?: boolean; format?: 'tree' | 'flat' | 'grouped' | 'package'; maxDepth?: number }): Promise<JsonValue>;
  callers(symbol: string, options?: RelationOptions): Promise<JsonValue>;
  callees(symbol: string, options?: RelationOptions): Promise<JsonValue>;
  impact(symbol: string, options?: { file?: string; depth?: number }): Promise<JsonValue>;
  implementations(symbol: string, options?: { file?: string; depth?: number }): Promise<JsonValue>;
  cycles(): Promise<JsonValue>;
  context(task: string | string[], options?: { format?: 'json' | 'markdown'; maxNodes?: number; noCode?: boolean }): Promise<JsonValue | string>;
  daemonStatus(): Promise<JsonValue>;
}

export declare function resolveBinary(options?: ClientOptions): string;
export declare function createClient(options?: ClientOptions): CodegraphVClient;
