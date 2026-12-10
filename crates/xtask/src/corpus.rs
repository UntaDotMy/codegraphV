//! The benchmark's source trees: a crate from the local cargo registry, or this repository at a
//! pinned revision, copied fresh into a work folder so every run indexes the same files.

use crate::truth::SKIP_DIRS;
use std::path::{Path, PathBuf};

/// Where a repository's source comes from (`queries.json`).
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// A crate folder name under the cargo registry's `src/*/`, e.g. `serde_json-1.0.145`.
    Cargo(String),
    /// This repository at a revision.
    Git { rev: String },
}

/// The cargo registry's source folder: `$CARGO_HOME/registry/src`, else `~/.cargo/registry/src`.
pub fn registry_src() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("CARGO_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(home).join("registry").join("src"));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())?;
    Some(
        PathBuf::from(home)
            .join(".cargo")
            .join("registry")
            .join("src"),
    )
}

/// A fresh copy of `source` at `dest`: whatever was there is removed first.
pub fn prepare(source: &Source, repo_root: &Path, dest: &Path) -> std::io::Result<()> {
    if dest.exists() {
        std::fs::remove_dir_all(dest)?;
    }
    std::fs::create_dir_all(dest)?;
    match source {
        Source::Cargo(name) => {
            let registry = registry_src()
                .ok_or_else(|| std::io::Error::other("no cargo home: set CARGO_HOME or HOME"))?;
            let mut indexes: Vec<PathBuf> = std::fs::read_dir(&registry)?
                .flatten()
                .map(|e| e.path())
                .collect();
            indexes.sort();
            let found = indexes
                .iter()
                .map(|i| i.join(name))
                .find(|p| p.is_dir())
                .ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        format!(
                            "{name} is not in {}: fetch it with cargo first",
                            registry.display()
                        ),
                    )
                })?;
            copy_tree(&found, dest, &SKIP_DIRS)
        }
        Source::Git { rev } => extract_revision(repo_root, rev, dest),
    }
}

/// Writes the tree of `rev` to `dest` through a throwaway index file, so the repository's own
/// index and working tree are never touched.
fn extract_revision(repo_root: &Path, rev: &str, dest: &Path) -> std::io::Result<()> {
    let scratch = tempfile_path(dest);
    let git = |args: &[&str]| -> std::io::Result<()> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo_root)
            .env("GIT_INDEX_FILE", &scratch)
            .output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(std::io::Error::other(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            )))
        }
    };
    let prefix = format!("--prefix={}/", dest.to_string_lossy().replace('\\', "/"));
    let result = git(&["read-tree", rev])
        .and_then(|_| git(&["checkout-index", "--all", "--force", &prefix]));
    let _ = std::fs::remove_file(&scratch);
    result
}

/// A scratch file beside `dest`, unique to it.
fn tempfile_path(dest: &Path) -> PathBuf {
    let name = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    dest.with_file_name(format!(".{name}.xtask-index-{}", std::process::id()))
}

/// What the index gates leave out of their copies, as the former `scripts/bench/proc_measure.py`
/// did: build output stays, since it is part of what an index of the tree reads.
pub const GATE_SKIP: [&str; 3] = [".git", ".codegraphV", "node_modules"];

/// Copies a folder, following links, and leaves out every entry named in `skip` at any depth.
pub fn copy_tree(from: &Path, to: &Path, skip: &[&str]) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        if skip.contains(&entry.file_name().to_string_lossy().as_ref()) {
            continue;
        }
        let (source, target) = (entry.path(), to.join(entry.file_name()));
        if std::fs::metadata(&source)?.is_dir() {
            copy_tree(&source, &target, skip)?;
        } else {
            std::fs::copy(&source, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "core.autocrlf=false",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[test]
    fn a_revision_is_extracted_without_touching_the_repository() {
        let repo = tempfile::tempdir().unwrap();
        git(repo.path(), &["init", "-q"]);
        std::fs::create_dir(repo.path().join("src")).unwrap();
        std::fs::write(repo.path().join("src/a.rs"), "pub fn old() {}\n").unwrap();
        git(repo.path(), &["add", "."]);
        git(repo.path(), &["commit", "-q", "-m", "one"]);
        let first = git(repo.path(), &["rev-parse", "HEAD"]);
        std::fs::write(repo.path().join("src/a.rs"), "pub fn new() {}\n").unwrap();
        std::fs::write(repo.path().join("b.rs"), "pub fn b() {}\n").unwrap();
        git(repo.path(), &["add", "."]);
        git(repo.path(), &["commit", "-q", "-m", "two"]);
        // Uncommitted work and the staging area must survive.
        std::fs::write(repo.path().join("b.rs"), "pub fn staged() {}\n").unwrap();
        git(repo.path(), &["add", "b.rs"]);
        let index_before = std::fs::read(repo.path().join(".git/index")).unwrap();

        let dest = tempfile::tempdir().unwrap();
        let out = dest.path().join("copy");
        std::fs::create_dir(&out).unwrap();
        std::fs::write(out.join("stale.rs"), "left from an earlier run\n").unwrap();
        prepare(&Source::Git { rev: first }, repo.path(), &out).unwrap();

        // Line endings follow the user's git config (core.autocrlf), as `git archive`'s did for
        // the v0.0.13 baseline; the text is what the revision holds.
        assert_eq!(
            std::fs::read_to_string(out.join("src/a.rs"))
                .unwrap()
                .replace('\r', ""),
            "pub fn old() {}\n"
        );
        assert!(!out.join("b.rs").exists(), "a file from a later commit");
        assert!(!out.join("stale.rs").exists(), "the destination is fresh");
        assert!(!out.join(".git").exists());
        assert_eq!(
            std::fs::read(repo.path().join(".git/index")).unwrap(),
            index_before,
            "the real index is untouched"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("b.rs")).unwrap(),
            "pub fn staged() {}\n"
        );
    }

    #[test]
    fn a_folder_copy_skips_index_and_build_folders() {
        let src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("src/nested")).unwrap();
        std::fs::write(src.path().join("src/nested/lib.rs"), "pub fn x() {}\n").unwrap();
        std::fs::write(src.path().join("Cargo.toml"), "[package]\n").unwrap();
        for skipped in SKIP_DIRS {
            std::fs::create_dir_all(src.path().join("src").join(skipped)).unwrap();
            std::fs::write(
                src.path().join("src").join(skipped).join("x.rs"),
                "pub fn y() {}\n",
            )
            .unwrap();
        }
        let dest = tempfile::tempdir().unwrap();
        let out = dest.path().join("copy");
        copy_tree(src.path(), &out, &SKIP_DIRS).unwrap();
        assert!(out.join("src/nested/lib.rs").is_file());
        assert!(out.join("Cargo.toml").is_file());
        for skipped in SKIP_DIRS {
            assert!(!out.join("src").join(skipped).exists(), "{skipped}");
        }
    }

    #[test]
    fn a_gate_copy_keeps_build_folders() {
        let src = tempfile::tempdir().unwrap();
        for folder in [".git", ".codegraphV", "node_modules", "target", "dist"] {
            std::fs::create_dir_all(src.path().join("src").join(folder)).unwrap();
            std::fs::write(
                src.path().join("src").join(folder).join("x.rs"),
                "fn y() {}
",
            )
            .unwrap();
        }
        let dest = tempfile::tempdir().unwrap();
        let out = dest.path().join("copy");
        copy_tree(src.path(), &out, &GATE_SKIP).unwrap();
        for kept in ["target", "dist"] {
            assert!(out.join("src").join(kept).join("x.rs").is_file(), "{kept}");
        }
        for skipped in GATE_SKIP {
            assert!(!out.join("src").join(skipped).exists(), "{skipped}");
        }
    }
}
