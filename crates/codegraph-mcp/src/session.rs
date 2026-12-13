//! Lazy, newline-delimited MCP session. No engine is opened during initialize.
use crate::tools::{ToolHandler, INSTRUCTIONS, NO_INDEX_INSTRUCTIONS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
pub(crate) const MAX_FRAME_BYTES: usize = 1_048_576;
pub(crate) const MAX_QUEUED_FRAMES: usize = 32;

/// The handoff format version a resumed server accepts. A newer binary that changes
/// the format bumps this; an older binary that does not know `--resume-check` fails
/// the pre-check, so it never takes over a session it cannot resume.
pub const RESUME_FORMAT: u32 = 1;

/// How often the in-process fallback looks at its own binary for an upgrade
/// (matches the daemon's `UPGRADE_POLL`).
const UPGRADE_POLL: Duration = Duration::from_secs(2);
/// Grace period after an idle timeout before an exec: a request that arrives here
/// aborts the exec, so the request is answered, not lost.
const EXEC_GRACE: Duration = Duration::from_millis(100);

/// The session state a replacement binary needs to resume an in-process MCP session
/// without the client re-initializing. Saved to a handoff file before an exec
/// self-restart, loaded by the new binary's `--resume`. Projects are NOT carried:
/// the handler re-opens them on demand from the on-disk index, exactly as a fresh
/// session does.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResumeState {
    pub format: u32,
    /// The client's `initialize` params (rootUri/rootPath, capabilities).
    pub initialize_params: Value,
    /// Whether the session was started with an explicit `--path`.
    pub explicit_path: bool,
    /// The `--path` argument, when one was given.
    pub path: Option<String>,
    pub watch: bool,
    pub initialized: bool,
    pub roots_requested: bool,
    /// Raw input bytes the old reader had consumed from stdin but not yet
    /// framed when the exec fired: a partial line (no newline yet) that
    /// would otherwise die with the old process image. The successor seeds
    /// its reader with these bytes, so the line completes when the client
    /// sends the rest. Always a line tail, never a whole line: the
    /// drainable reader forwards every complete line the moment it reads
    /// it, so only an unterminated tail can be left over.
    #[serde(default)]
    pub pending_input: Vec<u8>,
}

impl ResumeState {
    /// Capture the state of a live session for a handoff.
    pub fn from_session(session: &Session) -> Self {
        ResumeState {
            format: RESUME_FORMAT,
            initialize_params: session.initialize_params.clone().unwrap_or(json!({})),
            explicit_path: session.explicit_path,
            path: session.cli_path.clone(),
            watch: session.handler.watch,
            initialized: session.initialized,
            roots_requested: session.roots_requested,
            // Drained by the exec attempt itself, not by the session: the
            // reader's leftover bytes are attached after the drain.
            pending_input: Vec::new(),
        }
    }
}

/// A unique handoff file for one exec attempt, in the OS temp dir.
pub fn resume_handoff_path() -> PathBuf {
    std::env::temp_dir().join(format!(
        "codegraphV-resume-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ))
}

/// Write a resume state atomically (temp file + rename) with mode 0600 on Unix,
/// so a torn write is never read as a handoff.
pub fn save_resume(state: &ResumeState, path: &Path) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let text = serde_json::to_string(state)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    {
        // The mode is set at creation (0600 on Unix), so the file is never
        // briefly world-readable, and set again before any content is
        // written: a tmp file left by an earlier crashed run may already
        // exist with wider permissions, and the creation mode only applies
        // to files OpenOptions itself creates. Either way the mode is 0600
        // before the first byte of content is written.
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let mut file = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Read and validate a resume state. Rejects garbage, a wrong format version, and
/// missing fields: a handoff the new binary cannot understand must never resume.
pub fn load_resume(path: &Path) -> Result<ResumeState, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let state: ResumeState = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if state.format != RESUME_FORMAT {
        return Err(format!(
            "unsupported resume format {} (this binary reads {})",
            state.format, RESUME_FORMAT
        ));
    }
    if !state.initialize_params.is_object() {
        return Err("resume state is missing initialize params".into());
    }
    // from_session only ever sets explicit_path beside a path, so a handoff
    // that claims one without the other is corrupt, not a session to restore.
    if state.explicit_path && state.path.is_none() {
        return Err("resume state claims an explicit --path but has none".into());
    }
    Ok(state)
}

/// Whether a handoff file is one this binary can resume from (the `--resume-check`
/// pre-check: load and validate, without serving).
pub fn validate_resume(path: &Path) -> Result<(), String> {
    load_resume(path).map(|_| ())
}

/// At most one sentinel byte beyond the limit is read, including for unterminated input.
pub(crate) fn read_frame(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    let size = reader.take((MAX_FRAME_BYTES + 1) as u64).read_line(&mut line)?;
    if size > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "MCP frame exceeds 1 MiB"));
    }
    Ok((size != 0).then_some(line))
}
pub const PROTOCOL_VERSION: &str = "2024-11-05";

/// A host may show this in place of `name`. The SVG is a data URI so the server carries its
/// identity without a network fetch (upstream f4c4dae9).
const SERVER_ICON: &str = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAzMiAzMiIgZmlsbD0ibm9uZSIgc3Ryb2tlPSIjMTYxNTBmIiBzdHJva2Utd2lkdGg9IjIiPjxyZWN0IHdpZHRoPSIzMiIgaGVpZ2h0PSIzMiIgcng9IjYiIGZpbGw9IiNmN2Y2ZjIiIHN0cm9rZT0ibm9uZSIvPjxsaW5lIHgxPSIxNiIgeTE9IjgiIHgyPSI4IiB5Mj0iMjMiLz48bGluZSB4MT0iMTYiIHkxPSI4IiB4Mj0iMjQiIHkyPSIyMyIvPjxsaW5lIHgxPSI4IiB5MT0iMjMiIHgyPSIyNCIgeTI9IjIzIi8+PGNpcmNsZSBjeD0iMTYiIGN5PSI4IiByPSIzLjQiIGZpbGw9IiMxNjE1MGYiLz48Y2lyY2xlIGN4PSI4IiBjeT0iMjMiIHI9IjMuNCIgZmlsbD0iI2Y3ZjZmMiIvPjxjaXJjbGUgY3g9IjI0IiBjeT0iMjMiIHI9IjMuNCIgZmlsbD0iI2Y3ZjZmMiIvPjwvc3ZnPg==";

fn server_info() -> Value {
    json!({
        "name": "codegraphV",
        "title": "CodeGraphV",
        "version": env!("CARGO_PKG_VERSION"),
        "icons": [{"src": SERVER_ICON, "mimeType": "image/svg+xml"}]
    })
}
pub struct Session {
    pub handler: ToolHandler,
    initialized: bool,
    roots_requested: bool,
    pub exiting: bool,
    explicit_path: bool,
    /// The `--path` argument the session was started with, when one was given.
    cli_path: Option<String>,
    /// The client's `initialize` params, kept so an exec self-restart can resume
    /// the session without the client re-initializing.
    initialize_params: Option<Value>,
    /// True when this session can actually restart into a replacement binary: hosted
    /// by a daemon that hands it over, or served by the in-process loop whose ExeWatch
    /// exec-restarts it. False until the hosting loop proves that path exists, so the
    /// seamless-upgrade claim and trigger never promise a swap nobody performs.
    restart_available: bool,
    /// The live install path of this binary, from the hosting loop's ExeWatch
    /// (captured at start): what the auto-upgrade trigger re-runs as
    /// `upgrade <tag>`. A fresh `current_exe()` at trigger time would point at the
    /// deleted inode after a replace-by-rename. None until the hosting loop
    /// supplies it; the trigger then claims nothing.
    exe_path: Option<PathBuf>,
}
impl Session {
    pub(crate) fn process_frame(&mut self, frame: &crate::requests::RequestFrame) -> Vec<Value> {
        if let Some(response) = frame.cancelled_response() { return vec![response]; }
        self.handler.cancellation = frame.token.clone();
        let responses = self.process(&frame.line);
        self.handler.cancellation = None;
        responses
    }
    pub fn new(path: Option<String>, watch: bool) -> Self {
        let explicit_path = path.is_some();
        Self {
            handler: ToolHandler::new(path.clone(), watch),
            initialized: false,
            roots_requested: false,
            exiting: false,
            explicit_path,
            cli_path: path,
            initialize_params: None,
            restart_available: false,
            exe_path: None,
        }
    }
    /// Rebuild a session from a resume handoff, so the new binary serves the same
    /// session the old one was serving: initialized, same default project, same
    /// roots state, no re-initialize from the client.
    pub fn restore(state: &ResumeState) -> Self {
        let mut session = Session::new(state.path.clone(), state.watch);
        // Take explicit_path from the handoff rather than re-deriving it
        // from path: the two are captured together by from_session and
        // load_resume rejects a handoff that disagrees, but restore must
        // not silently re-derive one from the other if that ever changes.
        session.explicit_path = state.explicit_path;
        session.initialized = state.initialized;
        session.roots_requested = state.roots_requested;
        session.initialize_params = Some(state.initialize_params.clone());
        session.apply_initialize_params(&state.initialize_params);
        session.handler.reset_session();
        session
    }
    /// Set the handler's default project from the client's initialize params
    /// (rootUri, then rootPath), unless the session was started with an explicit
    /// `--path`, which wins. Shared by the initialize handler and `restore`.
    fn apply_initialize_params(&mut self, params: &Value) {
        if self.explicit_path {
            return;
        }
        for key in ["rootUri", "rootPath"] {
            if let Some(path) = params[key].as_str().and_then(file_path) {
                self.handler.default_path = Some(path);
                break;
            }
        }
    }
    /// Record whether the hosting loop can restart this session into a replacement
    /// binary (see `restart_available`): the daemon passes its binary watch's
    /// presence, and the in-process serve loop sets it from its own ExeWatch.
    pub fn with_restart_available(mut self, available: bool) -> Self {
        self.restart_available = available;
        self
    }

    /// Whether this session can restart into a replacement binary.
    pub fn restart_available(&self) -> bool {
        self.restart_available
    }

    /// Record the live install path from the hosting loop's binary watch (see
    /// `exe_path`): the daemon passes its watch's path, and the in-process serve
    /// loop sets it from its own ExeWatch.
    pub fn with_exe_path(mut self, exe_path: Option<PathBuf>) -> Self {
        self.exe_path = exe_path;
        self
    }

    /// The live install path the auto-upgrade trigger re-runs, when known.
    pub fn exe_path(&self) -> Option<&Path> {
        self.exe_path.as_deref()
    }
    pub fn process(&mut self, line: &str) -> Vec<Value> {
        let request: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => return vec![error(Value::Null, -32700, "Parse error")],
        };
        if request["id"] == "codegraph-roots" && request.get("method").is_none() {
            if !self.explicit_path {
                self.adopt_roots(&request["result"]);
            }
            return vec![];
        }
        let id = request.get("id").cloned();
        let method = request["method"].as_str();
        if request["jsonrpc"] != "2.0"
            || method.is_none()
            || id
                .as_ref()
                .is_some_and(|id| !id.is_string() && !id.is_number() && !id.is_null())
        {
            return vec![error(id.unwrap_or(Value::Null), -32600, "Invalid Request")];
        }
        let method = method.unwrap();
        let params = request.get("params").cloned().unwrap_or(json!({}));
        if method == "exit" {
            self.exiting = true;
            return vec![];
        }
        if id.is_none() {
            if method == "notifications/roots/list_changed" && !self.explicit_path {
                self.roots_requested = true;
                return vec![
                    json!({"jsonrpc":"2.0","id":"codegraph-roots","method":"roots/list","params":{}}),
                ];
            }
            return vec![];
        }
        let id = id.unwrap();
        if !params.is_object() && !params.is_null() {
            return vec![error(id, -32602, "Invalid params")];
        }
        let result = match method {
            "initialize" => {
                self.initialized = true;
                self.handler.reset_session();
                self.initialize_params = Some(params.clone());
                self.apply_initialize_params(&params);
                // The seamless trigger needs the opt-in and a real restart path (the
                // daemon hand-off or this loop's exec self-restart); the claim in the
                // instructions additionally needs the known release to not be one a
                // rollback suppressed, because that tag will not auto-install.
                let env = |name: &str| std::env::var(name).ok();
                let seamless_trigger = codegraph_installer::upgrade::seamless_upgrade_available(
                    &env,
                    self.restart_available,
                );
                let seamless_claim = codegraph_installer::upgrade::seamless_upgrade_claim(
                    &env,
                    self.restart_available,
                    env!("CARGO_PKG_VERSION"),
                    codegraph_installer::upgrade::default_state_dir().as_deref(),
                    codegraph_installer::upgrade::now_ms(),
                );
                let result = json!({"protocolVersion":PROTOCOL_VERSION,"capabilities":{"tools":{"listChanged":true}},"serverInfo":server_info(),"instructions":codegraph_installer::upgrade::initialize_instructions(if self.handler.default_root().is_some(){INSTRUCTIONS}else{NO_INDEX_INSTRUCTIONS},codegraph_installer::upgrade::get_update_notice(env!("CARGO_PKG_VERSION")).as_deref(),seamless_claim)});
                if seamless_trigger {
                    // Initialize is an idle moment: a newer release the background check
                    // already found upgrades now, and the restart path hands the
                    // session to the new binary.
                    codegraph_installer::upgrade::maybe_auto_upgrade(
                        env!("CARGO_PKG_VERSION"),
                        self.exe_path.as_deref().unwrap_or(Path::new("")),
                    );
                }
                let mut messages = vec![response(id, result)];
                if !self.explicit_path && params["capabilities"].get("roots").is_some() {
                    self.roots_requested = true;
                    messages.push(json!({"jsonrpc":"2.0","id":"codegraph-roots","method":"roots/list","params":{}}));
                }
                return messages;
            }
            "ping" => json!({}),
            "tools/list" => json!({"tools":self.handler.list_tools()}),
            "tools/call" => {
                if !self.initialized {
                    return vec![error(id, -32002, "Server not initialized")];
                }
                let Some(name) = params["name"].as_str() else {
                    return vec![error(id, -32602, "Tool name must be a string")];
                };
                if !serde_json::from_str::<Vec<Value>>(crate::tools::TOOLS_JSON)
                    .unwrap()
                    .iter()
                    .any(|t| t["name"] == name)
                {
                    return vec![error(id, -32602, "Unknown tool")];
                }
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                if !args.is_object() {
                    return vec![error(id, -32602, "Tool arguments must be an object")];
                }
                serde_json::to_value(self.handler.call(name, &args)).unwrap()
            }
            "shutdown" => {
                self.exiting = true;
                Value::Null
            }
            _ => return vec![error(id, -32601, "Method not found")],
        };
        vec![response(id, result)]
    }
    fn adopt_roots(&mut self, result: &Value) {
        if let Some(roots) = result["roots"].as_array() {
            let paths: Vec<_> = roots
                .iter()
                .filter_map(|r| r["uri"].as_str().and_then(file_path))
                .collect();
            if let Some(path) = paths
                .iter()
                .find(|p| {
                    codegraph_core::directory::resolve_server_root(p, true)
                        .root
                        .is_some()
                })
                .or(paths.first())
            {
                self.handler.default_path = Some(path.clone());
            }
        }
        self.roots_requested = false;
    }
}
fn file_path(path: &str) -> Option<String> {
    if path.starts_with("file:") {
        url::Url::parse(path)
            .ok()?
            .to_file_path()
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
    } else if path.contains("://") {
        None
    } else {
        Some(path.into())
    }
}
fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
/// The host stopped reading our standard output. Treat it as a normal end of session so the
/// engine is dropped (releasing the writer lock) instead of the process failing on EPIPE.
pub(crate) fn client_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::NotConnected
    ) || matches!(error.raw_os_error(), Some(109 | 232 | 10054))
}

fn emit<W: Write>(writer: &mut W, response: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, response)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Serve newline-delimited requests from `reader`. Lines are read on their own thread, so a
/// project opened for a `projectPath` is released on its own idle deadline while the client is
/// quiet (#2087).
///
/// On Unix the production path is [`serve_stdio`], whose reader can be drained at exec time;
/// this generic form (used by tests, and on Windows) reads on a plain thread instead and
/// cannot recover bytes its reader has buffered but not forwarded.
pub fn serve<R: BufRead + Send + 'static, W: Write>(
    reader: R,
    writer: W,
    path: Option<String>,
    watch: bool,
) -> io::Result<()> {
    serve_with_session(reader, writer, Session::new(path, watch))
}

/// Serve with a session built by the caller: a fresh one, or one restored from a
/// resume handoff by a replacement binary after an exec self-restart.
pub fn serve_with_session<R: BufRead + Send + 'static, W: Write>(
    mut reader: R,
    writer: W,
    session: Session,
) -> io::Result<()> {
    let pending = crate::requests::PendingRequests::default();
    let (sender, lines) = std::sync::mpsc::sync_channel::<io::Result<crate::requests::RequestFrame>>(MAX_QUEUED_FRAMES);
    std::thread::spawn(move || {
        loop {
            match read_frame(&mut reader) {
                Ok(Some(line)) => {
                    if pending.cancel_notification(&line) { continue; }
                    let frame = match pending.frame(line) {
                        Ok(frame) => frame,
                        Err(error) => {
                            pending.cancel_all();
                            let _ = sender.send(Err(io::Error::new(io::ErrorKind::InvalidData, error)));
                            break;
                        }
                    };
                    match sender.try_send(Ok(frame)) {
                        Ok(()) => {},
                        Err(std::sync::mpsc::TrySendError::Disconnected(_)) => break,
                        Err(std::sync::mpsc::TrySendError::Full(_)) => {
                            pending.cancel_all();
                            let _ = sender.send(Err(io::Error::new(io::ErrorKind::InvalidData, "MCP request queue full; reconnect and retry")));
                            break;
                        }
                    }
                },
                Ok(None) => break,
                Err(error) => { pending.cancel_all(); let _ = sender.send(Err(error)); break; }
            }
        }
    });
    serve_loop(writer, session, lines, None)
}

/// Serve a session on the process's own stdin/stdout (Unix), with a reader
/// that can be drained at exec time (see [`LinePump`]). `prefix` seeds the
/// reader's line buffer: bytes a previous process consumed but never framed
/// (a handoff's `pending_input`, or a drained tail after an aborted exec
/// attempt). The production entry point; `serve`/`serve_with_session` are
/// the generic form for tests and for Windows, where this reader is not
/// available.
#[cfg(unix)]
pub fn serve_stdio<W: Write>(
    writer: W,
    session: Session,
    prefix: Vec<u8>,
) -> io::Result<()> {
    use std::os::unix::io::{AsFd, AsRawFd};
    let fd = std::io::stdin().as_fd().as_raw_fd();
    let pending = crate::requests::PendingRequests::default();
    let (sender, lines) = std::sync::mpsc::sync_channel::<io::Result<crate::requests::RequestFrame>>(MAX_QUEUED_FRAMES);
    let mut pump = LinePump::new(fd, sender, pending);
    pump.start(prefix);
    serve_loop(writer, session, lines, Some(&mut pump))
}

/// The serve loop shared by [`serve_with_session`] and [`serve_stdio`]:
/// answer frames until the client goes away or the session exits, and at
/// each idle moment try the exec self-restart. `pump` is the drainable
/// reader when one is in use; it is None for the generic reader thread,
/// whose buffered bytes cannot be recovered (its exec attempts carry no
/// pending_input).
fn serve_loop<W: Write>(
    mut writer: W,
    mut session: Session,
    lines: std::sync::mpsc::Receiver<io::Result<crate::requests::RequestFrame>>,
    mut pump: Option<&mut dyn PumpDrain>,
) -> io::Result<()> {
    codegraph_installer::upgrade::check_for_update_in_background(env!("CARGO_PKG_VERSION"));
    // Watch this binary for a replacement: when a verified install (or a rebuild)
    // replaces it, the session execs into the new binary instead of serving the
    // old one until the session ends. Same gate as the daemon's ExeWatch.
    let mut exe_watch = std::env::current_exe().ok().map(crate::handoff::ExeWatch::new);
    // The exec self-restart below is this session's restart path: only with a watch
    // on the binary may it claim or trigger the seamless upgrade.
    session.restart_available = exe_watch.is_some();
    // The watch's path, captured before any replacement, is the live install path
    // the auto-upgrade trigger re-runs (never a fresh current_exe()).
    session.exe_path = exe_watch.as_ref().map(|w| w.path().to_path_buf());
    let mut last_auto_upgrade_check: Option<std::time::Instant> = None;
    loop {
        // Bound the wait so the upgrade poll runs every UPGRADE_POLL even when no
        // project release is due (the old code blocked forever in recv() then).
        let now = std::time::Instant::now();
        let wait = match session.handler.next_release_due() {
            Some(due) => due.saturating_duration_since(now).min(UPGRADE_POLL),
            None => UPGRADE_POLL,
        };
        let next = lines.recv_timeout(wait);
        let frame = match next {
            Ok(line) => line?,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // The drainable reader signals EOF with a flag, not by
                // dropping the channel (its sender is kept across
                // restarts): a closed stdin ends the session here, after
                // any frames already queued have been answered.
                if pump.as_ref().is_some_and(|p| p.at_eof()) {
                    break;
                }
                session.handler.release_idle(std::time::Instant::now());
                // Idle moment, no request in flight: if the binary was replaced by
                // one that runs, exec into it. A request that arrives while the
                // exec is prepared aborts it and is answered, not lost.
                let fired = exe_watch.as_mut().is_some_and(|w| w.poll(crate::handoff::binary_runs));
                if !fired
                    && last_auto_upgrade_check.is_none_or(|at| {
                        at.elapsed()
                            >= codegraph_installer::upgrade::AUTO_UPGRADE_IDLE_CHECK_INTERVAL
                    })
                {
                    // Idle moment: re-check the auto-upgrade trigger on its interval,
                    // so a refreshed update cache is acted on without waiting for a
                    // new initialize. The atomic attempt claim keeps this, the
                    // daemon's check and every initialize to one spawn per tag per
                    // day, and a suppressed tag never spawns at all.
                    last_auto_upgrade_check = Some(std::time::Instant::now());
                    if codegraph_installer::upgrade::seamless_upgrade_available(
                        &|name: &str| std::env::var(name).ok(),
                        session.restart_available,
                    ) {
                        codegraph_installer::upgrade::maybe_auto_upgrade(
                            env!("CARGO_PKG_VERSION"),
                            exe_watch
                                .as_ref()
                                .map(|w| w.path())
                                .unwrap_or(Path::new("")),
                        );
                    }
                }
                if fired {
                    // The replacement's path, from the watch built at start: a fresh
                    // current_exe() now points at the deleted inode (" (deleted)").
                    if let Some(exe) = exe_watch.as_ref().map(|w| w.path().to_path_buf()) {
                        match try_exec_upgrade(&lines, &session, &exe, &mut pump) {
                            ExecAttempt::Aborted => {}
                            ExecAttempt::Failed => {
                                // A replacement that can never take over
                                // (a downgrade predating --resume-check, a
                                // binary that cannot exec) is not retried
                                // until the binary or the marker changes.
                                if let Some(w) = exe_watch.as_mut() {
                                    w.reject_accepted();
                                }
                            }
                            ExecAttempt::Frame(frame) => {
                                if process_one_frame(&mut session, &mut writer, frame?)? {
                                    break;
                                }
                            }
                        }
                    }
                }
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if process_one_frame(&mut session, &mut writer, frame)? {
            break;
        }
    }
    Ok(())
}

/// What a drainable stdin reader offers the serve loop at exec time.
/// Implemented by [`LinePump`] on Unix; the generic reader thread has no
/// implementation, so its exec attempts pass None instead.
trait PumpDrain {
    /// Stop the reader and return the bytes it consumed but never framed.
    fn stop_and_drain(&mut self) -> Vec<u8>;
    /// Start the reader again after a drain, seeded with the drained bytes.
    fn restart(&mut self, prefix: Vec<u8>);
    /// True once stdin has ended (EOF or an unreadable fd).
    fn at_eof(&self) -> bool;
}

/// What the reader thread hands back when it stops: the bytes it had
/// consumed from stdin but never framed (a partial line tail), and whether
/// it stopped because stdin ended rather than because it was asked to.
#[cfg(unix)]
struct PumpDone {
    leftover: Vec<u8>,
    at_eof: bool,
}

/// The stdin reader for [`serve_stdio`]: a thread that polls fd 0 with a
/// short timeout instead of blocking in `read_line`, so it can be stopped
/// on demand and hand back every byte it consumed but never forwarded.
///
/// The old reader thread did `read_line` on a `BufReader<Stdin>`, whose
/// 8 KB userspace buffer could hold whole pipelined lines while the main
/// thread saw an empty channel: invisible to every exec abort check, those
/// lines died with the old process image on exec. This pump instead reads
/// raw chunks off the fd (no userspace buffering anywhere: the fd is read
/// with `libc::read`, never through `Stdin`'s own buffer) and forwards
/// every complete line the moment it is read, so the only bytes it can
/// hold at drain time are a partial line tail, which the drain returns.
///
/// The pump borrows its fd and never closes it: fd 0 belongs to the
/// process (or, in tests, to a socket the test owns).
#[cfg(unix)]
pub(crate) struct LinePump {
    fd: std::os::unix::io::RawFd,
    /// A sender for the frames channel, kept so the channel stays open
    /// across pump restarts (the running thread holds its own clone).
    spare: std::sync::mpsc::SyncSender<io::Result<crate::requests::RequestFrame>>,
    pending: crate::requests::PendingRequests,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    eof: std::sync::Arc<std::sync::atomic::AtomicBool>,
    done: Option<std::sync::mpsc::Receiver<PumpDone>>,
    running: bool,
}

#[cfg(unix)]
impl LinePump {
    pub(crate) fn new(
        fd: std::os::unix::io::RawFd,
        spare: std::sync::mpsc::SyncSender<io::Result<crate::requests::RequestFrame>>,
        pending: crate::requests::PendingRequests,
    ) -> Self {
        Self {
            fd,
            spare,
            pending,
            stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            eof: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            done: None,
            running: false,
        }
    }

    /// Spawn the reader thread, seeding its line buffer with `prefix`
    /// (bytes a previous pump consumed but never framed, or a handoff's
    /// `pending_input`). Complete lines in the prefix are framed and sent
    /// at once, in order, before any newly read input; a trailing partial
    /// line stays buffered until the client sends the rest of it. A later
    /// complete line is framed on its own and does not swallow the tail:
    /// the tail only glues to bytes that finish it into a whole JSON text
    /// (see `pump_run`).
    pub(crate) fn start(&mut self, prefix: Vec<u8>) {
        use std::sync::atomic::Ordering;
        if self.running {
            return;
        }
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        self.done = Some(done_rx);
        self.stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sender = self.spare.clone();
        let pending = self.pending.clone();
        let stop = self.stop.clone();
        let eof = self.eof.clone();
        let fd = self.fd;
        match std::thread::Builder::new()
            .name("codegraphV-stdin-pump".into())
            .spawn(move || {
                let done = pump_run(fd, &sender, &pending, prefix, &stop, &eof);
                let _ = done_tx.send(done);
            }) {
            Ok(_) => self.running = true,
            Err(_) => {
                self.done = None;
                // No reader thread: nothing will ever arrive on the
                // channel, and the serve loop would spin on timeouts
                // forever without ever seeing EOF. Signal EOF so it ends
                // the session instead of spinning.
                self.eof.store(true, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(unix)]
impl PumpDrain for LinePump {
    /// Ask the reader thread to stop and wait for its leftover bytes: the
    /// partial line it had consumed but not yet framed. Empty when the
    /// thread already ended or never started. On timeout the thread is
    /// left running (it will exit on its own once it notices the flag)
    /// and a later call retries the wait; `restart` stays a no-op until
    /// the thread has actually handed back, so two threads never read
    /// the same fd.
    fn stop_and_drain(&mut self) -> Vec<u8> {
        use std::sync::atomic::Ordering;
        self.stop.store(true, Ordering::Relaxed);
        let Some(done_rx) = self.done.as_ref() else {
            return Vec::new();
        };
        match done_rx.recv_timeout(PUMP_DRAIN_TIMEOUT) {
            Ok(done) => {
                self.running = false;
                self.done = None;
                done.leftover
            }
            Err(_) => Vec::new(),
        }
    }

    /// Spawn the reader thread again after a drain, seeding it with the
    /// drained bytes. No-op while a thread is still running, and no-op
    /// once stdin has ended: there is nothing left to read.
    fn restart(&mut self, prefix: Vec<u8>) {
        use std::sync::atomic::Ordering;
        if self.running || self.eof.load(Ordering::Relaxed) {
            return;
        }
        self.start(prefix);
    }

    /// True once stdin has ended (EOF or an unreadable fd). The serve
    /// loop checks this on each idle timeout, because the channel itself
    /// never disconnects while the pump's spare sender is held.
    fn at_eof(&self) -> bool {
        use std::sync::atomic::Ordering;
        self.eof.load(Ordering::Relaxed)
    }
}

/// How long the reader thread waits in `poll` between checks of its stop
/// flag: the drain at exec time never waits longer than this plus one read.
#[cfg(unix)]
const PUMP_POLL_TIMEOUT_MS: i32 = 50;
/// How long the main thread waits for the reader thread to hand back its
/// leftover bytes at exec time. The reader only ever blocks in `poll` for
/// `PUMP_POLL_TIMEOUT_MS`, so this is generous; on timeout the exec
/// proceeds with whatever was captured (possibly nothing) rather than
/// stalling the session.
#[cfg(unix)]
const PUMP_DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// The reader thread body: poll fd 0, read what is ready, frame complete
/// lines at once. Never blocks in a read while holding bytes: `poll` says
/// data is ready before every `read`, and each chunk is fully framed
/// before the next poll, so at any moment the only unforwarded bytes are
/// the partial line tail in `buf`. A carried tail only glues to a new
/// chunk when the bytes that finish it make a whole JSON text: a genuine
/// continuation glues, but a fresh complete line that merely follows the
/// tail is framed on its own, so a seeded tail is never swallowed into
/// the next line and lost from the drain. Once a tail is proven orphaned
/// by such a fresh line it is kept in a separate buffer from the live
/// line, so a later chunk completing the live line is glue-probed against
/// the live line only; the drain returns orphan then live, in stream order.
#[cfg(unix)]
fn pump_run(
    fd: std::os::unix::io::RawFd,
    sender: &std::sync::mpsc::SyncSender<io::Result<crate::requests::RequestFrame>>,
    pending: &crate::requests::PendingRequests,
    prefix: Vec<u8>,
    stop: &std::sync::Arc<std::sync::atomic::AtomicBool>,
    eof: &std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> PumpDone {
    use std::sync::atomic::Ordering;
    // A tail proven orphaned by a fresh complete line (it can never be
    // finished by later bytes, which belong to later lines) is kept apart
    // from the live line buffer: gluing them would corrupt a later split
    // line, and the drain must return orphan then live, in stream order.
    let mut orphan: Vec<u8> = Vec::new();
    let mut buf: Vec<u8> = prefix;
    // A handoff's pending_input (or a drained tail) may already hold
    // whole lines: frame them before reading anything new, in order.
    if flush_lines(&mut buf, sender, pending).is_err() {
        return PumpDone {
            leftover: join_leftover(orphan, &buf),
            at_eof: false,
        };
    }
    let mut scratch = vec![0u8; 16384];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let ready = unsafe { libc::poll(&mut pfd, 1, PUMP_POLL_TIMEOUT_MS) };
        if ready < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            eof.store(true, Ordering::Relaxed);
            break;
        }
        if ready == 0 {
            continue; // timeout: re-check the stop flag
        }
        if pfd.revents & libc::POLLNVAL != 0 {
            eof.store(true, Ordering::Relaxed);
            break;
        }
        if pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) == 0 {
            continue;
        }
        let n = unsafe {
            libc::read(fd, scratch.as_mut_ptr() as *mut libc::c_void, scratch.len())
        };
        if n < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            eof.store(true, Ordering::Relaxed);
            break;
        }
        if n == 0 {
            eof.store(true, Ordering::Relaxed);
            break;
        }
        let chunk = &scratch[..n as usize];
        // A carried partial tail (seeded, or left by the previous read)
        // is the start of the next line only when the bytes that finish
        // it make a whole JSON text. A genuine continuation glues; a
        // fresh complete line does not. Without this, a seeded tail such
        // as `tail` would be swallowed into the next line read off the fd
        // and the drain would come back empty although the tail was never
        // a line of its own. The probe runs against the live buffer only:
        // a tail already proven orphaned lives in `orphan` and is never
        // glued to anything.
        if !buf.is_empty()
            && chunk.iter().position(|b| *b == b'\n').is_some_and(|rel| {
                let mut glued = buf.clone();
                glued.extend_from_slice(&chunk[..rel + 1]);
                !glued_is_json(&glued)
            })
        {
            // The chunk's first line is a new line, not the tail's
            // continuation: the tail is orphaned, no later bytes can ever
            // finish it. An orphaned tail that is not valid UTF-8 errors
            // now, as the parent code errored when the merged line was
            // validated, instead of lingering across restarts. This runs
            // before the chunk's lines are framed, as the parent code
            // forwarded nothing from that chunk either.
            if std::str::from_utf8(&buf).is_err() {
                pending.cancel_all();
                let _ = sender.try_send(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP frame is not valid UTF-8",
                )));
                let mut leftover = join_leftover(orphan, &buf);
                leftover.extend_from_slice(chunk);
                return PumpDone { leftover, at_eof: false };
            }
            // Frame the chunk's lines on their own and keep the tail
            // carried, in its own buffer.
            let mut chunk_buf = chunk.to_vec();
            if flush_lines(&mut chunk_buf, sender, pending).is_err() {
                let mut leftover = join_leftover(orphan, &buf);
                leftover.extend_from_slice(&chunk_buf);
                return PumpDone { leftover, at_eof: false };
            }
            // What is left of the chunk is its own partial tail, a new
            // partial line: it becomes the live buffer, and the orphaned
            // tail stays separate, so a later chunk completing the live
            // line is glue-probed against the live line only.
            orphan.append(&mut buf);
            buf = chunk_buf;
            // The tail check flush_lines would have run on a merged
            // buffer: orphaned plus live bytes already longer than the
            // limit can never become a valid frame.
            if orphan.len() + buf.len() > MAX_FRAME_BYTES {
                pending.cancel_all();
                let _ = sender.try_send(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP frame exceeds 1 MiB",
                )));
                return PumpDone {
                    leftover: join_leftover(orphan, &buf),
                    at_eof: false,
                };
            }
            continue;
        }
        buf.extend_from_slice(chunk);
        if flush_lines(&mut buf, sender, pending).is_err() {
            return PumpDone {
                leftover: join_leftover(orphan, &buf),
                at_eof: false,
            };
        }
    }
    PumpDone {
        leftover: join_leftover(orphan, &buf),
        at_eof: eof.load(Ordering::Relaxed),
    }
}

/// True when `bytes` are one whole JSON text (a complete JSON-RPC line,
/// trailing newline included). Tells a carried partial tail's genuine
/// continuation from a fresh complete line that merely follows it.
#[cfg(unix)]
fn glued_is_json(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes)
        .is_ok_and(|text| serde_json::from_str::<serde_json::Value>(text).is_ok())
}

/// Join an orphaned tail and the live line buffer in stream order for the
/// drain: the orphan came first, the live line after it.
#[cfg(unix)]
fn join_leftover(mut orphan: Vec<u8>, live: &[u8]) -> Vec<u8> {
    orphan.extend_from_slice(live);
    orphan
}

/// Frame every complete line in `buf` and send it, in order, leaving only
/// a partial tail behind. The framing mirrors the old reader thread
/// (cancellation swallowing, `PendingRequests::frame`, the 32-frame queue
/// and its full-queue error) and the 1 MiB frame limit mirrors
/// `read_frame`: a line longer than the limit, or a tail already longer
/// than the limit with no newline in sight, is an error, reported on the
/// channel the same way. Returns Err after reporting; the caller stops.
/// Every send here is `try_send`, never a blocking `send`: the error paths
/// can run while the serve loop is blocked in `stop_and_drain` (not
/// consuming), so a blocking error report into a full queue would stall
/// the drain past its 10 s timeout and lose the tail. A report dropped
/// because the queue is full or disconnected is acceptable: the pump still
/// stops promptly and hands the tail back.
#[cfg(unix)]
fn flush_lines(
    buf: &mut Vec<u8>,
    sender: &std::sync::mpsc::SyncSender<io::Result<crate::requests::RequestFrame>>,
    pending: &crate::requests::PendingRequests,
) -> Result<(), ()> {
    let mut start = 0;
    while let Some(rel) = buf[start..].iter().position(|b| *b == b'\n') {
        let line_end = start + rel + 1;
        if line_end - start > MAX_FRAME_BYTES {
            pending.cancel_all();
            let _ = sender.try_send(Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "MCP frame exceeds 1 MiB",
            )));
            return Err(());
        }
        let line = match String::from_utf8(buf[start..line_end].to_vec()) {
            Ok(line) => line,
            Err(_) => {
                pending.cancel_all();
                let _ = sender.try_send(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP frame is not valid UTF-8",
                )));
                return Err(());
            }
        };
        start = line_end;
        if pending.cancel_notification(&line) {
            continue;
        }
        let frame = match pending.frame(line) {
            Ok(frame) => frame,
            Err(error) => {
                pending.cancel_all();
                let _ = sender.try_send(Err(io::Error::new(io::ErrorKind::InvalidData, error)));
                return Err(());
            }
        };
        match sender.try_send(Ok(frame)) {
            Ok(()) => {}
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => return Err(()),
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                pending.cancel_all();
                let _ = sender.try_send(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "MCP request queue full; reconnect and retry",
                )));
                return Err(());
            }
        }
    }
    buf.drain(..start);
    // No newline left: a tail already longer than the limit can never
    // become a valid frame, however much more of it arrives.
    if buf.len() > MAX_FRAME_BYTES {
        pending.cancel_all();
        let _ = sender.try_send(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MCP frame exceeds 1 MiB",
        )));
        return Err(());
    }
    Ok(())
}

/// Process one received frame and emit its responses. Returns Ok(true) when the
/// session should end (the client went away, or the session is exiting).
fn process_one_frame<W: Write>(
    session: &mut Session,
    writer: &mut W,
    frame: crate::requests::RequestFrame,
) -> io::Result<bool> {
    if frame.line.trim().is_empty() {
        return Ok(false);
    }
    for response in session.process_frame(&frame) {
        if let Err(error) = emit(writer, &response) {
            if client_gone(&error) {
                return Ok(true);
            }
            return Err(error);
        }
    }
    Ok(session.exiting)
}

/// The outcome of one exec attempt.
enum ExecAttempt {
    /// Aborted (the session is ending); keep serving.
    Aborted,
    /// A request arrived while preparing; the caller must answer it.
    Frame(io::Result<crate::requests::RequestFrame>),
    /// Aborted by a deterministic failure (the handoff could not be saved,
    /// the pre-check failed, or the exec itself failed): the caller must
    /// latch the replacement as rejected, so it is not retried every poll
    /// for the rest of the session. Never returned for an arriving request:
    /// that abort is transient and retries at the next idle moment.
    Failed,
}

/// Attempt an exec self-restart into the replacement binary ExeWatch just accepted.
/// Only called at an idle moment (no request in flight, channel empty). A request
/// that arrives during the attempt aborts it and is returned for answering, so no
/// request is ever lost to the swap.
///
/// The reader keeps running through the handoff save and the pre-check, so a
/// request that arrives in that window is framed and caught by the final
/// check, answered by the old process. It is stopped and drained only just
/// before the exec, and the handoff is re-saved with the drained tail, so
/// bytes it consumed but never framed travel in `pending_input` and the
/// successor completes them. (The re-saved file is technically unvalidated
/// by `--resume-check`, but only the `pending_input` bytes change and
/// `load_resume` validates the rest.) Bytes that arrive after the drain stay
/// in the kernel pipe buffer (nobody is reading stdin any more) and the
/// successor reads them from the same stdin fd. If the attempt aborts after
/// the drain, the reader is restarted with the drained bytes as its prefix,
/// so on the abort path the bytes are delayed, not lost. One exception to
/// delayed-not-lost: if the drain itself times out, `stop_and_drain`
/// returns empty and leaves the reader thread running, and the exec still
/// proceeds; the old image then dies with that thread and whatever partial
/// line it had consumed but never framed, so that tail is lost, not
/// delayed. That is near-unreachable in practice: the reader only ever
/// blocks in `poll` for 50 ms, so it notices the stop flag within ~50 ms
/// plus one read, against a 10 s drain timeout. One known narrowing:
/// a `notifications/cancelled` the old reader already swallowed while its
/// `tools/call` is still in flight across the exec is not carried over, so
/// the successor runs that call instead of short-circuiting it; the call is
/// still answered exactly once.
fn try_exec_upgrade(
    lines: &std::sync::mpsc::Receiver<io::Result<crate::requests::RequestFrame>>,
    session: &Session,
    exe: &Path,
    pump: &mut Option<&mut dyn PumpDrain>,
) -> ExecAttempt {
    // Grace double-check: the reader thread may have read a line just as the idle
    // timeout fired. If a frame arrives here, answer it instead of execing.
    match lines.recv_timeout(EXEC_GRACE) {
        Ok(frame) => return ExecAttempt::Frame(frame),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return ExecAttempt::Aborted,
    }
    // Save the handoff while the reader is still running: a request that
    // arrives during the save or the pre-check is framed by the pump and
    // caught by the final check below, answered by the old process.
    // Draining first would deafen the attempt for the whole pre-check (up
    // to the 10 s probe timeout): arrivals would sit unread in the kernel
    // buffer, the final check would see nothing, and the exec would proceed
    // under a request the old process never answered.
    let handoff = resume_handoff_path();
    let mut state = ResumeState::from_session(session);
    if save_resume(&state, &handoff).is_err() {
        return ExecAttempt::Failed;
    }
    // Pre-check the replacement: it must run and accept this handoff. A binary
    // that predates --resume-check fails here and never takes over a session it
    // cannot resume. `exe` is the watch's path from before the replace, not a
    // fresh current_exe() (that points at the deleted inode after a rename).
    if !resume_check_runs(exe, &handoff) {
        let _ = std::fs::remove_file(&handoff);
        return ExecAttempt::Failed;
    }
    // Final check: a request that arrived during save/pre-check aborts the exec.
    match lines.try_recv() {
        Ok(frame) => {
            let _ = std::fs::remove_file(&handoff);
            return ExecAttempt::Frame(frame);
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {}
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            let _ = std::fs::remove_file(&handoff);
            return ExecAttempt::Aborted;
        }
    }
    // Only now stop the reader and take its leftover bytes: everything it
    // consumed but never framed. A frame the pump forwarded after the final
    // check is still in the channel, so check once more before execing, or
    // it dies with the old process image.
    let leftover = pump
        .as_mut()
        .map(|p| p.stop_and_drain())
        .unwrap_or_default();
    let restart = |pump: &mut Option<&mut dyn PumpDrain>, leftover: Vec<u8>| {
        if let Some(p) = pump.as_mut() {
            p.restart(leftover);
        }
    };
    match lines.try_recv() {
        Ok(frame) => {
            let _ = std::fs::remove_file(&handoff);
            restart(&mut *pump, leftover);
            return ExecAttempt::Frame(frame);
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => {}
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            let _ = std::fs::remove_file(&handoff);
            restart(&mut *pump, leftover);
            return ExecAttempt::Aborted;
        }
    }
    // The drained tail travels in the handoff, so the successor completes
    // the split line. Re-save with it now: the pre-check already validated
    // the handoff format, and only the pending_input bytes change;
    // load_resume validates the rest on the successor side.
    state.pending_input = leftover.clone();
    if save_resume(&state, &handoff).is_err() {
        restart(&mut *pump, leftover);
        return ExecAttempt::Failed;
    }
    exec_into(exe, &handoff, &state);
    // exec_into only returns on failure; keep serving on the old binary.
    let _ = std::fs::remove_file(&handoff);
    restart(&mut *pump, leftover);
    ExecAttempt::Failed
}

/// Whether `exe --resume-check <handoff>` exits 0: the replacement runs and
/// accepts the handoff format. Timed out like every other probe: a hung
/// replacement must not stall the serve loop while the request queue fills.
fn resume_check_runs(exe: &Path, handoff: &Path) -> bool {
    let mut cmd = std::process::Command::new(exe);
    // --resume-check is a flag of the `serve` subcommand, not a top-level flag:
    // without `serve` clap rejects it (exit 2) and no exec ever happens.
    cmd.arg("serve").arg("--resume-check").arg(handoff)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    crate::handoff::probe_runs(cmd)
}

/// Replace this process with `exe serve --mcp --resume <handoff>` (Unix exec), or
/// spawn it with inherited stdio and leave (Windows). Either way the successor
/// inherits stdin/stdout, so the client's connection survives. Only returns on
/// failure. The Windows path needs verification on a real Windows machine via CI:
/// the local machine is Linux.
fn exec_into(exe: &Path, handoff: &Path, state: &ResumeState) -> io::Error {
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("serve").arg("--mcp");
    if let Some(path) = &state.path {
        cmd.arg("--path").arg(path);
    }
    if !state.watch {
        cmd.arg("--no-watch");
    }
    cmd.arg("--resume").arg(handoff);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // exec replaces this process image; the PID and the stdio fds survive.
        // On success this never returns.
        return cmd.exec();
    }
    #[cfg(windows)]
    {
        // No exec on Windows: spawn the successor with the same stdio and leave
        // at once. The successor holds the pipes open, so the client sees no EOF.
        cmd.stdin(std::process::Stdio::inherit())
            .stdout(std::process::Stdio::inherit())
            .stderr(std::process::Stdio::inherit());
        match cmd.spawn() {
            Ok(_) => std::process::exit(0),
            Err(error) => error,
        }
    }
}

#[cfg(test)]
mod frame_tests {
    use super::*;
    #[test]
    fn stdio_cancels_a_queued_tool_and_keeps_the_next_request_usable() {
        use std::sync::{Arc, Condvar, Mutex};
        struct Input {
            cursor: io::Cursor<Vec<u8>>,
            read_done: Arc<(Mutex<bool>, Condvar)>,
        }
        impl Read for Input {
            fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> { self.cursor.read(bytes) }
        }
        impl BufRead for Input {
            fn fill_buf(&mut self) -> io::Result<&[u8]> { self.cursor.fill_buf() }
            fn consume(&mut self, count: usize) { self.cursor.consume(count); }
        }
        impl Drop for Input {
            fn drop(&mut self) {
                *self.read_done.0.lock().unwrap() = true;
                self.read_done.1.notify_all();
            }
        }
        struct Output {
            bytes: Vec<u8>,
            read_done: Arc<(Mutex<bool>, Condvar)>,
        }
        impl Write for Output {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                let (ready, _) = self.read_done.1.wait_timeout_while(
                    self.read_done.0.lock().unwrap(), std::time::Duration::from_secs(5), |done| !*done).unwrap();
                assert!(*ready, "input reader failed to finish");
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> { Ok(()) }
        }
        let dir = tempfile::tempdir().unwrap();
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let input = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"target"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}),
            json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
        ].iter().map(|v| format!("{v}\n")).collect::<String>();
        let mut output = Output { bytes: Vec::new(), read_done: done.clone() };
        serve(Input { cursor: io::Cursor::new(input.into_bytes()), read_done: done }, &mut output,
            Some(dir.path().to_string_lossy().into_owned()), false).unwrap();
        let replies: Vec<Value> = String::from_utf8(output.bytes).unwrap().lines()
            .map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(replies.len(), 3);
        assert_eq!(replies[1]["id"], 2);
        assert!(replies[1]["result"]["content"][0]["text"].as_str().unwrap().contains("cancelled"));
        assert!(replies[1]["result"]["isError"].is_null());
        assert_eq!(replies[2]["id"], 3);
        assert!(replies[2]["result"].is_object());
        assert!(!dir.path().join(".codegraphV").exists());
    }
    #[test]
    fn oversized_and_unterminated_frames_stop_at_the_limit() {
        for suffix in ["", "\n"] {
            let data = format!("{}{suffix}", "x".repeat(MAX_FRAME_BYTES * 2));
            let mut reader = io::Cursor::new(data.as_bytes());
            assert_eq!(read_frame(&mut reader).unwrap_err().kind(), io::ErrorKind::InvalidData);
            assert_eq!(reader.position(), (MAX_FRAME_BYTES + 1) as u64);
        }
        let mut reader = io::Cursor::new(b"one\ntwo\n");
        assert_eq!(read_frame(&mut reader).unwrap().as_deref(), Some("one\n"));
        assert_eq!(read_frame(&mut reader).unwrap().as_deref(), Some("two\n"));
        assert!(read_frame(&mut reader).unwrap().is_none());
    }

    struct Gone;
    impl Write for Gone {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "client closed stdout"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_client_stdout_is_a_clean_shutdown() {
        std::env::set_var("CODEGRAPHV_NO_UPDATE_CHECK", "1");
        let request = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":\"2025-06-18\",\"capabilities\":{},\"clientInfo\":{\"name\":\"test\",\"version\":\"0\"}}}\n";
        assert!(serve(io::Cursor::new(request), Gone, None, false).is_ok());
    }
}

#[cfg(test)]
mod resume_tests {
    use super::*;
    use serde_json::json;

    fn sample_state() -> ResumeState {
        ResumeState {
            format: RESUME_FORMAT,
            initialize_params: json!({"capabilities":{"roots":{}},"rootUri":"file:///tmp/proj","clientInfo":{"name":"test","version":"0"}}),
            explicit_path: false,
            path: Some("/tmp/proj".to_string()),
            watch: false,
            initialized: true,
            roots_requested: false,
            pending_input: Vec::new(),
        }
    }

    #[test]
    fn session_restart_capability_defaults_off_until_the_host_proves_it() {
        // A bare session has no proven restart path, so it must not claim or trigger
        // the seamless upgrade; the daemon and the in-process serve loop set the
        // capability from their binary watch.
        assert!(!Session::new(None, false).restart_available());
        assert!(Session::new(None, false)
            .with_restart_available(true)
            .restart_available());
        assert!(!Session::new(None, false)
            .with_restart_available(false)
            .restart_available());
        assert!(!Session::restore(&sample_state()).restart_available());
        // The live install path likewise comes only from the hosting loop's watch:
        // a bare or restored session has none, so its trigger claims nothing.
        assert_eq!(Session::new(None, false).exe_path(), None);
        assert_eq!(Session::restore(&sample_state()).exe_path(), None);
        assert_eq!(
            Session::new(None, false)
                .with_exe_path(Some(PathBuf::from("/opt/codegraphV/bin/codegraphV")))
                .exe_path(),
            Some(Path::new("/opt/codegraphV/bin/codegraphV"))
        );
    }

    #[test]
    fn resume_state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("resume.json");
        let state = sample_state();
        save_resume(&state, &file).unwrap();
        let loaded = load_resume(&file).unwrap();
        assert_eq!(loaded, state);
    }

    #[test]
    fn resume_state_rejects_corrupt_wrong_version_and_missing_fields() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("resume.json");
        std::fs::write(&file, b"not json at all").unwrap();
        assert!(load_resume(&file).is_err(), "garbage must not load");
        let mut wrong = sample_state();
        wrong.format = RESUME_FORMAT + 1;
        save_resume(&wrong, &file).unwrap();
        assert!(load_resume(&file).is_err(), "a future format version must not load");
        std::fs::write(&file, b"{}").unwrap();
        assert!(load_resume(&file).is_err(), "missing fields must not load");
        assert!(
            load_resume(&dir.path().join("no-such-file.json")).is_err(),
            "a missing file must not load"
        );
    }

    #[test]
    fn session_restore_answers_tools_without_reinitialize() {
        let dir = tempfile::tempdir().unwrap();
        let mut state = sample_state();
        state.path = Some(dir.path().to_string_lossy().into_owned());
        state.initialize_params =
            json!({"capabilities":{},"rootUri": format!("file://{}", dir.path().display())});
        let mut session = Session::restore(&state);
        // No initialize is sent: tools/list works, and a tools/call must not be
        // refused as uninitialized.
        let list = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string();
        let replies = session.process(&list);
        assert_eq!(replies.len(), 1);
        assert!(replies[0]["result"]["tools"].is_array());
        let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"codegraphV_status","arguments":{}}}).to_string();
        let replies = session.process(&call);
        assert_eq!(replies.len(), 1);
        let text = replies[0].to_string();
        assert!(
            !text.contains("Server not initialized"),
            "restored session must be initialized: {text}"
        );
    }

    #[test]
    fn session_restore_without_explicit_path_takes_default_project_from_root_uri() {
        // No --path, no rootPath: the rootUri from initialize is what makes
        // the restored session serve the same default project.
        let dir = tempfile::tempdir().unwrap();
        let mut state = sample_state();
        state.explicit_path = false;
        state.path = None;
        state.initialize_params =
            json!({"capabilities":{},"rootUri": format!("file://{}", dir.path().display())});
        let session = Session::restore(&state);
        assert_eq!(
            session.handler.default_path.as_deref(),
            Some(dir.path().to_string_lossy().as_ref()),
            "restored session without --path must take its default project from rootUri"
        );
    }

    #[test]
    fn resume_state_rejects_an_explicit_path_with_no_path() {
        // from_session only ever sets explicit_path with a path beside it, so
        // a handoff that claims one without the other is corrupt, not a
        // session to restore.
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("resume.json");
        let mut state = sample_state();
        state.explicit_path = true;
        state.path = None;
        save_resume(&state, &file).unwrap();
        assert!(
            load_resume(&file).is_err(),
            "explicit_path without a path must not load"
        );
    }

    #[test]
    #[cfg(unix)]
    fn resume_handoff_file_is_created_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("resume.json");
        save_resume(&sample_state(), &file).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "handoff names project paths and must not be world-readable");
    }

    #[test]
    fn resume_check_accepts_valid_and_rejects_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("resume.json");
        save_resume(&sample_state(), &file).unwrap();
        assert!(validate_resume(&file).is_ok());
        std::fs::write(&file, b"garbage").unwrap();
        assert!(validate_resume(&file).is_err());
        assert!(validate_resume(&dir.path().join("missing.json")).is_err());
    }

    /// An open (never disconnected) empty frames channel: the grace check
    /// must time out on it, not report a disconnect.
    fn open_lines() -> (
        std::sync::mpsc::SyncSender<io::Result<crate::requests::RequestFrame>>,
        std::sync::mpsc::Receiver<io::Result<crate::requests::RequestFrame>>,
    ) {
        std::sync::mpsc::sync_channel(MAX_QUEUED_FRAMES)
    }

    #[test]
    fn exec_attempt_is_a_deterministic_failure_when_the_pre_check_fails() {
        // A replacement that cannot run --resume-check (here: no such
        // binary at all) must report Failed, so the serve loop latches it
        // as rejected instead of retrying it every poll.
        let dir = tempfile::tempdir().unwrap();
        let session = Session::new(None, false);
        let (_sender, lines) = open_lines();
        let attempt = try_exec_upgrade(
            &lines,
            &session,
            &dir.path().join("no-such-binary"),
            &mut None,
        );
        assert!(
            matches!(attempt, ExecAttempt::Failed),
            "a failing pre-check is deterministic, not a transient abort"
        );
    }

    #[test]
    fn exec_attempt_returns_an_arriving_request_for_answering_not_a_failure() {
        // A frame already queued when the attempt starts aborts it via the
        // grace check, and must NOT be latched as a failure: the same
        // replacement is tried again at the next idle moment.
        let (sender, lines) = std::sync::mpsc::sync_channel(MAX_QUEUED_FRAMES);
        let pending = crate::requests::PendingRequests::default();
        let frame = pending
            .frame("{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}".to_string())
            .unwrap();
        sender.try_send(Ok(frame)).unwrap();
        let session = Session::new(None, false);
        let attempt = try_exec_upgrade(&lines, &session, Path::new("/nonexistent"), &mut None);
        assert!(
            matches!(attempt, ExecAttempt::Frame(_)),
            "an arriving request aborts the attempt as Frame, never as Failed"
        );
    }
}

#[cfg(all(test, unix))]
mod pump_tests {
    use super::*;
    use std::os::unix::io::{AsFd, AsRawFd};
    use std::os::unix::net::UnixStream;

    /// A pump reading one end of a socket pair, with the other end to write
    /// to. The read end is returned so it stays alive (the pump borrows
    /// only its fd number).
    fn test_pump(
        prefix: Vec<u8>,
    ) -> (
        LinePump,
        UnixStream,
        UnixStream,
        std::sync::mpsc::Receiver<io::Result<crate::requests::RequestFrame>>,
    ) {
        let (read, write) = UnixStream::pair().unwrap();
        let (sender, lines) =
            std::sync::mpsc::sync_channel(MAX_QUEUED_FRAMES);
        let mut pump = LinePump::new(
            read.as_fd().as_raw_fd(),
            sender,
            crate::requests::PendingRequests::default(),
        );
        pump.start(prefix);
        (pump, read, write, lines)
    }

    fn next_line(
        lines: &std::sync::mpsc::Receiver<io::Result<crate::requests::RequestFrame>>,
    ) -> String {
        lines
            .recv_timeout(Duration::from_secs(5))
            .expect("the pump must forward the line")
            .expect("the pump must not error")
            .line
            .clone()
    }

    #[test]
    fn pump_forwards_complete_lines_and_drains_a_partial_tail() {
        let (mut pump, _read, mut write, lines) = test_pump(Vec::new());
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"")
            .unwrap();
        // The two complete lines arrive on the channel; the third has no
        // newline yet, so it can only be in the pump's buffer.
        assert!(next_line(&lines).contains("\"id\":1"));
        assert!(next_line(&lines).contains("\"id\":2"));
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(
            pump.stop_and_drain(),
            b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"",
            "the drain must return exactly the unframed tail"
        );
        assert!(
            lines.try_recv().is_err(),
            "nothing else was forwarded after the drain"
        );
    }

    #[test]
    fn pump_seed_prefix_lines_are_forwarded_before_new_input() {
        let (mut pump, _read, mut write, lines) = test_pump(
            b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"ping\"}\ntail"
                .to_vec(),
        );
        assert!(next_line(&lines).contains("\"id\":7"));
        assert!(next_line(&lines).contains("\"id\":8"));
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n")
            .unwrap();
        assert!(next_line(&lines).contains("\"id\":9"));
        assert_eq!(pump.stop_and_drain(), b"tail");
    }

    #[test]
    fn pump_orphaned_seed_tail_does_not_corrupt_a_later_split_line() {
        // C1: seed `tail`, then a fresh complete line (id 9) orphans it,
        // then a split line (id 10) across two writes. The orphan must
        // stay separate from the live line: the second half must complete
        // the live line into a whole forwarded frame, and the drain must
        // return only the orphaned tail.
        let (mut pump, _read, mut write, lines) = test_pump(
            b"{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"ping\"}\ntail"
                .to_vec(),
        );
        assert!(next_line(&lines).contains("\"id\":7"));
        assert!(next_line(&lines).contains("\"id\":8"));
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n")
            .unwrap();
        assert!(next_line(&lines).contains("\"id\":9"));
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"ping\"")
            .unwrap();
        // Let the pump consume the first half on its own, so the
        // completion arrives as a separate chunk.
        std::thread::sleep(Duration::from_millis(200));
        write.write_all(b"}\n").unwrap();
        assert!(next_line(&lines).contains("\"id\":10"));
        assert_eq!(pump.stop_and_drain(), b"tail");
        assert!(
            lines.try_recv().is_err(),
            "no garbage line was forwarded after the split line"
        );
    }

    #[test]
    fn pump_orphaned_non_utf8_seed_tail_errors_promptly() {
        // A seeded tail that is not valid UTF-8 is orphaned the moment a
        // fresh complete line follows it: it can never become a frame, so
        // it must error now, as the parent code errored when the merged
        // line was validated, instead of lingering across restarts.
        let (mut pump, _read, mut write, lines) = test_pump(vec![0xff, 0xfe]);
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n")
            .unwrap();
        let err = lines
            .recv_timeout(Duration::from_secs(5))
            .expect("the pump must report the non-UTF8 orphaned tail")
            .err()
            .expect("the pump must report an error, not a frame");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(
            pump.stop_and_drain(),
            b"\xff\xfe{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\"}\n",
            "the drain must return the orphaned bytes and the unframed chunk, nothing dropped"
        );
    }

    #[test]
    fn pump_restart_keeps_a_drained_partial_tail_for_the_next_line() {
        let (mut pump, _read, mut write, lines) = test_pump(Vec::new());
        write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"")
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let tail = pump.stop_and_drain();
        assert_eq!(tail, b"{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"");
        pump.restart(tail);
        write.write_all(b"}\n").unwrap();
        assert!(next_line(&lines).contains("\"id\":5"));
    }

    #[test]
    fn pump_rejects_an_oversized_line_like_read_frame() {
        let (mut pump, _read, _write, lines) = test_pump(vec![b'x'; MAX_FRAME_BYTES + 2]);
        let err = lines
            .recv_timeout(Duration::from_secs(5))
            .expect("the pump must report the oversized line")
            .err()
            .expect("the pump must report an error, not a frame");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let _ = pump.stop_and_drain();
    }
}
