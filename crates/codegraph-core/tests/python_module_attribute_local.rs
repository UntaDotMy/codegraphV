//! Upstream 5969542c (their #3360, issue #2957): a Python local built through its module
//! (`client = pkg.AsyncClient()`) or bound by `with … as client` / `async with … as client` has its
//! class. The local-type scan read only a class written bare and capitalized, and no pattern read a
//! `with` item, so `client.fetch()` fell to the guess by the receiver's name. A module path must
//! name a project class, and a `with` binds the instance unless the project's own `__enter__`
//! (`__aenter__`) returns something else. Ported from
//! `__tests__/python-module-attribute-local.test.ts`.
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

const CLIENT: &str = "class Client:\n    def fetch(self, url):\n        return url\n\n\nclass AsyncClient:\n    async def fetch(self, url):\n        return url\n";
const ENTERING: &str = "class Client:\n    def __enter__(self):\n        return self\n\n    def __exit__(self, *a):\n        return None\n\n    def fetch(self, url):\n        return url\n\n\nclass AsyncClient:\n    async def __aenter__(self):\n        return self\n\n    async def __aexit__(self, *a):\n        return None\n\n    async def fetch(self, url):\n        return url\n";
const USE: &str = "import pkg\nfrom pkg import AsyncClient\n\n\nasync def attr_named_client():\n    client = pkg.AsyncClient()\n    await client.fetch(\"u\")\n\n\nasync def attr_named_c():\n    c = pkg.AsyncClient()\n    await c.fetch(\"u\")\n\n\nasync def from_named_client():\n    client = AsyncClient()\n    await client.fetch(\"u\")\n\n\nasync def with_named_client():\n    async with pkg.AsyncClient() as client:\n        await client.fetch(\"u\")\n\n\nasync def with_direct_named_client():\n    async with AsyncClient() as client:\n        await client.fetch(\"u\")\n\n\nasync def with_second_item():\n    async with pkg.AsyncClient() as first, pkg.AsyncClient() as client:\n        await client.fetch(\"u\")\n";
const FNS: &[&str] = &["attr_named_client", "attr_named_c", "from_named_client", "with_named_client", "with_direct_named_client", "with_second_item"];

fn index(files: &[(&str, String)]) -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        let path = dir.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// The methods the function `name` calls, as `qualified_name@file`.
fn method_callees(cg: &CodeGraph, name: &str) -> Vec<String> {
    let from = cg
        .get_all_nodes()
        .unwrap()
        .into_iter()
        .find(|n| n.kind.as_str() == "function" && n.qualified_name == name)
        .unwrap_or_else(|| panic!("{name} should be indexed"));
    let mut out: Vec<String> = cg
        .get_outgoing_edges(&from.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.kind == EdgeKind::Calls)
        .filter_map(|e| cg.get_node(&e.target).unwrap())
        .filter(|n| n.kind.as_str() == "method")
        .map(|n| format!("{}@{}", n.qualified_name, n.file_path))
        .collect();
    out.sort();
    out
}

/// Every form reaches `AsyncClient::fetch` and nothing else; the misses of all forms, together.
fn check_every_form(cg: &CodeGraph) {
    let misses: Vec<String> = FNS
        .iter()
        .filter_map(|f| {
            let got = method_callees(cg, f);
            (got != ["AsyncClient::fetch@pkg/_client.py"]).then(|| format!("{f}: {got:?}"))
        })
        .collect();
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn the_issue_s_repro_every_form_reaches_async_client_fetch_none_client_fetch() {
    let (_dir, cg) = index(&[
        ("pkg/_client.py", CLIENT.to_string()),
        ("pkg/__init__.py", "from ._client import Client, AsyncClient\n".to_string()),
        ("use.py", USE.to_string()),
    ]);
    check_every_form(&cg);
}

#[test]
fn and_so_with_a_class_whose_aenter_returns_itself_as_httpx_writes_it() {
    let (_dir, cg) = index(&[
        ("pkg/_client.py", ENTERING.to_string()),
        ("pkg/__init__.py", "from ._client import Client, AsyncClient\n".to_string()),
        ("use.py", USE.to_string()),
    ]);
    check_every_form(&cg);
}

#[test]
fn reads_that_aenter_in_a_file_with_windows_line_endings() {
    let (_dir, cg) = index(&[
        ("pkg/_client.py", ENTERING.replace('\n', "\r\n")),
        ("pkg/__init__.py", "from ._client import Client, AsyncClient\r\n".to_string()),
        ("use.py", USE.replace('\n', "\r\n")),
    ]);
    check_every_form(&cg);
}

#[test]
fn takes_the_class_the_module_path_names_among_namesakes() {
    let (_dir, cg) = index(&[
        ("pkg/__init__.py", String::new()),
        ("pkg/a.py", "class Runner:\n    def run(self):\n        return 1\n".to_string()),
        ("pkg/b.py", "class Runner:\n    def run(self):\n        return 2\n".to_string()),
        ("use.py", "import pkg.b\n\n\ndef go():\n    r = pkg.b.Runner()\n    return r.run()\n".to_string()),
    ]);
    assert_eq!(method_callees(&cg, "go"), ["Runner::run@pkg/b.py"]);
}

#[test]
fn does_not_type_a_with_target_by_a_class_whose_enter_hands_out_something_else() {
    let (_dir, cg) = index(&[("db.py", "class Conn:\n    def execute(self):\n        return 1\n\n\nclass Pool:\n    def __enter__(self):\n        return Conn()\n\n    def __exit__(self, *a):\n        return None\n\n    def execute(self):\n        return 2\n\n\ndef use():\n    with Pool() as conn:\n        return conn.execute()\n".to_string())]);
    assert!(!method_callees(&cg, "use").contains(&"Pool::execute@db.py".to_string()));
}

#[test]
fn does_not_type_a_local_by_a_project_class_sharing_an_outside_module_s_class_name() {
    let (_dir, cg) = index(&[
        ("session.py", "class Session:\n    def get(self, url):\n        return url\n".to_string()),
        ("use.py", "import requests\n\n\ndef go():\n    s = requests.Session()\n    return s.get(\"u\")\n".to_string()),
    ]);
    assert!(method_callees(&cg, "go").is_empty());
}
