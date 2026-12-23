//! All-target uninstall may remove the installed binary; selected targets retain it.
//! The binary is a copy placed in a throwaway install dir; agent config lives in a
//! throwaway home, so nothing on the machine is touched.
#[path = "common/spawn.rs"]
mod common;

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "codegraphV.exe"
    } else {
        "codegraphV"
    }
}

/// A copy of the built binary in `<root>/install/`, as install-rust.* lays it out.
fn installed_copy(root: &Path) -> PathBuf {
    let dir = root.join("install");
    std::fs::create_dir_all(&dir).unwrap();
    let copy = dir.join(exe_name());
    std::fs::copy(env!("CARGO_BIN_EXE_codegraphV"), &copy).unwrap();
    copy
}

/// Runs `command` to completion like `Command::output`, starting it through `common::spawn_retrying`.
fn run_to_completion(command: &mut Command) -> std::process::Output {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    common::spawn_retrying(command).unwrap().wait_with_output().unwrap()
}

fn uninstall(exe: &Path, home: &Path, extra: &[&str]) -> std::process::Output {
    std::fs::create_dir_all(home.join("project")).unwrap();
    run_to_completion(
        Command::new(exe)
            .args(["uninstall", "--yes"])
            .args(extra)
            .current_dir(home.join("project"))
            .env("HOME", home)
            .env("USERPROFILE", home)
            // The default install location must never be the machine's real one in a test.
            .env("LOCALAPPDATA", home)
            .env("APPDATA", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("HERMES_HOME")
            .env_remove("COPILOT_HOME")
            .env("CODEGRAPHV_INSTALL_DIR", exe.parent().unwrap())
            .env("CODEGRAPHV_NO_UPDATE_CHECK", "1"),
    )
}

fn gone_within(path: &Path, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if !path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    !path.exists()
}

#[test]
fn uninstall_removes_the_installed_binary_unless_keep_cli() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir_all(&home).unwrap();

    let kept = installed_copy(root.path());
    let out = uninstall(&kept, &home, &["--keep-cli"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(kept.exists(), "--keep-cli must keep the binary");

    // BUG-79: copies an upgrade renamed aside are removed with it (Windows names; harmless elsewhere).
    let dir = kept.parent().unwrap();
    std::fs::write(dir.join(format!("{}.old", exe_name())), "stale").unwrap();
    std::fs::write(dir.join(format!("{}.old-123", exe_name())), "stale").unwrap();
    let out = uninstall(&kept, &home, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Removed the codegraphV CLI"), "{stdout}");
    // Windows can't delete a running exe: it is moved aside and deleted once the process exits.
    assert!(gone_within(&kept, Duration::from_secs(15)), "binary still at {}", kept.display());
    let leftovers: Vec<_> = std::fs::read_dir(kept.parent().unwrap()).unwrap().flatten().collect();
    let start = Instant::now();
    let mut remaining = leftovers.len();
    while remaining > 0 && start.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(200));
        remaining = std::fs::read_dir(kept.parent().unwrap()).map(|d| d.count()).unwrap_or(0);
    }
    assert_eq!(remaining, 0, "leftover files in the install dir");
}

#[test]
fn selected_target_and_remaining_local_consumer_keep_the_binary() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let exe = installed_copy(root.path());
    let out = uninstall(&exe, &home, &["--target", "claude"]);
    assert!(out.status.success());
    assert!(exe.exists());
    let config = home.join("project/.cursor/mcp.json");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    let entry = serde_json::json!({"mcpServers":{"codegraphV":{"command":exe,"args":["serve","--mcp"]}}}).to_string();
    std::fs::write(&config, &entry).unwrap();
    let out = uninstall(&exe, &home, &["--target", "all"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(config).unwrap(), entry);
    assert!(run_to_completion(Command::new(&exe).arg("--version")).status.success());
}

#[test]
fn a_cargo_built_binary_is_reported_never_deleted() {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(["uninstall", "--yes", "--target", "claude"])
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("LOCALAPPDATA", home.path())
        .env_remove("CODEGRAPHV_INSTALL_DIR")
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(Path::new(env!("CARGO_BIN_EXE_codegraphV")).exists());
    assert!(String::from_utf8_lossy(&out.stdout).contains("CLI retained"), "{}", String::from_utf8_lossy(&out.stdout));
}
