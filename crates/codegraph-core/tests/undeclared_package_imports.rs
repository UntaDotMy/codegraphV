//! Upstream df208537 (their #3271): a JS/TS name imported from a package the manifest doesn't
//! list, but that the project has installed (hoisted to a parent `node_modules` in a monorepo, or
//! pulled in by another package), is the package's. It must not link to an unrelated project
//! export of the same name that the file never imports. An undeclared specifier with no install
//! evidence may be an alias the resolver doesn't read (a bundler's `ui`, an import map's
//! `helpers`) or a sibling package, and keeps linking as before. Ported from
//! `__tests__/undeclared-package-imports.test.ts`; Node's `'junction'` links are `mklink /J` on
//! Windows and symbolic links elsewhere.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;
use std::path::Path;

fn write(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let abs = root.join(rel);
        fs::create_dir_all(abs.parent().unwrap()).unwrap();
        fs::write(abs, content).unwrap();
    }
}

/// A directory link at `at` to `target`, as Node's `fs.symlinkSync(target, at, 'junction')`.
fn link(target: &Path, at: &Path) {
    #[cfg(windows)]
    {
        // Spelled with `\` throughout: cmd would read a `/app` inside a path as a switch.
        let (at, target): (std::path::PathBuf, std::path::PathBuf) = (at.components().collect(), target.components().collect());
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&at).arg(&target).output().unwrap().status.success();
        assert!(made, "mklink /J {} {}", at.display(), target.display());
    }
    #[cfg(not(windows))]
    std::os::unix::fs::symlink(target, at).unwrap();
}

fn open(root: &Path) -> CodeGraph {
    CodeGraph::init_and_index(root.to_str().unwrap(), None).unwrap()
}

/// Index `files` (relative to a temp dir) as a project rooted at `project_dir` under it.
fn index(files: &[(&str, &str)], project_dir: &str) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), files);
    let cg = if project_dir.is_empty() { open(dir.path()) } else { open(&dir.path().join(project_dir)) };
    (dir, cg)
}

/// `kind file:name` for every calls/imports edge out of `file`.
fn edges_from(cg: &CodeGraph, file: &str) -> Vec<String> {
    let mut out = Vec::new();
    for node in cg.get_nodes_by_file(file).unwrap() {
        for e in cg.get_outgoing_edges(&node.id).unwrap() {
            if e.kind != EdgeKind::Calls && e.kind != EdgeKind::Imports {
                continue;
            }
            let t = cg.get_node(&e.target).unwrap().unwrap();
            out.push(format!("{} {}:{}", e.kind.as_str(), t.file_path, t.name));
        }
    }
    out.sort();
    out
}

/// An installed package's files under `node_modules` (never indexed).
fn installed(name: &str, dir: &str) -> Vec<(String, String)> {
    let base = if dir.is_empty() { format!("node_modules/{name}") } else { format!("{dir}/node_modules/{name}") };
    vec![
        (format!("{base}/package.json"), format!(r#"{{"name":"{name}","version":"1.0.0","types":"index.d.ts"}}"#)),
        (format!("{base}/index.d.ts"), "export declare function useForm(): number;\n".to_string()),
    ]
}

/// `installed` packages plus `files`, as one list `write` takes.
fn with(packages: &[Vec<(String, String)>], files: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut all: Vec<(String, String)> = packages.iter().flatten().cloned().collect();
    all.extend(files.iter().map(|(p, c)| (p.to_string(), c.to_string())));
    all
}

fn refs(files: &[(String, String)]) -> Vec<(&str, &str)> {
    files.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect()
}

const DECOY: &str = "export function useForm() { return 42; }\n";
const MAIN: &str = "import { useForm } from 'react-hook-form';\nexport function entry() {\n  return useForm();\n}\n";
const NONE: Vec<String> = Vec::new();

// --- a name imported from an installed package the manifest does not list ----------------------

#[test]
fn links_to_no_project_export_when_there_is_no_package_json() {
    let files = with(&[installed("react-hook-form", "")], &[("main.ts", MAIN), ("decoy.ts", DECOY)]);
    let (_dir, cg) = index(&refs(&files), "");
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_when_a_monorepo_hoists_it_to_the_root_node_modules() {
    let files = with(
        &[installed("react-hook-form", "")],
        &[
            ("package.json", r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#),
            ("packages/app/package.json", r#"{"name":"app","dependencies":{"react":"18.0.0"}}"#),
            ("packages/app/src/main.ts", MAIN),
            ("packages/app/src/decoy.ts", DECOY),
        ],
    );
    let (_dir, cg) = index(&refs(&files), "");
    assert_eq!(edges_from(&cg, "packages/app/src/main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_when_a_subdirectory_indexed_on_its_own_installs_into_its_parent() {
    let files = with(&[installed("react-hook-form", "")], &[("app/main.ts", MAIN), ("app/decoy.ts", DECOY)]);
    let (_dir, cg) = index(&refs(&files), "app");
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_through_a_renamed_import() {
    let files = with(
        &[installed("react-hook-form", "")],
        &[
            ("main.ts", "import { useForm as form } from 'react-hook-form';\nexport function entry() {\n  return form();\n}\n"),
            ("decoy.ts", "export function form() { return 42; }\n"),
        ],
    );
    let (_dir, cg) = index(&refs(&files), "");
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_from_a_scoped_dotted_or_subpath_import_whose_name_a_project_path_shares() {
    let files = with(
        &[installed("@tanstack/react-query", ""), installed("chart.js", ""), installed("firebase", "")],
        &[
            (
                "src/main.ts",
                "import { useQuery } from '@tanstack/react-query';\nimport { Chart } from 'chart.js';\nimport { getAuth } from 'firebase/auth';\nexport function entry() {\n  return useQuery() + Chart() + getAuth();\n}\n",
            ),
            ("src/hooks.ts", "export function useQuery() { return 1; }\n"),
            ("src/components/Chart.ts", "export function Chart() { return 2; }\n"),
            ("src/auth/session.ts", "export function getAuth() { return 3; }\n"),
        ],
    );
    let (_dir, cg) = index(&refs(&files), "");
    assert_eq!(edges_from(&cg, "src/main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_from_a_legacy_capitalized_package_name() {
    let files = with(
        &[installed("JSONStream", "")],
        &[("main.ts", "import { parse } from 'JSONStream';\nexport function entry() {\n  return parse();\n}\n"), ("decoy.ts", "export function parse() { return 42; }\n")],
    );
    let (_dir, cg) = index(&refs(&files), "");
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_when_the_project_is_opened_through_a_link_out_of_the_monorepo_that_hoists_it() {
    let dir = tempfile::tempdir().unwrap();
    let files = with(&[installed("react-hook-form", "mono")], &[("mono/apps/app/main.ts", MAIN), ("mono/apps/app/decoy.ts", DECOY)]);
    write(dir.path(), &refs(&files));
    fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
    link(&dir.path().join("mono/apps/app"), &dir.path().join("elsewhere/app"));
    let cg = open(&dir.path().join("elsewhere/app"));
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_when_pnpms_store_holds_it() {
    // pnpm: node_modules/<name> links into node_modules/.pnpm/<name>@<v>/node_modules/<name>.
    let dir = tempfile::tempdir().unwrap();
    let files = with(&[installed("react-hook-form", "node_modules/.pnpm/react-hook-form@7.0.0")], &[("main.ts", MAIN), ("decoy.ts", DECOY)]);
    write(dir.path(), &refs(&files));
    link(
        &dir.path().join("node_modules/.pnpm/react-hook-form@7.0.0/node_modules/react-hook-form"),
        &dir.path().join("node_modules/react-hook-form"),
    );
    let cg = open(dir.path());
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

#[test]
fn links_to_no_project_export_when_the_nearest_node_modules_holds_a_broken_link_and_a_parent_one_holds_the_package() {
    let dir = tempfile::tempdir().unwrap();
    let files = with(&[installed("react-hook-form", "")], &[("app/main.ts", MAIN), ("app/decoy.ts", DECOY)]);
    write(dir.path(), &refs(&files));
    fs::create_dir_all(dir.path().join("app/node_modules")).unwrap();
    link(&dir.path().join("gone"), &dir.path().join("app/node_modules/react-hook-form"));
    let cg = open(&dir.path().join("app"));
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

/// A FIFO where an installed package.json would be must not block the read. Run under a deadline
/// so a regression fails here instead of hanging the suite.
#[cfg(unix)]
#[test]
fn finishes_indexing_when_an_installed_package_json_is_a_fifo() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("main.ts", MAIN), ("decoy.ts", DECOY)]);
    fs::create_dir_all(dir.path().join("node_modules/react-hook-form")).unwrap();
    let fifo = dir.path().join("node_modules/react-hook-form/package.json");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let root = dir.path().to_path_buf();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let cg = open(&root);
        let _ = tx.send(edges_from(&cg, "main.ts"));
    });
    let edges = rx.recv_timeout(std::time::Duration::from_secs(30)).expect("indexing did not finish within 30 s");
    assert_eq!(edges, NONE);
}

#[test]
fn still_lets_an_inner_declaration_shadow_the_import() {
    let files = with(
        &[installed("react-hook-form", "")],
        &[
            ("main.ts", "import { useForm } from 'react-hook-form';\nexport function entry() {\n  function useForm() { return 1; }\n  return useForm();\n}\n"),
            ("decoy.ts", DECOY),
        ],
    );
    let (_dir, cg) = index(&refs(&files), "");
    assert_eq!(edges_from(&cg, "main.ts"), ["calls main.ts:useForm"]);
}

#[test]
fn keeps_a_project_declare_module_for_it() {
    let files = with(
        &[installed("react-hook-form", "")],
        &[
            ("types.d.ts", "declare module 'react-hook-form' {\n  export function useForm(): number;\n}\n"),
            ("main.ts", MAIN),
            ("decoy.ts", DECOY),
        ],
    );
    let (_dir, cg) = index(&refs(&files), "");
    let edges = edges_from(&cg, "main.ts");
    assert!(edges.contains(&"calls types.d.ts:useForm".to_string()), "{edges:?}");
    assert!(edges.iter().all(|e| !e.contains("decoy.ts")), "{edges:?}");
}

#[test]
fn matches_what_a_declared_dependency_already_does() {
    let (_dir, cg) = index(&[("package.json", r#"{"name":"app","dependencies":{"react-hook-form":"7.0.0"}}"#), ("main.ts", MAIN), ("decoy.ts", DECOY)], "");
    assert_eq!(edges_from(&cg, "main.ts"), NONE);
}

// --- an undeclared specifier with no install evidence keeps linking ----------------------------

fn assert_links(cg: &CodeGraph, file: &str, edge: &str) {
    let edges = edges_from(cg, file);
    assert!(edges.contains(&edge.to_string()), "{file}: {edges:?}");
}

#[test]
fn keeps_a_bundler_alias_whose_name_is_no_project_path() {
    let files = with(
        &[installed("react", "")],
        &[
            ("webpack.config.js", "module.exports = { resolve: { alias: { ui: require('path').resolve(__dirname, 'src/design-system') } } };\n"),
            ("src/design-system/index.ts", "export function Button() { return 1; }\n"),
            ("src/app.ts", "import { Button } from 'ui';\nexport function App() {\n  return Button();\n}\n"),
        ],
    );
    let (_dir, cg) = index(&refs(&files), "");
    assert_links(&cg, "src/app.ts", "calls src/design-system/index.ts:Button");
}

#[test]
fn keeps_an_import_map_entry() {
    let (_dir, cg) = index(
        &[
            ("deno.json", r#"{"imports":{"helpers":"./src/h.ts"}}"#),
            ("src/h.ts", "export function help() { return 1; }\n"),
            ("src/main.ts", "import { help } from 'helpers';\nexport function main() {\n  return help();\n}\n"),
        ],
        "",
    );
    assert_links(&cg, "src/main.ts", "calls src/h.ts:help");
}

#[test]
fn keeps_an_alias_that_is_not_a_package_name() {
    let mut misses = Vec::new();
    for (specifier, file) in [("$lib/format", "src/lib/format.ts"), ("~/format", "src/format.ts"), ("@/format", "src/format.ts"), ("#format", "src/format.ts")] {
        let app = format!("import {{ fmt }} from '{specifier}';\nexport function App() {{\n  return fmt();\n}}\n");
        let (_dir, cg) = index(&[(file, "export function fmt() { return 1; }\n"), ("src/app.ts", &app)], "");
        let edges = edges_from(&cg, "src/app.ts");
        if !edges.contains(&format!("calls {file}:fmt")) {
            misses.push(format!("{specifier}: {edges:?}"));
        }
    }
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn keeps_a_sibling_package_no_workspaces_field_lists_named_unlike_its_folder() {
    let (_dir, cg) = index(
        &[
            ("packages/shared/package.json", r#"{"name":"@acme/common","main":"src/index.ts"}"#),
            ("packages/shared/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("apps/web/package.json", r#"{"name":"web"}"#),
            ("apps/web/src/main.ts", "import { makeKit } from '@acme/common';\nexport function run() {\n  return makeKit();\n}\n"),
        ],
        "",
    );
    assert_links(&cg, "apps/web/src/main.ts", "calls packages/shared/src/index.ts:makeKit");
}

const KIT_MAIN: &str = "import { makeKit } from 'acme-kit';\nexport function run() {\n  return makeKit();\n}\n";

#[test]
fn keeps_a_sibling_package_that_node_modules_links_back_into_the_project() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("packages/kit/package.json", r#"{"name":"acme-kit","main":"src/index.ts"}"#),
            ("packages/kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("packages/app/src/main.ts", KIT_MAIN),
        ],
    );
    fs::create_dir_all(dir.path().join("node_modules")).unwrap();
    link(&dir.path().join("packages/kit"), &dir.path().join("node_modules/acme-kit"));
    let cg = open(dir.path());
    assert_links(&cg, "packages/app/src/main.ts", "calls packages/kit/src/index.ts:makeKit");
}

#[test]
fn keeps_a_sibling_package_linked_from_node_modules_when_the_project_is_opened_through_a_link() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("real/packages/kit/package.json", r#"{"name":"acme-kit","main":"src/index.ts"}"#),
            ("real/packages/kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("real/packages/app/src/main.ts", KIT_MAIN),
        ],
    );
    fs::create_dir_all(dir.path().join("real/node_modules")).unwrap();
    link(&dir.path().join("real/packages/kit"), &dir.path().join("real/node_modules/acme-kit"));
    link(&dir.path().join("real"), &dir.path().join("link"));
    let cg = open(&dir.path().join("link"));
    assert_links(&cg, "packages/app/src/main.ts", "calls packages/kit/src/index.ts:makeKit");
}

#[test]
fn keeps_a_subpath_of_the_indexed_package_itself_which_a_parent_node_modules_links_to() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("app/util.ts", "export function fmt() { return 1; }\n"),
            ("app/src/main.ts", "import { fmt } from 'acme-app/util';\nexport function run() {\n  return fmt();\n}\n"),
        ],
    );
    fs::create_dir_all(dir.path().join("node_modules")).unwrap();
    link(&dir.path().join("app"), &dir.path().join("node_modules/acme-app"));
    let cg = open(&dir.path().join("app"));
    assert_links(&cg, "src/main.ts", "calls util.ts:fmt");
}

#[test]
fn keeps_a_worktree_whose_node_modules_links_to_the_main_checkouts() {
    let dir = tempfile::tempdir().unwrap();
    let tree = [
        ("packages/sib/package.json", r#"{"name":"@acme/sib","main":"src/index.ts"}"#),
        ("packages/sib/src/index.ts", "export function sibFn() { return 1; }\n"),
        ("packages/app/src/main.ts", "import { sibFn } from '@acme/sib';\nexport function run() {\n  return sibFn();\n}\n"),
    ];
    write(&dir.path().join("main"), &tree);
    write(&dir.path().join("wt"), &tree);
    fs::create_dir_all(dir.path().join("main/node_modules/@acme")).unwrap();
    link(&dir.path().join("main/packages/sib"), &dir.path().join("main/node_modules/@acme/sib"));
    link(&dir.path().join("main/node_modules"), &dir.path().join("wt/node_modules"));
    let cg = open(&dir.path().join("wt"));
    assert_links(&cg, "packages/app/src/main.ts", "calls packages/sib/src/index.ts:sibFn");
}

#[test]
fn keeps_a_sibling_package_under_a_packages_folder_that_links_out_of_the_project() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("outside/kit/package.json", r#"{"name":"acme-kit","main":"src/index.ts"}"#),
            ("outside/kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("proj/app/src/main.ts", KIT_MAIN),
        ],
    );
    link(&dir.path().join("outside"), &dir.path().join("proj/packages"));
    fs::create_dir_all(dir.path().join("proj/node_modules")).unwrap();
    link(&dir.path().join("proj/packages/kit"), &dir.path().join("proj/node_modules/acme-kit"));
    let cg = open(&dir.path().join("proj"));
    assert_links(&cg, "app/src/main.ts", "calls packages/kit/src/index.ts:makeKit");
}

#[test]
fn keeps_a_sibling_package_in_a_folder_whose_name_starts_with_two_dots() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("..kit/package.json", r#"{"name":"acme-kit","main":"src/index.ts"}"#),
            ("..kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("app/src/main.ts", KIT_MAIN),
        ],
    );
    fs::create_dir_all(dir.path().join("node_modules")).unwrap();
    link(&dir.path().join("..kit"), &dir.path().join("node_modules/acme-kit"));
    let cg = open(dir.path());
    assert_links(&cg, "app/src/main.ts", "calls ..kit/src/index.ts:makeKit");
}

#[test]
fn keeps_an_alias_when_a_node_modules_above_the_link_the_project_was_opened_through_holds_that_name() {
    let dir = tempfile::tempdir().unwrap();
    let files = with(
        &[installed("ui", "home")],
        &[
            ("work/app/webpack.config.js", "module.exports = { resolve: { alias: { ui: require('path').resolve(__dirname, 'src/ds') } } };\n"),
            ("work/app/src/ds/index.ts", "export function Button() { return 1; }\n"),
            ("work/app/src/app.ts", "import { Button } from 'ui';\nexport function App() {\n  return Button();\n}\n"),
        ],
    );
    write(dir.path(), &refs(&files));
    link(&dir.path().join("work/app"), &dir.path().join("home/link"));
    let cg = open(&dir.path().join("home/link"));
    assert_links(&cg, "src/app.ts", "calls src/ds/index.ts:Button");
}

const LIB_MAIN: &str = "export function entry() {\n  return useLib();\n}\n";

#[test]
fn keeps_a_sibling_package_an_install_copied_into_node_modules() {
    // yarn v1's `file:` and npm's install-links copy the folder instead of linking it.
    let (_dir, cg) = index(
        &[
            ("packages/kit/package.json", r#"{"name":"acme-kit","version":"1.2.0","main":"src/index.ts"}"#),
            ("packages/kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("node_modules/acme-kit/package.json", r#"{"name":"acme-kit","version":"1.2.0","main":"src/index.ts"}"#),
            ("node_modules/acme-kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("apps/web/package.json", r#"{"name":"web"}"#),
            ("apps/web/src/main.ts", KIT_MAIN),
        ],
        "",
    );
    assert_links(&cg, "apps/web/src/main.ts", "calls packages/kit/src/index.ts:makeKit");
}

#[test]
fn keeps_a_sibling_package_copied_into_node_modules_before_its_version_was_bumped() {
    let main = format!("import {{ useLib }} from '@acme/lib';\n{LIB_MAIN}");
    let (_dir, cg) = index(
        &[
            ("libs/lib/package.json", r#"{"name":"@acme/lib","version":"1.3.0","main":"index.ts"}"#),
            ("libs/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("node_modules/@acme/lib/package.json", r#"{"name":"@acme/lib","version":"1.2.3","main":"index.ts"}"#),
            ("node_modules/@acme/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("apps/web/main.ts", &main),
        ],
        "",
    );
    assert_links(&cg, "apps/web/main.ts", "calls libs/lib/index.ts:useLib");
}

#[test]
fn keeps_a_sibling_package_copied_into_node_modules_under_another_name() {
    // Nothing indexed declares `kit`: the copy's own package.json names the sibling.
    let main = format!("import {{ useLib }} from 'kit';\n{LIB_MAIN}");
    let (_dir, cg) = index(
        &[
            ("libs/lib/package.json", r#"{"name":"@acme/lib","version":"1.2.3","main":"index.ts"}"#),
            ("libs/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("node_modules/kit/package.json", r#"{"name":"@acme/lib","version":"1.2.3","main":"index.ts"}"#),
            ("node_modules/kit/index.ts", "export function useLib() { return 1; }\n"),
            ("apps/web/main.ts", &main),
        ],
        "",
    );
    assert_links(&cg, "apps/web/main.ts", "calls libs/lib/index.ts:useLib");
}

#[test]
fn keeps_a_copied_sibling_whose_package_json_starts_with_a_byte_order_mark() {
    let manifest = format!("\u{FEFF}{}", r#"{"name":"@acme/lib","version":"1.2.3","main":"index.ts"}"#);
    let main = format!("import {{ useLib }} from '@acme/lib';\n{LIB_MAIN}");
    let (_dir, cg) = index(
        &[
            ("libs/lib/package.json", &manifest),
            ("libs/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("node_modules/@acme/lib/package.json", &manifest),
            ("node_modules/@acme/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("apps/web/main.ts", &main),
        ],
        "",
    );
    assert_links(&cg, "apps/web/main.ts", "calls libs/lib/index.ts:useLib");
}

#[test]
fn keeps_a_copy_under_another_name_whose_package_json_starts_with_a_byte_order_mark() {
    let copy = format!("\u{FEFF}{}", r#"{"name":"@acme/lib","main":"index.ts"}"#);
    let main = format!("import {{ useLib }} from 'kit';\n{LIB_MAIN}");
    let (_dir, cg) = index(
        &[
            ("libs/lib/package.json", r#"{"name":"@acme/lib","main":"index.ts"}"#),
            ("libs/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("node_modules/kit/package.json", &copy),
            ("node_modules/kit/index.ts", "export function useLib() { return 1; }\n"),
            ("apps/web/main.ts", &main),
        ],
        "",
    );
    assert_links(&cg, "apps/web/main.ts", "calls libs/lib/index.ts:useLib");
}

#[test]
fn keeps_a_nameless_sibling_a_package_takes_by_a_bare_local_path() {
    let main = format!("import {{ useLib }} from 'lib';\n{LIB_MAIN}");
    let (_dir, cg) = index(
        &[
            ("libs/lib/package.json", r#"{"version":"1.0.0","main":"index.ts"}"#),
            ("libs/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("apps/api/package.json", r#"{"name":"api","dependencies":{"lib":"../../libs/lib"}}"#),
            ("apps/api/index.ts", "export const api = 1;\n"),
            ("node_modules/lib/package.json", r#"{"version":"1.0.0","main":"index.ts"}"#),
            ("node_modules/lib/index.ts", "export function useLib() { return 1; }\n"),
            ("apps/web/main.ts", &main),
        ],
        "",
    );
    assert_links(&cg, "apps/web/main.ts", "calls libs/lib/index.ts:useLib");
}

#[test]
fn keeps_a_sibling_package_when_the_project_itself_lives_inside_a_node_modules_folder() {
    let (_dir, cg) = index(
        &[
            ("node_modules/@acme/core/package.json", r#"{"name":"@acme/core","main":"src/index.ts"}"#),
            ("node_modules/@acme/core/src/index.ts", "export function useCore() { return 1; }\n"),
            ("node_modules/@acme/ui/package.json", r#"{"name":"@acme/ui"}"#),
            ("node_modules/@acme/ui/src/main.ts", "import { useCore } from '@acme/core';\nexport function entry() {\n  return useCore();\n}\n"),
        ],
        "node_modules/@acme",
    );
    assert_links(&cg, "ui/src/main.ts", "calls core/src/index.ts:useCore");
}

#[test]
fn keeps_a_workspace_package_the_importing_package_does_not_declare() {
    let (_dir, cg) = index(
        &[
            ("package.json", r#"{"name":"root","private":true,"workspaces":["packages/*"]}"#),
            ("packages/kit/package.json", r#"{"name":"@acme/kit","main":"src/index.ts"}"#),
            ("packages/kit/src/index.ts", "export function makeKit() { return 1; }\n"),
            ("packages/app/package.json", r#"{"name":"@acme/app"}"#),
            ("packages/app/src/main.ts", "import { makeKit } from '@acme/kit';\nexport function run() {\n  return makeKit();\n}\n"),
        ],
        "",
    );
    assert_links(&cg, "packages/app/src/main.ts", "calls packages/kit/src/index.ts:makeKit");
}
