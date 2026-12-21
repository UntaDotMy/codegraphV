//! `codegraph upgrade [version] [--check] [--force]` (src/upgrade/index.ts `runUpgrade`, for
//! the native binary): re-runs the release installer pinned to the target tag into the folder
//! the running binary lives in, proves the new version is the one on PATH, then refreshes the
//! agent configuration earlier versions wrote.
use codegraph_installer::upgrade::{
    default_state_dir, installer_url, is_update_available, normalize_version,
    record_suppressed_auto_upgrade_tag, reindex_advisory, resolve_latest_version,
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

/// What `upgrade` does, decided from the versions and the options alone.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// --check: report, change nothing.
    Report { update_available: bool },
    /// Already on the target and nothing forces a reinstall.
    UpToDate,
    /// A build from a source checkout (cargo's target dir): the installer must not overwrite it.
    Source { root: PathBuf },
    /// Run the installer for this tag into this folder.
    Install { tag: String, dir: PathBuf },
}

pub fn plan(current: &str, target: &str, pinned: bool, check: bool, force: bool, exe: &Path) -> Plan {
    let update_available = is_update_available(current, target);
    if check {
        return Plan::Report { update_available };
    }
    if !update_available && !force && !pinned {
        return Plan::UpToDate;
    }
    if let Some(root) = source_checkout(exe) {
        return Plan::Source { root };
    }
    Plan::Install {
        tag: normalize_version(target),
        dir: exe.parent().map(Path::to_path_buf).unwrap_or_default(),
    }
}

/// The workspace a cargo-built binary came from: `<root>/target/<profile>/codegraph[.exe]`
/// (or `<root>/target/<triple>/<profile>/…`) with a Cargo.toml at `<root>`.
pub fn source_checkout(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .skip(1)
        .take(3)
        .find(|dir| dir.file_name().is_some_and(|n| n == "target"))
        .and_then(Path::parent)
        .filter(|root| root.join("Cargo.toml").is_file())
        .map(Path::to_path_buf)
}

fn binary_name() -> &'static str {
    if cfg!(windows) {
        "codegraphV.exe"
    } else {
        "codegraphV"
    }
}

/// The version a binary reports (`codegraph 0.0.1` → `v0.0.1`).
/// @param program - The binary to probe.
fn reported_version(program: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null());
    let out = output_retrying_busy(&mut command).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text.split_whitespace().last()?;
    Some(normalize_version(version))
}

/// Runs a version probe, retrying only while the executable is busy (ETXTBSY).
/// @param command - The configured version-probe command.
fn output_retrying_busy(command: &mut Command) -> std::io::Result<std::process::Output> {
    const ATTEMPTS: u32 = 50;
    let mut attempt = 1;
    loop {
        match command.output() {
            Err(error)
                if error.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && attempt < ATTEMPTS =>
            {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result,
        }
    }
}

/// `powershell.exe -NoProfile` for codegraph's own scripts. It gets no PSModulePath, so it builds
/// its own: one inherited from PowerShell 7 makes 5.1 load 7's modules and lose built-in cmdlets
/// such as Get-FileHash and Start-Sleep.
pub fn windows_powershell() -> Command {
    let mut c = Command::new("powershell.exe");
    c.arg("-NoProfile").env_remove("PSModulePath");
    c
}

/// Runs the current installer pinned to `tag`; an old tag's script may select the wrong architecture.
/// @param tag - target release tag. @param dir - folder the running binary lives in.
fn run_installer(tag: &str, dir: &Path) -> std::io::Result<bool> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    if codegraph_installer::upgrade::release_platform(os, arch).is_none() {
        eprintln!(
            "Error: no codegraphV release archive for {os}/{arch}; \
             build from source with: cargo build --release -p codegraph-cli"
        );
        return Ok(false);
    }
    let url = installer_url(cfg!(windows));
    let mut command = if cfg!(windows) {
        let mut c = windows_powershell();
        c.args(["-ExecutionPolicy", "Bypass", "-Command", &format!("irm '{url}' | iex")]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", &format!("curl -fsSL '{url}' | sh")]);
        c
    };
    command.env("CODEGRAPHV_VERSION", tag).env("CODEGRAPHV_INSTALL_DIR", dir);
    Ok(command.status()?.success())
}

/// Returns the process exit code.
pub fn run(version: Option<String>, check: bool, force: bool) -> i32 {
    let current = env!("CARGO_PKG_VERSION");
    let pinned = version.is_some();
    let target = match version.map(|v| normalize_version(&v)).map(Ok).unwrap_or_else(|| resolve_latest_version(12)) {
        Ok(tag) => tag,
        Err(error) => {
            eprintln!("Error: {error}");
            return 1;
        }
    };
    println!(
        "CodeGraphV  current {}  {} {target}",
        normalize_version(current),
        if pinned { "target" } else { "latest" }
    );
    let exe = std::env::current_exe().unwrap_or_default();
    match plan(current, &target, pinned, check, force, &exe) {
        Plan::Report { update_available: true } => {
            println!("An update is available: {} -> {target}", normalize_version(current));
            println!("Run `codegraphV upgrade` to install it.");
            0
        }
        Plan::Report { update_available: false } => {
            println!("You're on the latest version ({}).", normalize_version(current));
            0
        }
        Plan::UpToDate => {
            println!("Already up to date ({}).", normalize_version(current));
            println!("Use `--force` to reinstall, or `codegraphV upgrade <version>` to change versions.");
            0
        }
        Plan::Source { root } => {
            println!("Running from a source checkout at {}.", root.display());
            println!("Upgrade it with: git pull && cargo build --release -p codegraph-cli");
            0
        }
        Plan::Install { tag, dir } => {
            match run_installer(&tag, &dir) {
                Ok(true) => {}
                Ok(false) => {
                    eprintln!("Error: the installer failed; codegraphV was not changed.");
                    return 1;
                }
                Err(error) => {
                    eprintln!("Error: could not run the installer ({error}).");
                    return 1;
                }
            }
            let installed = dir.join(binary_name());
            if reported_version(&installed).as_deref() != Some(tag.as_str()) {
                eprintln!("Error: {} does not report {tag} after the upgrade.", installed.display());
                return 1;
            }
            // Another codegraph earlier on PATH would keep serving the old version.
            let on_path = reported_version(Path::new("codegraphV"));
            if on_path.as_deref().is_some_and(|v| v != tag) {
                println!(
                    "Warning: the `codegraphV` first on your PATH still reports {}; remove that install or put {} first on PATH.",
                    on_path.unwrap_or_default(),
                    dir.display()
                );
                println!("Then run `codegraphV install --refresh` to refresh agent configuration.");
            } else if std::env::var("CODEGRAPHV_NO_INSTALL_REFRESH").as_deref() != Ok("1") {
                println!("Refreshing agent configuration written by previous versions...");
                let refreshed = Command::new(&installed).args(["install", "--refresh"]).status();
                if !refreshed.is_ok_and(|s| s.success()) {
                    println!("Could not refresh agent configuration; run `codegraphV install --refresh`.");
                }
                // A local-only setup lives in the project the user upgrades from. Refresh it
                // only when it is already configured for this project; never scan or write
                // other projects (A11).
                if let Ok(environment) = codegraph_installer::Environment::current() {
                    let configured = codegraph_installer::TARGETS.iter().any(|id| {
                        environment.supports(id, codegraph_installer::Location::Local)
                            && environment.configured(id, codegraph_installer::Location::Local)
                    });
                    if configured {
                        println!("Refreshing this project's local agent configuration...");
                        let refreshed = Command::new(&installed)
                            .args(["install", "--refresh", "--location", "local"])
                            .current_dir(&environment.project)
                            .status();
                        if !refreshed.is_ok_and(|s| s.success()) {
                            println!("Could not refresh this project's local configuration; run `codegraphV install --refresh --location local`.");
                        }
                    }
                }
            }
            // The installer renamed the binary this process runs from aside; drop it once we exit.
            crate::remove_cli::delete_now_or_after_exit(&crate::remove_cli::stale_copies(&dir), &[]);
            println!("Upgraded to {tag}.");
            println!("{}", reindex_advisory());
            0
        }
    }
}

/// The previous binary the installer keeps beside the installed one, with the version it
/// reported and the marker naming its sha256.
fn prev_names() -> (&'static str, &'static str, &'static str) {
    if cfg!(windows) {
        (
            "codegraphV.exe.prev",
            "codegraphV.exe.prev.version",
            "codegraphV.exe.prev.sha256",
        )
    } else {
        (
            "codegraphV.prev",
            "codegraphV.prev.version",
            "codegraphV.prev.sha256",
        )
    }
}

/// What an upgrade keeps in `dir` to roll back with: the previous binary and its two records, those that are there.
/// @param dir: the folder the binary is installed in.
pub fn rollback_files(dir: &Path) -> Vec<PathBuf> {
    let (binary, version, sha256) = prev_names();
    [binary, version, sha256].into_iter().map(|name| dir.join(name)).filter(|path| path.is_file()).collect()
}

/// The version a `.prev.version` file records: its last word, so both `0.0.14` and
/// `codegraphV 0.0.14` read the same.
fn recorded_version(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name))
        .ok()?
        .trim_start_matches('\u{feff}')
        .split_whitespace()
        .last()
        .map(normalize_version)
}

/// What a rollback did, for the CLI to report exactly.
#[derive(Debug, PartialEq, Eq)]
pub struct RollbackOutcome {
    /// The version rolled back to.
    pub version: String,
    /// The version rolled back from, recorded as suppressed so auto-upgrade never
    /// reinstalls it. `None` when there was no state directory or version to record.
    pub suppressed_version: Option<String>,
    /// Whether a valid verified marker for the previous binary was restored, which is
    /// what lets running sessions prove the rollback state and hand back on their own.
    pub seamless_handback: bool,
}

/// The sha256 a marker file names: its first word, when that is 64 hex digits.
fn recorded_sha256(dir: &Path, name: &str) -> Option<String> {
    let word = std::fs::read_to_string(dir.join(name))
        .ok()?
        .split_whitespace()
        .next()?
        .to_ascii_lowercase();
    (word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())).then_some(word)
}

/// Put the verified-install marker back to `previous` (or drop it when there was
/// none; an already-absent marker counts as dropped).
fn restore_marker(marker: &Path, previous: Option<&str>) -> std::io::Result<()> {
    match previous {
        Some(text) => std::fs::write(marker, text),
        None => match std::fs::remove_file(marker) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        },
    }
}

/// Swap the kept previous binary back into place and restore the marker naming its sha256
/// (or drop the marker when no previous sha was recorded that the kept binary itself
/// matches, so the daemon's marker check has nothing stale to judge the binary against
/// and no rollback hand-back is claimed). The current binary is moved aside first, to a
/// name a later upgrade cleans up as a stale copy. The kept binary must run and report
/// the recorded version before it goes back in place: a bad upgrade is exactly what
/// rollback is for, and a broken previous binary must not take over either. The
/// `.prev.version` / `.prev.sha256` records stay: together with the restored marker they
/// are the proof of the rollback state a newer proxy and the older daemon check before
/// handing sessions back, and a successful later upgrade replaces them, ending that
/// exception. `bad_version` (the version being rolled back from) is recorded in
/// `state_dir` as suppressed BEFORE anything is swapped, once the previous binary is
/// verified, so auto-upgrade never reinstalls it; a manual upgrade to it still can. If
/// that record cannot be written the rollback does not happen at all (fail closed:
/// rolling back first and recording afterwards could leave auto-upgrade free to
/// reinstall the bad version). If the swap then fails, the version still installed
/// stays suppressed from auto-upgrade — safe, since a manual upgrade to it still works
/// — and the error says so.
pub fn restore_previous(
    dir: &Path,
    state_dir: Option<&Path>,
    bad_version: Option<&str>,
) -> Result<RollbackOutcome, String> {
    let (prev_name, version_name, sha_name) = prev_names();
    let prev = dir.join(prev_name);
    if !prev.is_file() {
        return Err(format!(
            "No previous version was kept in {} (nothing to roll back to).",
            dir.display()
        ));
    }
    let recorded = recorded_version(dir, version_name);
    let reported = reported_version(&prev).ok_or_else(|| {
        format!(
            "The kept previous binary {} does not run; not rolling back.",
            prev.display()
        )
    })?;
    if let Some(recorded) = &recorded {
        if &reported != recorded {
            return Err(format!(
                "The kept previous binary reports {reported} but {version_name} records {recorded}; not rolling back."
            ));
        }
    }
    let version = recorded.unwrap_or(reported);
    // A hand-back is claimed only for a recorded sha the kept binary itself matches:
    // the format alone proves nothing about the bytes that would go in place. A
    // missing, corrupt or mismatched record drops the marker instead (below).
    let verified_sha = recorded_sha256(dir, sha_name)
        .filter(|sha| codegraph_mcp::handoff::file_sha256(&prev).as_ref() == Some(sha));
    // Record the suppression before the swap, now the previous binary is verified:
    // if it cannot be recorded, do not roll back into a state auto-upgrade could
    // immediately undo by reinstalling the bad version.
    let suppressed_version = match (state_dir, bad_version) {
        (Some(state_dir), Some(bad_version)) => {
            match record_suppressed_auto_upgrade_tag(state_dir, bad_version) {
                Ok(canonical) => Some(canonical),
                Err(error) => {
                    return Err(format!(
                        "Could not record auto-upgrade suppression for {} ({error}); not rolling back, so auto-upgrade cannot reinstall it after a rollback.",
                        normalize_version(bad_version)
                    ))
                }
            }
        }
        _ => None,
    };
    // From here a failure leaves the still-installed version suppressed (see above).
    let suppression_note = match &suppressed_version {
        Some(suppressed) => format!(
            " Auto-upgrade suppression for {suppressed} was already recorded, so it will not auto-install while it remains installed; a manual `codegraphV upgrade {suppressed}` still can."
        ),
        None => String::new(),
    };
    let current = dir.join(binary_name());
    let aside = dir.join(format!(
        "{}.old-rollback-{}",
        binary_name(),
        std::process::id()
    ));
    let mut moved_aside = false;
    if current.is_file() {
        // Windows cannot delete a running exe but can rename it; this process is that exe.
        std::fs::rename(&current, &aside).map_err(|error| {
            format!("Could not move the current binary aside ({error}).{suppression_note}")
        })?;
        moved_aside = true;
    }
    // The marker names the binary the daemon may hand sessions to: it must name the
    // previous binary before that binary goes in place. The write (or the drop, when
    // no sha verified) is checked: a marker that could not be put right aborts the
    // rollback rather than claiming a hand-back the marker does not prove.
    let marker = dir.join("codegraphV.sha256");
    let previous_marker = std::fs::read_to_string(&marker).ok();
    let marker_result = match &verified_sha {
        Some(sha) => std::fs::write(&marker, format!("{sha}\n")),
        None => restore_marker(&marker, None),
    };
    // Undo the swap so far, reporting whatever could not be put back.
    let undo = |moved_aside: bool| -> String {
        let mut note = String::new();
        if moved_aside {
            if let Err(error) = std::fs::rename(&aside, &current) {
                note.push_str(&format!(
                    " The current binary could not be put back either ({error})."
                ));
            }
        }
        if let Err(error) = restore_marker(&marker, previous_marker.as_deref()) {
            note.push_str(&format!(
                " The previous verified-install marker could not be restored either ({error})."
            ));
        }
        note
    };
    if let Err(error) = marker_result {
        let verb = if verified_sha.is_some() { "restore" } else { "drop" };
        return Err(format!(
            "Could not {verb} the verified-install marker ({error}); not rolling back.{}{suppression_note}",
            undo(moved_aside)
        ));
    }
    if let Err(error) = std::fs::rename(&prev, &current) {
        return Err(format!(
            "Could not put the previous binary in place ({error}).{}{suppression_note}",
            undo(moved_aside)
        ));
    }
    // The moved-aside current binary is stale once this process exits.
    if moved_aside {
        crate::remove_cli::delete_now_or_after_exit(&[aside], &[]);
    }
    Ok(RollbackOutcome {
        version,
        suppressed_version,
        // The marker write above was checked and the sha matches the binary now in
        // place, so the rollback state really is provable to running sessions.
        seamless_handback: verified_sha.is_some(),
    })
}

/// `codegraphV upgrade --rollback`: revert to the previous version the installer kept.
/// Returns the process exit code.
pub fn rollback() -> i32 {
    let exe = std::env::current_exe().unwrap_or_default();
    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    let bad_version = normalize_version(env!("CARGO_PKG_VERSION"));
    let state_dir = default_state_dir();
    match restore_previous(&dir, state_dir.as_deref(), Some(&bad_version)) {
        Ok(outcome) => {
            println!("Rolled back to {}.", outcome.version);
            if outcome.seamless_handback {
                println!("Running sessions hand back to the previous binary on their own when that binary supports seamless hand-off; if a session does not, restart or reconnect the MCP server.");
            } else {
                println!("No verified marker was recorded for the previous binary, so running sessions may not hand back on their own; restart or reconnect the MCP server.");
            }
            match &outcome.suppressed_version {
                Some(suppressed) => {
                    println!("Auto-upgrade will not reinstall {suppressed}; a manual `codegraphV upgrade {suppressed}` still can.");
                }
                None => {
                    println!("Warning: auto-upgrade suppression for {bad_version} was not recorded (no state directory), so auto-upgrade may reinstall it.");
                }
            }
            println!("{}", reindex_advisory());
            0
        }
        Err(error) => {
            eprintln!("Error: {error}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-73: started from PowerShell 7, the inherited PSModulePath makes Windows PowerShell 5.1
    /// load 7's modules and lose Get-FileHash / Start-Sleep, so the installer script fails.
    #[cfg(windows)]
    #[test]
    fn windows_powershell_gets_its_own_module_path() {
        // The module path a real PowerShell 7 hands its children (only real 7 module folders
        // trigger it). No pwsh on the machine: nothing to reproduce.
        let Ok(ps7) = Command::new("pwsh").args(["-NoProfile", "-Command", "$env:PSModulePath"]).output() else {
            return;
        };
        let ps7 = String::from_utf8_lossy(&ps7.stdout).trim().to_string();
        assert!(ps7.to_lowercase().contains("powershell"), "{ps7}");
        // As when codegraph itself was started from PowerShell 7 (no other test here reads it).
        std::env::set_var("PSModulePath", ps7);
        let out = windows_powershell()
            .args(["-Command", "(Get-Command Get-FileHash).Source; (Get-Command Start-Sleep).Source"])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            text.matches("Microsoft.PowerShell.Utility").count(),
            2,
            "{text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn plan_check_up_to_date_force_pin_and_source() {
        let installed = Path::new("C:/Users/x/AppData/Local/codegraphV/bin/codegraphV.exe");
        assert_eq!(plan("0.0.1", "v0.0.2", false, true, false, installed), Plan::Report { update_available: true });
        assert_eq!(plan("0.0.2", "v0.0.2", false, true, false, installed), Plan::Report { update_available: false });
        assert_eq!(plan("0.0.2", "v0.0.2", false, false, false, installed), Plan::UpToDate);
        let install = Plan::Install {
            tag: "v0.0.2".into(),
            dir: PathBuf::from("C:/Users/x/AppData/Local/codegraphV/bin"),
        };
        assert_eq!(plan("0.0.2", "v0.0.2", false, false, true, installed), install);
        assert_eq!(plan("0.0.1", "0.0.2", false, false, false, installed), install);
        // A pinned version installs even when it is older.
        assert!(matches!(plan("0.0.2", "v0.0.1", true, false, false, installed), Plan::Install { .. }));

        let repo = tempfile::tempdir().unwrap();
        std::fs::write(repo.path().join("Cargo.toml"), "[workspace]").unwrap();
        let built = repo.path().join("target").join("release").join("codegraphV.exe");
        assert_eq!(
            plan("0.0.1", "v0.0.2", false, false, false, &built),
            Plan::Source { root: repo.path().to_path_buf() }
        );
        let cross = repo.path().join("target").join("x86_64-pc-windows-msvc").join("release").join("codegraphV.exe");
        assert_eq!(source_checkout(&cross).as_deref(), Some(repo.path()));
        assert_eq!(source_checkout(installed), None);
    }

    #[test]
    fn rollback_needs_a_kept_previous_binary() {
        let dir = tempfile::tempdir().unwrap();
        assert!(restore_previous(dir.path(), None, None).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn reported_version_retries_while_the_binary_is_busy() {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("codegraphV.prev");
        let mut writer = std::fs::File::create(&program).unwrap();
        writer
            .write_all(b"#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 0.0.14; fi\n")
            .unwrap();
        writer.flush().unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(writer);
        });

        assert_eq!(reported_version(&program).as_deref(), Some("v0.0.14"));
        closer.join().unwrap();
    }

    /// A runnable stand-in for the kept binary: a shell script answering --version.
    #[cfg(not(windows))]
    fn kept_previous(dir: &Path, version_file: &str, with_sha: bool) {
        use std::os::unix::fs::PermissionsExt;
        let prev = dir.join("codegraphV.prev");
        std::fs::write(
            &prev,
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 0.0.14; fi\n",
        )
        .unwrap();
        std::fs::set_permissions(&prev, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("codegraphV.prev.version"), version_file).unwrap();
        if with_sha {
            // The record names the kept binary's real sha256, as the installer writes it.
            let sha = codegraph_mcp::handoff::file_sha256(&prev).unwrap();
            std::fs::write(dir.join("codegraphV.prev.sha256"), format!("{sha}\n")).unwrap();
        }
        std::fs::write(dir.join("codegraphV"), "current-bytes").unwrap();
        std::fs::write(dir.join("codegraphV.sha256"), "bad-sha\n").unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_restores_the_previous_binary_and_marker() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let state = tempfile::tempdir().unwrap();
        kept_previous(d, "0.0.14\n", true);
        let prev_sha = codegraph_mcp::handoff::file_sha256(&d.join("codegraphV.prev")).unwrap();
        let outcome = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap();
        assert_eq!(outcome.version, "v0.0.14");
        assert!(outcome.seamless_handback);
        assert_eq!(outcome.suppressed_version.as_deref(), Some("v0.0.15"));
        assert!(std::fs::read_to_string(d.join("codegraphV"))
            .unwrap()
            .starts_with("#!/bin/sh"));
        assert!(!d.join("codegraphV.prev").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV.sha256")).unwrap(),
            format!("{prev_sha}\n")
        );
        // The previous-binary records stay: with the restored marker they prove the
        // rollback state to a newer proxy and the older daemon.
        assert!(d.join("codegraphV.prev.version").exists());
        assert!(d.join("codegraphV.prev.sha256").exists());
        // The bad version is suppressed persistently, so auto-upgrade cannot
        // reinstall it.
        assert_eq!(
            codegraph_installer::upgrade::read_suppressed_auto_upgrade_tags(state.path())
                .unwrap(),
            vec!["v0.0.15".to_string()]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_refuses_a_previous_binary_that_disagrees_with_its_record() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        kept_previous(d, "0.0.13\n", true);
        let state = tempfile::tempdir().unwrap();
        assert!(restore_previous(d, Some(state.path()), Some("v0.0.15")).is_err());
        // A refused rollback records no suppression.
        assert!(
            codegraph_installer::upgrade::read_suppressed_auto_upgrade_tags(state.path())
                .unwrap()
                .is_empty()
        );
        assert!(d.join("codegraphV.prev").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV")).unwrap(),
            "current-bytes"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_drops_the_marker_when_no_previous_sha_was_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        kept_previous(d, "0.0.14\n", false);
        let state = tempfile::tempdir().unwrap();
        let outcome = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap();
        assert_eq!(outcome.version, "v0.0.14");
        // No .prev.sha256 was recorded, so the daemon's marker check has nothing stale
        // to judge the rolled-back binary against: the marker is dropped, not kept, and
        // no seamless hand-back is claimed.
        assert!(!outcome.seamless_handback);
        assert!(!d.join("codegraphV.sha256").exists());
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_restores_the_marker_when_the_previous_binary_cannot_go_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        kept_previous(d, "0.0.14\n", true);
        // The current name is taken by a directory, so renaming the previous binary
        // into place fails after the marker was already swapped.
        std::fs::remove_file(d.join("codegraphV")).unwrap();
        std::fs::create_dir(d.join("codegraphV")).unwrap();
        let state = tempfile::tempdir().unwrap();
        let error = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap_err();
        assert!(
            error.contains("Could not put the previous binary in place"),
            "{error}"
        );
        assert!(d.join("codegraphV.prev").exists());
        assert!(d.join("codegraphV").is_dir());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV.sha256")).unwrap(),
            "bad-sha\n"
        );
        // The suppression was recorded before the swap, so the version still
        // installed will not auto-install over itself; the error says so, and a
        // manual upgrade to it remains possible.
        assert!(error.contains("already recorded"), "{error}");
        assert_eq!(
            codegraph_installer::upgrade::read_suppressed_auto_upgrade_tags(state.path())
                .unwrap(),
            vec!["v0.0.15".to_string()]
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_fails_cleanly_when_the_current_binary_cannot_move_aside() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        kept_previous(d, "0.0.14\n", true);
        // The aside name is taken by a directory, so the first rename fails. The
        // suppression is already recorded by then (it precedes the swap), but the
        // binary and marker are untouched.
        std::fs::create_dir(d.join(format!("codegraphV.old-rollback-{}", std::process::id())))
            .unwrap();
        let state = tempfile::tempdir().unwrap();
        let error = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap_err();
        assert!(
            error.contains("Could not move the current binary aside"),
            "{error}"
        );
        assert!(d.join("codegraphV.prev").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV")).unwrap(),
            "current-bytes"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV.sha256")).unwrap(),
            "bad-sha\n"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_drops_the_marker_when_the_previous_sha_is_corrupt() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let state = tempfile::tempdir().unwrap();
        kept_previous(d, "0.0.14\n", true);
        std::fs::write(d.join("codegraphV.prev.sha256"), "not-a-sha\n").unwrap();
        let outcome = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap();
        assert_eq!(outcome.version, "v0.0.14");
        // A corrupt record proves nothing: the marker is dropped and no seamless
        // hand-back is claimed, though the suppression is still recorded.
        assert!(!outcome.seamless_handback);
        assert!(!d.join("codegraphV.sha256").exists());
        assert_eq!(outcome.suppressed_version.as_deref(), Some("v0.0.15"));
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_claims_no_handback_when_the_recorded_sha_is_not_the_previous_binary() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let state = tempfile::tempdir().unwrap();
        kept_previous(d, "0.0.14\n", true);
        // Well-formed hex, but not this binary's sha256: format alone proves nothing.
        std::fs::write(d.join("codegraphV.prev.sha256"), format!("{}\n", "ab".repeat(32))).unwrap();
        let outcome = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap();
        assert_eq!(outcome.version, "v0.0.14");
        assert!(!outcome.seamless_handback);
        // The marker is dropped, so the rollback exception (marker == .prev.sha256)
        // cannot fire for a binary the record does not name.
        assert!(!d.join("codegraphV.sha256").exists());
        assert_eq!(outcome.suppressed_version.as_deref(), Some("v0.0.15"));
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_aborts_when_the_marker_cannot_be_restored() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let state = tempfile::tempdir().unwrap();
        kept_previous(d, "0.0.14\n", true);
        // The marker name is taken by a directory, so writing the verified sha fails.
        std::fs::remove_file(d.join("codegraphV.sha256")).unwrap();
        std::fs::create_dir(d.join("codegraphV.sha256")).unwrap();
        let error = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap_err();
        assert!(error.contains("Could not restore the verified-install marker"), "{error}");
        assert!(error.contains("not rolling back"), "{error}");
        // Nothing was swapped: the current binary was put back and the previous kept.
        assert!(d.join("codegraphV.prev").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV")).unwrap(),
            "current-bytes"
        );
        assert!(d.join("codegraphV.sha256").is_dir());
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_aborts_when_the_marker_cannot_be_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let state = tempfile::tempdir().unwrap();
        kept_previous(d, "0.0.14\n", false);
        // No sha verified, so the marker must be dropped; a directory in its place
        // cannot be removed as a file.
        std::fs::remove_file(d.join("codegraphV.sha256")).unwrap();
        std::fs::create_dir(d.join("codegraphV.sha256")).unwrap();
        let error = restore_previous(d, Some(state.path()), Some("v0.0.15")).unwrap_err();
        assert!(error.contains("Could not drop the verified-install marker"), "{error}");
        assert!(error.contains("not rolling back"), "{error}");
        assert!(d.join("codegraphV.prev").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV")).unwrap(),
            "current-bytes"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn rollback_does_not_happen_when_suppression_cannot_be_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        kept_previous(d, "0.0.14\n", true);
        // The state path is a file, so the suppression record cannot be created.
        let state_file = d.join("state-is-a-file");
        std::fs::write(&state_file, "x").unwrap();
        let error = restore_previous(d, Some(&state_file), Some("v0.0.15")).unwrap_err();
        assert!(error.contains("suppression"), "{error}");
        assert!(error.contains("not rolling back"), "{error}");
        // Fail closed: nothing was swapped, so there is no rolled-back state for
        // auto-upgrade to undo by reinstalling the bad version.
        assert!(d.join("codegraphV.prev").exists());
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV")).unwrap(),
            "current-bytes"
        );
        assert_eq!(
            std::fs::read_to_string(d.join("codegraphV.sha256")).unwrap(),
            "bad-sha\n"
        );
    }
}
