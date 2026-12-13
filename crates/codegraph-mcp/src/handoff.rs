//! Handing an open MCP session to an upgraded engine without the agent reconnecting.
//!
//! The agent's stdio process is a proxy to the project's shared daemon. When the codegraphV
//! binary is replaced (`codegraphV upgrade`, a rebuild), the daemon notices and leaves; each
//! proxy then starts the new binary's daemon, replays its session into it and tells the agent
//! the tool list may have changed. The agent's connection never drops, which matters because
//! Claude Code marks a stdio server that exits mid-session as failed until the user reconnects.
//!
//! An installer that checked the release's checksum says so beside the binary
//! ([`VERIFIED_MARKER`]); a daemon then moves only to the binary whose sha256 that names.
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

/// Beside the binary: the sha256 (lowercase hex) of the binary `install-rust.ps1` /
/// `install-rust.sh` checked against the release's SHA256SUMS, written before they put it in place.
pub const VERIFIED_MARKER: &str = "codegraphV.sha256";

/// Beside the binary: the sha256 the previous binary had, kept by the installer when
/// it replaced that binary, and the version that binary reported. A rollback restores
/// the previous binary and its marker but leaves these records, which is how a proxy
/// and daemon prove the install is in a rolled-back state (see
/// [`rollback_install_state`]).
pub const PREV_SHA256: &str = if cfg!(windows) {
    "codegraphV.exe.prev.sha256"
} else {
    "codegraphV.prev.sha256"
};
pub const PREV_VERSION: &str = if cfg!(windows) {
    "codegraphV.exe.prev.version"
} else {
    "codegraphV.prev.version"
};

/// The sha256 of a file as lowercase hex, or None when it can't be read.
pub fn file_sha256(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The sha256 a verified-install marker names: its first word, when that is 64 hex digits.
fn read_marker(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let word = text.split_whitespace().next()?.to_ascii_lowercase();
    (word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())).then_some(word)
}

/// Sent to the agent after a hand-off: the new engine may expose different tools.
pub const TOOLS_CHANGED: &str = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;

/// The session state a proxy needs to rebuild its daemon-side session on a successor.
#[derive(Default)]
pub struct Relay {
    initialize: Option<Value>,
    initialized: Option<String>,
    /// Client requests not yet answered, by serialized id, in the order they were sent.
    pending: IndexMap<String, String>,
    /// Serialized id of the replayed initialize, whose answer belongs to the proxy.
    replayed_initialize: Option<String>,
    handoffs: u64,
    answered: u64,
}

impl Relay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a line the agent sent to the daemon.
    pub fn from_client(&mut self, line: &str) {
        let Ok(message) = serde_json::from_str::<Value>(line) else { return };
        let Some(method) = message["method"].as_str() else { return };
        match message.get("id").filter(|id| !id.is_null()) {
            Some(id) => {
                if method == "initialize" {
                    self.initialize = Some(message.get("params").cloned().unwrap_or(json!({})));
                }
                self.pending.insert(id.to_string(), line.trim_end().to_string());
            }
            None if method == "notifications/initialized" => self.initialized = Some(line.trim_end().to_string()),
            None => {}
        }
    }

    /// Account for a line the daemon sent; false when it must not reach the agent.
    pub fn from_daemon(&mut self, line: &str) -> bool {
        let Ok(message) = serde_json::from_str::<Value>(line) else { return true };
        if message.get("method").is_some() {
            return true;
        }
        let Some(id) = message.get("id").map(Value::to_string) else { return true };
        if self.replayed_initialize.as_ref() == Some(&id) {
            self.replayed_initialize = None;
            return false;
        }
        if self.pending.shift_remove(&id).is_some() {
            self.answered += 1;
        }
        true
    }

    /// How many of the client's requests have been answered so far.
    pub fn answered(&self) -> u64 {
        self.answered
    }

    /// The lines that rebuild this session on a successor daemon: the agent's initialize (under
    /// an id of the proxy's own once the agent has had its answer), its initialized
    /// notification, then every request still unanswered, in order.
    pub fn replay(&mut self) -> Vec<String> {
        self.handoffs += 1;
        let mut lines = Vec::new();
        let initialize_pending = self
            .pending
            .values()
            .any(|l| serde_json::from_str::<Value>(l).is_ok_and(|m| m["method"] == "initialize"));
        if let (Some(params), false) = (&self.initialize, initialize_pending) {
            let id = Value::String(format!("codegraphV-handoff-{}", self.handoffs));
            self.replayed_initialize = Some(id.to_string());
            lines.push(json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":params}).to_string());
            lines.extend(self.initialized.clone());
        }
        lines.extend(self.pending.values().cloned());
        lines
    }
}

/// Order two versions; anything that is not a version only equals itself.
fn order(a: &str, b: &str) -> Option<Ordering> {
    codegraph_installer::upgrade::compare_versions(a, b).or_else(|| (a == b).then_some(Ordering::Equal))
}

/// A daemon serves proxies of its own version or older: a proxy only relays bytes, so an old one
/// can ride a newer engine after a hand-off.
pub fn daemon_accepts_client(daemon: &str, client: &str) -> bool {
    matches!(order(client, daemon), Some(Ordering::Less | Ordering::Equal))
}

/// A proxy uses a daemon of its own version or newer, never an older engine.
pub fn proxy_uses_daemon(proxy: &str, daemon: &str) -> bool {
    matches!(order(daemon, proxy), Some(Ordering::Greater | Ordering::Equal))
}

/// Whether the install in `dir` is provably in a rolled-back state serving
/// `daemon_version`: the verified-install marker names exactly the sha256 recorded
/// for the previous binary, and the recorded previous version — when one was kept —
/// is the daemon's version. A missing or corrupt marker or previous-sha record never
/// proves it, and neither does a previous-version record that is present but does
/// not name the daemon. A successful later upgrade ends the state on its own: the
/// installer replaces the previous-binary records and the marker then names the new
/// binary, so the two no longer match.
pub fn rollback_install_state(dir: &Path, daemon_version: &str) -> bool {
    let Some(marker) = read_marker(&dir.join(VERIFIED_MARKER)) else {
        return false;
    };
    if read_marker(&dir.join(PREV_SHA256)).as_ref() != Some(&marker) {
        return false;
    }
    match std::fs::read_to_string(dir.join(PREV_VERSION)) {
        Ok(recorded) => {
            let recorded = recorded.trim_start_matches('\u{feff}');
            recorded
                .split_whitespace()
                .last()
                .and_then(codegraph_installer::upgrade::canonical_version_tag)
                .is_some_and(|recorded| {
                    codegraph_installer::upgrade::canonical_version_tag(daemon_version)
                        .as_ref()
                        == Some(&recorded)
                })
        }
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
    }
}

/// A proxy uses an older daemon only in a provable rollback state (see
/// [`rollback_install_state`]): after `codegraphV upgrade --rollback` the daemon that
/// takes over is the previous, older binary, and the still-running newer proxy must
/// hand its session back to it instead of demanding a reconnect. In every ordinary
/// state an older daemon is still refused.
pub fn proxy_uses_daemon_in_install(
    proxy: &str,
    daemon: &str,
    install_dir: Option<&Path>,
) -> bool {
    proxy_uses_daemon(proxy, daemon)
        || (order(daemon, proxy) == Some(Ordering::Less)
            && install_dir.is_some_and(|dir| rollback_install_state(dir, daemon)))
}

/// The daemon side of the rollback exception: an older daemon accepts a newer proxy
/// only in a provable rollback state, mirroring [`proxy_uses_daemon_in_install`], so
/// the hand-back the proxy attempts is not refused at authentication. (A previous
/// binary that predates this exception still refuses, and the proxy then falls back
/// to serving in-process or asking for a reconnect.)
pub fn daemon_accepts_client_in_install(
    daemon: &str,
    client: &str,
    install_dir: Option<&Path>,
) -> bool {
    daemon_accepts_client(daemon, client)
        || (order(client, daemon) == Some(Ordering::Greater)
            && install_dir.is_some_and(|dir| rollback_install_state(dir, daemon)))
}

type Stamp = (u64, SystemTime);

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Notices the binary a daemon was started from being replaced by one that runs.
pub struct ExeWatch {
    path: PathBuf,
    marker: PathBuf,
    baseline: Option<Stamp>,
    /// The verified-install marker's sha256 when the daemon started.
    marker_at_start: Option<String>,
    /// A changed stamp seen on the previous poll; it must hold for a whole poll to count.
    candidate: Option<Stamp>,
    /// A replacement turned down, with the marker it was judged against.
    rejected: Option<(Stamp, Option<String>)>,
    /// The (stamp, marker) `poll` last accepted. A caller that accepted the
    /// binary and then found it cannot take over hands this back to
    /// [`ExeWatch::reject_accepted`]; it is cleared on every poll that does
    /// not accept, so it is only ever the binary just accepted.
    accepted: Option<(Stamp, Option<String>)>,
}

impl ExeWatch {
    pub fn new(path: PathBuf) -> Self {
        let baseline = stamp(&path);
        let marker = path.with_file_name(VERIFIED_MARKER);
        let marker_at_start = read_marker(&marker);
        Self { path, marker, baseline, marker_at_start, candidate: None, rejected: None, accepted: None }
    }

    /// The binary path this watch was built from. Taken at start, before any
    /// replacement, so it is the live path to spawn: a fresh `current_exe()`
    /// after a replace-by-rename points at the deleted inode and returns a
    /// path with " (deleted)" appended, which does not exist.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// True once the binary differs from the one at start, has not changed since the previous
    /// poll (an installer may still be copying it), is the one a checksum-verified install named,
    /// and `runs` accepts it. A missing file is a rename in progress. When the
    /// [`VERIFIED_MARKER`] beside the binary changed since start, the binary's sha256 must equal
    /// it; with the marker unchanged or absent (a rebuild, a copied dev build) there is nothing
    /// to check it against. A binary turned down is not tried again until it or the marker
    /// changes.
    pub fn poll(&mut self, runs: impl FnOnce(&Path) -> bool) -> bool {
        self.accepted = None;
        let Some(now) = stamp(&self.path) else {
            self.candidate = None;
            return false;
        };
        if Some(now) == self.baseline {
            self.candidate = None;
            return false;
        }
        let marker = read_marker(&self.marker);
        if self.rejected.as_ref().is_some_and(|(stamp, judged)| *stamp == now && *judged == marker) {
            self.candidate = None;
            return false;
        }
        if self.candidate != Some(now) {
            self.candidate = Some(now);
            return false;
        }
        let verified = match &marker {
            Some(expected) if marker != self.marker_at_start => file_sha256(&self.path).as_ref() == Some(expected),
            _ => true,
        };
        if verified && runs(&self.path) {
            self.accepted = Some((now, marker));
            return true;
        }
        self.rejected = Some((now, marker));
        self.candidate = None;
        false
    }

    /// Mark the replacement `poll` last accepted as rejected, the same latch
    /// `poll` itself uses: it is not tried again until the binary or the
    /// marker changes. For a caller that accepted the binary and then found
    /// it cannot take over (a handoff save failure, a failing
    /// `--resume-check`, a failed exec): without this, `poll` keeps
    /// returning true for the same stamp and the failure is retried every
    /// poll for the rest of the session, each cycle saving a handoff and
    /// spawning probes. A request that arrives mid-attempt must NOT call
    /// this: that abort is transient, and the attempt retries at the next
    /// idle moment.
    pub fn reject_accepted(&mut self) {
        if let Some(accepted) = self.accepted.take() {
            self.rejected = Some(accepted);
            self.candidate = None;
        }
    }
}

/// How long a probe of a replacement binary may run. `--version` and
/// `--resume-check` answer in well under a second on a quiet machine; a
/// hung replacement must not stall the serve loop (or the daemon's poll)
/// while the request queue fills and breaks.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Run `command` to completion, killing it after `timeout`. False when it
/// cannot start, times out, or exits non-zero. Implemented as a `try_wait`
/// poll loop on purpose: `std::process::Child` has no `wait_timeout` method
/// (that comes from the `wait-timeout` crate's `ChildExt`, which this crate
/// does not depend on), so calling one would not compile.
pub(crate) fn probe_runs_with_timeout(mut command: Command, timeout: Duration) -> bool {
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return false,
    };
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            // try_wait itself failed: reap the child rather than leaking a
            // process that may still be running.
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}

/// Run `command` to completion, or kill it after [`PROBE_TIMEOUT`].
pub(crate) fn probe_runs(command: Command) -> bool {
    probe_runs_with_timeout(command, PROBE_TIMEOUT)
}

/// Whether `path --version` succeeds: the replacement is a working binary, not a torn copy.
/// Timed out like every other probe: a hung replacement must not stall the caller.
pub fn binary_runs(path: &Path) -> bool {
    let mut command = Command::new(path);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    probe_runs(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn probe_times_out_on_a_hung_binary() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("hang.sh");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut command = Command::new(&script);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let start = std::time::Instant::now();
        assert!(!probe_runs_with_timeout(command, Duration::from_secs(1)));
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "a hung probe must be killed, not waited out"
        );
    }
}
