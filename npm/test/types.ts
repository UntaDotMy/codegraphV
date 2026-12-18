import {
  CodegraphVError,
  createClient,
  resolveBinary,
  type CallersResult,
  type ContextResult,
  type CyclesResult,
  type ImpactResult,
  type QueryResultItem,
  type StatusResult,
} from 'codegraphv';
import { connectDaemon, readDaemonEndpoint } from 'codegraphv/daemon';
import { startViewer } from 'codegraphv/viewer';

const client = createClient({ projectPath: '.' });
const binary: string = resolveBinary();
const failure = new CodegraphVError('failed', { code: 1, stdout: '{}', stderr: '' });

async function checkShapes(): Promise<void> {
  const status: StatusResult = await client.status();
  const nodeCount: number = status.nodeCount;
  const state: string = status.index.state;
  const results: QueryResultItem[] = await client.query('connectDaemon', { limit: 5 });
  const firstName: string = results[0].node.name;
  const firstScore: number = results[0].score;
  const callers: CallersResult = await client.callers('connectDaemon', { file: 'src/daemon.mjs' });
  const callerName: string = callers.callers[0].name;
  const impact: ImpactResult = await client.impact('connectDaemon', { depth: 2 });
  const affectedCount: number = impact.affected.length;
  const cycles: CyclesResult = await client.cycles();
  const cycleCount: number = cycles.count;
  const context: ContextResult = await client.context('fix viewer');
  const markdown: string = await client.context('fix viewer', { format: 'markdown' });
  const daemonStatus = await client.daemonStatus();
  const running: boolean = daemonStatus.running;
  const endpoint = readDaemonEndpoint('.');
  const port: number = endpoint.port;
  const daemon = await connectDaemon({ projectPath: '.' });
  const viewer = await startViewer({ client, port: 0 });
  const url: string = viewer.url;
  daemon.close();
  await viewer.close();
  void [binary, failure, nodeCount, state, firstName, firstScore, callerName];
  void [affectedCount, cycleCount, context, markdown, running, port, url];
}

// @ts-expect-error query search must be a string
void client.query(123);
// @ts-expect-error status nodeCount is a number, not a string
const wrongCount: string = (await client.status()).nodeCount;
void wrongCount;

void checkShapes;
