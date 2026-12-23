//! What a Rust file imports and how its modules lay out: `use` trees, `mod` blocks, the Cargo
//! crate graph, and the project items a path (or a glob) can reach.
//!
//! Offsets here are byte offsets into the comment-stripped file text (`RustUses::text`); a node's
//! offset is its line start plus its UTF-16 column converted into that text.

use crate::ctx::Ctx;
use crate::frameworks::cargo_workspace::{
    get_cargo_workspace_crate_map, parse_package_name, parse_target_paths,
};
use crate::name_matcher::util::{memo_map, memoized};
use crate::rust_scopes::{blank_rust_code, rust_units};
use crate::types::UnresolvedRef;
use codegraph_jsre::re;
use codegraph_types::jscompat::js_trim;
use codegraph_types::nodepath::posix;
use codegraph_types::{Node, NodeKind, Visibility};
use indexmap::{IndexMap, IndexSet};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub const RUST_PRELUDE: [&str; 33] = [
    "Ok",
    "Err",
    "Some",
    "None",
    "Result",
    "Option",
    "Box",
    "Vec",
    "String",
    "Default",
    "Drop",
    "Iterator",
    "IntoIterator",
    "From",
    "Into",
    "Clone",
    "Copy",
    "Send",
    "Sync",
    "Sized",
    "ToString",
    "ToOwned",
    "PartialEq",
    "Eq",
    "PartialOrd",
    "Ord",
    "AsRef",
    "AsMut",
    "Fn",
    "FnMut",
    "FnOnce",
    "Extend",
    "drop",
];

pub fn in_rust_prelude(name: &str) -> bool {
    RUST_PRELUDE.contains(&name)
}

pub const RUST_STD_ROOTS: [&str; 4] = ["std", "core", "alloc", "proc_macro"];

pub fn is_rust_std_root(name: &str) -> bool {
    RUST_STD_ROOTS.contains(&name)
}

#[derive(Debug, Clone)]
pub struct RustUsePath {
    pub segs: Vec<String>,
    pub at: usize,
    /// A `pub use` (of any reach), which a glob over its module passes on.
    pub pub_: bool,
    /// The braces of the block it is written in — a function's body, a block in one — where alone
    /// it binds its name, rather than in its module. `None` for a `use` of the module itself: at a
    /// file's top level, in an inline `mod … { }`, or in a macro's braces there (`cfg_rt! { use …; }`).
    pub scope: Option<RustUseScope>,
}

/// A block a `use` is written in, by the offsets of its braces.
#[derive(Debug, Clone, Copy)]
pub struct RustUseScope {
    pub open: usize,
    pub close: usize,
}

/// An inline `mod name { … }`; `parent` indexes the file's `blocks`.
#[derive(Debug, Clone)]
pub struct RustModBlock {
    pub name: String,
    pub open: usize,
    pub close: usize,
    pub parent: Option<usize>,
}

pub struct RustUses {
    /// Every identifier in a `use` of an in-project path.
    pub names: HashSet<String>,
    /// Segments before a `*` in an in-project `use`.
    pub globs: HashSet<String>,
    /// Leaves of `use`s that reach std or a dependency crate.
    pub external: HashSet<String>,
    /// Leaves of `use`s of in-project paths.
    pub bound: HashSet<String>,
    pub bound_from: HashMap<String, HashSet<String>>,
    pub paths: HashMap<String, Vec<RustUsePath>>,
    /// Each name a `use` from the standard library binds → those paths (`fs` → `std::fs`).
    pub std_paths: HashMap<String, Vec<RustUsePath>>,
    pub glob_paths: Vec<RustUsePath>,
    pub blocks: Vec<RustModBlock>,
    pub path_mods: HashSet<String>,
    /// Modules it declares out of line with no `#[path]` (`mod name;`): the files the regular
    /// rules name.
    pub mods: HashSet<String>,
    /// Every module it declares, inline or not, by the inline module it is declared in (an index
    /// into `blocks`, `None` at the file's top level) and then by name → whether it is `pub` (of
    /// any reach): what a glob of that module passes on.
    pub mod_decls: HashMap<Option<usize>, HashMap<String, bool>>,
    /// Whether it starts a binary of its own: a top-level `fn main` or `#![no_main]` (a trybuild
    /// case, a fuzz target).
    pub main: bool,
    pub balanced: bool,
    pub line_starts: Vec<usize>,
    /// The file with comments and strings blanked, one byte per UTF-16 unit (`rust_units`), so an
    /// offset into it is the UTF-16 offset a line start and a column give.
    pub text: String,
}

impl RustUses {
    /// Offset of `line` (1-based) at UTF-16 `column` (`lineStarts[line - 1] + max(0, column)`).
    pub fn offset_of(&self, line: u32, column: u32) -> usize {
        let start = (line as usize)
            .checked_sub(1)
            .and_then(|i| self.line_starts.get(i))
            .copied()
            .unwrap_or(0);
        start + column as usize
    }
}

// -- Cargo manifests -----------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DepKind {
    Normal,
    Dev,
    Build,
    Workspace,
}

#[derive(Debug, Clone)]
pub struct RustManifestDependency {
    pub key: String,
    pub pkg: String,
    pub path: Option<String>,
    pub workspace: bool,
    pub kind: DepKind,
}

fn read_dependency_fields(dep: &mut RustManifestDependency, fields: &str) {
    if let Some(pkg) = re!(r#"\bpackage\s*=\s*"([^"]+)""#)
        .captures(fields)
        .and_then(|c| c.text(1).map(String::from))
    {
        if !pkg.is_empty() {
            dep.pkg = pkg.replace('-', "_");
        }
    }
    if let Some(at) = re!(r#"\bpath\s*=\s*"([^"]+)""#)
        .captures(fields)
        .and_then(|c| c.text(1).map(String::from))
    {
        if !at.is_empty() {
            dep.path = Some(at.replace('\\', "/"));
        }
    }
    if re!(r"\bworkspace\s*=\s*true\b").is_match(fields) {
        dep.workspace = true;
    }
}

/// The dependencies a `Cargo.toml` declares, in the order they first appear.
pub fn rust_manifest_dependencies(text: &str) -> Vec<RustManifestDependency> {
    type Deps = IndexMap<(DepKind, String), RustManifestDependency>;
    fn entry(deps: &mut Deps, kind: DepKind, name: &str) -> (DepKind, String) {
        let key = name.replace('-', "_");
        let k = (kind, key.clone());
        deps.entry(k.clone())
            .or_insert_with(|| RustManifestDependency {
                key: key.clone(),
                pkg: key,
                path: None,
                workspace: false,
                kind,
            });
        k
    }
    let mut deps: Deps = IndexMap::new();
    let mut kind: Option<DepKind> = None;
    let mut table: Option<(DepKind, String)> = None;
    for raw in re!(r"\r?\n").split(text) {
        let line: String = js_trim(&re!(r"#.*$").replace_first(raw, |_| String::new())).to_string();
        let header_inner = re!(r"^\[([^\]]+)\]$")
            .captures(&line)
            .map(|h| js_trim(h.text(1).unwrap_or("")).to_string());
        if let Some(inner) = header_inner {
            let m = re!(r"^(?:(workspace)\.|target\..+\.)?(dev-|build-)?dependencies(?:\.([A-Za-z0-9_-]+))?$").captures(&inner);
            let of = m.as_ref().map(|m| {
                if m.text(1).is_some() {
                    DepKind::Workspace
                } else if m.text(2) == Some("dev-") {
                    DepKind::Dev
                } else if m.text(2) == Some("build-") {
                    DepKind::Build
                } else {
                    DepKind::Normal
                }
            });
            let sub = m
                .as_ref()
                .and_then(|m| m.text(3))
                .filter(|s| !s.is_empty())
                .map(String::from);
            kind = match (of, &sub) {
                (Some(of), None) => Some(of),
                _ => None,
            };
            table = match (of, sub) {
                (Some(of), Some(name)) => Some(entry(&mut deps, of, &name)),
                _ => None,
            };
            continue;
        }
        if let Some(t) = &table {
            if let Some(dep) = deps.get_mut(t) {
                read_dependency_fields(dep, &line);
            }
            continue;
        }
        let Some(k) = kind else { continue };
        let parsed: Option<(String, Option<String>, String)> =
            re!(r#"^"?([A-Za-z0-9_-]+)"?\s*(?:\.\s*([A-Za-z_-]+)\s*)?=\s*(.*)$"#)
                .captures(&line)
                .map(|d| {
                    (
                        d.text(1).unwrap_or("").to_string(),
                        d.text(2).filter(|s| !s.is_empty()).map(String::from),
                        d.text(3).unwrap_or("").to_string(),
                    )
                });
        if let Some((name, sub, value)) = parsed {
            let fields = match sub {
                Some(sub) => format!("{sub} = {value}"),
                None => value,
            };
            let key = entry(&mut deps, k, &name);
            if let Some(dep) = deps.get_mut(&key) {
                read_dependency_fields(dep, &fields);
            }
        }
    }
    deps.into_values().collect()
}

memo_map!(RustDependencyMemo, (), Rc<HashSet<String>>);
memo_map!(RustCrateNamesMemo, (), Rc<HashSet<String>>);

/// Dependency crates of the project's manifests, minus the project's own crates.
pub fn rust_dependency_crates(ctx: &Ctx) -> Rc<HashSet<String>> {
    memoized::<RustDependencyMemo>(ctx, (), || {
        let mut deps: HashSet<String> = HashSet::new();
        let mut manifests: Vec<String> = vec!["Cargo.toml".to_string()];
        for dir in get_cargo_workspace_crate_map(ctx).values() {
            manifests.push(format!("{dir}/Cargo.toml"));
        }
        let mut seen: HashSet<String> = HashSet::new();
        for manifest in manifests {
            if !seen.insert(manifest.clone()) {
                continue;
            }
            for d in rust_manifest_dependencies(
                &ctx.read_file(&manifest)
                    .map(|t| t.to_string())
                    .unwrap_or_default(),
            ) {
                deps.insert(d.key);
            }
        }
        for own in rust_project_crates(ctx).iter() {
            deps.remove(own);
        }
        Rc::new(deps)
    })
}

/// The project's own crate names, `_`-spelled.
pub fn rust_project_crates(ctx: &Ctx) -> Rc<HashSet<String>> {
    memoized::<RustCrateNamesMemo>(ctx, (), || {
        let mut crates: HashSet<String> = HashSet::new();
        let root = ctx
            .read_file("Cargo.toml")
            .map(|t| t.to_string())
            .unwrap_or_default();
        if let Some(name) = parse_package_name(&root).filter(|n| !n.is_empty()) {
            crates.insert(name.replace('-', "_"));
        }
        for name in get_cargo_workspace_crate_map(ctx).keys() {
            crates.insert(name.replace('-', "_"));
        }
        Rc::new(crates)
    })
}

// -- Crate graph ---------------------------------------------------------------------------

pub struct RustCrate {
    pub name: String,
    /// Dependency key → the crate directory it names.
    pub keys: HashMap<String, String>,
    pub deps: HashSet<String>,
    /// The library root its manifest gives a `path` of its own (`[lib] path = …`), as a project file.
    pub lib: Option<String>,
    /// The binaries' roots its manifest gives a `path` (ripgrep's `crates/core/main.rs`), as project files.
    pub bins: Vec<String>,
    /// The examples', tests' and benches' roots its manifest gives a `path`, as project files:
    /// each its own crate.
    pub others: Vec<String>,
}

pub struct RustCrateGraph {
    pub crates: IndexMap<String, RustCrate>,
    pub reach: HashMap<String, HashSet<String>>,
    file_crate: RefCell<HashMap<String, Option<String>>>,
}

memo_map!(RustCrateGraphMemo, (), Rc<RustCrateGraph>);

fn join_crate_dir(dir: &str, rel: &str) -> Option<String> {
    let joined = if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    };
    let joined = posix::normalize(&joined);
    let joined = joined.trim_end_matches('/').to_string();
    if joined == "." {
        Some(String::new())
    } else if joined == ".." || joined.starts_with("../") || posix::is_absolute(&joined) {
        None
    } else {
        Some(joined)
    }
}

struct CrateScan {
    crates: IndexMap<String, RustCrate>,
    manifests: HashMap<String, String>,
    by_name: HashMap<String, String>,
}

impl CrateScan {
    fn add(&mut self, dir: &str, ctx: &Ctx) -> bool {
        if self.crates.contains_key(dir) {
            return true;
        }
        let path = if dir.is_empty() {
            "Cargo.toml".to_string()
        } else {
            format!("{dir}/Cargo.toml")
        };
        let Some(text) = ctx
            .read_file(&path)
            .map(|t| t.to_string())
            .filter(|t| !t.is_empty())
        else {
            return false;
        };
        // By its section: axum-core's manifest writes `categories = [ … ]` above its `name`.
        let Some(name) = parse_package_name(&text)
            .map(|n| n.replace('-', "_"))
            .filter(|n| !n.is_empty())
        else {
            return false;
        };
        let targets = parse_target_paths(&text);
        let krate = RustCrate {
            name: name.clone(),
            keys: HashMap::new(),
            deps: HashSet::new(),
            lib: targets
                .lib
                .as_deref()
                .and_then(|rel| join_crate_dir(dir, rel)),
            bins: targets
                .bins
                .iter()
                .filter_map(|b| join_crate_dir(dir, b))
                .collect(),
            others: targets
                .others
                .iter()
                .filter_map(|b| join_crate_dir(dir, b))
                .collect(),
        };
        self.crates.insert(dir.to_string(), krate);
        self.manifests.insert(dir.to_string(), text);
        self.by_name.entry(name).or_insert_with(|| dir.to_string());
        true
    }
}

/// The workspace's crates, what each depends on, and what each can reach.
pub fn rust_crate_graph(ctx: &Ctx) -> Rc<RustCrateGraph> {
    memoized::<RustCrateGraphMemo>(ctx, (), || {
        let mut scan = CrateScan {
            crates: IndexMap::new(),
            manifests: HashMap::new(),
            by_name: HashMap::new(),
        };
        scan.add("", ctx);
        for member in get_cargo_workspace_crate_map(ctx).values() {
            let Some(dir) = join_crate_dir("", member) else {
                continue;
            };
            scan.add(&dir, ctx);
        }
        let root_manifest = ctx
            .read_file("Cargo.toml")
            .map(|t| t.to_string())
            .unwrap_or_default();
        let inherited: HashMap<String, RustManifestDependency> =
            rust_manifest_dependencies(&root_manifest)
                .into_iter()
                .filter(|d| d.kind == DepKind::Workspace)
                .map(|d| (d.key.clone(), d))
                .collect();
        let mut queue: Vec<String> = scan.crates.keys().cloned().collect();
        let mut i = 0;
        while i < queue.len() {
            let dir = queue[i].clone();
            i += 1;
            let manifest = scan.manifests.get(&dir).cloned().unwrap_or_default();
            for dep in rust_manifest_dependencies(&manifest) {
                if dep.kind == DepKind::Workspace {
                    continue;
                }
                let shared = if dep.workspace {
                    inherited.get(&dep.key)
                } else {
                    None
                };
                let at = match shared {
                    Some(s) => s.path.as_ref().and_then(|p| join_crate_dir("", p)),
                    None => dep.path.as_ref().and_then(|p| join_crate_dir(&dir, p)),
                };
                if let Some(at) = &at {
                    if !scan.crates.contains_key(at) && scan.add(at, ctx) {
                        queue.push(at.clone());
                    }
                }
                let to = match &at {
                    Some(at) if scan.crates.contains_key(at) => Some(at.clone()),
                    _ => scan
                        .by_name
                        .get(shared.map(|s| s.pkg.as_str()).unwrap_or(&dep.pkg))
                        .cloned(),
                };
                let Some(to) = to else { continue };
                if to == dir {
                    continue;
                }
                let crate_ = scan.crates.get_mut(&dir).expect("queued crate exists");
                crate_.keys.insert(dep.key.clone(), to.clone());
                if dep.kind == DepKind::Normal {
                    crate_.deps.insert(to);
                }
            }
        }
        let crates = scan.crates;
        let mut reach: HashMap<String, HashSet<String>> = HashMap::new();
        for dir in crates.keys() {
            let mut seen: HashSet<String> = HashSet::from([dir.clone()]);
            let mut pending = vec![dir.clone()];
            while let Some(next) = pending.pop() {
                for to in &crates[&next].deps {
                    if seen.insert(to.clone()) {
                        pending.push(to.clone());
                    }
                }
            }
            reach.insert(dir.clone(), seen);
        }
        Rc::new(RustCrateGraph {
            crates,
            reach,
            file_crate: RefCell::new(HashMap::new()),
        })
    })
}

/// The directory of the crate `file_path` belongs to (the longest manifest directory above it).
pub fn rust_crate_dir_of(file_path: &str, graph: &RustCrateGraph) -> Option<String> {
    if let Some(hit) = graph.file_crate.borrow().get(file_path) {
        return hit.clone();
    }
    let mut best: Option<String> = if graph.crates.contains_key("") {
        Some(String::new())
    } else {
        None
    };
    for dir in graph.crates.keys() {
        if !dir.is_empty()
            && file_path.starts_with(&format!("{dir}/"))
            && best.as_ref().is_none_or(|b| dir.len() > b.len())
        {
            best = Some(dir.clone());
        }
    }
    graph
        .file_crate
        .borrow_mut()
        .insert(file_path.to_string(), best.clone());
    best
}

/// Whether a `use` rooted at any of `roots` can reach the crate `candidate` lives in.
pub fn rust_use_can_reach(
    roots: &HashSet<String>,
    candidate: &Node,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> bool {
    let graph = rust_crate_graph(ctx);
    let at = rust_crate_dir_of(&candidate.file_path, &graph);
    let own = rust_crate_dir_of(&r.file_path, &graph);
    let (Some(at), Some(own)) = (at, own) else {
        return true;
    };
    let crate_ = &graph.crates[&own];
    for root in roots {
        let from = if root == "crate" || root == "self" || root == "super" || *root == crate_.name {
            Some(own.clone())
        } else {
            crate_.keys.get(root).cloned()
        };
        match from {
            None => return true,
            Some(from) => {
                if graph.reach.get(&from).is_some_and(|r| r.contains(&at)) {
                    return true;
                }
            }
        }
    }
    false
}

// -- `use` trees ---------------------------------------------------------------------------

struct UseBinding {
    segs: Vec<String>,
    local: Option<String>,
}

/// Every name a `use` tree binds with the path it names (`None` for a glob).
fn rust_use_tree_bindings(tree: &str) -> Vec<UseBinding> {
    let tokens: Vec<String> = re!(r"(?:r#)?\$?[A-Za-z_]\w*|::|[{},*]", "g")
        .captures_iter(tree)
        .map(|c| c.text(0).unwrap_or("").to_string())
        .collect();
    struct Reader<'a> {
        tokens: &'a [String],
        i: usize,
        out: Vec<UseBinding>,
    }
    impl Reader<'_> {
        fn tok(&self, i: usize) -> Option<&str> {
            self.tokens.get(i).map(String::as_str)
        }
        fn read(&mut self, prefix: &[String]) {
            let mut segs: Vec<String> = prefix.to_vec();
            while self.i < self.tokens.len() {
                let t = self.tokens[self.i].clone();
                if t == "::" {
                    self.i += 1;
                    continue;
                }
                if t == "*" {
                    self.i += 1;
                    self.out.push(UseBinding { segs, local: None });
                    return;
                }
                if t == "{" {
                    self.i += 1;
                    while self.i < self.tokens.len() && self.tokens[self.i] != "}" {
                        let before = self.i;
                        self.read(&segs);
                        if self.tok(self.i) == Some(",") || self.i == before {
                            self.i += 1;
                        }
                    }
                    self.i += 1;
                    return;
                }
                if t == "," || t == "}" || (t == "as" && segs.len() > prefix.len()) {
                    break;
                }
                segs.push(t.strip_prefix("r#").unwrap_or(&t).to_string());
                self.i += 1;
                if self.tok(self.i) != Some("::") {
                    break;
                }
            }
            if segs.len() == prefix.len() {
                return;
            }
            let mut local: Option<String> = None;
            if self.tok(self.i) == Some("as") {
                local = self.tok(self.i + 1).map(String::from);
                self.i += 2;
            }
            if segs.last().map(String::as_str) == Some("self") {
                segs.pop();
            }
            if local.is_none() {
                local = segs.last().cloned();
            }
            if let Some(local) = local {
                if !segs.is_empty() && local != "_" && re!(r"^[A-Za-z_]\w*$").is_match(&local) {
                    self.out.push(UseBinding {
                        segs,
                        local: Some(local),
                    });
                }
            }
        }
    }
    let mut reader = Reader {
        tokens: &tokens,
        i: 0,
        out: Vec::new(),
    };
    while reader.i < tokens.len() {
        let before = reader.i;
        reader.read(&[]);
        if reader.i == before {
            reader.i += 1;
        }
    }
    reader.out
}

/// The offsets of every `{` and `}` outside strings, raw strings and char literals.
/// @param text: the Rust source.
fn rust_code_braces(text: &str) -> Vec<usize> {
    let scan = re!(r#"[{}]|\b(?:b?r(#*)")|"|'"#, "g");
    let mut braces: Vec<usize> = Vec::new();
    let mut pos = 0usize;
    while let Some(m) = scan.captures_at(text, pos) {
        let whole = m.get(0).expect("group 0");
        let at = whole.start();
        let c = whole.as_str();
        pos = whole.end();
        if c == "{" || c == "}" {
            braces.push(at);
        } else if c == "'" {
            let window: String = text[at..].chars().take(12).collect();
            if let Some(lit) =
                re!(r"^'(?:\\(?:u\{[0-9A-Fa-f]{1,6}\}|x[0-9A-Fa-f]{2}|.)|[^\\'\n])'").find(&window)
            {
                pos = at + lit.end();
            }
        } else if c == "\"" {
            let bytes = text.as_bytes();
            let mut end = at;
            let found: Option<usize> = loop {
                match text[end + 1..].find('"') {
                    None => break None,
                    Some(rel) => {
                        end = end + 1 + rel;
                        let mut slashes = 0usize;
                        while end > slashes && bytes[end - 1 - slashes] == b'\\' {
                            slashes += 1;
                        }
                        if slashes.is_multiple_of(2) {
                            break Some(end);
                        }
                    }
                }
            };
            pos = found.map_or(text.len(), |e| e + 1);
        } else {
            let hashes = m.text(1).unwrap_or("");
            let needle = format!("\"{hashes}");
            let from = at + c.len();
            pos = match text.get(from..).and_then(|t| t.find(&needle)) {
                Some(rel) => from + rel + 1 + hashes.len(),
                None => text.len(),
            };
        }
        if pos > text.len() {
            break;
        }
    }
    braces
}

/// A file's code braces, read on first use: most files declare no inline module and have no
/// `use` inside a block, so they never need them.
struct LazyBraces<'a> {
    text: &'a str,
    cell: std::cell::OnceCell<Vec<usize>>,
}

impl<'a> LazyBraces<'a> {
    fn new(text: &'a str) -> Self {
        LazyBraces {
            text,
            cell: std::cell::OnceCell::new(),
        }
    }

    fn get(&self) -> &[usize] {
        self.cell.get_or_init(|| rust_code_braces(self.text))
    }
}

fn rust_mod_blocks(text: &str, braces: &LazyBraces) -> (Vec<RustModBlock>, bool) {
    let mut heads: HashMap<usize, String> = HashMap::new();
    for m in re!(r"\bmod\s+(?:r#)?([A-Za-z_]\w*)\s*\{", "g").captures_iter(text) {
        let whole = m.get(0).expect("group 0");
        heads.insert(whole.end() - 1, m.text(1).unwrap_or("").to_string());
    }
    let mut blocks: Vec<RustModBlock> = Vec::new();
    if heads.is_empty() {
        return (blocks, true);
    }
    let mut open: Vec<Option<usize>> = Vec::new();
    let mut inner: Option<usize> = None;
    let mut balanced = true;
    for &at in braces.get() {
        if text.as_bytes()[at] == b'{' {
            let block = heads.get(&at).map(|name| {
                blocks.push(RustModBlock {
                    name: name.clone(),
                    open: at,
                    close: text.len(),
                    parent: inner,
                });
                inner = Some(blocks.len() - 1);
                blocks.len() - 1
            });
            open.push(block);
            continue;
        }
        let Some(closed) = open.pop() else {
            balanced = false;
            continue;
        };
        if let Some(c) = closed {
            blocks[c].close = at;
            inner = blocks[c].parent;
        }
    }
    let balanced = balanced && open.is_empty();
    (blocks, balanced)
}

/// The block each `use` at `kws` (ascending offsets) is written in, read from the file's code
/// braces: the innermost one around it — a function's body, a block in one — that is no module's
/// own. An inline `mod … {` is the module's, and a macro's braces (`cfg_rt! {`,
/// `macro_rules! m {`), with every brace in them, are the scope around them: tokio's
/// `cfg_sync! { pub use … }` and a `cfg_if! { if #[cfg(unix)] { pub use … } }` are the module's own
/// `use`s. `None` for a `use` of its module; `None` overall when the braces don't pair.
fn rust_use_scopes(
    text: &str,
    kws: &[usize],
    braces: &[usize],
    mod_opens: &HashSet<usize>,
) -> Option<Vec<Option<RustUseScope>>> {
    enum Open {
        Module,
        Macro,
        /// An index into `blocks`.
        Block(usize),
    }
    fn innermost(open: &[Open]) -> Option<usize> {
        for e in open.iter().rev() {
            match e {
                Open::Macro => continue,
                Open::Module => return None,
                Open::Block(i) => return Some(*i),
            }
        }
        None
    }
    let mut blocks: Vec<RustUseScope> = Vec::new();
    let mut open: Vec<Open> = Vec::new();
    let mut out: Vec<Option<usize>> = vec![None; kws.len()];
    let mut k = 0usize;
    for &at in braces {
        while k < kws.len() && kws[k] < at {
            out[k] = innermost(&open);
            k += 1;
        }
        if text.as_bytes()[at] == b'{' {
            let entry = if mod_opens.contains(&at) {
                Open::Module
            } else if matches!(open.last(), Some(Open::Macro)) || is_rust_macro_brace(text, at) {
                Open::Macro
            } else {
                blocks.push(RustUseScope {
                    open: at,
                    close: text.len(),
                });
                Open::Block(blocks.len() - 1)
            };
            open.push(entry);
            continue;
        }
        match open.pop()? {
            Open::Block(i) => blocks[i].close = at,
            Open::Module | Open::Macro => {}
        }
    }
    // (A `use` after the last brace is in no block.)
    if !open.is_empty() {
        return None;
    }
    Some(out.into_iter().map(|b| b.map(|i| blocks[i])).collect())
}

/// Whether the `{` at `at` opens a macro's input: `name! {`, `path::name! {`, `macro_rules! name {`.
fn is_rust_macro_brace(text: &str, at: usize) -> bool {
    let bytes = text.as_bytes();
    let space = |c: u8| matches!(c, b' ' | b'\t'..=b'\r');
    let mut p = at as isize - 1;
    while p >= 0 && space(bytes[p as usize]) {
        p -= 1;
    }
    if p >= 0 && bytes[p as usize] == b'!' {
        return true;
    }
    // `macro_rules! name {`: the name, then the `!` before it.
    let mut q = p;
    while q >= 0 && (bytes[q as usize].is_ascii_alphanumeric() || bytes[q as usize] == b'_') {
        q -= 1;
    }
    if q == p {
        return false;
    }
    while q >= 0 && space(bytes[q as usize]) {
        q -= 1;
    }
    q >= 0
        && bytes[q as usize] == b'!'
        && re!(r"\bmacro_rules\s*$").is_match(&text[(q as usize).saturating_sub(24)..q as usize])
}

/// The innermost block containing `offset`.
pub fn rust_block_at(blocks: &[RustModBlock], offset: usize) -> Option<usize> {
    let mut at = None;
    for (i, b) in blocks.iter().enumerate() {
        if b.open > offset {
            break;
        }
        if offset < b.close {
            at = Some(i);
        }
    }
    at
}

fn tail_units(s: &str, end: usize, units: usize) -> &str {
    let mut start = end;
    let mut seen = 0usize;
    for c in s[..end].chars().rev() {
        if seen >= units {
            break;
        }
        seen += c.len_utf16();
        start -= c.len_utf8();
    }
    &s[start..end]
}

fn use_leaves(tree: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for leaf in re!(
        r"([A-Za-z_]\w*)\s*(?=[,}]|$|\s+as\b)|\bas\s+([A-Za-z_]\w*)",
        "g"
    )
    .captures_iter(tree)
    {
        let id = leaf.text(2).or(leaf.text(1)).unwrap_or("");
        if id != "self" && id != "as" {
            out.push(id.to_string());
        }
    }
    for m in re!(r"([A-Za-z_]\w*)\s*::\s*\{[^{}]*\bself\b", "g").captures_iter(tree) {
        out.push(m.text(1).unwrap_or("").to_string());
    }
    out
}

memo_map!(RustUsesMemo, String, Rc<RustUses>);

/// What `file_path` imports and how its inline modules nest.
pub fn rust_uses_of(file_path: &str, ctx: &Ctx) -> Rc<RustUses> {
    memoized::<RustUsesMemo>(ctx, file_path.to_string(), || {
        let source = ctx
            .read_file(file_path)
            .map(|t| t.to_string())
            .unwrap_or_default();
        // Comments and strings blanked first: a doc comment's prose ("…use the Option…"), a
        // string's `"use crate::x;"` is no `use`.
        let text = blank_rust_code(&rust_units(&source));
        let dependencies = rust_dependency_crates(ctx);
        let mut uses = RustUses {
            names: HashSet::new(),
            globs: HashSet::new(),
            external: HashSet::new(),
            bound: HashSet::new(),
            bound_from: HashMap::new(),
            paths: HashMap::new(),
            std_paths: HashMap::new(),
            glob_paths: Vec::new(),
            blocks: Vec::new(),
            path_mods: HashSet::new(),
            mods: HashSet::new(),
            mod_decls: HashMap::new(),
            main: false,
            balanced: true,
            line_starts: Vec::new(),
            text: String::new(),
        };
        // (where the match starts, where its `use` keyword is, the tree it names)
        let matches: Vec<(usize, usize, String)> = re!(r"(?:^|[;{}\s])use\s+([^;]{1,2000});", "g")
            .captures_iter(&text)
            .map(|m| {
                let whole = m.get(0).expect("group 0");
                (
                    whole.start(),
                    whole.start() + whole.as_str().find("use").unwrap_or(0),
                    m.text(1).unwrap_or("").to_string(),
                )
            })
            .collect();
        // The braces are read for inline modules, and for the block a `use` is in when one may
        // be in a block: indented, or after a brace on its line.
        let braces = LazyBraces::new(&text);
        let (blocks, balanced) = rust_mod_blocks(&text, &braces);
        uses.blocks = blocks;
        uses.balanced = balanced;
        // (Braces that don't pair say nothing: every `use` then counts for its module.)
        let nested = matches.iter().any(|(_, kw, _)| {
            let prefix = &text[text[..*kw].rfind('\n').map_or(0, |p| p + 1)..*kw];
            prefix.chars().next().is_some_and(char::is_whitespace) || prefix.contains(['{', '}'])
        });
        let scopes = if nested {
            let kws: Vec<usize> = matches.iter().map(|(_, kw, _)| *kw).collect();
            let mod_opens: HashSet<usize> = uses.blocks.iter().map(|b| b.open).collect();
            rust_use_scopes(&text, &kws, braces.get(), &mod_opens)
        } else {
            None
        };
        for (i, (at, kw, tree)) in matches.iter().enumerate() {
            let root = re!(r"^\s*(?:::)?([A-Za-z_]\w*)")
                .captures(tree)
                .and_then(|c| c.text(1).map(String::from))
                .unwrap_or_default();
            // Outside: the standard library or a crate the manifests depend on — not a
            // module of the project's own.
            let outside =
                is_rust_std_root_use(&root) || (!root.is_empty() && dependencies.contains(&root));
            let pub_ = re!(r"\bpub(?:\s*\([^()]*\))?\s*$").is_match(tail_units(&text, *kw, 48));
            let scope = scopes.as_ref().and_then(|s| s[i]);
            // Every path, outside ones too: walked, a path dependency on a crate the workspace
            // doesn't list is the project's (a facade's `pub use shared::Thing`).
            for b in rust_use_tree_bindings(tree) {
                // A macro's own `use $crate::…` names no module of this file's.
                if b.segs.is_empty() || b.segs[0].starts_with('$') {
                    continue;
                }
                let local = b.local;
                let path = RustUsePath {
                    segs: b.segs,
                    at: *at,
                    pub_,
                    scope,
                };
                // The standard library's: what its name means where the `use` reaches.
                if is_rust_std_root(&path.segs[0]) {
                    if let Some(local) = local {
                        uses.std_paths.entry(local).or_default().push(path);
                    }
                    continue;
                }
                match local {
                    None => uses.glob_paths.push(path),
                    Some(local) => uses.paths.entry(local).or_default().push(path),
                }
            }
            // The items it binds: each leaf (`as` aliases by their alias), never the path it walks.
            if outside {
                for id in use_leaves(tree) {
                    uses.external.insert(id);
                }
                continue;
            }
            for id in use_leaves(tree) {
                uses.bound.insert(id.clone());
                uses.bound_from.entry(id).or_default().insert(root.clone());
            }
            for id in re!(r"[A-Za-z_]\w*", "g").captures_iter(tree) {
                uses.names.insert(id.text(0).unwrap_or("").to_string());
            }
            for g in re!(r"(\w+)\s*::\s*(?:\{[^}]*)?\*", "g").captures_iter(tree) {
                uses.globs.insert(g.text(1).unwrap_or("").to_string());
            }
        }
        let mut path_mod_at: HashSet<usize> = HashSet::new();
        for m in re!(
            r"#\[\s*(?:cfg_attr\s*\([^\]]*\bpath|path)\s*=[^\]]*\]\s*(?:#!?\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(?:r#)?([A-Za-z_]\w*)",
            "g"
        )
        .captures_iter(&text)
        {
            uses.path_mods.insert(m.text(1).unwrap_or("").to_string());
            let whole = m.get(0).expect("group 0");
            if let Some(hit) = re!(r"\bmod\s+(?:r#)?[A-Za-z_]\w*$").captures(whole.as_str()).and_then(|c| c.get(0)) {
                path_mod_at.insert(whole.start() + hit.start());
            }
        }
        // `mod name;` with no `#[path]` of its own.
        for m in re!(r"\bmod\s+(?:r#)?([A-Za-z_]\w*)\s*;", "g").captures_iter(&text) {
            let whole = m.get(0).expect("group 0");
            if !path_mod_at.contains(&whole.start()) {
                uses.mods.insert(m.text(1).unwrap_or("").to_string());
            }
        }
        // Every module declaration, `mod name;` or `mod name {`, by the inline module it is in,
        // and whether it is `pub` (cfg alternatives declare one name twice: either `pub` counts).
        for m in re!(r"\bmod\s+(?:r#)?([A-Za-z_]\w*)\s*[;{]", "g").captures_iter(&text) {
            let at = m.get(0).expect("group 0").start();
            let pub_ = re!(r"\bpub(?:\s*\([^()]*\))?\s*$").is_match(tail_units(&text, at, 48));
            let declared = uses
                .mod_decls
                .entry(rust_block_at(&uses.blocks, at))
                .or_default()
                .entry(m.text(1).unwrap_or("").to_string())
                .or_insert(false);
            *declared |= pub_;
        }
        uses.main = re!(
            r"^(?:pub\s+)?(?:async\s+)?fn\s+main\s*\(|^[ \t]*#!\[\s*no_main\s*\]",
            "m"
        )
        .is_match(&text);
        uses.line_starts.push(0);
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                uses.line_starts.push(i + 1);
            }
        }
        uses.text = text;
        Rc::new(uses)
    })
}

fn is_rust_std_root_use(root: &str) -> bool {
    root == "std" || root == "core" || root == "alloc"
}

// -- Modules -------------------------------------------------------------------------------

/// A module: a file (or an inline block of one) and the directory its children live in.
#[derive(Debug, Clone)]
pub struct RustModule {
    pub file: String,
    pub dir: String,
    pub block: Option<usize>,
    pub root: bool,
    pub alt: Option<String>,
    /// Each file a `#[path]` names for it, one per cfg: `file` is only the first
    /// (`rust_cfg_choice_items` reads them all).
    pub choices: Option<Vec<RustModule>>,
}

pub fn rust_join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

pub fn rust_parent_dir(p: &str) -> String {
    match p.rfind('/') {
        Some(i) => p[..i].to_string(),
        None => String::new(),
    }
}

fn is_rust_target_root(file_path: &str, ctx: &Ctx) -> bool {
    let graph = rust_crate_graph(ctx);
    let Some(dir) = rust_crate_dir_of(file_path, &graph) else {
        return re!(r"(?:^|/)(?:lib|main)\.rs$").is_match(file_path);
    };
    if graph.crates.get(&dir).is_some_and(|c| {
        c.lib.as_deref() == Some(file_path)
            || c.bins.iter().any(|b| b == file_path)
            || c.others.iter().any(|b| b == file_path)
    }) {
        return true;
    }
    let rel = if dir.is_empty() {
        file_path
    } else {
        file_path.get(dir.len() + 1..).unwrap_or("")
    };
    re!(r"^(?:src/(?:lib|main)\.rs|src/bin/[^/]+(?:\.rs|/main\.rs)|(?:tests|examples|benches)/[^/]+(?:\.rs|/main\.rs)|build\.rs)$").is_match(rel)
}

/// A `#[path = "…"] mod name;` declaration.
#[derive(Debug, Clone)]
pub struct RustPathDecl {
    /// The file it is written in.
    file: String,
    /// The offset of its `mod`: the module it is declared in.
    at: usize,
    name: String,
    /// The file it loads, or `None` when a `cfg_attr` sets the path or the path leaves the project.
    target: Option<String>,
}

memo_map!(RustPathDeclsMemo, String, Rc<Vec<RustPathDecl>>);
memo_map!(
    RustPathLoadsMemo,
    (),
    Rc<HashMap<String, Vec<RustPathDecl>>>
);
memo_map!(RustPathLoadersMemo, String, Rc<Vec<RustPathDecl>>);
memo_map!(RustFilesByDirMemo, (), Rc<HashMap<String, Vec<String>>>);

fn rust_attributes_before(code: &str, at: usize) -> Vec<(usize, usize)> {
    let bytes = code.as_bytes();
    let mut spans = Vec::new();
    let mut p = at;
    loop {
        let mut q = p as isize - 1;
        while q >= 0 && bytes[q as usize].is_ascii_whitespace() {
            q -= 1;
        }
        if q < 0 || bytes[q as usize] != b']' {
            break;
        }
        let mut depth = 0i32;
        let mut open = -1isize;
        let mut i = q;
        while i >= 0 {
            match bytes[i as usize] {
                b']' => depth += 1,
                b'[' => {
                    depth -= 1;
                    if depth == 0 {
                        open = i;
                        break;
                    }
                }
                _ => {}
            }
            i -= 1;
        }
        let mut hash = open - 1;
        while hash >= 0 && bytes[hash as usize].is_ascii_whitespace() {
            hash -= 1;
        }
        if open < 0 || hash < 0 || bytes[hash as usize] != b'#' {
            break;
        }
        spans.push((hash as usize, q as usize + 1));
        p = hash as usize;
    }
    spans
}

fn rust_brace_depth(code: &str, at: usize) -> usize {
    let mut depth = 0usize;
    for b in code.as_bytes().iter().take(at) {
        if *b == b'{' {
            depth += 1;
        } else if *b == b'}' && depth > 0 {
            depth -= 1;
        }
    }
    depth
}

/// A file's own `#[path = "…"] mod name;` declarations. The attribute's path is relative to the
/// directory of the file it is written in — or, inside an inline `mod`, to that module's own
/// directory (the Rust Reference, "The path attribute").
fn rust_path_decls_in(file: &str, ctx: &Ctx) -> Rc<Vec<RustPathDecl>> {
    memoized::<RustPathDeclsMemo>(ctx, file.to_string(), || {
        Rc::new(rust_read_path_decls(file, ctx))
    })
}

fn rust_read_path_decls(file: &str, ctx: &Ctx) -> Vec<RustPathDecl> {
    if !file.ends_with(".rs") || !ctx.file_contains(file, "path") {
        return Vec::new();
    }
    let Some(src) = ctx.read_file(file) else {
        return Vec::new();
    };
    if !re!(r"\bpath\s*=").is_match(&src) {
        return Vec::new();
    }
    let units = rust_units(&src);
    let code = blank_rust_code(&units);
    let mut decls = Vec::new();
    let mut layout: Option<Rc<RustUses>> = None;
    for m in re!(
        r"(?:\bpub(?:\s*\([^()]*\))?\s+)?\bmod\s+(?:r#)?([A-Za-z_]\w*)\s*;",
        "g"
    )
    .captures_iter(&code)
    {
        let whole = m.get(0).expect("group 0");
        // `None` until an attribute decides: a plain path, or a `cfg_attr` that names one.
        let mut decided: Option<Option<String>> = None;
        for (from, to) in rust_attributes_before(&code, whole.start()) {
            let raw = units.get(from..to).unwrap_or("");
            if let Some(plain) = re!(r#"^#\s*\[\s*path\s*=\s*"([^"]*)"\s*\]$"#)
                .captures(raw)
                .and_then(|c| c.text(1))
            {
                decided = Some(Some(plain.replace('\\', "/")));
            } else if decided.is_none()
                && re!(r"^#\s*\[\s*cfg_attr\b[\s\S]*\bpath\s*=").is_match(raw)
            {
                decided = Some(None);
            }
        }
        let Some(rel) = decided else { continue };
        let mod_at = whole.start()
            + re!(r"\bmod\s")
                .captures(whole.as_str())
                .and_then(|c| c.get(0))
                .map(|g| g.start())
                .unwrap_or(0);
        let block = if rust_brace_depth(&code, mod_at) == 0 {
            None
        } else {
            let uses = layout.get_or_insert_with(|| rust_uses_of(file, ctx));
            rust_block_at(&uses.blocks, mod_at)
        };
        let mut base = rust_parent_dir(file);
        if block.is_some() {
            let rooted =
                is_rust_target_root(file, ctx) || file == "mod.rs" || file.ends_with("/mod.rs");
            if !rooted {
                base = re!(r"\.rs$").replace_first(file, |_| String::new());
            }
            let uses = layout.get_or_insert_with(|| rust_uses_of(file, ctx));
            let mut names = Vec::new();
            let mut b = block;
            while let Some(i) = b {
                names.push(uses.blocks[i].name.clone());
                b = uses.blocks[i].parent;
            }
            for name in names.iter().rev() {
                base = rust_join(&base, name);
            }
        }
        let loads = match rel {
            Some(rel) if !re!(r"^(?:/|[A-Za-z]:)").is_match(&rel) => join_crate_dir(&base, &rel),
            _ => None,
        };
        decls.push(RustPathDecl {
            file: file.to_string(),
            at: mod_at,
            name: m.text(1).unwrap_or("").to_string(),
            target: loads,
        });
    }
    decls
}

/// Each file a `#[path]` of the project loads, and the declarations that load it.
fn rust_path_loads(ctx: &Ctx) -> Rc<HashMap<String, Vec<RustPathDecl>>> {
    memoized::<RustPathLoadsMemo>(ctx, (), || {
        let mut out: HashMap<String, Vec<RustPathDecl>> = HashMap::new();
        for file in ctx.get_all_files() {
            for decl in rust_path_decls_in(&file, ctx).iter() {
                let Some(target) = &decl.target else { continue };
                out.entry(target.clone()).or_default().push(decl.clone());
            }
        }
        Rc::new(out)
    })
}

fn rust_files_by_dir(ctx: &Ctx) -> Rc<HashMap<String, Vec<String>>> {
    memoized::<RustFilesByDirMemo>(ctx, (), || {
        let mut index: HashMap<String, Vec<String>> = HashMap::new();
        for file in ctx.get_all_files() {
            if file.ends_with(".rs") {
                index.entry(rust_parent_dir(&file)).or_default().push(file);
            }
        }
        Rc::new(index)
    })
}

/// Whether a file declares the inline modules `names` (outermost first) nested from its top level.
fn rust_has_inline_modules(blocks: &[RustModBlock], names: &[String]) -> bool {
    blocks.iter().enumerate().any(|(start, _)| {
        let mut b = Some(start);
        for name in names.iter().rev() {
            let Some(i) = b else { return false };
            if blocks[i].name != *name {
                return false;
            }
            b = blocks[i].parent;
        }
        b.is_none()
    })
}

/// Whether the regular rules place a Rust file: a crate root (one with a `fn main` of its own
/// too), or `name.rs` / `name/mod.rs` that a plain `mod name;` declares in the module owning its
/// directory, or in an inline module of a directory above it. Such a file is that module,
/// whatever else loads it.
fn rust_placed_by_name(file: &str, ctx: &Ctx) -> bool {
    if is_rust_target_root(file, ctx) || rust_uses_of(file, ctx).main {
        return true;
    }
    let dir = rust_parent_dir(file);
    let is_mod = file == "mod.rs" || file.ends_with("/mod.rs");
    if is_mod && dir.is_empty() {
        return false;
    }
    let name = posix::basename_ext(if is_mod { dir.as_str() } else { file }, ".rs");
    let mut parent = if is_mod { rust_parent_dir(&dir) } else { dir };
    let mut inline: Vec<String> = Vec::new();
    for _depth in 0..4 {
        let mut owners = vec![rust_join(&parent, "mod.rs")];
        if !parent.is_empty() {
            owners.push(format!("{parent}.rs"));
        }
        for owner_file in rust_files_by_dir(ctx).get(&parent).into_iter().flatten() {
            if is_rust_target_root(owner_file, ctx) {
                owners.push(owner_file.clone());
            }
        }
        for owner in owners {
            if owner == file || !ctx.file_exists(&owner) {
                continue;
            }
            let uses = rust_uses_of(&owner, ctx);
            if uses.mods.contains(&name)
                && (inline.is_empty() || rust_has_inline_modules(&uses.blocks, &inline))
            {
                return true;
            }
        }
        if parent.is_empty() {
            break;
        }
        inline.insert(0, posix::basename(&parent));
        parent = rust_parent_dir(&parent);
    }
    false
}

/// The `#[path]` declarations that load `file`, when the regular rules do not place it.
fn rust_path_loaders(file: &str, ctx: &Ctx) -> Rc<Vec<RustPathDecl>> {
    memoized::<RustPathLoadersMemo>(ctx, file.to_string(), || {
        if !file.ends_with(".rs") || rust_placed_by_name(file, ctx) {
            Rc::new(Vec::new())
        } else {
            Rc::new(rust_path_loads(ctx).get(file).cloned().unwrap_or_default())
        }
    })
}

/// The one `#[path]` declaration that loads `file` as a module. `None` when the regular rules
/// place it, none loads it, or several do (a helper each test loads).
fn rust_path_claim(file: &str, ctx: &Ctx) -> Option<RustPathDecl> {
    let loaders = rust_path_loaders(file, ctx);
    if loaders.len() == 1 {
        Some(loaders[0].clone())
    } else {
        None
    }
}

/// Whether `file` is inside the module whose file is `owner_file` and whose submodules live under
/// `owner_dir`: below that directory, or loaded by a `#[path]` written inside it.
pub fn rust_file_under(file: &str, owner_dir: &str, owner_file: &str, ctx: &Ctx) -> bool {
    let mut f = file.to_string();
    for i in 0..8 {
        if f.starts_with(&format!("{owner_dir}/")) || (i > 0 && f == owner_file) {
            return true;
        }
        let Some(claim) = rust_path_claim(&f, ctx) else {
            return false;
        };
        f = claim.file;
    }
    false
}

pub fn rust_file_module(file_path: &str, ctx: &Ctx) -> RustModule {
    // A file a `#[path]` loads owns its directory, as a `mod.rs` does: rustc reads every such file so.
    if rust_path_claim(file_path, ctx).is_some() {
        return RustModule {
            file: file_path.to_string(),
            dir: rust_parent_dir(file_path),
            block: None,
            root: false,
            alt: None,
            choices: None,
        };
    }
    let root = is_rust_target_root(file_path, ctx);
    let dir = if root || file_path.ends_with("/mod.rs") || file_path == "mod.rs" {
        rust_parent_dir(file_path)
    } else {
        re!(r"\.rs$").replace_first(file_path, |_| String::new())
    };
    RustModule {
        file: file_path.to_string(),
        dir,
        block: None,
        root,
        alt: None,
        choices: None,
    }
}

pub fn rust_module_at(file_path: &str, offset: usize, ctx: &Ctx) -> RustModule {
    let own = rust_file_module(file_path, ctx);
    let uses = rust_uses_of(file_path, ctx);
    let Some(block) = rust_block_at(&uses.blocks, offset) else {
        return own;
    };
    let mut names: Vec<&str> = Vec::new();
    let mut b = Some(block);
    while let Some(i) = b {
        names.push(&uses.blocks[i].name);
        b = uses.blocks[i].parent;
    }
    let mut dir = own.dir;
    for name in names.iter().rev() {
        dir = rust_join(&dir, name);
    }
    RustModule {
        file: file_path.to_string(),
        dir,
        block: Some(block),
        root: false,
        alt: None,
        choices: None,
    }
}

/// The root of the crate `file_path` is in — what its `crate::` names: a test, example, bench or
/// bin target's own file, else the package's `src/lib.rs` (or `src/main.rs`); in no crate the
/// manifests name, the nearest `lib.rs` or `main.rs` above it. `None` when no single root is the
/// file's: a `tests/support/` module serves every test that declares it.
pub fn rust_crate_root_module(file_path: &str, ctx: &Ctx) -> Option<RustModule> {
    rust_crate_root_at(file_path, ctx, 0)
}

fn rust_crate_root_at(file_path: &str, ctx: &Ctx, depth: u32) -> Option<RustModule> {
    // A file a `#[path]` loads is in the crate of the file that declares it.
    if depth < 8 {
        if let Some(claim) = rust_path_claim(file_path, ctx) {
            return rust_crate_root_at(&claim.file, ctx, depth + 1);
        }
    }
    let graph = rust_crate_graph(ctx);
    let Some(dir) = rust_crate_dir_of(file_path, &graph) else {
        return rust_nearest_root_module(file_path, ctx);
    };
    // An example, test or bench the manifest places with a path of its own is its own crate's root.
    if graph
        .crates
        .get(&dir)
        .is_some_and(|c| c.others.iter().any(|o| o == file_path))
    {
        return Some(RustModule {
            file: file_path.to_string(),
            dir: rust_parent_dir(file_path),
            block: None,
            root: true,
            alt: None,
            choices: None,
        });
    }
    let base = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let rel = file_path.get(base.len()..).unwrap_or("");
    if let Some(t) = re!(r"^(src/bin|tests|examples|benches)/([^/]+?)(\.rs$|/)").captures(rel) {
        let file = if t.text(3) == Some(".rs") {
            file_path.to_string()
        } else {
            format!(
                "{base}{}/{}/main.rs",
                t.text(1).unwrap_or(""),
                t.text(2).unwrap_or("")
            )
        };
        return if ctx.file_exists(&file) {
            Some(RustModule {
                dir: rust_parent_dir(&file),
                file,
                block: None,
                root: true,
                alt: None,
                choices: None,
            })
        } else {
            None
        };
    }
    if !rel.starts_with("src/") {
        // A root its manifest places elsewhere (ripgrep's `[[bin]] path = "crates/core/main.rs"`):
        // the nearest one whose directory holds the file.
        let krate = graph.crates.get(&dir);
        let holds = |r: &&String| {
            let parent = rust_parent_dir(r);
            (parent.is_empty() || file_path.starts_with(&format!("{parent}/")))
                && ctx.file_exists(r)
        };
        let mut own: Vec<&String> = krate
            .into_iter()
            .flat_map(|c| c.lib.iter().chain(c.bins.iter()))
            .filter(holds)
            .collect();
        own.sort_by_key(|r| std::cmp::Reverse(r.len()));
        return own.first().map(|r| RustModule {
            file: r.to_string(),
            dir: rust_parent_dir(r),
            block: None,
            root: true,
            alt: None,
            choices: None,
        });
    }
    let lib = format!("{base}src/lib.rs");
    let main = format!("{base}src/main.rs");
    let has_lib = ctx.file_exists(&lib);
    let has_main = ctx.file_exists(&main);
    if !has_lib && !has_main {
        return None;
    }
    let file = if has_main && (file_path == main || !has_lib) {
        main.clone()
    } else {
        lib.clone()
    };
    let alt = if has_lib && has_main {
        Some(if file == lib { main } else { lib })
    } else {
        None
    };
    Some(RustModule {
        file,
        dir: format!("{base}src"),
        block: None,
        root: true,
        alt,
        choices: None,
    })
}

/// For a file no manifest the project holds covers (sources indexed without their `Cargo.toml`),
/// the crate root nearest above it: the first `lib.rs` or `main.rs` up its directories.
fn rust_nearest_root_module(file_path: &str, ctx: &Ctx) -> Option<RustModule> {
    let mut dir = rust_parent_dir(file_path);
    for _ in 0..64 {
        for name in ["lib.rs", "main.rs"] {
            let file = rust_join(&dir, name);
            if ctx.file_exists(&file) {
                return Some(RustModule {
                    file,
                    dir,
                    block: None,
                    root: true,
                    alt: None,
                    choices: None,
                });
            }
        }
        if dir.is_empty() {
            return None;
        }
        dir = rust_parent_dir(&dir);
    }
    None
}

/// The root of a project crate's library: what a path that starts with the crate's name
/// (`tokio::sync::…`) walks from.
fn rust_lib_module(crate_dir: &str, ctx: &Ctx) -> Option<RustModule> {
    let file = rust_crate_graph(ctx)
        .crates
        .get(crate_dir)
        .and_then(|c| c.lib.clone())
        .unwrap_or_else(|| {
            if crate_dir.is_empty() {
                "src/lib.rs".to_string()
            } else {
                format!("{crate_dir}/src/lib.rs")
            }
        });
    if ctx.file_exists(&file) {
        Some(RustModule {
            dir: rust_parent_dir(&file),
            file,
            block: None,
            root: true,
            alt: None,
            choices: None,
        })
    } else {
        None
    }
}

/// The result of following a `use` path through the module tree.
pub enum Walked {
    Module(RustModule),
    /// std, core, alloc or a dependency crate.
    Outside,
    Unknown,
}

pub fn rust_submodule(m: &RustModule, name: &str, ctx: &Ctx, depth: u32) -> Option<RustModule> {
    rust_submodule_in(m, name, ctx, depth, false, &mut RustWalk::new())
}

/// The lookups one walk of a `use` path has made that can lead back to themselves: the `use`s
/// that pass a name on (`rust_submodule_in`), kept by module, name, depth and whether only what
/// the module makes public counts. Each answers the
/// same whenever it is asked again, so it is made once. A path that starts with the name it
/// brings in (rustfmt's import tests write `use a::{d, e, b, a, f};`, `use g::a;`, `use h::{a};`)
/// looks itself up through every such `use` at every depth down to the cut, and without this the
/// walk was those `use`s to the eighth power (upstream 73cd6e48). A lookup at depth 0 is asked
/// once for each segment of the path, so it is not kept.
type RustWalk = HashMap<RustWalkKey, Option<RustModule>>;

/// A module, not a choice of cfg alternatives (everything a lookup in it reads of it: file, dir,
/// block, root, alt), the name looked up in it, the depth, and `public_only`.
type RustWalkKey = (String, String, Option<usize>, bool, Option<String>, String, u32, bool);

/// The module `name` in `m`. `public_only` is a glob's view of `m` from outside it: only a module `m` declares `pub`, or passes on with a `pub use`.
/// @param m: the module; @param name: the name to look up; @param ctx: the resolver's context; @param depth: how many steps deep the reading is; it stops past a few; @param public_only: leaves out what `m` does not make public; @param walk: the modules already gone through.
fn rust_submodule_in(
    m: &RustModule,
    name: &str,
    ctx: &Ctx,
    depth: u32,
    public_only: bool,
    walk: &mut RustWalk,
) -> Option<RustModule> {
    if let Some(choices) = &m.choices {
        let modules: Vec<RustModule> = choices
            .iter()
            .filter_map(|c| rust_submodule_in(c, name, ctx, depth, public_only, walk))
            .collect();
        return rust_cfg_choice(modules);
    }
    let dir = rust_join(&m.dir, name);
    let layout = rust_uses_of(&m.file, ctx);
    // A `mod name;` without `pub` keeps the name to `m` and the modules in it.
    let declared = layout.mod_decls.get(&m.block).and_then(|names| names.get(name)).copied();
    if public_only && declared == Some(false) {
        return None;
    }
    if layout.path_mods.contains(name) {
        // One `#[path]` names the file, whatever else loads it too. Cfg alternatives name a
        // file each — all of them, one per choice. A `cfg_attr`, or a path out of the project,
        // names no file: a 2015 fallback must not walk past it.
        let decls: Vec<RustPathDecl> = rust_path_decls_in(&m.file, ctx)
            .iter()
            .filter(|d| d.name == name && rust_block_at(&layout.blocks, d.at) == m.block)
            .cloned()
            .collect();
        let mut files: Vec<String> = Vec::new();
        for decl in &decls {
            let target = decl.target.as_deref().filter(|target| ctx.file_exists(target))?;
            if !files.iter().any(|f| f == target) {
                files.push(target.to_string());
            }
        }
        return rust_cfg_choice(
            files
                .into_iter()
                .map(|file| RustModule {
                    dir: rust_parent_dir(&file),
                    file,
                    block: None,
                    root: false,
                    alt: None,
                    choices: None,
                })
                .collect(),
        );
    }
    if let Some(block) = layout
        .blocks
        .iter()
        .position(|b| b.name == name && b.parent == m.block)
    {
        return Some(RustModule {
            file: m.file.clone(),
            dir,
            block: Some(block),
            root: false,
            alt: None,
            choices: None,
        });
    }
    // (From outside, a file is the module only when `m` declares it.)
    if !public_only || declared == Some(true) {
        for file in [format!("{dir}.rs"), format!("{dir}/mod.rs")] {
            if ctx.file_exists(&file) {
                return Some(RustModule {
                    file,
                    dir,
                    block: None,
                    root: false,
                    alt: None,
                    choices: None,
                });
            }
        }
    }
    if depth >= 8 {
        return None;
    }
    // Only here can a lookup lead back to itself, so only here is it kept (RustWalk). The key is
    // made when the first `use` to follow is found: `None` until then, `Some(None)` at depth 0.
    let mut key: Option<Option<RustWalkKey>> = None;
    let mut found = None;
    for p in layout.paths.get(name).map(Vec::as_slice).unwrap_or(&[]) {
        if p.scope.is_some() || (public_only && !p.pub_) || rust_block_at(&layout.blocks, p.at) != m.block {
            continue;
        }
        if key.is_none() {
            let made = (depth > 0).then(|| {
                (m.file.clone(), m.dir.clone(), m.block, m.root, m.alt.clone(), name.to_string(), depth, public_only)
            });
            if let Some(hit) = made.as_ref().and_then(|k| walk.get(k)) {
                return hit.clone();
            }
            key = Some(made);
        }
        if let Walked::Module(passed) = rust_walk_modules_in(&p.segs, m, ctx, depth + 1, true, walk) {
            found = Some(passed);
            break;
        }
    }
    if let Some(Some(made)) = key {
        walk.insert(made, found.clone());
    }
    found
}

/// The module `name` that a glob `m` writes at its own level brings in, as Rust looks a name up
/// past a module's own items and `use`s (upstream 1ddbe699): a test's `use super::*` sees its
/// parent's `mod gzip;`, `pub` or not, and a glob of any other module only the modules that one
/// makes public — through its own globs too, when they are `pub use …::*`. A glob's path is walked
/// without globs, so modules that glob each other end the walk, as `seen` (the lookups under way)
/// does for a module reached twice.
fn rust_globbed_submodule(
    m: &RustModule,
    name: &str,
    ctx: &Ctx,
    depth: u32,
    public_only: bool,
    seen: &mut HashSet<String>,
    walk: &mut RustWalk,
) -> Option<RustModule> {
    if let Some(choices) = &m.choices {
        let modules: Vec<RustModule> = choices
            .iter()
            .filter_map(|c| rust_globbed_submodule(c, name, ctx, depth, public_only, seen, walk))
            .collect();
        return rust_cfg_choice(modules);
    }
    if depth >= 8 {
        return None;
    }
    let layout = rust_uses_of(&m.file, ctx);
    if layout.glob_paths.is_empty() {
        return None;
    }
    let key = format!("{}\0{:?}\0{name}\0{}", m.file, m.block, u8::from(public_only));
    if !seen.insert(key) {
        return None;
    }
    for g in &layout.glob_paths {
        if g.scope.is_some() || (public_only && !g.pub_) || rust_block_at(&layout.blocks, g.at) != m.block {
            continue;
        }
        let Walked::Module(globbed) = rust_walk_modules_in(&g.segs, m, ctx, depth + 1, false, walk) else {
            continue;
        };
        // What a glob brings in is what its module lets `m` see: all of it from inside.
        let outside = !rust_module_within(m, &globbed, ctx);
        let found = rust_submodule_in(&globbed, name, ctx, depth + 1, outside, walk)
            .or_else(|| rust_globbed_submodule(&globbed, name, ctx, depth + 1, outside, seen, walk));
        if found.is_some() {
            return found;
        }
    }
    None
}

/// One module for the cfg alternatives `mods`; none for none.
fn rust_cfg_choice(mut mods: Vec<RustModule>) -> Option<RustModule> {
    if mods.len() > 1 {
        let choices = mods.clone();
        let mut first = mods.remove(0);
        first.choices = Some(choices);
        Some(first)
    } else {
        mods.pop()
    }
}

fn rust_super_module(m: &RustModule, ctx: &Ctx) -> Option<RustModule> {
    if let Some(block) = m.block {
        let layout = rust_uses_of(&m.file, ctx);
        return match layout.blocks[block].parent {
            Some(parent) => Some(RustModule {
                file: m.file.clone(),
                dir: rust_parent_dir(&m.dir),
                block: Some(parent),
                root: false,
                alt: None,
                choices: None,
            }),
            None => Some(rust_file_module(&m.file, ctx)),
        };
    }
    // A file a `#[path]` loads is declared where that attribute is, wherever the file lies.
    if let Some(claim) = rust_path_claim(&m.file, ctx) {
        return Some(rust_module_at(&claim.file, claim.at, ctx));
    }
    if m.root {
        return None;
    }
    let dir = rust_parent_dir(&m.dir);
    let mut files = vec![rust_join(&dir, "mod.rs")];
    if !dir.is_empty() {
        files.push(format!("{dir}.rs"));
    }
    files.push(rust_join(&dir, "lib.rs"));
    files.push(rust_join(&dir, "main.rs"));
    for file in files {
        if ctx.file_exists(&file) {
            return Some(rust_file_module(&file, ctx));
        }
    }
    None
}

/// Follow `segs` (`crate`, `self`, `super`, a child module, a dependency crate…) from `from`.
pub fn rust_walk_modules(segs: &[String], from: &RustModule, ctx: &Ctx, depth: u32) -> Walked {
    rust_walk_modules_in(segs, from, ctx, depth, true, &mut RustWalk::new())
}

/// [`rust_walk_modules`]. Without `globs`, a first segment that only a glob of `from` brings in is
/// none.
fn rust_walk_modules_in(
    segs: &[String],
    from: &RustModule,
    ctx: &Ctx,
    depth: u32,
    globs: bool,
    walk: &mut RustWalk,
) -> Walked {
    let Some(first) = segs.first() else {
        return Walked::Module(from.clone());
    };
    let mut at: Option<RustModule>;
    if first == "crate" {
        at = rust_crate_root_module(&from.file, ctx);
    } else if first == "self" {
        at = Some(from.clone());
    } else if first == "super" {
        at = rust_super_module(from, ctx);
    } else if is_rust_std_root(first) {
        return Walked::Outside;
    } else {
        at = rust_submodule_in(from, first, ctx, depth, false, walk);
        // One a glob of `from` brings in: `gzip::write()` under `use super::*` (upstream 1ddbe699).
        if at.is_none() && globs {
            at = rust_globbed_submodule(from, first, ctx, depth, false, &mut HashSet::new(), walk);
        }
        if at.is_none() {
            let graph = rust_crate_graph(ctx);
            let own = rust_crate_dir_of(&from.file, &graph);
            let dep: Option<String> = own.as_ref().and_then(|own| {
                let crate_ = graph.crates.get(own)?;
                if *first == crate_.name {
                    Some(own.clone())
                } else {
                    crate_.keys.get(first).cloned()
                }
            });
            if let Some(dep) = dep {
                at = rust_lib_module(&dep, ctx);
            } else if rust_dependency_crates(ctx).contains(first) {
                return Walked::Outside;
            }
        }
    }
    for seg in &segs[1..] {
        let Some(cur) = at else {
            return Walked::Unknown;
        };
        at = if seg == "self" {
            Some(cur)
        } else if seg == "super" {
            rust_super_module(&cur, ctx)
        } else {
            rust_submodule_in(&cur, seg, ctx, depth, false, walk)
        };
    }
    match at {
        Some(m) => Walked::Module(m),
        None => Walked::Unknown,
    }
}

pub fn is_rust_module_item_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Function
            | NodeKind::Struct
            | NodeKind::Enum
            | NodeKind::Union
            | NodeKind::TypeAlias
            | NodeKind::Trait
            | NodeKind::Constant
            | NodeKind::Variable
    )
}

fn rust_declared_items(m: &RustModule, name: &str, ctx: &Ctx, public_only: bool) -> Vec<Rc<Node>> {
    let mut out: Vec<Rc<Node>> = Vec::new();
    let files: Vec<&String> = match &m.alt {
        Some(alt) => vec![&m.file, alt],
        None => vec![&m.file],
    };
    for file in files {
        let layout = rust_uses_of(file, ctx);
        let block = if *file == m.file { m.block } else { None };
        for n in ctx.get_nodes_in_file_named(file, name) {
            if n.language.as_str() != "rust"
                || n.qualified_name != name
                || !is_rust_module_item_kind(n.kind)
            {
                continue;
            }
            if public_only && n.visibility == Some(Visibility::Private) {
                continue;
            }
            let at = layout.offset_of(n.start_line, n.start_column);
            if rust_block_at(&layout.blocks, at) == block {
                out.push(n);
            }
        }
    }
    out
}

fn rust_module_items(
    m: &RustModule,
    name: &str,
    ctx: &Ctx,
    seen: &mut HashSet<String>,
    public_only: bool,
) -> Option<Vec<Rc<Node>>> {
    if let Some(choices) = &m.choices {
        return rust_cfg_choice_items(choices, name, ctx, seen, public_only);
    }
    let uses = rust_uses_of(&m.file, ctx);
    let open = m.block.map(|b| uses.blocks[b].open as i64).unwrap_or(-1);
    let key = format!(
        "{}\0{}\0{}\0{}",
        m.file,
        open,
        name,
        if public_only { 1 } else { 0 }
    );
    if seen.contains(&key) {
        return Some(Vec::new());
    }
    if seen.len() >= 32 {
        return None;
    }
    if !uses.balanced {
        return None;
    }
    seen.insert(key.clone());
    let result = (|| {
        let declared = rust_declared_items(m, name, ctx, public_only);
        if !declared.is_empty() {
            return Some(declared);
        }
        // (A `use` in a function's body binds its name there alone.)
        let here = |p: &&RustUsePath| {
            (p.pub_ || !public_only)
                && p.scope.is_none()
                && rust_block_at(&uses.blocks, p.at) == m.block
        };
        let named: Vec<&RustUsePath> = uses
            .paths
            .get(name)
            .map(|v| v.iter().filter(here).collect())
            .unwrap_or_default();
        let mut found: Vec<Rc<Node>> = Vec::new();
        for p in named {
            found.extend(rust_use_path_items(&p.segs, m, ctx, seen)?);
        }
        if !found.is_empty() {
            return Some(found);
        }
        let globs: Vec<&RustUsePath> = uses.glob_paths.iter().filter(here).collect();
        let globbed = rust_globbed_items(&globs, &|_| m.clone(), name, ctx, seen)?;
        found.extend(globbed);
        Some(found)
    })();
    seen.remove(&key);
    result
}

/// The items named `name` in a module whose cfg alternatives name a file each. What only one
/// of them holds is that one's, whichever the build takes: tokio's
/// `crate::process::unix::GlobalOrphanQueue` reaches `unix/mod.rs` through
/// `mod unix { pub(crate) use super::imp::*; }`, as `windows.rs` has none. A name two of them
/// hold is the build's choice: none, as for any module that can't be followed.
fn rust_cfg_choice_items(
    choices: &[RustModule],
    name: &str,
    ctx: &Ctx,
    seen: &mut HashSet<String>,
    public_only: bool,
) -> Option<Vec<Rc<Node>>> {
    let mut found: Vec<Rc<Node>> = Vec::new();
    let mut unknown = false;
    for choice in choices {
        match rust_module_items(choice, name, ctx, seen, public_only) {
            None => unknown = true,
            Some(items) if !items.is_empty() => {
                if !found.is_empty() {
                    return None;
                }
                found = items;
            }
            Some(_) => {}
        }
    }
    if !found.is_empty() || !unknown {
        Some(found)
    } else {
        None
    }
}

fn rust_globbed_items(
    globs: &[&RustUsePath],
    from_of: &dyn Fn(&RustUsePath) -> RustModule,
    name: &str,
    ctx: &Ctx,
    seen: &mut HashSet<String>,
) -> Option<Vec<Rc<Node>>> {
    let mut found: Vec<Rc<Node>> = Vec::new();
    let mut unknown = false;
    for g in globs {
        let from = from_of(g);
        let items = match rust_walk_modules(&g.segs, &from, ctx, 0) {
            Walked::Outside => continue,
            Walked::Unknown => None,
            Walked::Module(module) => rust_module_items(
                &module,
                name,
                ctx,
                seen,
                !rust_module_within(&from, &module, ctx),
            ),
        };
        match items {
            None => unknown = true,
            Some(items) => found.extend(items),
        }
    }
    if !found.is_empty() || !unknown {
        Some(found)
    } else {
        None
    }
}

fn rust_module_within(inner: &RustModule, outer: &RustModule, ctx: &Ctx) -> bool {
    rust_module_within_at(inner, outer, ctx, 0)
}

fn rust_module_within_at(inner: &RustModule, outer: &RustModule, ctx: &Ctx, depth: u32) -> bool {
    if inner.file == outer.file {
        let layout = rust_uses_of(&inner.file, ctx);
        let mut b = inner.block;
        loop {
            if b == outer.block {
                return true;
            }
            match b {
                None => return false,
                Some(i) => b = layout.blocks[i].parent,
            }
        }
    }
    let prefix = if outer.dir.is_empty() {
        String::new()
    } else {
        format!("{}/", outer.dir)
    };
    if inner.file.starts_with(&prefix) && !(outer.dir.is_empty() && outer.block.is_some()) {
        return true;
    }
    // A file a `#[path]` loads is inside the module that declares it.
    if depth < 8 && inner.block.is_none() {
        if let Some(claim) = rust_path_claim(&inner.file, ctx) {
            let declared = rust_module_at(&claim.file, claim.at, ctx);
            return rust_module_within_at(&declared, outer, ctx, depth + 1);
        }
    }
    false
}

/// The items a `use` path names from `from`: its last segment's, in the module the rest walks to —
/// or, when that segment's parent is an enum the module holds, the enum's variant:
/// `use crate::models::Mode::Fast` names `Fast` of that `Mode`, never a namesake's.
pub fn rust_use_path_items(
    segs: &[String],
    from: &RustModule,
    ctx: &Ctx,
    seen: &mut HashSet<String>,
) -> Option<Vec<Rc<Node>>> {
    if segs.len() < 2 {
        return None;
    }
    let last = &segs[segs.len() - 1];
    match rust_walk_modules(&segs[..segs.len() - 1], from, ctx, 0) {
        Walked::Outside => return Some(Vec::new()),
        Walked::Module(m) => return rust_module_items(&m, last, ctx, seen, false),
        Walked::Unknown => {}
    }
    let owner = if segs.len() > 2 {
        rust_walk_modules(&segs[..segs.len() - 2], from, ctx, 0)
    } else {
        Walked::Module(from.clone())
    };
    let owner = match owner {
        Walked::Outside => return Some(Vec::new()),
        Walked::Unknown => return None,
        Walked::Module(m) => m,
    };
    let enums: Vec<Rc<Node>> = rust_module_items(&owner, &segs[segs.len() - 2], ctx, seen, false)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| n.kind == NodeKind::Enum)
        .collect();
    if enums.is_empty() {
        return None;
    }
    Some(
        enums
            .iter()
            .flat_map(|e| rust_enum_variants(e, last, ctx))
            .collect(),
    )
}

/// The variant `name` of a Rust enum: the member written inside its braces, not a namesake's in
/// the same file.
pub(crate) fn rust_enum_variants(e: &Node, name: &str, ctx: &Ctx) -> Vec<Rc<Node>> {
    let qualified = format!("{}::{name}", e.qualified_name);
    ctx.get_nodes_in_file_named(&e.file_path, name)
        .into_iter()
        .filter(|n| {
            n.kind == NodeKind::EnumMember
                && n.qualified_name == qualified
                && n.start_line >= e.start_line
                && n.start_line <= e.end_line
        })
        .collect()
}

// Ordered as the items are found (as the reference's `Set` iterates): callers that take the
// first item must not depend on a hash seed, or a cfg alternative changes from run to run.
memo_map!(RustUseItemsMemo, String, Option<Rc<IndexSet<String>>>);
memo_map!(RustVisibleItemsMemo, String, Option<Rc<IndexSet<String>>>);
memo_map!(RustGlobItemsMemo, String, Option<Rc<HashSet<String>>>);

/// The ids of the items the file's `use`s of `name` import, or `None` when that can't be known.
pub fn rust_use_items(name: &str, file_path: &str, ctx: &Ctx) -> Option<Rc<IndexSet<String>>> {
    memoized::<RustUseItemsMemo>(ctx, format!("{file_path}\0{name}"), || {
        let uses = rust_uses_of(file_path, ctx);
        let paths = if uses.balanced {
            uses.paths.get(name)
        } else {
            None
        };
        rust_paths_items(paths?, file_path, ctx).map(Rc::new)
    })
}

/// What `use` paths of `file_path` name, each walked from the module it is written in, in the
/// order they are found; `None` if one can't be followed.
pub fn rust_paths_nodes(
    paths: &[RustUsePath],
    file_path: &str,
    ctx: &Ctx,
) -> Option<Vec<Rc<Node>>> {
    let mut found: Vec<Rc<Node>> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for p in paths {
        let items = rust_use_path_items(
            &p.segs,
            &rust_module_at(file_path, p.at, ctx),
            ctx,
            &mut HashSet::new(),
        )?;
        found.extend(items.into_iter().filter(|n| seen.insert(n.id.clone())));
    }
    Some(found)
}

/// The ids of what `use` paths of `file_path` name ([`rust_paths_nodes`]).
fn rust_paths_items(paths: &[RustUsePath], file_path: &str, ctx: &Ctx) -> Option<IndexSet<String>> {
    rust_paths_nodes(paths, file_path, ctx)
        .map(|nodes| nodes.iter().map(|n| n.id.clone()).collect())
}

/// The `use`s that bind a name where a reference is ([`rust_visible_use`]).
pub struct RustVisibleUse {
    /// The project's paths among them (`crate::util::take`, a dependency's).
    pub paths: Vec<RustUsePath>,
    /// The standard library's (`use std::fs;`).
    pub std: Vec<RustUsePath>,
    /// The `{` of the block they are written in, or -1 for a `use` of the module itself.
    pub block: isize,
}

/// The `use`s that bind `name` at `offset` of `file_path`, as Rust scopes them: those of the
/// innermost block around it — a function's body, a block in one — else those of the module it is
/// written in, at the file's top level or in an inline `mod`, whose `use`s neither the modules
/// around it nor those inside it see. `None` when none binds it there, or the file's braces don't
/// close.
pub fn rust_visible_use(
    name: &str,
    file_path: &str,
    offset: usize,
    ctx: &Ctx,
) -> Option<RustVisibleUse> {
    let uses = rust_uses_of(file_path, ctx);
    let project = uses.paths.get(name);
    let std = uses.std_paths.get(name);
    if (project.is_none() && std.is_none()) || !uses.balanced {
        return None;
    }
    let module = rust_block_at(&uses.blocks, offset);
    let mut best: Option<RustVisibleUse> = None;
    let mut take = |p: &RustUsePath, is_std: bool| {
        if p.scope
            .is_some_and(|s| offset <= s.open || offset >= s.close)
            || rust_block_at(&uses.blocks, p.at) != module
        {
            return;
        }
        let block = p.scope.map_or(-1, |s| s.open as isize);
        match &best {
            Some(b) if block < b.block => return,
            Some(b) if block == b.block => {}
            _ => {
                best = Some(RustVisibleUse {
                    paths: Vec::new(),
                    std: Vec::new(),
                    block,
                })
            }
        }
        let b = best.as_mut().expect("set above");
        if is_std {
            b.std.push(p.clone())
        } else {
            b.paths.push(p.clone())
        }
    };
    for p in project.into_iter().flatten() {
        take(p, false);
    }
    for p in std.into_iter().flatten() {
        take(p, true);
    }
    best
}

/// The ids of what the `use`s binding `name` where `r` is name ([`rust_visible_use`]):
/// `fn first() { use crate::util::take; take() }` reaches util's `take`, the next function's
/// `use crate::a::take;` a's. Empty for a name only the standard library's `use` binds there.
/// Where no `use` binds it, those of the whole file ([`rust_use_items`]), as a reference no scope
/// reads.
pub fn rust_use_items_at(name: &str, r: &UnresolvedRef, ctx: &Ctx) -> Option<Rc<IndexSet<String>>> {
    let Some(visible) = rust_visible_use(name, &r.file_path, rust_use_ref_offset(r, ctx), ctx)
    else {
        return rust_use_items(name, &r.file_path, ctx);
    };
    if visible.paths.is_empty() {
        return Some(Rc::new(IndexSet::new()));
    }
    let key = format!(
        "{}\0{name}\0{}\0{}",
        r.file_path, visible.block, visible.paths[0].at
    );
    memoized::<RustVisibleItemsMemo>(ctx, key, || {
        rust_paths_items(&visible.paths, &r.file_path, ctx).map(Rc::new)
    })
}

/// The offset of a reference in its file's text (its line's start, plus its column).
pub fn rust_use_ref_offset(r: &UnresolvedRef, ctx: &Ctx) -> usize {
    rust_uses_of(&r.file_path, ctx).offset_of(r.line, r.column)
}

/// The ids of the items the file's globs bring in under `name`, or `None` when unknown.
pub fn rust_glob_items(name: &str, file_path: &str, ctx: &Ctx) -> Option<Rc<HashSet<String>>> {
    memoized::<RustGlobItemsMemo>(ctx, format!("{file_path}\0{name}"), || {
        let uses = rust_uses_of(file_path, ctx);
        if !(uses.balanced && !uses.glob_paths.is_empty()) {
            return None;
        }
        let globs: Vec<&RustUsePath> = uses.glob_paths.iter().collect();
        let items = rust_globbed_items(
            &globs,
            &|g| rust_module_at(file_path, g.at, ctx),
            name,
            ctx,
            &mut HashSet::new(),
        )?;
        Some(Rc::new(items.iter().map(|n| n.id.clone()).collect()))
    })
}

/// What a file's `use …::*` globs say about one name.
pub enum GlobReach {
    /// A glob brings the name, as these project nodes.
    Brings(Vec<Rc<Node>>),
    /// No glob can bring the name.
    Absent,
    /// A glob cannot be read, or leaves the project (std, a dependency): it might bring the name.
    Unknown,
}

/// The reach of `name`'s globs in `file_path`. Unlike `rust_glob_items`, which counts a glob that leaves the
/// project as bringing nothing, this answers `Unknown` for it, so a dependency's `Option` cannot read as std.
pub fn rust_glob_reach(name: &str, file_path: &str, ctx: &Ctx) -> GlobReach {
    let uses = rust_uses_of(file_path, ctx);
    if uses.glob_paths.is_empty() {
        return GlobReach::Absent;
    }
    if !uses.balanced {
        return GlobReach::Unknown;
    }
    let mut found: Vec<Rc<Node>> = Vec::new();
    let mut unknown = false;
    for g in &uses.glob_paths {
        let from = rust_module_at(file_path, g.at, ctx);
        match rust_walk_modules(&g.segs, &from, ctx, 0) {
            Walked::Module(module) => {
                let public_only = !rust_module_within(&from, &module, ctx);
                match rust_module_items(&module, name, ctx, &mut HashSet::new(), public_only) {
                    Some(items) => found.extend(items),
                    None => unknown = true,
                }
            }
            Walked::Outside | Walked::Unknown => unknown = true,
        }
    }
    if !found.is_empty() {
        GlobReach::Brings(found)
    } else if unknown {
        GlobReach::Unknown
    } else {
        GlobReach::Absent
    }
}

/// Whether a glob import brings `candidate` in under `name`.
pub fn rust_glob_scope(
    name: &str,
    candidate: &Node,
    uses: &RustUses,
    r: &UnresolvedRef,
    ctx: &Ctx,
) -> bool {
    let ids = if is_rust_module_item_kind(candidate.kind) {
        rust_glob_items(name, &r.file_path, ctx)
    } else {
        None
    };
    match ids {
        None => rust_glob_covers(uses, candidate, r),
        Some(ids) => ids.contains(&candidate.id),
    }
}

/// `foo/bar.rs` → `bar`; `foo/mod.rs`, `lib.rs`, `main.rs` → the directory.
pub fn rust_module_name(file_path: &str) -> String {
    let parts: Vec<&str> = file_path.split('/').collect();
    let last = parts[parts.len() - 1];
    let base = last.strip_suffix(".rs").unwrap_or(last);
    if base == "mod" || base == "lib" || base == "main" {
        if parts.len() >= 2 {
            parts[parts.len() - 2].to_string()
        } else {
            base.to_string()
        }
    } else {
        base.to_string()
    }
}

/// The directory a file's module owns: the directory itself for `mod.rs`/`lib.rs`/`main.rs`, else
/// the sibling directory named after the file.
pub fn rust_module_dir(file_path: &str) -> String {
    let base = posix::basename(file_path);
    let dir = posix::dirname(file_path);
    if base == "mod.rs" || base == "lib.rs" || base == "main.rs" {
        return dir;
    }
    posix::join(&[&dir, &re!(r"\.rs$").replace_first(&base, |_| String::new())])
}

/// Whether `candidate` is visible from `r`'s file (a private item is visible from its module and below).
pub fn is_rust_item_visible_from(candidate: &Node, r: &UnresolvedRef, ctx: &Ctx) -> bool {
    if candidate.language.as_str() != "rust"
        || candidate.visibility != Some(Visibility::Private)
        || !is_rust_module_item_kind(candidate.kind)
    {
        return true;
    }
    candidate.file_path == r.file_path
        || rust_file_under(
            &r.file_path,
            &rust_module_dir(&candidate.file_path),
            &candidate.file_path,
            ctx,
        )
}

pub fn is_rust_associated_item(n: &Node) -> bool {
    n.language.as_str() == "rust"
        && matches!(
            n.kind,
            NodeKind::TypeAlias | NodeKind::Variable | NodeKind::Constant
        )
        && n.qualified_name.contains("::")
}

/// Whether a `use …::*` of the candidate's module (or of `super`) reaches it.
pub fn rust_glob_covers(uses: &RustUses, candidate: &Node, r: &UnresolvedRef) -> bool {
    if uses.globs.contains(&rust_module_name(&candidate.file_path)) {
        return true;
    }
    if !uses.globs.contains("super") {
        return false;
    }
    fn dir(p: &str) -> &str {
        match p.rfind('/') {
            Some(i) => &p[..i],
            None => "",
        }
    }
    let cd = dir(&candidate.file_path);
    cd == dir(&r.file_path) || cd == dir(dir(&r.file_path))
}

/// Whether `candidate` sits in an inline `mod name { … }` of its own file.
pub fn is_in_rust_inline_module(candidate: &Node, name: &str, ctx: &Ctx) -> bool {
    let layout = rust_uses_of(&candidate.file_path, ctx);
    if !layout.balanced {
        return false;
    }
    let at = layout.offset_of(candidate.start_line, candidate.start_column);
    rust_block_at(&layout.blocks, at).is_some_and(|b| layout.blocks[b].name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bindings(tree: &str) -> Vec<(Vec<String>, Option<String>)> {
        rust_use_tree_bindings(tree)
            .into_iter()
            .map(|b| (b.segs, b.local))
            .collect()
    }

    #[test]
    fn a_use_tree_binds_each_leaf_with_its_path() {
        let got = bindings("crate::a::{b, c as d, e::{self, f}, *}");
        let paths: Vec<String> = got
            .iter()
            .map(|(s, l)| format!("{}={}", s.join("::"), l.clone().unwrap_or("*".into())))
            .collect();
        assert_eq!(
            paths,
            [
                "crate::a::b=b",
                "crate::a::c=d",
                "crate::a::e=e",
                "crate::a::e::f=f",
                "crate::a=*"
            ]
        );
    }

    #[test]
    fn braces_inside_strings_and_chars_are_skipped() {
        let text = "fn a() { let s = \"{\"; let c = '}'; let r = r#\"}\"#; }";
        let braces = rust_code_braces(text);
        assert_eq!(braces.len(), 2);
    }

    #[test]
    fn mod_blocks_nest() {
        let text = "mod a { mod b { fn x() {} } }";
        let (blocks, balanced) = rust_mod_blocks(text, &LazyBraces::new(text));
        assert!(balanced);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[1].parent, Some(0));
    }

    #[test]
    fn manifest_dependencies_read_every_table_form() {
        let deps = rust_manifest_dependencies(
            "[dependencies]\nserde = \"1\"\nfoo-bar = { path = \"../foo\", package = \"foo-pkg\" }\n[dev-dependencies.tempfile]\nversion = \"3\"\n",
        );
        let keys: Vec<(String, DepKind)> = deps.iter().map(|d| (d.key.clone(), d.kind)).collect();
        assert_eq!(
            keys,
            [
                ("serde".to_string(), DepKind::Normal),
                ("foo_bar".to_string(), DepKind::Normal),
                ("tempfile".to_string(), DepKind::Dev)
            ]
        );
        assert_eq!(deps[1].path.as_deref(), Some("../foo"));
        assert_eq!(deps[1].pkg, "foo_pkg");
    }
}
