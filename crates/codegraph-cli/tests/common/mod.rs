//! Helpers shared by the CLI integration tests; each test file that needs one pulls this in with
//! `mod common;`.

use std::{
    io,
    process::{Child, Command},
    thread,
    time::Duration,
};

/// Spawns `command`, retrying while the executable is busy.
///
/// A test runs a binary it has just copied. While another test thread's fork still holds the copy's
/// write descriptor (before that child's exec), the kernel refuses to start the file with ETXTBSY
/// ("Text file busy"). The window is brief, so a few short retries clear it. Every other error is
/// returned at once.
#[allow(dead_code)] // Not every test file that pulls in `common` spawns a copied binary.
pub fn spawn_retrying(command: &mut Command) -> io::Result<Child> {
    const ATTEMPTS: u32 = 50;
    const PAUSE: Duration = Duration::from_millis(10);
    let mut attempt = 1;
    loop {
        match command.spawn() {
            Err(err) if err.kind() == io::ErrorKind::ExecutableFileBusy && attempt < ATTEMPTS => {
                attempt += 1;
                thread::sleep(PAUSE);
            }
            result => return result,
        }
    }
}

/// An agent's side of a stdio MCP session with the built binary: requests wait for their own
/// response up to a deadline, a request from the server (`roots/list`) is answered with no roots,
/// and dropping the session closes stdin and ends the server.
#[allow(dead_code)]
pub struct McpSession {
    child: Child,
    stdin: Option<std::process::ChildStdin>,
    lines: std::sync::mpsc::Receiver<String>,
    next_id: u64,
}

#[allow(dead_code)]
impl McpSession {
    /// How long one request may wait for its response.
    const DEADLINE: Duration = Duration::from_secs(60);

    /// Starts `command` (a `serve --mcp` invocation) and completes the MCP handshake.
    pub fn start(command: &mut Command) -> McpSession {
        let params = serde_json::json!({"protocolVersion": "2025-06-18", "capabilities": {},
                                        "clientInfo": {"name": "cli-tests", "version": "0"}});
        Self::start_with(command, params)
    }

    /// Starts `command` and completes the MCP handshake with the given
    /// `initialize` params (for example a `rootUri` to test the default
    /// project a session restores without an explicit `--path`).
    pub fn start_with(command: &mut Command, params: serde_json::Value) -> McpSession {
        use std::io::BufRead;
        use std::process::Stdio;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = std::sync::mpsc::channel();
        thread::spawn(move || {
            for line in io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = McpSession {
            stdin: child.stdin.take(),
            child,
            lines,
            next_id: 0,
        };
        let init = session.request("initialize", params);
        assert!(init.get("result").is_some(), "initialize: {init}");
        session.send(&serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        session
    }

    fn send(&mut self, message: &serde_json::Value) {
        use std::io::Write;
        let stdin = self.stdin.as_mut().unwrap();
        writeln!(stdin, "{message}").unwrap();
        stdin.flush().unwrap();
    }

    /// Writes raw bytes to the server's stdin with no newline added, for
    /// tests that pipeline a burst in one write or send a partial line.
    pub fn send_raw(&mut self, text: &str) {
        use std::io::Write;
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(text.as_bytes()).unwrap();
        stdin.flush().unwrap();
    }

    /// Receives the next parsed stdout line, or None on timeout. Lines that
    /// are not JSON are skipped.
    pub fn recv_value(&mut self, timeout: Duration) -> Option<serde_json::Value> {
        loop {
            let line = self.lines.recv_timeout(timeout).ok()?;
            if let Ok(value) = serde_json::from_str(&line) {
                return Some(value);
            }
        }
    }

    /// Sends a request and returns its response.
    pub fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        use serde_json::{json, Value};
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let deadline = std::time::Instant::now() + Self::DEADLINE;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("no response to {method} within {:?}", Self::DEADLINE));
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message["id"] == json!(id) && message.get("method").is_none() {
                return message;
            }
            if message.get("id").is_some() && message.get("method").is_some() {
                self.send(&json!({"jsonrpc": "2.0", "id": message["id"], "result": {"roots": []}}));
            }
        }
    }

    /// The server process id (for /proc inspection in tests).
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Calls a tool and returns the text of its answer, with whether it was an error.
    pub fn call(&mut self, tool: &str, arguments: serde_json::Value) -> (String, bool) {
        let answer = self.request(
            "tools/call",
            serde_json::json!({"name": tool, "arguments": arguments}),
        );
        let result = &answer["result"];
        let text = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect();
        (
            text,
            answer.get("error").is_some() || result["isError"] == serde_json::json!(true),
        )
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while self.child.try_wait().ok().flatten().is_none() && std::time::Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
