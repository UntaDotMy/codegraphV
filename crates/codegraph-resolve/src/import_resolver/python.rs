//! Python module resolution — the Python half of `import-resolver.ts`.
//!
//! Python imports name MODULES (`pkg.sub.mod`, `..sibling`), which the interpreter finds by
//! searching `sys.path` roots, so the answer depends on where packages start — not on any file
//! that merely ends in `pkg/sub/mod.py`.
//!
//! Two kinds of root, both derived from evidence:
//!  - PROJECT roots — what `sys.path` holds for any code in the repo: the repo root; each service
//!    root (a directory with its own `pyproject.toml`, `setup.cfg` or `setup.py`); the `src/` of
//!    any of those; the package directories their build config declares; and the import paths a
//!    config at the top of the repo declares for pytest or Pyright
//!    (`declared_python_import_paths`). These may answer an importer anywhere, but only
//!    unambiguously.
//!  - LOCAL roots — the parent of every top-level regular package, a script's own directory, a
//!    namespace package's parent seen from inside it, and an import path declared by a config
//!    below the top, or lying in a folder like `tests/` (`python_import_root_at`). These answer
//!    only importers within their REACH: a fixture's `tests/fixtures/proj/requests/` must never
//!    become the application's `requests`.

use super::{find_exported_symbol, resolve_import_path, Want};
use crate::ctx::Ctx;
use crate::types::{ImportMapping, NodeRef};
use codegraph_extract::strip_comments::{strip_comments_for_regex, utf16_to_byte_offset};
use codegraph_jsre::{re, utf16_len};
use codegraph_types::jscompat::js_trim;
use codegraph_types::{nodepath, Language, NodeKind};
use indexmap::{IndexMap, IndexSet};
use sha1::{Digest, Sha1};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct Heads {
    pub concrete: Vec<String>,
    pub namespace: Vec<String>,
}

pub struct PythonModuleIndex {
    pub files: HashSet<String>,
    /// Directories holding an `__init__.py` — regular packages.
    pub package_dirs: IndexSet<String>,
    /// Every directory that holds a `.py` file at any depth — namespace candidates.
    pub dirs: IndexSet<String>,
    pub project_roots: IndexSet<String>,
    /// Local roots, each with the directory whose importers it may answer.
    pub local_roots: IndexMap<String, String>,
    /// Per top-level name, the roots (project and local) that provide it, split by kind.
    heads_by_name: RefCell<HashMap<String, Rc<Heads>>>,
}

#[derive(Default)]
pub struct PythonModuleIndexes(RefCell<Option<Rc<PythonModuleIndex>>>);

#[derive(Default)]
pub struct PythonStarExportMemo(RefCell<HashMap<String, Option<Rc<HashSet<String>>>>>);

/// Directory names that, by near-universal convention, hold code that is not the project's
/// importable API: test inputs, sample projects, vendored copies.
const PYTHON_NON_PROJECT_DIRS: &[&str] =
    &["tests", "test", "testing", "fixtures", "testdata", "examples", "example", "samples", "vendor", "third_party"];

/// `sys.stdlib_module_names`, less the private `_x` modules. A folder only a script has on
/// its path never takes one of these. CPython's own `test` package is not one of them.
const PYTHON_STDLIB_MODULES: &[&str] = &[
    "__future__", "abc", "annotationlib", "antigravity", "argparse", "array", "ast", "asyncio", "atexit", "base64", "bdb",
    "binascii", "bisect", "builtins", "bz2", "cProfile", "calendar", "cmath", "cmd", "code", "codecs", "codeop", "collections",
    "colorsys", "compileall", "compression", "concurrent", "configparser", "contextlib", "contextvars", "copy", "copyreg", "csv",
    "ctypes", "curses", "dataclasses", "datetime", "dbm", "decimal", "difflib", "dis", "doctest", "email", "encodings", "ensurepip",
    "enum", "errno", "faulthandler", "fcntl", "filecmp", "fileinput", "fnmatch", "fractions", "ftplib", "functools", "gc", "genericpath",
    "getopt", "getpass", "gettext", "glob", "graphlib", "grp", "gzip", "hashlib", "heapq", "hmac", "html", "http", "idlelib", "imaplib",
    "importlib", "inspect", "io", "ipaddress", "itertools", "json", "keyword", "linecache", "locale", "logging", "lzma", "mailbox",
    "marshal", "math", "mimetypes", "mmap", "modulefinder", "msvcrt", "multiprocessing", "netrc", "nt", "ntpath", "nturl2path", "numbers",
    "opcode", "operator", "optparse", "os", "pathlib", "pdb", "pickle", "pickletools", "pkgutil", "platform", "plistlib", "poplib", "posix",
    "posixpath", "pprint", "profile", "profiling", "pstats", "pty", "pwd", "py_compile", "pyclbr", "pydoc", "pydoc_data", "pyexpat", "queue",
    "quopri", "random", "re", "readline", "reprlib", "resource", "rlcompleter", "runpy", "sched", "secrets", "select", "selectors", "shelve",
    "shlex", "shutil", "signal", "site", "smtplib", "socket", "socketserver", "sqlite3", "ssl", "stat", "statistics", "string", "stringprep",
    "struct", "subprocess", "symtable", "sys", "sysconfig", "syslog", "tabnanny", "tarfile", "tempfile", "termios", "textwrap", "this",
    "threading", "time", "timeit", "tkinter", "token", "tokenize", "tomllib", "trace", "traceback", "tracemalloc", "tty", "turtle",
    "turtledemo", "types", "typing", "unicodedata", "unittest", "urllib", "uuid", "venv", "warnings", "wave", "weakref", "webbrowser",
    "winreg", "winsound", "wsgiref", "xml", "xmlrpc", "zipapp", "zipfile", "zipimport", "zlib", "zoneinfo",
];

/// Whether a module is one of Python's own. @param specifier: its dotted name.
pub(crate) fn python_stdlib_module(specifier: &str) -> bool {
    let head = specifier.split('.').next().unwrap_or("");
    PYTHON_STDLIB_MODULES.contains(&head)
}

pub fn parent_dir(dir: &str) -> String {
    match dir.rfind('/') {
        Some(i) => dir[..i].to_string(),
        None => String::new(),
    }
}

pub fn join_rel(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

/// Whether `dir` is `scope` or inside it.
fn is_within(dir: &str, scope: &str) -> bool {
    scope.is_empty() || dir == scope || dir.starts_with(&format!("{scope}/"))
}

fn python_module_index(ctx: &Ctx) -> Rc<PythonModuleIndex> {
    let memo = ctx.memo::<PythonModuleIndexes>();
    if let Some(i) = memo.0.borrow().as_ref() {
        return Rc::clone(i);
    }
    let index = Rc::new(build_python_module_index(ctx));
    *memo.0.borrow_mut() = Some(Rc::clone(&index));
    index
}

fn build_python_module_index(ctx: &Ctx) -> PythonModuleIndex {
    let mut files: HashSet<String> = HashSet::new();
    let mut package_dirs: IndexSet<String> = IndexSet::new();
    let mut dirs: IndexSet<String> = IndexSet::from([String::new()]);
    for f in ctx.get_all_files() {
        let norm = f.replace('\\', "/");
        if !re!(r"\.py$").is_match(&norm) {
            continue;
        }
        files.insert(norm.clone());
        let dir = parent_dir(&norm);
        if norm == "__init__.py" || norm.ends_with("/__init__.py") {
            package_dirs.insert(dir.clone());
        }
        let mut d = dir;
        while !d.is_empty() && !dirs.contains(&d) {
            dirs.insert(d.clone());
            d = parent_dir(&d);
        }
    }

    // Where a service's roots may answer from: everywhere (None), only itself when a package
    // encloses it, or the nearest enclosing directory named as non-project code.
    let service_reach = |service: &str| -> Option<String> {
        if package_dirs.contains(service) {
            return Some(service.to_string());
        }
        let mut a = parent_dir(service);
        while !a.is_empty() {
            if package_dirs.contains(&a) {
                return Some(service.to_string());
            }
            let last = &a[a.rfind('/').map_or(0, |i| i + 1)..];
            if PYTHON_NON_PROJECT_DIRS.contains(&last) {
                return Some(a);
            }
            a = parent_dir(&a);
        }
        None
    };

    let mut project_roots: IndexSet<String> = IndexSet::from([String::new()]);
    let mut local_roots: IndexMap<String, String> = IndexMap::new();
    let add_local = |local_roots: &mut IndexMap<String, String>, root: String, reach: String| {
        let replace = match local_roots.get(&root) {
            None => true,
            // Two claims on one root: the wider reach wins.
            Some(prior) => is_within(prior, &reach),
        };
        if replace {
            local_roots.insert(root, reach);
        }
    };
    for dir in &package_dirs {
        let mut top = dir.clone();
        while !top.is_empty() && package_dirs.contains(&parent_dir(&top)) {
            top = parent_dir(&top);
        }
        if !top.is_empty() {
            add_local(&mut local_roots, parent_dir(&top), parent_dir(&top));
        }
    }
    // Whether `dir` is a regular package or lies inside one.
    let in_package = |dir: &str| -> bool {
        let mut d = dir.to_string();
        while !d.is_empty() {
            if package_dirs.contains(&d) {
                return true;
            }
            d = parent_dir(&d);
        }
        false
    };
    // The directories that hold another directory of Python.
    let with_subdirs: HashSet<String> = dirs.iter().filter(|d| !d.is_empty()).map(|d| parent_dir(d)).collect();
    for service in &dirs {
        let has_config = files.contains(&join_rel(service, "setup.py"))
            || ctx.file_exists(&join_rel(service, "pyproject.toml"))
            || ctx.file_exists(&join_rel(service, "setup.cfg"));
        let is_service = has_config || service.is_empty();
        // A tool's own config file (`pytest.ini`, `pyrightconfig.json`) can sit in a folder with
        // no build config, and looking for one is six probes of the disk (`pytest.toml`,
        // `.pytest.toml`, `pytest.ini`, `.pytest.ini`, `tox.ini`, `pyrightconfig.json`). So
        // it is looked for only where it can name a folder: in one that holds another folder of
        // Python, and is no part of a package, which is not where a tool is run from. That leaves
        // out the leaves of the tree, nearly all of it, and a tree of packages whole.
        if !is_service && (!with_subdirs.contains(service) || in_package(service)) {
            continue;
        }
        // The folder's config files, each read once. A build config is read as it always was,
        // outright, and a folder that is no service was just asked for both and has neither. A
        // tool's own file is read only if it is there.
        let texts: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
        let read = |name: &str| -> Option<String> {
            if let Some(text) = texts.borrow().get(name) {
                return text.clone();
            }
            let file = join_rel(service, name);
            let text = if name == "pyproject.toml" || name == "setup.cfg" {
                if is_service { ctx.read_file(&file).map(|t| t.to_string()) } else { None }
            } else if ctx.file_exists(&file) {
                ctx.read_file(&file).map(|t| t.to_string())
            } else {
                None
            };
            texts.borrow_mut().insert(name.to_string(), text.clone());
            text
        };
        if is_service {
            let reach = if service.is_empty() { None } else { service_reach(service) };
            let mut roots = vec![service.clone()];
            let src = join_rel(service, "src");
            if dirs.contains(&src) && !package_dirs.contains(&src) {
                roots.push(src);
            }
            for declared in declared_python_roots(&read, service) {
                if dirs.contains(&declared) {
                    roots.push(declared);
                }
            }
            for root in roots {
                match &reach {
                    None => {
                        project_roots.insert(root);
                    }
                    Some(r) => add_local(&mut local_roots, root, r.clone()),
                }
            }
        }
        for written in declared_python_import_paths(&read) {
            let Some((root, reach)) = python_import_root_at(service, &written) else { continue };
            if !dirs.contains(&root) {
                continue;
            }
            if reach.is_empty() {
                project_roots.insert(root);
            } else {
                add_local(&mut local_roots, root, reach);
            }
        }
    }
    for root in &project_roots {
        local_roots.shift_remove(root);
    }
    PythonModuleIndex { files, package_dirs, dirs, project_roots, local_roots, heads_by_name: RefCell::new(HashMap::new()) }
}

/// Package roots a build config declares, relative to the repo root. `read` gives a file of the
/// service by name, or `None`.
fn declared_python_roots(read: &dyn Fn(&str) -> Option<String>, service: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |raw: &str| {
        let t = js_trim(raw);
        let t = re!(r#"^["']|["']$"#, "g").replace_all_str(t, "");
        let t = re!(r"^\.(?:/|$)").replace_all_str(&t, "");
        let dir = re!(r"/+$").replace_all_str(&t, "");
        if dir.is_empty() || nodepath::leaves_root(&dir) {
            return;
        }
        out.push(join_rel(service, &dir));
    };
    if let Some(toml) = read("pyproject.toml").filter(|s| !s.is_empty()) {
        for (table, body) in ini_tables(&toml) {
            match table.as_str() {
                "tool.setuptools.packages.find" => {
                    if let Some(m) = re!(r"^\s*where\s*=\s*\[([^\]]*)\]", "m").captures(&body) {
                        for item in m.text(1).unwrap().split(',') {
                            add(item);
                        }
                    }
                }
                "tool.setuptools.package-dir" => {
                    if let Some(m) = re!(r#"^\s*["']{2}\s*=\s*["']([^"']+)["']"#, "m").captures(&body) {
                        add(m.text(1).unwrap());
                    }
                }
                "tool.setuptools" => {
                    if let Some(m) = re!(r#"package-dir\s*=\s*\{[^}]*?["']{2}\s*=\s*["']([^"']+)["']"#).captures(&body) {
                        add(m.text(1).unwrap());
                    }
                }
                "tool.poetry" => {
                    if let Some(pkgs) = re!(r"^\s*packages\s*=\s*\[([\s\S]*?)\]\s*$", "m").captures(&body) {
                        for m in re!(r#"\bfrom\s*=\s*["']([^"']+)["']"#, "g").captures_iter(pkgs.text(1).unwrap()) {
                            add(m.text(1).unwrap());
                        }
                    }
                }
                "tool.hatch.build.targets.wheel" => {
                    if let Some(pkgs) = re!(r"^\s*packages\s*=\s*\[([^\]]*)\]", "m").captures(&body) {
                        for item in pkgs.text(1).unwrap().split(',') {
                            let p = re!(r#"^["']|["']$"#, "g").replace_all_str(js_trim(item), "");
                            if let Some(slash) = p.rfind('/') {
                                add(&p[..slash]);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(cfg) = read("setup.cfg").filter(|s| !s.is_empty()) {
        for (table, body) in ini_tables(&cfg) {
            if table == "options" {
                if let Some(m) = re!(r"^\s*package_dir\s*=\s*(?:\n\s+)?=\s*(\S+)\s*$", "m").captures(&body) {
                    add(m.text(1).unwrap());
                }
            } else if table == "options.packages.find" {
                if let Some(m) = re!(r"^\s*where\s*=\s*(\S+)\s*$", "m").captures(&body) {
                    add(m.text(1).unwrap());
                }
            }
        }
    }
    out
}

/// The import paths the tool configs of one folder declare, as written there: pytest's
/// `pythonpath` and Pyright's `extraPaths`, the two settings that say "modules are imported from
/// this folder" and nothing else (upstream #3470). `import helpers` in `tests/test_attr.py` is
/// `server/helpers.py` in a project whose `pyproject.toml` says `pythonpath = ["server"]`, and no
/// `__init__.py` chain or `src/` convention shows it.
///
/// Each tool is read as it reads itself, so a setting it ignores declares nothing:
///  - pytest takes one config file, the first of `pytest.toml`, `.pytest.toml`, `pytest.ini` and
///    `.pytest.ini` that exists, whatever it holds, then `pyproject.toml` with a `[tool.pytest]`
///    or `[tool.pytest.ini_options]` table, `tox.ini` with `[pytest]`, `setup.cfg` with
///    `[tool:pytest]`.
///  - Pyright and BasedPyright take `pyrightconfig.json`, and their `pyproject.toml` tables only
///    without one. The `extraPaths` of one execution environment are that environment's, and are
///    not read.
///
/// `read` gives a file of the folder by name, or `None`. A sync reads them through a fresh
/// context, so a config added or removed since the last pass is seen.
pub fn declared_python_import_paths(read: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for written in pytest_python_path(read).into_iter().chain(pyright_extra_paths(read)) {
        if !written.is_empty() && !out.contains(&written) {
            out.push(written);
        }
    }
    out
}

/// The bodies of the tables of `content` named one of `names`; none for a file that is not there.
fn table_bodies(content: Option<&str>, names: &[&str]) -> Vec<String> {
    match content {
        Some(c) if !c.is_empty() => ini_tables(c).into_iter().filter(|(name, _)| names.contains(&name.as_str())).map(|(_, body)| body).collect(),
        _ => Vec::new(),
    }
}

/// pytest's `pythonpath`, from the one config file pytest takes ([`declared_python_import_paths`]).
fn pytest_python_path(file: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let toml = |bodies: Vec<String>| -> Vec<String> { bodies.iter().flat_map(|b| toml_path_list(b, TomlPathKey::PythonPath, true)).collect() };
    let ini = |bodies: Vec<String>| -> Vec<String> { bodies.iter().flat_map(|b| ini_path_list(b)).collect() };
    for name in ["pytest.toml", ".pytest.toml"] {
        if let Some(text) = file(name) {
            return toml(table_bodies(Some(&text), &["pytest"]));
        }
    }
    for name in ["pytest.ini", ".pytest.ini"] {
        if let Some(text) = file(name) {
            return ini(table_bodies(Some(&text), &["pytest"]));
        }
    }
    // The other three are pytest's only with its table in them.
    let pyproject = table_bodies(file("pyproject.toml").as_deref(), &["tool.pytest", "tool.pytest.ini_options"]);
    if !pyproject.is_empty() {
        return toml(pyproject);
    }
    let tox = table_bodies(file("tox.ini").as_deref(), &["pytest"]);
    if !tox.is_empty() {
        return ini(tox);
    }
    ini(table_bodies(file("setup.cfg").as_deref(), &["tool:pytest"]))
}

/// Pyright's and BasedPyright's project-wide `extraPaths` ([`declared_python_import_paths`]).
fn pyright_extra_paths(file: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    if let Some(json) = file("pyrightconfig.json") {
        // Pyright reads it as JSON with comments and trailing commas.
        let config = jsonc_parser::parse_to_serde_value(&json, &jsonc_parser::ParseOptions::default()).ok().flatten();
        return match config.as_ref().and_then(|c| c.get("extraPaths")).and_then(|e| e.as_array()) {
            Some(items) => items.iter().filter_map(|i| i.as_str().map(str::to_string)).collect(),
            None => Vec::new(),
        };
    }
    table_bodies(file("pyproject.toml").as_deref(), &["tool.pyright", "tool.basedpyright"])
        .iter()
        .flat_map(|b| toml_path_list(b, TomlPathKey::ExtraPaths, false))
        .collect()
}

/// The key whose value [`toml_path_list`] reads.
#[derive(Clone, Copy)]
enum TomlPathKey {
    PythonPath,
    ExtraPaths,
}

/// The strings of the TOML value of `key` in a table body: the items of an array, which may run
/// over lines with comments and a trailing comma, or, where `split_string` says a plain string is
/// a space-separated list (pytest's `ini_options`, kept in the form of the INI file they replace),
/// its words.
fn toml_path_list(body: &str, key: TomlPathKey, split_string: bool) -> Vec<String> {
    let at = match key {
        TomlPathKey::PythonPath => re!(r#"^[ \t]*["']?pythonpath["']?[ \t]*=[ \t]*"#, "m").find(body),
        TomlPathKey::ExtraPaths => re!(r#"^[ \t]*["']?extraPaths["']?[ \t]*=[ \t]*"#, "m").find(body),
    };
    let Some(at) = at else { return Vec::new() };
    let chars: Vec<char> = body[at.end()..].chars().collect();
    let mut i = 0usize;
    // The string that starts at `i`, leaving `i` past it; None where there is none on that line.
    let string = |i: &mut usize| -> Option<String> {
        let quote = *chars.get(*i)?;
        if (quote != '"' && quote != '\'') || (chars.get(*i + 1) == Some(&quote) && chars.get(*i + 2) == Some(&quote)) {
            return None;
        }
        let mut value = String::new();
        *i += 1;
        while *i < chars.len() {
            let ch = chars[*i];
            if ch == quote {
                *i += 1;
                return Some(value);
            }
            if ch == '\n' || ch == '\r' {
                return None;
            }
            // A basic string escapes a backslash or a quote; a literal one escapes nothing.
            if ch == '\\' && quote == '"' {
                *i += 1;
                if let Some(&next) = chars.get(*i) {
                    value.push(next);
                }
            } else {
                value.push(ch);
            }
            *i += 1;
        }
        None
    };
    if chars.first() != Some(&'[') {
        let one = if split_string { string(&mut i) } else { None };
        return one.map_or_else(Vec::new, |s| s.split_whitespace().map(str::to_string).collect());
    }
    let mut out = Vec::new();
    i = 1;
    while i < chars.len() && chars[i] != ']' {
        match chars[i] {
            '#' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            ',' | ' ' | '\t' | '\n' | '\r' => i += 1,
            _ => match string(&mut i) {
                Some(item) => out.push(item),
                // Anything else is no path list: keep what was read.
                None => break,
            },
        }
    }
    out
}

/// The paths of the INI value of `pythonpath` in a section body, as pytest reads a list of paths:
/// split on spaces, over the indented lines that continue the value, with quotes around a path that
/// has a space. A comment is a line of its own; what follows ` #` on a line is dropped too, which
/// costs a folder with that name and never adds one.
fn ini_path_list(body: &str) -> Vec<String> {
    let Some(value) = re!(r"^pythonpath[ \t]*[=:](.*(?:\r?\n[ \t]+.*)*)", "m").captures(body) else { return Vec::new() };
    let mut out = Vec::new();
    for line in value.text(1).unwrap_or("").split('\n') {
        let text = js_trim(line.strip_suffix('\r').unwrap_or(line));
        if text.starts_with('#') || text.starts_with(';') {
            continue;
        }
        let text = re!(r"\s[#;].*$").replace_all_str(text, "");
        for word in re!(r#""([^"]*)"|'([^']*)'|(\S+)"#, "g").captures_iter(&text) {
            out.push(word.text(1).or(word.text(2)).or(word.text(3)).unwrap_or("").to_string());
        }
    }
    out
}

/// The root a declared import path names, and the folder whose code it answers. `written` is
/// relative to `service`, the folder of the config, and may climb out of it (`../code` in
/// `tests/pytest.ini`) but not out of the repo; an absolute path, a home folder or a variable names
/// nothing the index holds. The config governs the code of its own folder, so that is the reach
/// (the whole project, for a config at the top), except for a path through a folder named as
/// non-project code ([`PYTHON_NON_PROJECT_DIRS`]): `pythonpath = ["tests/support"]` puts the
/// helpers of the tests on the path of the tests, and must not make `tests/support/requests.py` the
/// application's `requests`. `None` for a path that names no folder of the repo.
fn python_import_root_at(service: &str, written: &str) -> Option<(String, String)> {
    let rel = js_trim(written).replace('\\', "/");
    if rel.is_empty() || rel.starts_with('/') || rel.starts_with('~') || re!(r"^[A-Za-z]:").is_match(&rel) || rel.contains('$') {
        return None;
    }
    let normalized = nodepath::posix::normalize(&join_rel(service, &rel));
    let joined = normalized.trim_end_matches('/');
    if joined == ".." || joined.starts_with("../") {
        return None;
    }
    let root = if joined == "." { String::new() } else { joined.to_string() };
    let mut reach = service.to_string();
    if is_within(&root, service) {
        let below = if service.is_empty() { root.as_str() } else { root.get(service.len() + 1..).unwrap_or("") };
        let mut at = service.to_string();
        for segment in below.split('/') {
            if segment.is_empty() {
                break;
            }
            at = join_rel(&at, segment);
            if PYTHON_NON_PROJECT_DIRS.contains(&segment) {
                reach = at;
                break;
            }
        }
    }
    Some((root, reach))
}

/// `[table]` sections of a TOML / INI file, with the body under each. A TOML `[[array.of.tables]]`
/// header ends the table before it and is kept under its doubled brackets, so that no key of one of
/// its entries reads as a key of the table above it.
fn ini_tables(content: &str) -> Vec<(String, String)> {
    let headers: Vec<(usize, usize, String)> = re!(r"^[ \t]*(\[\[[^\[\]\n]+\]\]|\[[^\[\]\n]+\])[ \t]*(?:#.*)?$", "gm")
        .captures_iter(content)
        .map(|h| {
            let whole = h.get(0).unwrap();
            (whole.start(), whole.end(), h.text(1).unwrap().to_string())
        })
        .collect();
    let mut out = Vec::new();
    for (i, (_, end_of_header, header)) in headers.iter().enumerate() {
        let end = if i + 1 < headers.len() { headers[i + 1].0 } else { content.len() };
        let name = js_trim(header.trim_start_matches('[').trim_end_matches(']')).replace(['"', '\''], "");
        let name = if header.starts_with("[[") { format!("[[{name}]]") } else { name };
        out.push((name, content[*end_of_header..end].to_string()));
    }
    out
}

/// The module file at `base` (dir-relative path), in Python's own order: a regular package
/// `base/__init__.py` beats a module `base.py`; a bare directory (a namespace portion) has no
/// file of its own.
fn python_module_at(base: &str, index: &PythonModuleIndex) -> Option<String> {
    let init = join_rel(base, "__init__.py");
    if index.files.contains(&init) {
        return Some(init);
    }
    let module = format!("{base}.py");
    index.files.contains(&module).then_some(module)
}

/// The module file for the dotted path `rel_path` (slash-joined) under `root`, walking it the
/// way the import system does: every prefix must be a package — regular, or a namespace
/// directory — so a prefix that is a plain module ends the walk.
fn python_module_under(root: &str, rel_path: &str, index: &PythonModuleIndex) -> Option<String> {
    let parts: Vec<&str> = rel_path.split('/').collect();
    let mut base = root.to_string();
    for part in &parts[..parts.len() - 1] {
        base = join_rel(&base, part);
        if index.files.contains(&join_rel(&base, "__init__.py")) {
            continue;
        }
        if index.files.contains(&format!("{base}.py")) || !index.dirs.contains(&base) {
            return None;
        }
    }
    python_module_at(&join_rel(root, rel_path), index)
}

#[derive(PartialEq, Eq)]
enum HeadKind {
    Concrete,
    Namespace,
}

/// How `root` provides the top-level name `head`: concretely, as a namespace portion, or not at all.
fn python_head_kind(root: &str, head: &str, index: &PythonModuleIndex) -> Option<HeadKind> {
    let base = join_rel(root, head);
    if python_module_at(&base, index).is_some() {
        return Some(HeadKind::Concrete);
    }
    index.dirs.contains(&base).then_some(HeadKind::Namespace)
}

/// Every root (project or local) providing the top-level name `head`, by kind.
fn python_root_heads(head: &str, index: &PythonModuleIndex) -> Rc<Heads> {
    if let Some(h) = index.heads_by_name.borrow().get(head) {
        return Rc::clone(h);
    }
    let mut heads = Heads { concrete: Vec::new(), namespace: Vec::new() };
    for root in index.project_roots.iter().chain(index.local_roots.keys()) {
        match python_head_kind(root, head, index) {
            Some(HeadKind::Concrete) => heads.concrete.push(root.clone()),
            Some(HeadKind::Namespace) => heads.namespace.push(root.clone()),
            None => {}
        }
    }
    let heads = Rc::new(heads);
    index.heads_by_name.borrow_mut().insert(head.to_string(), Rc::clone(&heads));
    heads
}

/// Resolve a Python import specifier to the file of the module it names — `pkg.sub.mod` →
/// `pkg/sub/mod.py`, `pkg` → `pkg/__init__.py`, `..sibling` relative to `from_file`'s package.
/// `None` when the module isn't in the index, when a relative import climbs above its top-level
/// package, or when two project roots that don't contain the importer both provide it.
pub fn resolve_python_module(specifier: &str, from_file: &str, ctx: &Ctx) -> Option<String> {
    if specifier.is_empty() || !re!(r"^\.*[\w.]*$").is_match(specifier) {
        return None;
    }
    let index = python_module_index(ctx);
    let importer_dir = parent_dir(&from_file.replace('\\', "/"));

    // Relative: leading dots are package levels (one dot = the importer's own package), the rest
    // a dotted path below it.
    let dots = specifier.len() - specifier.trim_start_matches('.').len();
    if dots > 0 {
        let mut base = importer_dir.clone();
        for _level in 1..dots {
            // Python refuses to climb out of the top-level package. Only a regular package
            // proves where the top is; a namespace package's boundary is unknown.
            if index.package_dirs.contains(&base) && !index.package_dirs.contains(&parent_dir(&base)) {
                return None;
            }
            if base.is_empty() {
                return None;
            }
            base = parent_dir(&base);
        }
        let rest = &specifier[dots..];
        if !rest.is_empty() {
            return python_module_under(&base, &rest.replace('.', "/"), &index);
        }
        // `from . import x` — the package itself, i.e. its `__init__.py`.
        let init = join_rel(&base, "__init__.py");
        return index.files.contains(&init).then_some(init);
    }

    let rel_path = specifier.replace('.', "/");
    let head = specifier.split('.').next().unwrap_or("");

    // Roots that contain the importer, nearest first.
    let mut containing: Vec<String> = Vec::new();
    let mut dir: Option<String> = Some(importer_dir.clone());
    while let Some(d) = dir {
        let head_dir = join_rel(&d, head);
        let is_root = index.project_roots.contains(&d)
            || index.local_roots.contains_key(&d)
            || (!index.package_dirs.contains(&d)
                && (d == importer_dir || importer_dir == head_dir || importer_dir.starts_with(&format!("{head_dir}/"))));
        if is_root {
            containing.push(d.clone());
        }
        dir = if d.is_empty() { None } else { Some(parent_dir(&d)) };
    }

    // A root containing the importer is on its path: the nearest one that holds the module
    // answers. If one holds `head` itself as a regular package or module but not the rest of the
    // path, Python stops there too.
    let mut head_is_local = false;
    for root in &containing {
        if let Some(hit) = python_module_under(root, &rel_path, &index) {
            return Some(hit);
        }
        if python_head_kind(root, head, &index) == Some(HeadKind::Concrete) {
            head_is_local = true;
        }
    }
    if head_is_local {
        return None;
    }

    // Otherwise a root elsewhere whose reach includes the importer, as `sys.path` would rank
    // them: a root holding `head` concretely shadows any namespace portion, and either way the
    // answer must be unambiguous.
    let heads = python_root_heads(head, &index);
    let reaches = |root: &String| -> bool {
        !containing.contains(root) && (index.project_roots.contains(root) || is_within(&importer_dir, &index.local_roots[root]))
    };
    let concrete: Vec<&String> = heads.concrete.iter().filter(|r| reaches(r)).collect();
    if !concrete.is_empty() {
        return if concrete.len() == 1 { python_module_under(concrete[0], &rel_path, &index) } else { None };
    }
    let mut found: Option<String> = None;
    for root in &heads.namespace {
        if !reaches(root) {
            continue;
        }
        let Some(hit) = python_module_under(root, &rel_path, &index) else { continue };
        if found.as_ref().is_some_and(|f| *f != hit) {
            return None;
        }
        found = Some(hit);
    }
    found.or_else(|| python_module_of_script(specifier, &rel_path, from_file, &importer_dir, &index, ctx))
}

/// The module only a script's own `sys.path[0]` provides, which no root does. That includes
/// the importer's own folder, even when it holds an `__init__.py`, and a folder above a script
/// that is not a package. A stdlib name never qualifies. A module that imports its own name
/// wraps the real one, so it is not the answer for its neighbours or for itself. Otherwise
/// every name the importer takes must be one the file defines at module level. A plain import
/// or a star import takes no name and stays unresolved. Nearest folder first. A package above
/// the importer is passed over.
fn python_module_of_script(
    specifier: &str,
    rel_path: &str,
    from_file: &str,
    importer_dir: &str,
    index: &PythonModuleIndex,
    ctx: &Ctx,
) -> Option<String> {
    if python_stdlib_module(specifier) {
        return None;
    }
    let taken: Vec<String> = ctx
        .get_import_mappings(from_file, Language::Python)
        .iter()
        .filter(|imp| imp.source == specifier && !imp.is_namespace && imp.exported_name != "*")
        .map(|imp| imp.exported_name.clone())
        .collect();
    if taken.is_empty() {
        return None;
    }
    let mut dir = importer_dir.to_string();
    while !dir.is_empty() {
        let skip_package = dir != importer_dir && index.package_dirs.contains(&dir);
        if !skip_package {
            if let Some(file) = python_module_under(&dir, rel_path, index) {
                let wraps = ctx.get_import_mappings(&file, Language::Python).iter().any(|imp| imp.source == specifier);
                if !wraps {
                    let defined: HashSet<String> = ctx
                        .get_nodes_in_file(&file)
                        .iter()
                        .filter(|n| is_python_module_level_name(n))
                        .map(|n| n.name.clone())
                        .collect();
                    if taken.iter().all(|name| defined.contains(name)) {
                        return Some(file);
                    }
                }
            }
        }
        dir = parent_dir(&dir);
    }
    None
}

fn is_python_module_level_name(n: &NodeRef) -> bool {
    matches!(n.kind, NodeKind::Function | NodeKind::Class | NodeKind::Variable | NodeKind::Constant) && !n.qualified_name.contains("::")
}

/// A digest of the Python root set — each root with its tier and reach. A change here can move
/// the answer for any import anywhere, so sync re-opens every Python resolution when it changes.
/// Built fresh, not from the memo.
pub fn python_root_fingerprint(ctx: &Ctx) -> String {
    let index = build_python_module_index(ctx);
    if index.files.is_empty() {
        return String::new();
    }
    let mut hash = Sha1::new();
    let mut roots: Vec<&String> = index.project_roots.iter().collect();
    roots.sort_by(|a, b| js_cmp(a, b));
    hash.update(roots.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n").as_bytes());
    hash.update(b"\0");
    let mut local: Vec<String> = index.local_roots.iter().map(|(root, reach)| format!("{root}\t{reach}")).collect();
    local.sort_by(|a, b| js_cmp(a, b));
    hash.update(local.join("\n").as_bytes());
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// `Array.prototype.sort()` default order: by UTF-16 code units.
pub fn js_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

pub struct PythonReopenScope {
    pub target_files: Vec<String>,
    pub source_dirs: Vec<String>,
    pub module_leaves: Vec<String>,
}

/// What a sync must re-open when Python files were added or removed but the root set held.
pub fn python_reopen_scope(ctx: &Ctx, changed_files: &[String]) -> PythonReopenScope {
    let index = build_python_module_index(ctx);
    let roots: Vec<&String> = index.project_roots.iter().chain(index.local_roots.keys()).collect();
    let module_names = |file: &str| -> Vec<String> {
        let mut out = Vec::new();
        let m = re!(r"(?:^|/)__init__\.py$").replace_all_str(file, "");
        let module = re!(r"\.py$").replace_all_str(&m, "");
        for root in &roots {
            if !root.is_empty() && !module.starts_with(&format!("{root}/")) {
                continue;
            }
            let rel = if root.is_empty() { module.as_str() } else { &module[root.len() + 1..] };
            if !rel.is_empty() {
                out.push(rel.replace('/', "."));
            }
        }
        out
    };
    let mut affected: IndexSet<String> = IndexSet::new();
    let mut source_dirs: IndexSet<String> = IndexSet::new();
    for raw in changed_files {
        let file = raw.replace('\\', "/");
        if !re!(r"\.py$").is_match(&file) {
            continue;
        }
        for m in module_names(&file) {
            affected.insert(m);
        }
        if file == "__init__.py" || file.ends_with("/__init__.py") {
            source_dirs.insert(parent_dir(&file));
        }
    }
    let mut target_files = Vec::new();
    // `index.files` is a Set in the TypeScript, iterated in insertion (path) order.
    let mut files: Vec<&String> = index.files.iter().collect();
    files.sort();
    for file in files {
        let hit = module_names(file).iter().any(|m| {
            let mut i = m.len();
            while i > 0 {
                if affected.contains(&m[..i]) {
                    return true;
                }
                i = m[..i].rfind('.').unwrap_or(0);
            }
            false
        });
        if hit {
            target_files.push(file.clone());
        }
    }
    let mut leaves: IndexSet<String> = IndexSet::new();
    for m in &affected {
        leaves.insert(m[m.rfind('.').map_or(0, |i| i + 1)..].to_string());
    }
    PythonReopenScope { target_files, source_dirs: source_dirs.into_iter().collect(), module_leaves: leaves.into_iter().collect() }
}

/// What an edit of these Python files can move through `python_module_of_script`. Such a module binds only while it defines the names its importers take, so an edit links or unlinks them though no file appeared or vanished. Each folder above a module asks for the spelling that reaches it from there: a file in a package folder, or a file anywhere below a plain folder that is not a root. An edit nobody imports that way re-opens nothing.
/// @param ctx: the resolver's context; @param edited_files: the files edited.
pub fn python_script_module_scope(ctx: &Ctx, edited_files: &[String]) -> PythonReopenScope {
    let index = python_module_index(ctx);
    let mut target_files = Vec::new();
    let mut module_leaves = Vec::new();
    for raw in edited_files {
        let file = raw.replace('\\', "/");
        if !re!(r"\.py$").is_match(&file) {
            continue;
        }
        let stripped = re!(r"(?:^|/)__init__\.py$").replace_all_str(&file, "");
        let module = re!(r"\.py$").replace_all_str(&stripped, "");
        let mut dir = parent_dir(&module);
        while !dir.is_empty() {
            let specifier = module[dir.len() + 1..].replace('/', ".");
            if python_stdlib_module(&specifier) {
                dir = parent_dir(&dir);
                continue;
            }
            let importers: Vec<String> = ctx
                .get_nodes_by_name(&specifier)
                .iter()
                .filter(|n| n.kind == NodeKind::Import && re!(r"\.py$").is_match(&n.file_path))
                .map(|n| parent_dir(&n.file_path))
                .collect();
            let reached = if index.package_dirs.contains(&dir) {
                importers.iter().any(|d| d == &dir)
            } else {
                !index.project_roots.contains(&dir)
                    && !index.local_roots.contains_key(&dir)
                    && importers.iter().any(|d| d.starts_with(&format!("{dir}/")))
            };
            if reached {
                let leaf = module[module.rfind('/').map(|i| i + 1).unwrap_or(0)..].to_string();
                target_files.push(file);
                module_leaves.push(leaf);
                break;
            }
            dir = parent_dir(&dir);
        }
    }
    PythonReopenScope { target_files, source_dirs: Vec::new(), module_leaves }
}

/// The Python files that import one of the packages whose `__init__.py` is in `init_files`, each
/// with the local names bound from it and what each name binds to NOW (`file\0name` of the
/// definition, `file\0` for a submodule, `None` when it can't be said). An importer that is
/// itself a package `__init__.py` passes the binding on, so its own importers are included too,
/// to a fixed point.
pub fn python_package_importers(ctx: &Ctx, init_files: &[String]) -> IndexMap<String, IndexMap<String, Option<String>>> {
    let index = python_module_index(ctx);
    let mut packages: HashSet<String> = init_files.iter().map(|f| f.replace('\\', "/")).collect();
    let mut out: IndexMap<String, IndexMap<String, Option<String>>> = IndexMap::new();
    let binding_now = |imp: &ImportMapping, file: &str| -> Option<String> {
        if imp.is_namespace || imp.exported_name == "*" {
            return None;
        }
        let package_file = resolve_import_path(&imp.source, file, Language::Python, ctx)?;
        let want = Want { is_default: false, is_namespace: false, exported_name: imp.exported_name.clone(), member_name: None };
        if let Some(symbol) = find_exported_symbol(&package_file, &want, Language::Python, ctx, &mut HashSet::new(), 0) {
            return Some(format!("{}\0{}", symbol.file_path, symbol.name));
        }
        let sub_spec = if imp.source.ends_with('.') {
            format!("{}{}", imp.source, imp.exported_name)
        } else {
            format!("{}.{}", imp.source, imp.exported_name)
        };
        match resolve_import_path(&sub_spec, file, Language::Python, ctx) {
            Some(sub) => Some(format!("{sub}\0")),
            None => Some("\0".to_string()),
        }
    };
    // Candidate importers from the import nodes (named by their specifier), so only files that
    // import an edited package pay for a mapping parse.
    let import_nodes: Vec<NodeRef> =
        ctx.get_nodes_by_kind(NodeKind::Import).iter().filter(|n| re!(r"\.py$").is_match(&n.file_path)).cloned().collect();
    let mut grew = true;
    while grew {
        grew = false;
        let mut candidates: IndexSet<String> = IndexSet::new();
        for n in &import_nodes {
            let target = resolve_import_path(&n.name, &n.file_path, Language::Python, ctx);
            if let Some(t) = target {
                if packages.contains(&t) && index.files.contains(&n.file_path) {
                    candidates.insert(n.file_path.clone());
                }
            }
        }
        for file in &candidates {
            for imp in ctx.get_import_mappings(file, Language::Python).iter() {
                let target = resolve_import_path(&imp.source, file, Language::Python, ctx);
                let Some(target) = target else { continue };
                if !packages.contains(&target) || target == *file {
                    continue;
                }
                let names = out.entry(file.clone()).or_default();
                names.insert(imp.local_name.clone(), binding_now(imp, file));
                // `import pkg.sub` is used as `pkg.sub.N`.
                if imp.is_namespace {
                    names.insert(imp.source.split('.').next().unwrap().to_string(), None);
                }
                if re!(r"(?:^|/)__init__\.py$").is_match(file) && !packages.contains(file) {
                    packages.insert(file.clone());
                    grew = true;
                }
            }
        }
    }
    out
}

/// The file node of the module `specifier` names, as seen from `from_file`.
pub fn python_module_file_node(specifier: &str, from_file: &str, ctx: &Ctx) -> Option<NodeRef> {
    let file = resolve_import_path(specifier, from_file, Language::Python, ctx)?;
    if file == from_file {
        return None;
    }
    ctx.get_nodes_in_file(&file).iter().find(|n| n.kind == NodeKind::File).cloned()
}

/// The names `from <file> import *` binds: the string literals of the module's `__all__` when it
/// assigns one, otherwise every public (non-`_`) name. `None` means "every public name".
fn python_star_exports(file_path: &str, ctx: &Ctx) -> Option<Rc<HashSet<String>>> {
    let memo = ctx.memo::<PythonStarExportMemo>();
    if let Some(v) = memo.0.borrow().get(file_path) {
        return v.clone();
    }
    let mut names: Option<Rc<HashSet<String>>> = None;
    if let Some(content) = ctx.read_file(file_path).filter(|c| c.contains("__all__")) {
        // Locate every statement that builds `__all__` on blanked source (so a docstring mention
        // is ignored), then read the literals from the original at the same offsets. Only a list
        // written out in full is trusted.
        let code = strip_comments_for_regex(&content, "python");
        // Blanking can shrink multi-byte characters, so offsets are carried through UTF-16.
        let to_original = |code_off: usize| -> usize {
            if code.len() == content.len() {
                code_off
            } else {
                utf16_to_byte_offset(&content, utf16_len(&code[..code_off]))
            }
        };
        let mut literal = true;
        let mut collected: HashSet<String> = HashSet::new();
        for m in re!(r"^[ \t]*__all__\b[ \t]*(\.|\+=|=|:[^=\n]*=)?[ \t]*(.?)", "gm").captures_iter(&code) {
            let whole = m.get(0).unwrap();
            // `open` is the offset of the last character the match consumed.
            let last_char_len = whole.as_str().chars().next_back().map_or(0, |c| c.len_utf8());
            let open = whole.end() - last_char_len;
            let bracket = m.text(2).unwrap_or("");
            let close: Option<usize> = match bracket {
                "[" => code[open..].find(']').map(|i| open + i),
                "(" => code[open..].find(')').map(|i| open + i),
                _ => None,
            };
            let assigns = m.get(1).is_some_and(|g| g.as_str() != ".");
            let tail = match close {
                None => "",
                Some(c) => match code[c..].find('\n') {
                    Some(nl) => &code[c + 1..c + nl],
                    None => &code[c + 1..],
                },
            };
            if !assigns || close.is_none() || !js_trim(tail).is_empty() {
                literal = false;
                break;
            }
            let (o, c) = (to_original(open), to_original(close.unwrap()));
            for lit in re!(r#"["']([A-Za-z_]\w*)["']"#, "g").captures_iter(&content[o..c.max(o)]) {
                collected.insert(lit.text(1).unwrap().to_string());
            }
        }
        if literal && !collected.is_empty() {
            names = Some(Rc::new(collected));
        }
    }
    memo.0.borrow_mut().insert(file_path.to_string(), names.clone());
    names
}

pub fn python_star_allows(file_path: &str, name: &str, ctx: &Ctx) -> bool {
    match python_star_exports(file_path, ctx) {
        Some(names) => names.contains(name),
        None => !name.starts_with('_'),
    }
}

#[cfg(test)]
mod tests {
    use super::declared_python_import_paths;

    /// The paths the configs `files` declare, in the order they are read (upstream 4d198948,
    /// `python-declared-import-roots.test.ts`, "reading the declared import paths of one folder").
    fn paths(files: &[(&str, &str)]) -> Vec<String> {
        let read = |name: &str| files.iter().find(|(n, _)| *n == name).map(|(_, text)| text.to_string());
        declared_python_import_paths(&read)
    }

    #[test]
    fn reads_nothing_where_no_file_configures_either_tool() {
        assert!(paths(&[]).is_empty());
        assert!(paths(&[
            ("pyproject.toml", "[project]\nname = \"x\"\n"),
            ("setup.cfg", "[metadata]\nname = x\n"),
            ("tox.ini", "[tox]\nenvlist = py\n"),
        ])
        .is_empty());
    }

    #[test]
    fn reads_a_toml_array_with_single_quotes_comments_a_trailing_comma_and_a_bracket_inside_a_string() {
        let toml = "[tool.pytest.ini_options]\npythonpath = [ # all of them\n  'one',\n  \"two]\", # with a bracket\n  \"three\\\\four\",\n]\ntestpaths = [\"tests\"]\n";
        assert_eq!(paths(&[("pyproject.toml", toml)]), ["one", "two]", "three\\four"]);
    }

    #[test]
    fn splits_a_string_value_on_spaces_as_pytest_reads_an_ini_value() {
        assert_eq!(paths(&[("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = \"one  two\"\n")]), ["one", "two"]);
        assert_eq!(paths(&[("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = 'one'\n")]), ["one"]);
    }

    #[test]
    fn reads_an_ini_value_on_one_line_or_several_with_eq_or_colon_quotes_and_comments_between() {
        assert_eq!(paths(&[("pytest.ini", "[pytest]\npythonpath = one two\n")]), ["one", "two"]);
        assert_eq!(paths(&[("pytest.ini", "[pytest]\npythonpath: one\n")]), ["one"]);
        assert_eq!(
            paths(&[("pytest.ini", "[pytest]\npythonpath =\n    one\n    ; not this\n    \"two three\"\ntestpaths = tests\n")]),
            ["one", "two three"]
        );
    }

    #[test]
    fn reads_a_key_only_in_the_table_of_the_tool_up_to_the_next_table_of_any_kind() {
        assert!(paths(&[("pyproject.toml", "[tool.pytest.ini_options]\naddopts = \"-q\"\n\n[tool.ruff]\npythonpath = [\"no\"]\n")]).is_empty());
        assert!(paths(&[(
            "pyproject.toml",
            "[tool.pyright]\nstrict = [\"a\"]\n\n[[tool.pyright.executionEnvironments]]\nroot = \"a\"\nextraPaths = [\"no\"]\n"
        )])
        .is_empty());
        assert!(paths(&[("pytest.ini", "[other]\npythonpath = no\n\n[pytest]\naddopts = -q\n")]).is_empty());
    }

    #[test]
    fn takes_pytests_first_config_file_and_no_other() {
        let all = [
            ("pytest.toml", "[pytest]\npythonpath = [\"a\"]\n"),
            (".pytest.toml", "[pytest]\npythonpath = [\"b\"]\n"),
            ("pytest.ini", "[pytest]\npythonpath = c\n"),
            (".pytest.ini", "[pytest]\npythonpath = d\n"),
            ("pyproject.toml", "[tool.pytest.ini_options]\npythonpath = [\"e\"]\n"),
            ("tox.ini", "[pytest]\npythonpath = f\n"),
            ("setup.cfg", "[tool:pytest]\npythonpath = g\n"),
        ];
        for (i, (file, _)) in all.iter().enumerate() {
            let expected = "abcdefg"[i..i + 1].to_string();
            assert_eq!(paths(&all[i..]), [expected], "{file}");
        }
        // The first four are pytest's whatever they hold; the others only with its table.
        let mut emptied = all;
        emptied[0].1 = "";
        assert!(paths(&emptied).is_empty());
        assert!(paths(&[("pytest.ini", ""), all[5]]).is_empty());
        assert_eq!(paths(&[("pyproject.toml", "[project]\nname = \"x\"\n"), ("tox.ini", "[tox]\nenvlist = py\n"), all[6]]), ["g"]);
    }

    #[test]
    fn takes_pyrightconfig_json_before_pyproject_toml_and_both_tools_tables_when_there_is_none() {
        let toml = "[tool.pyright]\nextraPaths = [\"a\"]\n\n[tool.basedpyright]\nextraPaths = [\"b\"]\n";
        assert_eq!(paths(&[("pyproject.toml", toml)]), ["a", "b"]);
        assert_eq!(paths(&[("pyproject.toml", toml), ("pyrightconfig.json", "{ \"extraPaths\": [\"c\"] }")]), ["c"]);
        assert!(paths(&[("pyproject.toml", toml), ("pyrightconfig.json", "{}")]).is_empty());
    }

    #[test]
    fn reads_only_strings_from_extra_paths_at_the_top_of_pyrightconfig_json_and_nothing_from_a_file_it_cannot_read() {
        assert_eq!(
            paths(&[(
                "pyrightconfig.json",
                "{ \"executionEnvironments\": [{ \"root\": \"a\", \"extraPaths\": [\"no\"] }], \"extraPaths\": [\"yes\", 3, null] }"
            )]),
            ["yes"]
        );
        assert!(paths(&[("pyrightconfig.json", "{ \"extraPaths\": \"one\" }")]).is_empty());
        assert!(paths(&[("pyrightconfig.json", "{ not json")]).is_empty());
    }

    #[test]
    fn gives_the_paths_of_both_tools_once_each() {
        assert_eq!(
            paths(&[(
                "pyproject.toml",
                "[tool.pytest.ini_options]\npythonpath = [\"server\", \"lib\"]\n[tool.pyright]\nextraPaths = [\"lib\", \"server\", \"more\"]\n"
            )]),
            ["server", "lib", "more"]
        );
    }
}
