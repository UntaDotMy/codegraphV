//! Authenticated loopback transport for a shared native engine. SQLite stays
//! on one owning thread; each client keeps its own retrieval emission state.
use crate::{
    handoff::{self, ExeWatch, Relay},
    session::Session,
    ToolHandler,
};
use codegraph_core::{directory, utils::FileLock};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
/// How long a proxy waits for a daemon to start or take over the project.
const DAEMON_READY_TIMEOUT: Duration = Duration::from_secs(10);
/// Shortest gap between two daemon starts while the lock is still held by another.
const DAEMON_RESPAWN_GAP: Duration = Duration::from_millis(250);
/// Hand-offs in a row with no request answered before a proxy gives up: a request that makes
/// every new daemon exit must not restart daemons forever.
const MAX_FRUITLESS_HANDOFFS: u32 = 3;
/// How often a daemon looks at its own binary for an upgrade.
const UPGRADE_POLL: Duration = Duration::from_secs(2);
/// How long an upgrade hand-off waits for full syncs still answering before it goes anyway.
const SYNC_DRAIN_CAP: Duration = Duration::from_secs(300);
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub project_path: String,
    pub version: String,
}
fn endpoint_path(root: &str) -> PathBuf {
    Path::new(&directory::get_code_graph_dir(root)).join("native-daemon.json")
}
/// Whether the endpoint file may be trusted as this user's daemon record.
/// @param path endpoint file inspected before its port or token is used.
#[cfg(unix)]
fn endpoint_trusted(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    // SAFETY: geteuid has no preconditions and only reads process state.
    meta.file_type().is_file() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o077 == 0
}
/// Whether the endpoint file may be trusted as this user's daemon record.
/// @param path endpoint file inspected before its port or token is used.
#[cfg(not(unix))]
fn endpoint_trusted(_path: &Path) -> bool {
    true
}
fn read_endpoint(root: &str) -> Option<Endpoint> {
    let path = endpoint_path(root);
    if !endpoint_trusted(&path) {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
/// HMAC-SHA256 of a message under a key, as lowercase hex.
/// @param key secret key bytes; @param message bytes being proved.
fn hmac_sha256(key: &[u8], message: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|byte| byte ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|byte| byte ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}
/// Proof a peer holds the daemon token, without the token crossing the wire.
/// @param token shared secret; @param label direction; @param nonce peer challenge.
fn auth_proof(token: &str, label: &str, nonce: &str) -> String {
    hmac_sha256(token.as_bytes(), format!("{label}:{nonce}").as_bytes())
}
/// A fresh 256-bit challenge or nonce, as lowercase hex.
/// @param none randomness comes from the operating system.
fn random_hex() -> io::Result<String> {
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|error| io::Error::other(error.to_string()))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}
/// Whether a challenge or nonce has the exact shape this protocol issues.
/// @param value candidate challenge or nonce received from a peer.
fn valid_nonce(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
/// Whether two proofs match, compared without an early exit on difference.
/// @param expected proof computed locally; @param given proof from the peer.
fn proof_matches(expected: &str, given: &str) -> bool {
    expected.len() == given.len()
        && expected.bytes().zip(given.bytes()).fold(0u8, |diff, (a, b)| diff | (a ^ b)) == 0
}
fn connect(endpoint: &Endpoint) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect_timeout(
        &SocketAddr::from(([127, 0, 0, 1], endpoint.port)),
        Duration::from_millis(500),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    // The daemon proves it holds the token before this client sends anything
    // worth reading: a planted endpoint or a squatter on a stale port gets a
    // random challenge only, never the token or a query (upstream 1.6.4).
    let challenge = random_hex()?;
    writeln!(
        stream,
        "{}",
        json!({"challenge":challenge,"version":env!("CARGO_PKG_VERSION")})
    )?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let reply: Value = serde_json::from_str(line.trim()).map_err(|_| auth_failed())?;
    let nonce = reply["nonce"].as_str().filter(|nonce| valid_nonce(nonce));
    let proven = reply["proof"]
        .as_str()
        .is_some_and(|proof| proof_matches(&auth_proof(&endpoint.token, "server", &challenge), proof));
    let Some(nonce) = nonce.filter(|_| proven) else {
        return Err(auth_failed());
    };
    writeln!(
        stream,
        "{}",
        json!({"proof":auth_proof(&endpoint.token, "client", nonce)})
    )?;
    line.clear();
    reader.read_line(&mut line)?;
    if line.trim() != "ok" {
        return Err(auth_failed());
    }
    stream.set_read_timeout(None)?;
    Ok(stream)
}
/// The one refusal every failed daemon identity proof ends in.
/// @param none the failure carries no detail a squatter could learn from.
fn auth_failed() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "Native daemon authentication failed")
}
pub fn status(root: &str) -> Option<Value> {
    let endpoint = read_endpoint(root)?;
    let mut stream = connect(&endpoint).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    writeln!(
        stream,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"daemon/status"})
    )
    .ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    serde_json::from_str::<Value>(&line)
        .ok()
        .and_then(|v| v.get("result").cloned())
}
pub fn stop(root: &str) -> Result<bool> {
    let Some(endpoint) = read_endpoint(root) else {
        return Ok(false);
    };
    let Ok(mut stream) = connect(&endpoint) else {
        return Ok(false);
    };
    writeln!(
        stream,
        "{}",
        json!({"jsonrpc":"2.0","id":1,"method":"daemon/stop"})
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    Ok(serde_json::from_str::<Value>(&line)?["result"]["stopped"] == true)
}
/// Hand `codegraphV sync` to the daemon serving `root`, when one is, so its watcher stays the
/// only writer and the command never fails on the lock that watcher holds (owner decision
/// 2026-12-09). Connects only; never starts a daemon. `Some` only for the daemon's own answer:
/// the result of a full sync that began after the request. An absent or stale endpoint, an older
/// daemon, any other reply and a closed connection give `None`, and the caller syncs itself.
/// There is no read timeout: the full sync can take minutes on a large project.
pub fn sync(root: &str) -> Option<Value> {
    let endpoint = read_endpoint(root)?;
    let mut stream = connect(&endpoint).ok()?;
    writeln!(stream, "{}", json!({"jsonrpc":"2.0","id":1,"method":"daemon/sync"})).ok()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).ok()?;
    let reply: Value = serde_json::from_str(&line).ok()?;
    if reply["id"] != 1 {
        return None;
    }
    let result = reply.get("result")?.get("sync")?;
    result.is_object().then(|| result.clone())
}
/// The id of a well-formed `daemon/sync` request, validated as `control_response` validates.
fn sync_request(line: &str) -> Option<Value> {
    let request: Value = serde_json::from_str(line).ok()?;
    let id = request.get("id")?.clone();
    let valid = request["jsonrpc"] == "2.0"
        && (id.is_string() || id.is_number())
        && request.get("params").is_none_or(|p| p.is_object() || p.is_null());
    (valid && request.get("method")? == "daemon/sync").then_some(id)
}
/// Answer a `daemon/sync` from the project's own watcher: it runs a full sync, and the reply
/// carries that sync's result once it ends. The wait runs on its own thread, so the event loop
/// keeps serving every other client. Nothing is opened for it: with the project not open and
/// watching here, this daemon writes nothing, so "method not found" sends the CLI to sync itself.
/// Whether an upgrade hand-off may go now, and since when full syncs still answering have held
/// it: not while one runs, unless one has for SYNC_DRAIN_CAP.
fn sync_lets_handoff(syncing: bool, held_since: Option<Instant>, now: Instant) -> (bool, Option<Instant>) {
    if !syncing {
        return (true, None);
    }
    let since = held_since.unwrap_or(now);
    (now.saturating_duration_since(since) >= SYNC_DRAIN_CAP, Some(since))
}

/// Answers a full-sync request from a thread of its own; `in_flight` counts those threads, so an
/// upgrade hand-off waits for them (they would be cut off mid-sync).
fn hand_off_sync(pool: &ToolHandler, root: &str, id: Value, client: &mut Client, in_flight: &Arc<std::sync::atomic::AtomicUsize>) {
    let ticket = pool.projects.get(root).and_then(|cg| cg.full_sync_ticket());
    let Some(ticket) = ticket else {
        let reply = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"No watched project to sync here"}});
        let _writing = client.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(client.stream, "{reply}");
        return;
    };
    let Ok(mut stream) = client.stream.try_clone() else {
        return;
    };
    let write_lock = client.write_lock.clone();
    struct InFlight(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for InFlight {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::Relaxed);
        }
    }
    in_flight.fetch_add(1, Ordering::Relaxed);
    let guard = InFlight(in_flight.clone());
    std::thread::spawn(move || {
        let _guard = guard;
        let reply = match ticket.wait() {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":{"sync":result}}),
            Err(message) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":message}}),
        };
        let _writing = write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = writeln!(stream, "{reply}");
    });
}
/// Windows gives a child every inheritable handle of its parent, so the daemon would get the
/// proxy's stdin/stdout pipes and hold the agent's pipes open after the proxy exits (BUG-89).
#[cfg(windows)]
fn keep_stdio_from_children() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    let handles = [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()];
    for handle in handles.into_iter().filter(|h| !h.is_null()) {
        // SAFETY: a handle this process owns; only its inherit flag changes.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

fn spawn_daemon(root: &str, executable: &Path) -> io::Result<Child> {
    #[cfg(windows)]
    keep_stdio_from_children();
    let mut command = Command::new(executable);
    command
        .args(["__daemon", "--path", root])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command.spawn()
}

/// Connect to the daemon that serves the project, starting `executable`'s when none is usable.
/// A daemon that leaves for an upgrade removes its endpoint before closing its clients, so the
/// endpoint found here is a live daemon or a crashed one's leftover. `Ok(None)`: a live daemon of
/// an older version holds the project outside a provable rollback state; it predates hand-offs
/// and keeps its lock, so the caller serves in-process. In a rollback state the older daemon is
/// the previous binary a rollback restored, and this proxy hands its session back to it.
fn open_daemon(root: &str, executable: &Path) -> Result<Option<TcpStream>> {
    let own = env!("CARGO_PKG_VERSION");
    let install_dir = executable.parent();
    let deadline = Instant::now() + DAEMON_READY_TIMEOUT;
    let mut child: Option<Child> = None;
    let mut spawned_at: Option<Instant> = None;
    let opened = loop {
        let endpoint_file = endpoint_path(root);
        if endpoint_file.exists() && !endpoint_trusted(&endpoint_file) {
            // Another user's record, a link, or a loose-mode file: this daemon
            // cannot prove it runs as this user, so serve in-process instead.
            break None;
        }
        if let Some(endpoint) = read_endpoint(root) {
            if handoff::proxy_uses_daemon_in_install(own, &endpoint.version, install_dir) {
                match connect(&endpoint) {
                    Ok(stream) => break Some(stream),
                    // An older rollback daemon that refuses authentication predates
                    // the rollback exception: spawning successors cannot change that,
                    // so stop instead of looping until the ready timeout.
                    Err(error)
                        if !handoff::proxy_uses_daemon(own, &endpoint.version)
                            && error.kind() == io::ErrorKind::PermissionDenied =>
                    {
                        break None;
                    }
                    Err(_) => {}
                }
            } else if codegraph_core::utils::is_process_alive(endpoint.pid) {
                break None;
            }
        }
        // Start a daemon, or another once ours lost the lock to a winner not yet published or
        // to a predecessor still leaving.
        let running = match child.as_mut() {
            Some(c) => c.try_wait()?.is_none(),
            None => false,
        };
        if !running && spawned_at.is_none_or(|at| at.elapsed() >= DAEMON_RESPAWN_GAP) {
            child = Some(spawn_daemon(root, executable)?);
            spawned_at = Some(Instant::now());
        }
        if Instant::now() >= deadline {
            return Err("Native daemon did not become ready".into());
        }
        std::thread::sleep(Duration::from_millis(40));
    };
    if let Some(mut child) = child {
        // Reap the helper when it eventually leaves, while this proxy lives.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(opened)
}

struct Link {
    relay: Relay,
    to_daemon: TcpStream,
    client_closed: bool,
}

/// Relay stdio to the project's daemon, preserving half-close: EOF from the client drains
/// responses before returning. When the daemon connection drops while the client is still
/// connected (the daemon left for an upgrade, or the link broke), the session is replayed on
/// whichever daemon now serves the project, on the same stdio connection.
/// Returns false, having read nothing, when an older daemon holds the project outside a
/// provable rollback state (serve in-process).
pub fn proxy(root: &str, executable: &Path) -> Result<bool> {
    let Some(stream) = open_daemon(root, executable)? else {
        return Ok(false);
    };
    let link = Arc::new(Mutex::new(Link { relay: Relay::new(), to_daemon: stream.try_clone()?, client_closed: false }));
    let input = link.clone();
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut line = String::new();
        loop {
            line.clear();
            if matches!(stdin.read_line(&mut line), Ok(0) | Err(_)) {
                break;
            }
            // Written under the lock, so a hand-off replays this line or it reaches the
            // successor, never both.
            let mut link = input.lock().unwrap();
            link.relay.from_client(&line);
            let _ = link.to_daemon.write_all(line.as_bytes());
        }
        let mut link = input.lock().unwrap();
        link.client_closed = true;
        let _ = link.to_daemon.shutdown(Shutdown::Write);
    });
    let mut from_daemon = BufReader::new(stream);
    let mut stdout = io::stdout().lock();
    let (mut fruitless, mut answered) = (0, 0);
    loop {
        let mut line = String::new();
        if from_daemon.read_line(&mut line).unwrap_or(0) > 0 {
            if link.lock().unwrap().relay.from_daemon(&line) {
                if let Err(error) = stdout.write_all(line.as_bytes()).and_then(|_| stdout.flush()) {
                    if crate::session::client_gone(&error) {
                        return Ok(true);
                    }
                    return Err(error.into());
                }
            }
            continue;
        }
        {
            let link = link.lock().unwrap();
            if link.client_closed {
                return Ok(true);
            }
            fruitless = if link.relay.answered() == answered { fruitless + 1 } else { 0 };
            answered = link.relay.answered();
        }
        if fruitless >= MAX_FRUITLESS_HANDOFFS {
            return Err("The CodeGraphV daemon keeps exiting before it answers; reconnect the MCP server.".into());
        }
        let Some(next) = open_daemon(root, executable)? else {
            return Err("An older CodeGraphV daemon took over this project; reconnect the MCP server.".into());
        };
        {
            let mut link = link.lock().unwrap();
            link.to_daemon = next.try_clone()?;
            for replayed in link.relay.replay() {
                writeln!(link.to_daemon, "{replayed}")?;
            }
            if link.client_closed {
                let _ = link.to_daemon.shutdown(Shutdown::Write);
            }
        }
        if let Err(error) = writeln!(stdout, "{}", handoff::TOOLS_CHANGED).and_then(|_| stdout.flush()) {
            if crate::session::client_gone(&error) {
                return Ok(true);
            }
            return Err(error.into());
        }
        from_daemon = BufReader::new(next);
    }
}
enum Event {
    Connected(usize, TcpStream, std::sync::Arc<std::sync::Mutex<()>>),
    Line(usize, crate::requests::RequestFrame),
    Closed(usize),
}
struct Client {
    session: Session,
    stream: TcpStream,
    write_lock: std::sync::Arc<std::sync::Mutex<()>>,
}
static NEXT_CLIENT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

// A full query queue must not park a reader: it still needs to receive ping/stop.
// Return an explicit retry response for requests; disconnect for notifications whose
// state changes cannot safely be dropped. Never silently discard a request.
fn overload_response(line: &str) -> Option<Value> {
    let request: Value = serde_json::from_str(line).ok()?;
    let id = request.get("id")?;
    Some(if request["method"] == "tools/call" {
        json!({"jsonrpc":"2.0","id":id,"result":{
            "content":[{"type":"text","text":"CodeGraphV is busy: the bounded request queue is full. Retry this request shortly."}]}})
    } else {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"CodeGraphV request queue full; retry shortly"}})
    })
}

/// Cheap protocol requests answered on the connection's own reader thread, so a long query in
/// the shared event loop never delays a ping, status or shutdown (A20). Returns the response
/// to write; `daemon/stop` also sets `quit`.
fn control_response(
    line: &str,
    root: &str,
    version: &str,
    clients: &std::sync::atomic::AtomicUsize,
    projects: &std::sync::atomic::AtomicUsize,
) -> Option<(String, bool)> {
    let request: Value = serde_json::from_str(line).ok()?;
    let id = request.get("id")?.clone();
    if request["jsonrpc"] != "2.0"
        || !(id.is_string() || id.is_number() || id.is_null())
        || request.get("params").is_some_and(|p| !p.is_object() && !p.is_null()) {
        return None;
    }
    match request.get("method")?.as_str()? {
        "ping" => Some((json!({"jsonrpc":"2.0","id":id,"result":{}}).to_string(), false)),
        "daemon/status" => Some((json!({"jsonrpc":"2.0","id":id,"result":{
            "pid": std::process::id(),
            "projectPath": root,
            "version": version,
            "clients": clients.load(Ordering::Relaxed),
            "projects": projects.load(Ordering::Relaxed),
        }}).to_string(), false)),
        // The reply is written before shutdown starts, so the caller always sees `stopped`.
        "daemon/stop" => Some((json!({"jsonrpc":"2.0","id":id,"result":{"stopped":true}}).to_string(), true)),
        _ => None,
    }
}

pub fn run(root: &str, stop: &AtomicBool, idle_timeout: Duration) -> Result<()> {
    let root = codegraph_types::paths::real_path(Path::new(root))?
        .to_string_lossy()
        .into_owned();
    if !directory::is_initialized(&root) {
        return Err("Project is not indexed".into());
    }
    let mut lock = FileLock::new(Path::new(&directory::get_code_graph_dir(&root)).join("native-daemon.lock"));
    lock.acquire()?;
    codegraph_installer::upgrade::check_for_update_in_background(env!("CARGO_PKG_VERSION"));
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let mut random = [0u8; 32];
    getrandom::fill(&mut random).map_err(|e| e.to_string())?;
    let token = random
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    let endpoint = Endpoint {
        pid: std::process::id(),
        port: listener.local_addr()?.port(),
        token: token.clone(),
        project_path: root.clone(),
        version: env!("CARGO_PKG_VERSION").into(),
    };
    let path = endpoint_path(&root);
    let encoded = serde_json::to_vec(&endpoint)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    // We hold the project-specific daemon lock, so a leftover endpoint is stale.
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    let mut file = options.open(&path)?;
    file.write_all(&encoded)?;
    file.sync_all()?;
    drop(file);
    struct Cleanup {
        path: PathBuf,
        token: String,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if std::fs::read(&self.path)
                .ok()
                .and_then(|s| serde_json::from_slice::<Endpoint>(&s).ok())
                .is_some_and(|e| e.token == self.token)
            {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
    let cleanup = Cleanup {
        path,
        token: token.clone(),
    };
    let (sender, receiver) = mpsc::sync_channel(crate::session::MAX_QUEUED_FRAMES);
    let connections = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let clients_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let projects_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let quit = Arc::new(AtomicBool::new(false));
    struct CountGuard(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for CountGuard {
        fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Relaxed); }
    }
    let mut clients = std::collections::HashMap::<usize, Client>::new();
    let mut pool = ToolHandler::new(Some(root.clone()), true);
    let mut idle = Instant::now();
    let mut binary = std::env::current_exe().ok().map(ExeWatch::new);
    // Beside this binary, where the installer keeps the verified marker and the
    // previous-binary records the rollback exception is judged against.
    let install_dir = binary
        .as_ref()
        .and_then(|watch| watch.path().parent().map(Path::to_path_buf));
    let mut next_upgrade_poll = Instant::now() + UPGRADE_POLL;
    let mut last_auto_upgrade_check: Option<Instant> = None;
    // Full syncs answered from threads of their own, and since when one has held up a hand-off.
    let syncs_in_flight = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut handoff_held_since: Option<Instant> = None;
    while !stop.load(Ordering::Relaxed) && !quit.load(Ordering::Relaxed) {
        // A connection flood must not keep the event loop in accept forever.
        for _ in 0..32 {
            let Ok((mut stream, _)) = listener.accept() else { break; };
            if connections.try_update(Ordering::Relaxed, Ordering::Relaxed,
                |n| (n < 32).then_some(n + 1)).is_err() { continue; }
            let connections = connections.clone();
            let clients_count = clients_count.clone();
            let projects_count = projects_count.clone();
            let quit = quit.clone();
            let root = root.clone();
            let sender = sender.clone();
            let token = token.clone();
            let install_dir = install_dir.clone();
            std::thread::spawn(move || {
                struct ConnectionGuard(Arc<std::sync::atomic::AtomicUsize>);
                impl Drop for ConnectionGuard {
                    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Relaxed); }
                }
                let _guard = ConnectionGuard(connections);
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let Ok(clone) = stream.try_clone() else {
                    return;
                };
                let mut reader = BufReader::new(clone);
                let mut auth = String::new();
                if reader.by_ref().take(4096).read_line(&mut auth).is_err() {
                    return;
                }
                let auth_value = serde_json::from_str::<Value>(&auth).ok();
                let version_ok = auth_value.as_ref().is_some_and(|v| {
                    handoff::daemon_accepts_client_in_install(
                        env!("CARGO_PKG_VERSION"),
                        v["version"].as_str().unwrap_or_default(),
                        install_dir.as_deref(),
                    )
                });
                // A current client proves token possession by challenge; the
                // plain token stays accepted for a rollback proxy only.
                let valid = version_ok
                    && auth_value.as_ref().is_some_and(|v| {
                        if v["token"] == token {
                            return true;
                        }
                        let Some(challenge) = v["challenge"].as_str().filter(|c| valid_nonce(c)) else {
                            return false;
                        };
                        let Ok(nonce) = random_hex() else { return false };
                        let proof = auth_proof(&token, "server", challenge);
                        if writeln!(stream, "{}", json!({"nonce":nonce,"proof":proof})).is_err() {
                            return false;
                        }
                        let mut reply = String::new();
                        if reader.by_ref().take(4096).read_line(&mut reply).is_err() {
                            return false;
                        }
                        serde_json::from_str::<Value>(&reply)
                            .ok()
                            .and_then(|r| r["proof"].as_str().map(str::to_owned))
                            .is_some_and(|given| proof_matches(&auth_proof(&token, "client", &nonce), &given))
                    });
                if !valid {
                    return;
                }
                if stream.write_all(b"ok\n").is_err() {
                    return;
                }
                // Windows keeps socket timeouts per handle: clear the auth timeout on the clone
                // this thread reads from too, or an idle client is dropped after 3 s (BUG-125).
                let _ = stream.set_read_timeout(None);
                let _ = reader.get_ref().set_read_timeout(None);
                let Ok(mut write_stream) = stream.try_clone() else {
                    return;
                };
                clients_count.fetch_add(1, Ordering::Relaxed);
                let _client_guard = CountGuard(clients_count.clone());
                let write_lock = std::sync::Arc::new(std::sync::Mutex::new(()));
                let pending = crate::requests::PendingRequests::default();
                let id = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
                if sender.try_send(Event::Connected(id, stream, write_lock.clone())).is_err() {
                    return;
                }
                loop {
                    match crate::session::read_frame(&mut reader) {
                        Ok(None) | Err(_) => break,
                        Ok(Some(line)) => {
                            if pending.cancel_notification(&line) { continue; }
                            // Cheap requests are answered here, never queued behind a query.
                            if let Some((reply, stop)) = control_response(
                                &line,
                                &root,
                                env!("CARGO_PKG_VERSION"),
                                &clients_count,
                                &projects_count,
                            ) {
                                let wrote = {
                                    let _writing = write_lock.lock().unwrap_or_else(|e| e.into_inner());
                                    writeln!(write_stream, "{reply}").is_ok()
                                };
                                if stop {
                                    quit.store(true, Ordering::Relaxed);
                                }
                                if !wrote || stop {
                                    break;
                                }
                                continue;
                            }
                            let frame = match pending.frame(line.clone()) {
                                Ok(frame) => frame,
                                Err(_) => {
                                    let Some(reply) = overload_response(&line) else { break; };
                                    let _writing = write_lock.lock().unwrap_or_else(|e| e.into_inner());
                                    if writeln!(write_stream, "{reply}").is_err() { break; }
                                    continue;
                                }
                            };
                            match sender.try_send(Event::Line(id, frame)) {
                                Ok(()) => {},
                                Err(mpsc::TrySendError::Disconnected(_)) => break,
                                Err(mpsc::TrySendError::Full(Event::Line(_, frame))) => {
                                    let Some(reply) = overload_response(&frame.line) else { break; };
                                    let _writing = write_lock.lock().unwrap_or_else(|e| e.into_inner());
                                    if writeln!(write_stream, "{reply}").is_err() { break; }
                                },
                                Err(mpsc::TrySendError::Full(_)) => unreachable!(),
                            }
                        }
                    }
                }
                pending.cancel_all();
                let _ = sender.send(Event::Closed(id));
            });
        }
        match receiver.recv_timeout(Duration::from_millis(25)) {
            Ok(Event::Connected(id, stream, write_lock)) => {
                // Sessions hosted here are handed to the new binary after an upgrade
                // when this daemon can see its binary being replaced, so only then may
                // the seamless upgrade be claimed and triggered for them.
                let session = Session::new(Some(root.clone()), true)
                    .with_restart_available(binary.is_some())
                    // The watch's path is the live install path the session's
                    // auto-upgrade trigger re-runs (never a fresh current_exe()).
                    .with_exe_path(binary.as_ref().map(|b| b.path().to_path_buf()));
                clients.insert(
                    id,
                    Client {
                        session,
                        stream,
                        write_lock,
                    },
                );
                projects_count.store(pool.open_project_count(), Ordering::Relaxed);
                idle = Instant::now();
            }
            Ok(Event::Closed(id)) => {
                clients.remove(&id);
                projects_count.store(pool.open_project_count(), Ordering::Relaxed);
                idle = Instant::now();
            }
            Ok(Event::Line(id, frame)) => {
                let Some(client) = clients.get_mut(&id) else {
                    continue;
                };
                let responses = if let Some(request_id) = sync_request(&frame.line) {
                    hand_off_sync(&pool, &root, request_id, client, &syncs_in_flight);
                    Vec::new()
                } else {
                    pool.swap_projects(&mut client.session.handler);
                    let responses = client.session.process_frame(&frame);
                    pool.swap_projects(&mut client.session.handler);
                    responses
                };
                let mut failed = false;
                let write_lock = client.write_lock.clone();
                for response in responses {
                    let _writing = write_lock.lock().unwrap_or_else(|e| e.into_inner());
                    if writeln!(client.stream, "{response}").is_err() {
                        failed = true;
                        break;
                    }
                }
                if failed || client.session.exiting {
                    let _ = client.stream.shutdown(Shutdown::Both);
                    clients.remove(&id);
                }
                projects_count.store(pool.open_project_count(), Ordering::Relaxed);
                idle = Instant::now();
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        // A project opened for a `projectPath` goes on its own idle deadline (#2087).
        if pool.next_release_due().is_some_and(|due| due <= Instant::now()) {
            pool.release_idle(Instant::now());
            projects_count.store(pool.open_project_count(), Ordering::Relaxed);
        }
        if clients.is_empty() && idle.elapsed() >= idle_timeout {
            break;
        }
        // Replaced by an upgrade: leave, and each client's proxy hands its session to the new
        // binary's daemon.
        if next_upgrade_poll <= Instant::now() {
            next_upgrade_poll = Instant::now() + UPGRADE_POLL;
            // Every other request is answered on this loop before the next poll; a full sync runs
            // on, so the hand-off waits for it (up to a cap: a stuck sync must not pin the old
            // binary forever).
            let (drained, held_since) =
                sync_lets_handoff(syncs_in_flight.load(Ordering::Relaxed) > 0, handoff_held_since, Instant::now());
            handoff_held_since = held_since;
            if drained && binary.as_mut().is_some_and(|b| b.poll(handoff::binary_runs)) {
                break;
            }
            // Idle moment: re-check the auto-upgrade trigger on its interval, so a
            // refreshed update cache is acted on without waiting for a new session's
            // initialize. The atomic attempt claim keeps this and every other
            // session's trigger to one spawn per tag per day.
            if last_auto_upgrade_check.is_none_or(|at| {
                at.elapsed()
                    >= codegraph_installer::upgrade::AUTO_UPGRADE_IDLE_CHECK_INTERVAL
            }) {
                last_auto_upgrade_check = Some(Instant::now());
                if codegraph_installer::upgrade::seamless_upgrade_available(
                    &|name: &str| std::env::var(name).ok(),
                    binary.is_some(),
                ) {
                    codegraph_installer::upgrade::maybe_auto_upgrade(
                        env!("CARGO_PKG_VERSION"),
                        binary.as_ref().map(|b| b.path()).unwrap_or(Path::new("")),
                    );
                }
            }
        }
    }
    // Free the project before the clients hear we left, so their successor can take it at once.
    drop(pool);
    drop(cleanup);
    drop(lock);
    for (_, client) in clients {
        let _ = client.stream.shutdown(Shutdown::Both);
    }
    Ok(())
}

#[cfg(test)]
mod control_tests {
    use super::*;

    #[test]
    fn a_running_full_sync_holds_an_upgrade_hand_off_up_to_the_cap() {
        let start = Instant::now();
        assert_eq!(sync_lets_handoff(false, None, start), (true, None), "nothing running: go");
        assert_eq!(sync_lets_handoff(true, None, start), (false, Some(start)), "a sync starts the hold");
        let later = start + SYNC_DRAIN_CAP - Duration::from_secs(1);
        assert_eq!(sync_lets_handoff(true, Some(start), later), (false, Some(start)), "still under the cap");
        let past = start + SYNC_DRAIN_CAP;
        assert_eq!(sync_lets_handoff(true, Some(start), past), (true, Some(start)), "a stuck sync does not pin the old binary");
        assert_eq!(sync_lets_handoff(false, Some(start), later), (true, None), "the sync ended: go, and the hold resets");
    }
    #[test]
    fn overload_is_retryable_and_does_not_silently_drop_notifications() {
        let reply = overload_response(r#"{"jsonrpc":"2.0","id":42,"method":"tools/call"}"#).unwrap();
        assert_eq!(reply["id"], 42);
        assert!(reply["result"]["isError"].is_null());
        assert!(reply["result"]["content"][0]["text"].as_str().unwrap().contains("Retry"));
        assert!(overload_response(r#"{"jsonrpc":"2.0","method":"notifications/roots/list_changed"}"#).is_none());
        let reply = overload_response(r#"{"jsonrpc":"2.0","id":"a","method":"initialize"}"#).unwrap();
        assert_eq!(reply["error"]["code"], -32000);
    }
    #[test]
    fn malformed_control_requests_cannot_stop_the_daemon() {
        let count = std::sync::atomic::AtomicUsize::new(1);
        for request in [
            json!({"id":1,"method":"daemon/stop"}),
            json!({"jsonrpc":"1.0","id":1,"method":"daemon/stop"}),
            json!({"jsonrpc":"2.0","id":{},"method":"daemon/stop"}),
            json!({"jsonrpc":"2.0","id":1,"method":"daemon/stop","params":[]}),
            json!({"jsonrpc":"2.0","method":"daemon/stop"}),
        ] {
            assert!(control_response(&request.to_string(), ".", "test", &count, &count).is_none());
        }
        for method in ["ping", "daemon/status", "daemon/stop"] {
            let (_, stopped) = control_response(&json!({"jsonrpc":"2.0","id":1,"method":method}).to_string(),
                ".", "test", &count, &count).unwrap();
            assert_eq!(stopped, method == "daemon/stop");
        }
    }

    #[test]
    fn hmac_sha256_matches_the_rfc_4231_vector() {
        assert_eq!(
            hmac_sha256(&[0x0b; 20], b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_ne!(auth_proof("token", "server", "aa"), auth_proof("token", "client", "aa"));
    }
    #[test]
    fn a_squatter_never_receives_the_token_or_a_query() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sent, received) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            sent.send(line).unwrap();
            // The old impersonation: answer "ok" to whatever arrived.
            let _ = writeln!(stream, "ok");
        });
        let endpoint = Endpoint {
            pid: 1,
            port,
            token: "squatter-must-not-learn-this".into(),
            project_path: ".".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        let error = connect(&endpoint).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let first_line = received.recv().unwrap();
        assert!(!first_line.contains("squatter-must-not-learn-this"), "{first_line}");
        assert!(first_line.contains("challenge"), "{first_line}");
    }
    #[cfg(unix)]
    #[test]
    fn an_endpoint_file_must_be_private_and_not_a_link() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join(".codegraphV");
        std::fs::create_dir_all(&data).unwrap();
        let endpoint = Endpoint {
            pid: 1,
            port: 9,
            token: "record".into(),
            project_path: dir.path().to_string_lossy().into_owned(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        let path = data.join("native-daemon.json");
        std::fs::write(&path, serde_json::to_vec(&endpoint).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let root = dir.path().to_str().unwrap();
        assert!(read_endpoint(root).is_some(), "a private record is trusted");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_endpoint(root).is_none(), "a loose-mode record is refused");
        std::fs::remove_file(&path).unwrap();
        let target = dir.path().join("elsewhere.json");
        std::fs::write(&target, serde_json::to_vec(&endpoint).unwrap()).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(read_endpoint(root).is_none(), "a linked record is refused");
    }
}
