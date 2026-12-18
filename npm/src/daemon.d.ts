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
  request(method: string, params?: Record<string, JsonValue>): Promise<JsonValue>;
  ping(): Promise<JsonValue>;
  status(): Promise<JsonValue>;
  callTool(name: string, args?: Record<string, JsonValue>): Promise<JsonValue>;
  close(): void;
}

export declare function readDaemonEndpoint(projectPath?: string): DaemonEndpoint;
export declare function connectDaemon(options?: { projectPath?: string; timeoutMs?: number }): Promise<DaemonClient>;
