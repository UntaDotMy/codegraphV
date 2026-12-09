//! Cross-tier queue jobs: a job put on a named queue reaches its consumer. Ported from the
//! queue-job cases of `__tests__/ui-steps-cross-tier.test.ts` (BullMQ producers, a Nest
//! `@Processor` and a BullMQ `Worker`), plus Bull's `queue.process(name, handler)`.
use codegraph_core::CodeGraph;
use codegraph_types::{Edge, Node};
use std::fs;

struct Graph {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
}

fn index(files: &[(&str, &str)]) -> Graph {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let nodes = cg.store().get_all_nodes().unwrap();
    let edges = nodes.iter().flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap()).collect();
    Graph { nodes, edges }
}

impl Graph {
    fn node(&self, id: &str) -> &Node {
        self.nodes.iter().find(|n| n.id == id).unwrap()
    }

    /// The queue-job edges out of the function named `from`.
    fn jobs_from(&self, from: &str) -> Vec<&Edge> {
        self.edges
            .iter()
            .filter(|e| self.node(&e.source).name == from)
            .filter(|e| meta(e, "synthesizedBy").as_deref() == Some("queue-job"))
            .collect()
    }
}

fn meta(edge: &Edge, key: &str) -> Option<String> {
    edge.metadata.as_ref()?.get(key)?.as_str().map(String::from)
}

const PACKAGE: (&str, &str) =
    ("package.json", r#"{"name":"api","dependencies":{"bullmq":"5","bull":"4","@nestjs/common":"10","@nestjs/bull":"10"}}"#);
const USERS: (&str, &str) = (
    "src/users.ts",
    "import { prisma } from './db'\nimport { emailQueue, reportQueue } from './queue'\nexport async function createUser(req, res) {\n  const user = await prisma.user.create({ data: req.body })\n  await emailQueue.add('welcome', { userId: user.id })\n  if (req.body.plan) {\n    await reportQueue.add('monthly', { userId: user.id })\n  }\n  res.status(201).json(user)\n}\n",
);
const DB: (&str, &str) = ("src/db.ts", "import { PrismaClient } from '@prisma/client'\nexport const prisma = new PrismaClient()\n");
const QUEUE: (&str, &str) =
    ("src/queue.ts", "import { Queue } from 'bullmq'\nexport const emailQueue = new Queue('email')\nexport const reportQueue = new Queue('reports')\n");
const PROCESSOR: (&str, &str) = (
    "src/email.processor.ts",
    "import { Processor, Process } from '@nestjs/bull'\n@Processor('email')\nexport class EmailProcessor {\n  constructor(private readonly mailer: MailerService) {}\n  @Process('welcome')\n  async sendWelcome(job) {\n    await this.mailer.sendMail({ to: job.data.email })\n  }\n}\n",
);
const WORKER: (&str, &str) = (
    "src/reports.worker.ts",
    "import { Worker } from 'bullmq'\nexport const reportWorker = new Worker('reports', async (job) => {\n  await buildReport(job.data)\n})\nexport async function buildReport(data) {\n  return data\n}\n",
);

#[test]
fn a_job_reaches_the_process_method_of_its_processor_class() {
    let g = index(&[PACKAGE, USERS, DB, QUEUE, PROCESSOR, WORKER]);
    let jobs = g.jobs_from("createUser");
    let welcome = jobs.iter().find(|e| meta(e, "event").as_deref() == Some("welcome")).expect("a welcome job edge");
    assert_eq!(g.node(&welcome.target).name, "sendWelcome");
    assert_eq!(welcome.line, Some(5));
    assert_eq!(meta(welcome, "callee").as_deref(), Some("emailQueue.add"));
    assert_eq!(meta(welcome, "queue").as_deref(), Some("email"));
    assert_eq!(meta(welcome, "registeredAt").as_deref(), Some("src/email.processor.ts:5"));
}

#[test]
fn a_job_reaches_the_worker_on_its_queue() {
    let g = index(&[PACKAGE, USERS, DB, QUEUE, PROCESSOR, WORKER]);
    let jobs = g.jobs_from("createUser");
    let monthly = jobs.iter().find(|e| meta(e, "event").as_deref() == Some("monthly")).expect("a monthly job edge");
    assert_eq!(g.node(&monthly.target).file_path, "src/reports.worker.ts");
    assert_eq!(meta(monthly, "queue").as_deref(), Some("reports"));
    assert_eq!(meta(monthly, "registeredAt").as_deref(), Some("src/reports.worker.ts:2"));
}

#[test]
fn a_bull_job_reaches_the_handler_its_queue_processes_it_with() {
    let audio = (
        "src/audio.ts",
        "import Queue from 'bull'\nexport const audioQueue = new Queue('audio')\nexport async function upload(file) {\n  await audioQueue.add('transcode', { file })\n}\nexport async function transcode(job) {\n  return job.data\n}\naudioQueue.process('transcode', transcode)\n",
    );
    let g = index(&[PACKAGE, audio]);
    let jobs = g.jobs_from("upload");
    let job = jobs.iter().find(|e| meta(e, "event").as_deref() == Some("transcode")).expect("a transcode job edge");
    assert_eq!(g.node(&job.target).name, "transcode");
    assert_eq!(meta(job, "queue").as_deref(), Some("audio"));
}
