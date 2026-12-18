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
  /** @param args: argument vector; @param options: per-call settings; */
  run(args: string[], options?: { timeoutMs?: number }): Promise<string>;
  /** @param options: per-call settings; */
  version(options?: { timeoutMs?: number }): Promise<string>;
  /** @param options: strict health gate flag; */
  status(options?: { strict?: boolean }): Promise<JsonValue>;
  /** @param search: symbol search text; @param options: limit, offset and kind filters; */
  query(search: string, options?: { limit?: number; offset?: number; kind?: string }): Promise<JsonValue>;
  /** @param query: explore question; @param options: maximum files; */
  explore(query: string | string[], options?: { maxFiles?: number }): Promise<string>;
  /** @param name: symbol name; @param options: file and paging settings; */
  node(name?: string, options?: { file?: string; offset?: number; limit?: number; symbolsOnly?: boolean }): Promise<string>;
  /** @param options: file listing filters; */
  files(options?: { filter?: string; pattern?: string; tests?: boolean; noTests?: boolean; format?: 'tree' | 'flat' | 'grouped' | 'package'; maxDepth?: number }): Promise<JsonValue>;
  /** @param symbol: symbol name; @param options: relation filters; */
  callers(symbol: string, options?: RelationOptions): Promise<JsonValue>;
  /** @param symbol: symbol name; @param options: relation filters; */
  callees(symbol: string, options?: RelationOptions): Promise<JsonValue>;
  /** @param symbol: symbol name; @param options: file and depth; */
  impact(symbol: string, options?: { file?: string; depth?: number }): Promise<JsonValue>;
  /** @param symbol: type name; @param options: file and depth; */
  implementations(symbol: string, options?: { file?: string; depth?: number }): Promise<JsonValue>;
  cycles(): Promise<JsonValue>;
  /** @param task: task description; @param options: format and node cap; */
  context(task: string | string[], options?: { format?: 'json' | 'markdown'; maxNodes?: number; noCode?: boolean }): Promise<JsonValue | string>;
  daemonStatus(): Promise<JsonValue>;
}

/** @param options: binary override and environment; */
export declare function resolveBinary(options?: ClientOptions): string;
/** @param options: client settings; */
export declare function createClient(options?: ClientOptions): CodegraphVClient;
