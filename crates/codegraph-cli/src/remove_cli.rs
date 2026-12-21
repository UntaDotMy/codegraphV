//! Removing the CLI on `codegraph uninstall` (src/upgrade/remove-binary.ts, for the native
//! binary): the running `codegraph` when it is an installed copy, plus the copies the installer
//! scripts put in their install locations, and the user-PATH entry install-rust.ps1 added.
//!
//! Safety: a cargo-built binary (a source checkout) is reported, never deleted; only files named
//! like the binary in an install location are candidates; a shared folder (~/.local/bin, a custom
//! CODEGRAPH_INSTALL_DIR) is never removed, only the dedicated %LOCALAPPDATA%\codegraph one when
//! it is left empty. Windows cannot delete a running exe but can rename it: the running copy is
//! moved aside and deleted by a helper once this process has exited.
use crate::upgrade::source_checkout;
use std::path::{Path, PathBuf};

pub fn exe_name() -> &'static str {
    if cfg!(windows) {
        "codegraphV.exe"
    } else {
        "codegraphV"
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    /// Installed binaries to delete.
    pub binaries: Vec<PathBuf>,
    /// The running binary is a cargo build in this checkout: reported, not deleted.
    pub source_root: Option<PathBuf>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Every installed copy: the running one (unless cargo-built), then CODEGRAPH_INSTALL_DIR and the
/// installers' default location.
pub fn plan(exe: &Path, env: &dyn Fn(&str) -> Option<String>, home: &Path) -> Plan {
    let mut plan = Plan::default();
    let mut candidates: Vec<PathBuf> = Vec::new();
    match source_checkout(exe) {
        Some(root) => plan.source_root = Some(root),
        None if exe.file_name().is_some_and(|n| n == exe_name()) => candidates.push(exe.to_path_buf()),
        None => {}
    }
    if let Some(dir) = env("CODEGRAPHV_INSTALL_DIR").filter(|d| !d.trim().is_empty()) {
        candidates.push(Path::new(&dir).join(exe_name()));
    }
    candidates.push(default_install_dir(env, home).join(exe_name()));
    for candidate in candidates {
        if candidate.is_file()
            && source_checkout(&candidate).is_none()
            && !plan.binaries.iter().any(|b| same_file(b, &candidate))
        {
            plan.binaries.push(candidate);
        }
    }
    plan
}

/// Where install-rust.ps1 / install-rust.sh put the binary by default.
pub fn default_install_dir(env: &dyn Fn(&str) -> Option<String>, home: &Path) -> PathBuf {
    if cfg!(windows) {
        let local = env("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData").join("Local"));
        local.join("codegraphV").join("bin")
    } else {
        home.join(".local").join("bin")
    }
}

/// A `;`-separated PATH value without `dir` (case-insensitive, trailing separators ignored), or
/// None when `dir` is not on it.
#[cfg(any(windows, test))] // its only caller is the Windows PATH edit
pub fn path_without(value: &str, dir: &str) -> Option<String> {
    let norm = |s: &str| s.trim().trim_end_matches(['\\', '/']).to_lowercase();
    let want = norm(dir);
    let parts: Vec<&str> = value.split(';').collect();
    let kept: Vec<&str> = parts.iter().copied().filter(|p| norm(p) != want).collect();
    (kept.len() != parts.len()).then(|| kept.join(";"))
}

#[cfg(windows)]
fn powershell(script: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    let out = crate::upgrade::windows_powershell()
        .args(["-NonInteractive", "-Command", script])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches(['\r', '\n']).to_string())
}

#[cfg(windows)]
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Drop `dir` from the user PATH install-rust.ps1 added it to. Windows only; the shell
/// installer never edits rc files, so there is nothing to undo elsewhere.
pub fn remove_from_user_path(dir: &Path) -> bool {
    #[cfg(windows)]
    {
        let Some(current) = powershell("[Environment]::GetEnvironmentVariable('Path','User')") else { return false };
        if let Some(next) = path_without(&current, &dir.to_string_lossy()) {
            return powershell(&format!("[Environment]::SetEnvironmentVariable('Path',{},'User')", ps_quote(&next))).is_some();
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        false
    }
}

/// Copies an upgrade or uninstall renamed aside next to an installed binary
/// (`codegraphV[.exe].old`, `….old-<stamp>`), and staged replacements a cancelled install left
/// behind — `.codegraphV-<guid>.new.exe` from `install-rust.ps1`, `.codegraphV.new.XXXXXX` from
/// `install-rust.sh`'s `mktemp`: stale once no process maps them.
pub fn stale_copies(dir: &Path) -> Vec<PathBuf> {
    let old = format!("{}.old", exe_name());
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let staged = name.starts_with(".codegraphV-") || name.starts_with(".codegraphV.new.");
            (name.starts_with(&old) || staged) && e.path().is_file()
        })
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// Delete each of `paths` now, or (Windows, a file still in use) once this process has exited.
/// `dirs` are removed afterwards when empty. Returns false when a deletion could not even be
/// scheduled.
pub fn delete_now_or_after_exit(paths: &[PathBuf], dirs: &[PathBuf]) -> bool {
    let locked: Vec<PathBuf> = paths.iter().filter(|p| std::fs::remove_file(p).is_err() && p.exists()).cloned().collect();
    if locked.is_empty() {
        for d in dirs {
            let _ = std::fs::remove_dir(d);
        }
        return true;
    }
    #[cfg(windows)]
    {
        delete_after_exit(&locked, dirs).is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// A hidden helper waits for this PID, removes `paths`, then the `dirs` left empty.
#[cfg(windows)]
fn delete_after_exit(paths: &[PathBuf], dirs: &[PathBuf]) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // Use .NET primitives: cleanup must also work when PowerShell's optional
    // management modules cannot load under an isolated or damaged user profile.
    let mut script = format!("try {{ [Diagnostics.Process]::GetProcessById({}).WaitForExit() }} catch {{}}", std::process::id());
    for path in paths {
        script.push_str(&format!(
            "; for ($i = 0; $i -lt 50 -and [IO.File]::Exists({a}); $i++) {{ try {{ [IO.File]::Delete({a}) }} catch {{}}; [Threading.Thread]::Sleep(200) }}",
            a = ps_quote(&path.to_string_lossy())
        ));
    }
    for d in dirs {
        script.push_str(&format!("; try {{ [IO.Directory]::Delete({}) }} catch {{}}", ps_quote(&d.to_string_lossy())));
    }
    crate::upgrade::windows_powershell()
        .args(["-NonInteractive", "-Command", &script])
        // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP: hidden, and a Ctrl+C in this console does not
        // reach it. Not DETACHED_PROCESS — PowerShell without a console never starts.
        .creation_flags(0x0800_0000 | 0x0000_0200)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    Ok(())
}

/// Print one line per removal. Returns the paths left behind. @param plan: what to remove.
/// @param exe: this program. @param env: reads a variable. @param home: the user's home directory.
pub fn execute(plan: &Plan, exe: &Path, env: &dyn Fn(&str) -> Option<String>, home: &Path) -> Vec<PathBuf> {
    let dedicated = default_install_dir(env, home);
    let mut leftovers = Vec::new();
    for binary in &plan.binaries {
        let dir = binary.parent().unwrap_or(Path::new("")).to_path_buf();
        let is_dedicated = cfg!(windows) && same_file(&dir, &dedicated);
        let running = same_file(binary, exe);
        // Copies earlier upgrades renamed aside go too, so the folder is left empty.
        let mut stale = stale_copies(&dir);
        // Windows cannot delete a running exe but can rename it; it is deleted after we exit.
        let removed = if cfg!(windows) && running {
            let aside = binary.with_file_name(format!("{}.old-{}", exe_name(), std::process::id()));
            let moved = std::fs::rename(binary, &aside).is_ok();
            stale.push(aside);
            moved
        } else {
            std::fs::remove_file(binary).is_ok()
        };
        if removed {
            // The verified-install marker the install scripts write beside it.
            let marker = dir.join(codegraph_mcp::handoff::VERIFIED_MARKER);
            if marker.is_file() {
                stale.push(marker);
            }
            stale.extend(crate::upgrade::rollback_files(&dir));
            println!("Removed the codegraphV CLI: {}", binary.display());
            if remove_from_user_path(&dir) {
                println!("Removed {} from your user PATH.", dir.display());
            }
            let dirs: Vec<PathBuf> =
                if is_dedicated { std::iter::once(dir.clone()).chain(dir.parent().map(Path::to_path_buf)).collect() } else { Vec::new() };
            if !delete_now_or_after_exit(&stale, &dirs) {
                println!("Could not remove old copies next to it: {}", stale.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "));
            }
        } else {
            println!(
                "Could not remove {} (is a codegraphV process still running it?). Close your agent sessions and delete it.",
                binary.display()
            );
            leftovers.push(binary.clone());
        }
    }
    if let Some(root) = &plan.source_root {
        println!(
            "This codegraphV runs from a source checkout at {}; it was not removed.",
            root.display()
        );
    }
    leftovers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_path_entry_is_dropped_case_insensitively() {
        assert_eq!(
            path_without(r"C:\a;C:\Users\X\AppData\Local\codegraphV\bin\;D:\b", r"c:\users\x\appdata\local\codegraphV\bin").as_deref(),
            Some(r"C:\a;D:\b")
        );
        assert_eq!(path_without(r"C:\a;D:\b", r"C:\codegraphV\bin"), None);
    }

    #[test]
    fn stale_copies_finds_renamed_aside_and_staged_replacements() {
        let dir = tempfile::tempdir().unwrap();
        // The binary's own name is per-OS, so the names are built from it rather than hard-coded.
        let live = exe_name().to_owned();
        let old = format!("{live}.old");
        let old_stamped = format!("{live}.old-010508");
        let staged_ps = ".codegraphV-4adb58b5-948b-4d4b-b1c5-63d78fe261d2.new.exe".to_owned();
        let staged_sh = ".codegraphV.new.Ab12Cd".to_owned();
        for name in [&live, &old, &old_stamped, &staged_ps, &staged_sh, "notes.txt"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let found: Vec<String> =
            stale_copies(dir.path()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let mut expected = vec![old.clone(), old_stamped.clone(), staged_ps.clone(), staged_sh.clone()];
        expected.sort();
        assert_eq!(found, expected, "the running binary and unrelated files are not stale copies");
    }

    /// The previous binary an upgrade keeps is as large as the installed one; uninstall takes it and its records, and nothing else in a shared folder.
    #[test]
    #[cfg(unix)]
    fn uninstall_removes_what_an_upgrade_kept_to_roll_back_with() {
        let home = tempfile::tempdir().unwrap();
        let env = |_: &str| None;
        let dir = default_install_dir(&env, home.path());
        std::fs::create_dir_all(&dir).unwrap();
        for name in [exe_name(), codegraph_mcp::handoff::VERIFIED_MARKER, "codegraphV.prev", "codegraphV.prev.version", "codegraphV.prev.sha256", "other-tool", "codegraphV.prev-notes"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        let exe = dir.join(exe_name());
        assert_eq!(execute(&plan(&exe, &env, home.path()), &exe, &env, home.path()), Vec::<PathBuf>::new());
        let mut left: Vec<String> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["codegraphV.prev-notes", "other-tool"]);
    }

    #[test]
    fn plan_takes_installed_copies_and_reports_a_source_build() {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("install");
        std::fs::create_dir_all(&install).unwrap();
        let copy = install.join(exe_name());
        std::fs::write(&copy, "bin").unwrap();
        let home = root.path().join("home");
        let vars = |name: &str| match name {
            "CODEGRAPHV_INSTALL_DIR" => Some(install.to_string_lossy().into_owned()),
            "LOCALAPPDATA" => Some(home.to_string_lossy().into_owned()),
            _ => None,
        };
        let p = plan(&copy, &vars, &home);
        assert_eq!(p.binaries, vec![copy.clone()], "deduplicated");
        assert_eq!(p.source_root, None);

        let repo = root.path().join("repo");
        std::fs::create_dir_all(repo.join("target").join("release")).unwrap();
        std::fs::write(repo.join("Cargo.toml"), "[workspace]").unwrap();
        let built = repo.join("target").join("release").join(exe_name());
        std::fs::write(&built, "bin").unwrap();
        let none = |_: &str| None;
        let p = plan(&built, &none, &home);
        assert_eq!(p.source_root.as_deref(), Some(repo.as_path()));
        assert!(p.binaries.is_empty());
    }
}
