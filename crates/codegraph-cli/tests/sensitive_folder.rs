//! The sensitive-folder guard at the CLI's entry points (upstream #2929, #3012): a daemon started by
//! hand for a credential folder leaves without taking its locks.
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

/// A home folder whose `.config` holds an index.
fn home_with_indexed_config() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let config = home.join(".config");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("secret.ts"), "export function leakedSecretToken() { return 1; }\n").unwrap();
    codegraph_core::CodeGraph::init_and_index(&config.to_string_lossy(), None).unwrap().close();
    (dir, home, config)
}

fn codegraph(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command.env("HOME", home).env("USERPROFILE", home).env("CODEGRAPHV_NO_UPDATE_CHECK", "1");
    command
}

/// Wait for `child` to exit on its own; kill it if it is still running after `limit`.
fn exits_within(child: &mut Child, limit: Duration) -> bool {
    let started = Instant::now();
    loop {
        if child.try_wait().unwrap().is_some() {
            return true;
        }
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_hand_started_daemon_for_a_sensitive_folder_exits_without_taking_its_locks() {
    let (_dir, home, config) = home_with_indexed_config();
    let mut child = codegraph(&home)
        .args(["__daemon", "--path"])
        .arg(&config)
        .args(["--idle-timeout", "600"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let left = exits_within(&mut child, Duration::from_secs(20));
    assert!(left, "the daemon kept serving a sensitive folder");
    assert!(child.wait().unwrap().success());
    assert!(!config.join(".codegraphV").join("native-daemon.json").exists(), "no endpoint was published in the folder");
}
