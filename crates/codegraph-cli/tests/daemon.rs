use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
struct Daemon {
    child: Child,
}
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if std::thread::panicking() {
            if let Some(mut stderr) = self.child.stderr.take() {
                let mut log = String::new();
                let _ = std::io::Read::read_to_string(&mut stderr, &mut log);
                eprintln!("daemon stderr: {log}");
            }
        }
    }
}
fn send(stream: &mut BufReader<TcpStream>, request: Value) -> Value {
    eprintln!("sending {request}");
    writeln!(stream.get_mut(), "{request}").unwrap();
    let mut line = String::new();
    stream.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}
fn connect(endpoint: &Value) -> BufReader<TcpStream> {
    let stream =
        TcpStream::connect(("127.0.0.1", endpoint["port"].as_u64().unwrap() as u16)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    writeln!(
        reader.get_mut(),
        "{}",
        json!({"token":endpoint["token"],"version":env!("CARGO_PKG_VERSION")})
    )
    .unwrap();
    let mut ack = String::new();
    reader.read_line(&mut ack).unwrap();
    assert_eq!(ack.trim(), "ok");
    reader
}
#[test]
fn shared_daemon_reuses_engine_and_keeps_client_source_history_separate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function finish(){return 42;}\nexport function start(){return finish();}\n",
    )
    .unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let mut daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .args([
                "__daemon",
                "--path",
                dir.path().to_str().unwrap(),
                "--idle-timeout",
                "20",
            ])
            .env_remove("CODEGRAPHV_MCP_TOOLS")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    };
    let path = dir.path().join(".codegraphV/native-daemon.json");
    let begin = Instant::now();
    let endpoint: Value = loop {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(v) = serde_json::from_slice(&bytes) {
                break v;
            }
        }
        assert!(begin.elapsed() < Duration::from_secs(10));
        assert!(daemon.child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut first = connect(&endpoint);
    let mut second = connect(&endpoint);
    let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut first, initialize.clone()).get("result").is_some());
    assert!(send(&mut second, initialize).get("result").is_some());
    let request = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"start finish"}}});
    let a = send(&mut first, request.clone());
    let b = send(&mut second, request.clone());
    assert!(a["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("return 42"));
    assert!(b["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("return 42"));
    let repeat = send(&mut first, request);
    assert!(!repeat["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("1\texport function finish"));
    let status = send(
        &mut first,
        json!({"jsonrpc":"2.0","id":3,"method":"daemon/status"}),
    );
    assert_eq!(status["result"]["projects"], 1);
    assert_eq!(status["result"]["clients"], 2);
    let stop = send(
        &mut first,
        json!({"jsonrpc":"2.0","id":4,"method":"daemon/stop"}),
    );
    assert_eq!(stop["result"]["stopped"], true);
    drop(first);
    drop(second);
    let start = Instant::now();
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!path.exists());
    assert!(!dir.path().join(".codegraphV/native-daemon.lock").exists());
}

/// BUG-89: with no clients left, the daemon leaves after its idle timeout and removes the
/// endpoint and lock that would claim it is still alive.
#[test]
fn idle_daemon_exits_and_leaves_no_state() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.ts"), "export function start(){return 1;}\n").unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let mut daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .args(["__daemon", "--path", dir.path().to_str().unwrap(), "--idle-timeout", "1"])
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    };
    let path = dir.path().join(".codegraphV/native-daemon.json");
    let begin = Instant::now();
    let endpoint: Value = loop {
        if let Some(v) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            break v;
        }
        assert!(begin.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    };
    // One client comes and goes; the idle clock starts when it leaves.
    let mut client = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut client, init).get("result").is_some());
    drop(client);
    let left = Instant::now();
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(left.elapsed() < Duration::from_secs(6), "still running 6 s after its 1 s idle timeout");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!path.exists());
    assert!(!dir.path().join(".codegraphV/native-daemon.lock").exists());
}

#[test]
fn ping_status_and_stop_stay_responsive_while_a_query_is_running() {
    // A hub with 8 000 callers keeps the shared event loop busy long enough to observe.
    let dir = tempfile::tempdir().unwrap();
    let mut source = String::from("export function hub(){return 1;}\n");
    for i in 0..8_000 {
        source.push_str(&format!("export function caller{i}(){{return hub();}}\n"));
    }
    std::fs::write(dir.path().join("app.ts"), source).unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let mut daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .args(["__daemon", "--path", dir.path().to_str().unwrap(), "--idle-timeout", "20"])
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    };
    let path = dir.path().join(".codegraphV/native-daemon.json");
    let begin = Instant::now();
    let endpoint: Value = loop {
        if let Some(v) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            break v;
        }
        assert!(begin.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut busy = connect(&endpoint);
    let mut control = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut busy, init.clone()).get("result").is_some());
    assert!(send(&mut control, init).get("result").is_some());

    let broad = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"codegraphV_callers","arguments":{"symbol":"hub","limit":100}}});
    writeln!(busy.get_mut(), "{broad}").unwrap();
    // The event loop must still be inside the broad query, not merely slow to receive it.
    // Peek leaves any bytes in the socket so the response can still be read below.
    busy.get_mut().set_read_timeout(Some(Duration::from_millis(1))).unwrap();
    let mut probe = [0u8; 1];
    let in_flight = busy.get_ref().peek(&mut probe).is_err();
    busy.get_mut().set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    assert!(in_flight, "the broad query completed before the fairness probe");

    // Both are served by the connection's own reader thread, never queued behind the query.
    let started = Instant::now();
    let ping = send(&mut control, json!({"jsonrpc":"2.0","id":3,"method":"ping"}));
    assert_eq!(ping["id"], 3, "{ping}");
    assert!(started.elapsed() < Duration::from_secs(2), "ping waited {:?}", started.elapsed());
    let status = send(&mut control, json!({"jsonrpc":"2.0","id":4,"method":"daemon/status"}));
    assert_eq!(status["result"]["pid"], endpoint["pid"], "{status}");
    assert_eq!(status["result"]["clients"], 2, "{status}");

    let broad_response = {
        let mut line = String::new();
        busy.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };
    assert_eq!(broad_response["id"], 2, "{broad_response}");
    let text = broad_response["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(text.contains("hub") && broad_response.get("error").is_none(), "{broad_response}");

    let stop = send(&mut control, json!({"jsonrpc":"2.0","id":6,"method":"daemon/stop"}));
    assert_eq!(stop["result"]["stopped"], true);
    drop(busy);
    drop(control);
    let left = Instant::now();
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(left.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// BUG-125: the 3 s auth timeout stayed on the socket clone the daemon reads from (Windows keeps
/// socket timeouts per handle), so a client idle for 3 s was dropped.
#[test]
fn an_idle_client_keeps_its_connection() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.ts"), "export function start(){return 1;}\n").unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let _daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .args(["__daemon", "--path", dir.path().to_str().unwrap(), "--idle-timeout", "20"])
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    };
    let path = dir.path().join(".codegraphV/native-daemon.json");
    let begin = Instant::now();
    let endpoint: Value = loop {
        if let Some(v) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            break v;
        }
        assert!(begin.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut client = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut client, init).get("result").is_some());
    std::thread::sleep(Duration::from_secs(6));
    let ping = send(&mut client, json!({"jsonrpc":"2.0","id":2,"method":"ping"}));
    assert_eq!(ping["id"], 2, "{ping}");
}

fn start_daemon(root: &std::path::Path) -> (Daemon, Value) {
    let daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .args([
                "__daemon",
                "--path",
                root.to_str().unwrap(),
                "--idle-timeout",
                "30",
            ])
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    };
    let path = root.join(".codegraphV/native-daemon.json");
    let begin = Instant::now();
    let endpoint: Value = loop {
        if let Some(v) = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
        {
            break v;
        }
        assert!(begin.elapsed() < Duration::from_secs(20));
        std::thread::sleep(Duration::from_millis(20));
    };
    (daemon, endpoint)
}

fn has_symbol(root: &std::path::Path, name: &str) -> bool {
    let cg = codegraph_core::CodeGraph::open(
        root.to_str().unwrap(),
        codegraph_core::OpenOptions {
            read_only: true,
            ..Default::default()
        },
    )
    .unwrap();
    let found = !cg.get_nodes_by_name(name).unwrap().is_empty();
    cg.close();
    found
}

fn json_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

/// `codegraphV sync` handed to the daemon (owner decision 2026-12-09). Red before the change:
/// the daemon answered "method not found" even with its project open and watched. Before any
/// tool call nothing is open, so it still says that and the CLI syncs itself.
#[test]
fn a_sync_hand_off_answers_with_a_full_sync_of_the_watched_project() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function start(){return 1;}\n",
    )
    .unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let (_daemon, endpoint) = start_daemon(dir.path());
    let mut client = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut client, init).get("result").is_some());
    let early = send(
        &mut client,
        json!({"jsonrpc":"2.0","id":2,"method":"daemon/sync"}),
    );
    assert_eq!(early["error"]["code"], -32601, "{early}");

    // A tool call opens and watches the project.
    let explore = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"start"}}});
    assert!(send(&mut client, explore).get("result").is_some());
    std::fs::write(
        dir.path().join("added.ts"),
        "export function freshlyAdded(){return 2;}\n",
    )
    .unwrap();
    let reply = send(
        &mut client,
        json!({"jsonrpc":"2.0","id":4,"method":"daemon/sync"}),
    );
    assert!(
        reply["result"]["sync"]["filesChecked"]
            .as_u64()
            .unwrap_or(0)
            >= 2,
        "{reply}"
    );
    // The full sync began after the edit, so the new file is in the index when it answers.
    assert!(has_symbol(dir.path(), "freshlyAdded"));
}

/// Guard: while a hand-off waits for a long full sync, the event loop still answers another
/// client's query (the wait runs on its own thread).
#[test]
fn a_pending_sync_hand_off_does_not_hold_up_other_clients() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..400 {
        std::fs::write(
            dir.path().join(format!("m{i}.ts")),
            format!("export function f{i}(){{return {i};}}\n"),
        )
        .unwrap();
    }
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let (_daemon, endpoint) = start_daemon(dir.path());
    let mut syncing = connect(&endpoint);
    let mut other = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut syncing, init.clone()).get("result").is_some());
    assert!(send(&mut other, init).get("result").is_some());
    let explore = |id: u32| json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"f1 f2"}}});
    assert!(send(&mut syncing, explore(2)).get("result").is_some());
    // Every file changes, so the full sync re-extracts all of them.
    for i in 0..400 {
        std::fs::write(
            dir.path().join(format!("m{i}.ts")),
            format!("export function g{i}(){{return {i};}}\n"),
        )
        .unwrap();
    }
    writeln!(
        syncing.get_mut(),
        "{}",
        json!({"jsonrpc":"2.0","id":3,"method":"daemon/sync"})
    )
    .unwrap();
    syncing
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(1)))
        .unwrap();
    let mut probe = [0u8; 1];
    assert!(
        syncing.get_ref().peek(&mut probe).is_err(),
        "the full sync ended before the probe"
    );
    let answer = send(&mut other, explore(4));
    assert_eq!(answer["id"], 4, "{answer}");
    assert!(
        syncing.get_ref().peek(&mut probe).is_err(),
        "the other client waited for the full sync"
    );
    syncing
        .get_mut()
        .set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let mut line = String::new();
    syncing.read_line(&mut line).unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert!(reply["result"]["sync"].is_object(), "{reply}");
    assert!(has_symbol(dir.path(), "g399"));
}

/// Guard: a hand-off answers with what a local sync prints (the fake-daemon tests pin that the CLI
/// prints the answer unchanged). Compared with the daemon's own reply, so a CLI that silently
/// synced itself cannot make this pass.
#[test]
fn a_handed_off_sync_prints_the_same_keys_as_a_local_one() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function start(){return 1;}\n",
    )
    .unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let cli_sync = || {
        let home = tempfile::tempdir().unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .arg("sync")
            .current_dir(dir.path())
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .env("LOCALAPPDATA", home.path())
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let local = cli_sync();
    let (_daemon, endpoint) = start_daemon(dir.path());
    let mut client = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut client, init).get("result").is_some());
    let explore = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"start"}}});
    assert!(send(&mut client, explore).get("result").is_some());
    let reply = send(&mut client, json!({"jsonrpc":"2.0","id":3,"method":"daemon/sync"}));
    let handed_off = reply["result"]["sync"].clone();
    assert!(handed_off.is_object(), "{reply}");
    assert_eq!(
        json_keys(&handed_off),
        json_keys(&local),
        "local {local}\nhanded off {handed_off}"
    );
}

/// Upstream 96abf099: a daemon whose project record stays gone exits even with a client connected; back inside grace, it stays.
#[test]
fn daemon_exits_when_its_project_record_stays_gone() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.ts"), "export function start(){return 1;}\n").unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let mut daemon = Daemon {
        child: Command::new(env!("CARGO_BIN_EXE_codegraphV"))
            .args(["__daemon", "--path", dir.path().to_str().unwrap(), "--idle-timeout", "60"])
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
            .env("CODEGRAPHV_DAEMON_ROOT_CHECK_MS", "100")
            .env("CODEGRAPHV_DAEMON_ROOT_GRACE_MS", "800")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    };
    let path = dir.path().join(".codegraphV/native-daemon.json");
    let begin = Instant::now();
    let (endpoint, record) = loop {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                break (v, bytes);
            }
        }
        assert!(begin.elapsed() < Duration::from_secs(10));
        assert!(daemon.child.try_wait().unwrap().is_none());
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut client = connect(&endpoint);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
    assert!(send(&mut client, init).get("result").is_some());
    std::fs::remove_file(&path).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    std::fs::write(&path, &record).unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    assert!(daemon.child.try_wait().unwrap().is_none(), "a project back inside grace keeps its daemon");
    let ping = send(&mut client, json!({"jsonrpc":"2.0","id":2,"method":"ping"}));
    assert_eq!(ping["id"], 2, "{ping}");
    std::fs::remove_file(&path).unwrap();
    let left = Instant::now();
    while daemon.child.try_wait().unwrap().is_none() {
        assert!(left.elapsed() < Duration::from_secs(10), "still running 10 s after its project record stayed gone");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!dir.path().join(".codegraphV/native-daemon.lock").exists(), "the lock leaves with the daemon");
    drop(client);
}
