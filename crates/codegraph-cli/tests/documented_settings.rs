//! Every `CODEGRAPHV_*` setting the program reads is on the site's configuration page, and that
//! page names none it does not read.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const PAGE: &str = "site/src/content/docs/getting-started/configuration.md";
/// What sets these is a build or a test of this repository, not a person who uses the program.
const NOT_SETTINGS: [&str; 3] = ["CODEGRAPHV_WRITE_REFERENCE", "CODEGRAPHV_START", "CODEGRAPHV_END"];

/// @param dir: a folder. @param found: takes every source file under it that ships with the program.
fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs" || ext == "ts") {
            found.push(path);
        }
    }
}

/// @param text: a file's text. @param names: takes every whole `CODEGRAPHV_*` name in it.
fn settings(text: &str, names: &mut BTreeSet<String>) {
    for (at, prefix) in text.match_indices("CODEGRAPHV_") {
        let rest = &text[at + prefix.len()..];
        let end = rest.find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')).unwrap_or(rest.len());
        if end > 0 && !rest[..end].ends_with('_') && !text[..at].ends_with('_') {
            names.insert(format!("{prefix}{}", &rest[..end]));
        }
    }
}

#[test]
fn every_setting_is_documented_and_every_documented_setting_exists() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = vec![root.join("install-rust.sh"), root.join("install-rust.ps1")];
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut read = BTreeSet::new();
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
        settings(text.split("#[cfg(test)]\nmod tests").next().unwrap(), &mut read);
    }
    read.retain(|name| !NOT_SETTINGS.contains(&name.as_str()));
    let mut documented = BTreeSet::new();
    settings(&std::fs::read_to_string(root.join(PAGE)).unwrap(), &mut documented);

    let missing: Vec<_> = read.difference(&documented).collect();
    assert!(missing.is_empty(), "{PAGE} does not name {missing:?}");
    let unknown: Vec<_> = documented.difference(&read).collect();
    assert!(unknown.is_empty(), "{PAGE} names {unknown:?}, which nothing reads");
}
