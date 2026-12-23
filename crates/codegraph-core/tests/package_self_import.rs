//! A package's own files import it by its name when its package.json has `exports`.
use codegraph_core::{CodeGraph, IndexOptions};
use std::fs;
use std::path::Path;

const MANIFEST: &str = r#"{"name":"own","exports":{".":"./dist/index.js","./v3":{"types":"./v3/index.d.ts","import":"./src/v3/index.ts"},"./sub/*":"./src/*.ts"}}"#;
const TEST: &str = "import * as v3 from \"own/v3\";\nimport { top } from \"own\";\nimport { other } from \"own/sub/other\";\nexport function use() {\n  const t = v3.make();\n  t.run();\n  top();\n  other();\n}\n";
const MAKE: &str = "export class Thing { run() { return 1; } }\nexport function make(): Thing { return new Thing(); }\n";

/// Write files. @param root: the folder; @param files: their paths and texts.
fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

/// What the function `use` calls. @param cg: the index.
fn called(cg: &CodeGraph) -> Vec<String> {
    let nodes = cg.store().get_all_nodes().unwrap();
    let user = nodes.iter().find(|n| n.name == "use").unwrap();
    let mut out: Vec<String> = cg.get_outgoing_edges(&user.id).unwrap().iter().filter_map(|e| cg.get_node(&e.target).unwrap()).map(|n| format!("{}@{}", n.qualified_name, n.file_path)).collect();
    out.sort();
    out
}

#[test]
fn a_package_is_itself_under_its_own_name() {
    for folder in ["", "tools/own/"] {
        let root = tempfile::tempdir().unwrap();
        // @param path: a path in the package.
        let at = |path: &str| format!("{folder}{path}");
        let files = [("package.json", MANIFEST), ("src/index.ts", "export function top() { return 1; }\n"), ("src/other.ts", "export function other() { return 1; }\n"), ("test/a.test.ts", TEST)].map(|(path, text)| (at(path), text));
        write(root.path(), &files.each_ref().map(|(path, text)| (path.as_str(), *text)));
        write(root.path(), &[("elsewhere/top.ts", "export function top() { return 2; }\nexport function make() { return 2; }\n")]);
        let mut cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
        let two = [format!("other@{folder}src/other.ts"), format!("top@{folder}src/index.ts")];
        assert_eq!(called(&cg), two, "before");

        write(root.path(), &[(&at("src/v3/index.ts"), MAKE)]);
        cg.sync(&IndexOptions::default(), None).unwrap();
        let mut four = [format!("Thing::run@{folder}src/v3/index.ts"), format!("make@{folder}src/v3/index.ts"), two[0].clone(), two[1].clone()];
        four.sort();
        assert_eq!(called(&cg), four, "after a sync");
        cg.close();
    }
}

#[test]
fn a_package_without_exports_is_not() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), &[("package.json", r#"{"name":"own"}"#), ("src/index.ts", "export function top() { return 1; }\n"), ("test/a.test.ts", "import * as own from \"own\";\nexport function use() {\n  own.top();\n}\n")]);
    let cg = CodeGraph::init_and_index(root.path().to_str().unwrap(), None).unwrap();
    assert_eq!(called(&cg), Vec::<String>::new());
    cg.close();
}
