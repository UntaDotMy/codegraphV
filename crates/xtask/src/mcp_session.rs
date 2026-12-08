//! A stdio MCP client for xtask's audits. A request waits for its own response up to a deadline; a
//! request from the server is answered "method not found"; lines that are not JSON are skipped.
//! The protocol works over a line receiver and a writer, so it is tested without a process;
//! [`Server`] adds the process: it spawns the binary, and on drop closes its stdin, waits up to
//! ten seconds and then kills it.

use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

/// One client side of a session.
pub struct Session<W: Write> {
    lines: Receiver<String>,
    writer: Option<W>,
    next_id: u64,
    deadline: Duration,
}

impl<W: Write> Session<W> {
    pub fn new(lines: Receiver<String>, writer: W, deadline: Duration) -> Self {
        Session {
            lines,
            writer: Some(writer),
            next_id: 0,
            deadline,
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let writer = self.writer.as_mut().ok_or("the session is closed")?;
        writeln!(writer, "{message}")
            .and_then(|()| writer.flush())
            .map_err(|e| format!("write to the server: {e}"))
    }

    /// Sends a request and returns its `result`. A JSON-RPC error, a closed output or no
    /// response within the deadline is an `Err`.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = json!(self.next_id);
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .map_err(|e| format!("{method}: {e}"))?;
        let end = std::time::Instant::now() + self.deadline;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            let line = match self.lines.recv_timeout(left) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("{method}: no response within {:?}", self.deadline))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("{method}: the server closed its output"))
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("method").is_some() {
                // A request from the server (it has an id); this client offers no methods.
                if let Some(their_id) = message.get("id") {
                    let refusal = json!({"jsonrpc": "2.0", "id": their_id,
                        "error": {"code": -32601, "message": "method not found"}});
                    self.send(&refusal).map_err(|e| format!("{method}: {e}"))?;
                }
                continue;
            }
            if message.get("id") != Some(&id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format!("{method}: {error}"));
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// Closes the writer, which ends a stdio server.
    pub fn close(&mut self) {
        self.writer = None;
    }
}

/// A spawned MCP server and the session with it.
pub struct Server {
    child: Child,
    pub session: Session<ChildStdin>,
}

impl Server {
    /// Starts `binary args` with `env` set and the `remove` variables cleared.
    pub fn start(
        binary: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        remove: &[&str],
        deadline: Duration,
    ) -> Result<Server, String> {
        let mut command = Command::new(binary);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        for (key, value) in env {
            command.env(key, value);
        }
        for key in remove {
            command.env_remove(key);
        }
        let mut child = command
            .spawn()
            .map_err(|e| format!("start {}: {e}", binary.display()))?;
        let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
        let (Some(stdin), Some(stdout)) = (stdin, stdout) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("the server's pipes were not opened".into());
        };
        let (sender, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::io::BufRead;
            for line in std::io::BufReader::new(stdout)
                .lines()
                .map_while(Result::ok)
            {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Server {
            child,
            session: Session::new(lines, stdin, deadline),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.session.close();
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while matches!(self.child.try_wait(), Ok(None)) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn session(lines: &[&str]) -> (Session<Vec<u8>>, std::sync::mpsc::Sender<String>) {
        let (sender, receiver) = channel();
        for line in lines {
            sender.send((*line).to_string()).unwrap();
        }
        (
            Session::new(receiver, Vec::new(), Duration::from_millis(200)),
            sender,
        )
    }

    fn written(session: &Session<Vec<u8>>) -> Vec<Value> {
        let bytes = session.writer.as_ref().unwrap();
        String::from_utf8_lossy(bytes)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn a_response_is_matched_by_its_id_past_noise_and_server_requests() {
        let (mut s, _keep) = session(&[
            "a log line, not JSON",
            r#"{"jsonrpc":"2.0","id":"s1","method":"roots/list"}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/message","params":{}}"#,
            r#"{"jsonrpc":"2.0","id":99,"result":{"wrong":true}}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#,
        ]);
        let result = s.request("tools/list", json!({})).unwrap();
        assert_eq!(result, json!({"ok": true}));
        let sent = written(&s);
        assert_eq!(sent[0]["method"], "tools/list");
        assert_eq!(sent[0]["id"], 1);
        // The server's request is answered, so it does not wait on us.
        assert_eq!(sent[1]["id"], "s1");
        assert_eq!(sent[1]["error"]["code"], -32601);
        assert_eq!(sent.len(), 2);
    }

    #[test]
    fn ids_count_up_per_request() {
        let (mut s, _keep) = session(&[
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":2,"result":{"second":true}}"#,
        ]);
        s.request("initialize", json!({})).unwrap();
        assert_eq!(
            s.request("tools/list", json!({})).unwrap(),
            json!({"second": true})
        );
    }

    #[test]
    fn no_response_by_the_deadline_is_an_error_not_a_hang() {
        let (mut s, _keep) = session(&[]);
        let error = s.request("initialize", json!({})).unwrap_err();
        assert!(
            error.contains("initialize") && error.contains("no response within"),
            "{error}"
        );
    }

    #[test]
    fn a_closed_output_is_an_error() {
        let (mut s, sender) = session(&[]);
        drop(sender);
        let error = s.request("initialize", json!({})).unwrap_err();
        assert!(error.contains("closed its output"), "{error}");
    }

    #[test]
    fn a_json_rpc_error_is_an_error() {
        let (mut s, _keep) = session(&[
            r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32602,"message":"bad params"}}"#,
        ]);
        let error = s.request("tools/call", json!({})).unwrap_err();
        assert!(
            error.contains("tools/call") && error.contains("bad params"),
            "{error}"
        );
    }

    #[test]
    fn close_drops_the_writer_and_a_later_request_fails() {
        let (mut s, _keep) = session(&[]);
        s.close();
        assert!(s.writer.is_none());
        assert!(s.request("initialize", json!({})).is_err());
    }
}
