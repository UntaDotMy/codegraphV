//! A declaration keyword in a comment (`/// the blank class in a locale`) declares nothing: the
//! explore that looks for a declaration of a query word the parser did not record printed the
//! comment's lines as if they were that word's source.
use codegraph_core::CodeGraph;
use codegraph_mcp::render;
use serde_json::json;
use std::collections::HashMap;
use std::fs;

fn write(root: &std::path::Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

fn explore(cg: &CodeGraph, query: &str) -> String {
    render::explore(cg, &json!({ "query": query }), &mut HashMap::new()).unwrap().message()
}

/// A long body, so printing it would be unmistakable.
fn body(marker: &str) -> String {
    (0..30).map(|i| format!("    let _{marker}_{i} = {i};\n")).collect()
}

fn project() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "Cargo.toml", "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write(
        dir.path(),
        "src/lib.rs",
        "pub mod cache;\npub mod tr;\n",
    );
    write(
        dir.path(),
        "src/cache.rs",
        &format!(
            "use crate::tr::normalize;\n\npub struct Cache {{\n    hits: u32,\n}}\n\nimpl Cache {{\n    pub fn plan(&self, cmd: &str) -> bool {{\n        self.answer(cmd)\n    }}\n\n    pub fn answer(&self, cmd: &str) -> bool {{\n        !normalize(cmd).is_empty() && self.hits > 0\n    }}\n}}\n\n{}\n/// glibc's blank class in a UTF-8 locale, PROSE_COMMENT_MARKER.\npub fn spare() -> u32 {{\n{}    0\n}}\n",
            "\n".repeat(40),
            body("spare")
        ),
    );
    write(
        dir.path(),
        "src/tr.rs",
        &format!(
            "pub fn normalize(cmd: &str) -> String {{\n    cmd.trim().to_string()\n}}\n\npub fn plan(spec: &str) -> usize {{\n{}    spec.len()\n}}\n\npub fn plan_tr_helper(n: usize) -> usize {{\n    n + 1\n}}\n\npub struct Tr;\n\nimpl Tr {{\n    pub fn stats(&self) -> usize {{\n        TR_STATS_BODY\n    }}\n}}\n\nconst TR_STATS_BODY: usize = 3;\n",
            body("tr_plan")
        ),
    );
    write(dir.path(), "benches/calls.rs", &format!("pub fn mcp() -> usize {{\n{}    1\n}}\n", body("bench_mcp")));
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

#[test]
fn a_doc_comment_is_no_declaration_of_a_query_word() {
    let (_dir, cg) = project();
    // `in` names nothing; the comment "blank class in a UTF-8 locale" is not its declaration.
    let text = explore(&cg, "Cache plan in src/cache.rs");
    assert!(text.contains("self.answer(cmd)"), "{text}");
    assert!(!text.contains("PROSE_COMMENT_MARKER"), "the doc comment is not printed:\n{text}");
    cg.close();
}
