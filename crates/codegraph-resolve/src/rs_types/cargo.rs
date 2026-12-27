//! The crates of a project: what its manifests declare, and what cargo finds by the places of files.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ops::Bound;

/// A package with a manifest.
#[derive(Default, Debug)]
pub struct Package {
    /// Its folder, empty for the project's own.
    pub dir: String,
    pub name: String,
    /// The library's name in code and its first file.
    pub lib: Option<(String, String)>,
    /// The first files of its programs, tests, examples and benches.
    pub roots: Vec<String>,
    /// Those that the manifest names.
    pub named_roots: Vec<String>,
    /// The name of each dependency in code, and its package's name.
    pub deps: Vec<(String, String)>,
    /// The dependencies that keep the name their library has.
    kept: BTreeSet<String>,
}

/// One line of a manifest: its section, its key and its value as written.
struct Entry {
    section: String,
    key: String,
    value: String,
}

/// The entries of a manifest. @param text: the manifest.
fn entries(text: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut section = String::new();
    let mut open = 0i32;
    for line in text.lines() {
        let line = without_comment(line).trim();
        // @param text: a value.
        let depth = |text: &str| text.chars().fold(0, |n, c| n + matches!(c, '[' | '{') as i32 - matches!(c, ']' | '}') as i32);
        if open > 0 {
            if let Some(last) = out.last_mut() {
                last.value.push(' ');
                last.value.push_str(line);
            }
            open += depth(line);
            continue;
        }
        if line.starts_with('[') {
            section = line.trim_matches(['[', ']']).trim().replace(['"', '\''], "");
            out.push(Entry { section: section.clone(), key: String::new(), value: String::new() });
        } else if let Some((key, value)) = line.split_once('=') {
            out.push(Entry { section: section.clone(), key: key.trim().replace(['"', '\''], ""), value: value.trim().to_string() });
            open = depth(value).max(0);
        }
    }
    out
}

/// @param line: a line of a manifest.
fn without_comment(line: &str) -> &str {
    let mut quote = None;
    for (at, c) in line.char_indices() {
        match (quote, c) {
            (None, '#') => return &line[..at],
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    line
}

/// The text in quotes. @param value: a value.
fn text(value: &str) -> Option<String> {
    let value = value.trim();
    let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    Some(value[1..].split(quote).next()?.to_string())
}

/// What a key of an inline table is, and all after it. @param value: the table; @param key: the key.
fn within<'t>(value: &'t str, key: &str) -> Option<&'t str> {
    let at = value.match_indices(key).find(|(at, _)| {
        let is_start = value[..*at].trim_end().ends_with(['{', ',']);
        is_start && value[at + key.len()..].trim_start().starts_with('=')
    })?;
    value[at.0 + key.len()..].trim_start().strip_prefix('=')
}

/// @param dir: a folder; @param path: a path in it.
pub fn join(dir: &str, path: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => _ = parts.pop(),
            part => parts.push(part),
        }
    }
    parts.join("/")
}

/// @param package: a package's name.
fn code_name(package: &str) -> String {
    package.replace('-', "_")
}

/// The packages of a project. @param files: its files; @param read: reads one.
pub fn packages(files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<Package> {
    let known: BTreeSet<&str> = files.iter().map(String::as_str).collect();
    let mut dirs: BTreeSet<String> = BTreeSet::from([String::new()]);
    for file in &known {
        let mut dir = *file;
        while let Some((parent, _)) = dir.rsplit_once('/') {
            if !dirs.insert(parent.to_string()) {
                break;
            }
            dir = parent;
        }
    }
    let mut shared: Vec<(&str, Vec<Dependency>)> = Vec::new();
    let mut out: Vec<Package> = Vec::new();
    for dir in &dirs {
        let Some(manifest) = read(&join(dir, "Cargo.toml")) else { continue };
        let entries = entries(&manifest);
        if entries.iter().any(|entry| entry.section == "workspace" || entry.section.starts_with("workspace.")) {
            shared.push((dir, dependencies(&entries, true)));
        }
        let of_workspace = shared.iter().rev().find(|(root, _)| root.is_empty() || dir == root || dir.starts_with(&format!("{root}/")));
        out.push(package(dir, &entries, &known, of_workspace.map_or(&[], |(_, all)| all)));
    }
    let libraries: BTreeMap<String, String> = out.iter().filter_map(|package| Some((package.name.clone(), package.lib.as_ref()?.0.clone()))).collect();
    for package in &mut out {
        for (own, of) in &mut package.deps {
            if let Some(library) = libraries.get(of).filter(|_| package.kept.contains(own)) {
                own.clone_from(library);
            }
        }
    }
    out
}

/// A dependency as a manifest has it.
struct Dependency {
    /// What the manifest calls it.
    key: String,
    /// The package, if that is said.
    package: Option<String>,
    /// Whether the workspace says more about it.
    is_shared: bool,
}

/// The dependencies of a manifest. @param entries: its entries; @param is_workspace: whether those are asked for that a workspace has for its members.
fn dependencies(entries: &[Entry], is_workspace: bool) -> Vec<Dependency> {
    let mut out: Vec<Dependency> = Vec::new();
    for entry in entries {
        let Some((before, after)) = dependency_section(&entry.section) else { continue };
        if before.starts_with("workspace") != is_workspace {
            continue;
        }
        let (key, of) = match after {
            "" if entry.key.is_empty() => continue,
            "" => entry.key.split_once('.').unwrap_or((&entry.key, "")),
            key => (key, entry.key.as_str()),
        };
        let (package, is_shared) = match of {
            "" => (within(&entry.value, "package").and_then(text), within(&entry.value, "workspace").is_some()),
            "package" => (text(&entry.value), false),
            of => (None, of == "workspace"),
        };
        let at = out.iter().position(|known| known.key == key).unwrap_or(out.len());
        if at == out.len() {
            out.push(Dependency { key: key.to_string(), package: None, is_shared: false });
        }
        out[at].package = package.or(out[at].package.take());
        out[at].is_shared |= is_shared;
    }
    out
}

/// One package. @param dir: its folder; @param entries: its manifest; @param files: the project's files; @param shared: what its workspace has for its members.
fn package(dir: &str, entries: &[Entry], files: &BTreeSet<&str>, shared: &[Dependency]) -> Package {
    // @param section: a section; @param key: a key.
    let value = |section: &str, key: &str| entries.iter().find(|e| e.section == section && e.key == key).and_then(|e| text(&e.value));
    let mut out = Package { dir: dir.to_string(), name: value("package", "name").unwrap_or_default(), ..Package::default() };
    let lib = value("lib", "path").map_or_else(|| join(dir, "src/lib.rs"), |path| join(dir, &path));
    if files.contains(lib.as_str()) {
        out.lib = Some((code_name(&value("lib", "name").unwrap_or_else(|| out.name.clone())), lib));
    }
    let mut roots: BTreeSet<String> = BTreeSet::from([join(dir, "src/main.rs"), join(dir, "build.rs")]);
    for section in ["bin", "test", "example", "bench"] {
        out.named_roots.extend(entries.iter().filter(|e| e.section == section && e.key == "path").filter_map(|e| Some(join(dir, &text(&e.value)?))));
    }
    roots.extend(out.named_roots.iter().cloned());
    for folder in ["src/bin", "tests", "examples", "benches"] {
        let folder = format!("{}/", join(dir, folder));
        for file in files.range::<str, (Bound<&str>, Bound<&str>)>((Bound::Included(folder.as_str()), Bound::Unbounded)).take_while(|f| f.starts_with(&folder)) {
            let inner = &file[folder.len()..];
            if !inner.contains('/') && inner.ends_with(".rs") || inner.split_once('/').is_some_and(|(_, name)| name == "main.rs") {
                roots.insert(file.to_string());
            }
        }
    }
    out.roots = roots.into_iter().filter(|root| files.contains(root.as_str())).collect();
    let mut deps = dependencies(entries, false);
    deps.sort_by(|one, other| one.key.cmp(&other.key));
    for dep in deps {
        let of_all = shared.iter().find(|all| dep.is_shared && all.key == dep.key).and_then(|all| all.package.clone());
        let own = code_name(&dep.key);
        let Some(package) = dep.package.or(of_all).filter(|package| *package != dep.key) else {
            out.kept.insert(own.clone());
            out.deps.push((own, dep.key));
            continue;
        };
        out.deps.push((own, package));
    }
    out
}

/// What is before and after `dependencies` in a section's name. @param section: the name.
fn dependency_section(section: &str) -> Option<(&str, &str)> {
    let at = section.find("dependencies")?;
    let after = &section[at + "dependencies".len()..];
    (after.is_empty() || after.starts_with('.')).then(|| (section[..at].trim_end_matches('.'), after.trim_start_matches('.')))
}

/// The files that no other file declares as its module, those first that a crate begins with and that are higher up. @param left: the files no crate reached.
pub fn loose_roots(left: &HashSet<String>) -> Vec<String> {
    let mut out: Vec<String> = left.iter().cloned().collect();
    // @param path: a file.
    let rank = |path: &str| (!(path.ends_with("lib.rs") || path.ends_with("main.rs")), path.matches('/').count());
    out.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_and_the_places_of_files_say_what_the_crates_are() {
        let files: Vec<String> = ["src/lib.rs", "src/a.rs", "src/bin/x.rs", "src/bin/y/main.rs", "src/bin/y/z.rs", "tests/t.rs", "tests/common/mod.rs", "sub/code.rs", "sub/examples/e.rs"].map(String::from).to_vec();
        // @param path: the file.
        let read = |path: &str| match path {
            "Cargo.toml" => Some("[package]\nname = \"my-crate\" # a \"name\"\n[dependencies]\nserde = \"1\"\nother-name = { version = \"1\", package = \"sub-crate\" }\n[target.'cfg(unix)'.dependencies.libc]\nversion = \"1\"\n[dev-dependencies]\nrand.workspace = true\n[features]\na = [\n \"b\",\n]\n".to_string()),
            "sub/Cargo.toml" => Some("[package]\nname = \"sub-crate\"\n[lib]\npath = \"code.rs\"\nname = \"sub\"\n".to_string()),
            _ => None,
        };
        let found = packages(&files, &read);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].lib, Some(("my_crate".into(), "src/lib.rs".into())));
        assert_eq!(found[0].roots, ["src/bin/x.rs", "src/bin/y/main.rs", "tests/t.rs"]);
        let deps: Vec<(&str, &str)> = found[0].deps.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(deps, [("libc", "libc"), ("other_name", "sub-crate"), ("rand", "rand"), ("serde", "serde")]);
        assert_eq!((found[1].lib.clone(), &found[1].roots), (Some(("sub".into(), "sub/code.rs".into())), &vec!["sub/examples/e.rs".to_string()]));
    }

    #[test]
    fn a_dependency_goes_by_the_name_of_its_library_unless_it_is_renamed() {
        let files: Vec<String> = ["app/src/main.rs", "store/src/lib.rs", "other/src/main.rs"].map(String::from).to_vec();
        // @param path: the file.
        let read = |path: &str| {
            let text = match path {
                "Cargo.toml" => "[workspace]\nmembers = [\"*\"]\n[workspace.dependencies]\nshelf = { path = \"store\", package = \"acme-store\" }\nacme-store.path = \"store\"\n[workspace.dependencies.place]\npath = \"store\"\npackage = \"acme-store\"\n",
                "store/Cargo.toml" => "[package]\nname = \"acme-store\"\n[lib]\nname = \"store\"\n",
                "app/Cargo.toml" => "[package]\nname = \"app\"\n[dependencies]\nacme-store = { workspace = true }\n[dev-dependencies]\nshelf.workspace = true\n[dependencies.place]\nworkspace = true\n",
                "other/Cargo.toml" => "[package]\nname = \"other\"\n[dependencies]\nacme-store = { path = \"../store\" }\nshelf = \"1\"\n",
                _ => return None,
            };
            Some(text.to_string())
        };
        let found = packages(&files, &read);
        // @param name: a package.
        let deps = |name: &str| found.iter().find(|p| p.name == name).unwrap().deps.iter().map(|(own, of)| format!("{own} {of}")).collect::<Vec<_>>();
        assert_eq!(deps("app"), ["store acme-store", "place acme-store", "shelf acme-store"]);
        assert_eq!(deps("other"), ["store acme-store", "shelf shelf"]);
    }
}
