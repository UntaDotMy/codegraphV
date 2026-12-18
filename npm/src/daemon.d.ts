import type { JsonValue } from './index.js';

export interface DaemonEndpoint {
  pid: number;
  port: number;
  token: string;
  projectPath: string;
  version: string;
}

export interface DaemonClient {
  endpoint: { pid: number; port: number; version: string };
  /** @param method: JSON-RPC method name; @param params: JSON-RPC parameters; */
  request(method: string, params?: Record<string, JsonValue>): Promise<JsonValue>;
  ping(): Promise<JsonValue>;
  /** @param options: strict health gate flag; */
  status(): Promise<JsonValue>;
  /** @param name: MCP tool name; @param args: MCP tool arguments; */
  callTool(name: string, args?: Record<string, JsonValue>): Promise<JsonValue>;
  close(): void;
}

/** @param projectPath: indexed project root; */
export declare function readDaemonEndpoint(projectPath?: string): DaemonEndpoint;
/** @param options: project path and timeout; */
export declare function connectDaemon(options?: { projectPath?: string; timeoutMs?: number }): Promise<DaemonClient>;
