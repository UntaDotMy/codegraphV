import type { ClientOptions, CodegraphVClient } from './index.js';

export interface ViewerOptions extends ClientOptions {
  client?: CodegraphVClient;
  port?: number;
  token?: string;
}

export interface Viewer {
  host: '127.0.0.1';
  port: number;
  url: string;
  close(): Promise<void>;
}

/** @param options: viewer settings; */
export declare function startViewer(options?: ViewerOptions): Promise<Viewer>;
