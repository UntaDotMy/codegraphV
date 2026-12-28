//! What the types of TypeScript, JavaScript, Python and Go say a call reaches, asked of whole small projects: `typed_calls/*.txt` holds one each, its files under `-- name --` lines.
//! `//>`, or `#>` in Python, at the end of a line names all that the calls of that line reach in the project, `file/name` where the name alone is not enough; a line without it reaches nothing. The marks were compared with the answers of TypeScript's own checker and of Pyright.
use codegraph_core::CodeGraph;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

/// Targets by file and line.
type Calls = BTreeMap<(String, u32), Vec<String>>;

/// The files of a project. @param text: the project as it is kept.
fn files(text: &str) -> Vec<(&str, String)> {
    let mut files: Vec<(&str, String)> = Vec::new();
    for line in text.lines() {
        match (line.strip_prefix("-- ").and_then(|l| l.strip_suffix(" --")), files.last_mut()) {
            (Some(name), _) => files.push((name, String::new())),
            (None, Some((_, body))) => *body += &format!("{line}\n"),
            (None, None) => panic!("a line before the first file: {line}"),
        }
    }
    files
}

/// What the marks say. @param files: a project's files.
fn wanted(files: &[(&str, String)]) -> Calls {
    let mut calls = Calls::new();
    for (name, body) in files {
        for (line, number) in body.lines().zip(1..) {
            let mut targets: Vec<String> = line.split_once("//>").or_else(|| line.split_once("#>")).map_or(Vec::new(), |(_, marks)| marks.split_whitespace().map(str::to_string).collect());
            targets.sort();
            if !targets.is_empty() {
                calls.insert(((*name).to_string(), number), targets);
            }
        }
    }
    calls
}

/// What the index of a project says, each target named as the mark of its line names it. @param root: the project; @param marks: the marks.
fn answered(root: &Path, marks: &Calls) -> Calls {
    let cg = CodeGraph::init_and_index(root.to_str().unwrap(), None).unwrap();
    let mut found: BTreeMap<(String, u32), BTreeSet<(String, String)>> = BTreeMap::new();
    for node in cg.store().get_all_nodes().unwrap() {
        for edge in cg.get_outgoing_edges(&node.id).unwrap() {
            // go/types stops at the interface. The graph also bridges it to implementations.
            if node.file_path.ends_with(".go")
                && edge.provenance == Some(codegraph_types::Provenance::Heuristic)
                && edge.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).is_some_and(|v| v == "interface-impl")
            {
                continue;
            }
            if matches!(edge.kind.as_str(), "calls" | "instantiates") {
                let target = cg.get_node(&edge.target).unwrap().unwrap();
                let line = edge.line.expect("a call has a line");
                found.entry((node.file_path.clone(), line)).or_default().insert((target.qualified_name, target.file_path));
            }
        }
    }
    cg.close();
    // @param at: the file and the line; @param name: the declaration; @param file: where it is.
    let named = |at: &(String, u32), (name, file): (String, String)| {
        let whole = format!("{file}/{name}");
        if marks.get(at).is_some_and(|m| m.contains(&whole)) { whole } else { name }
    };
    found
        .into_iter()
        .map(|(at, targets)| {
            let mut targets: Vec<String> = targets.into_iter().map(|t| named(&at, t)).collect();
            targets.sort();
            (at, targets)
        })
        .collect()
}

#[test]
fn a_call_reaches_what_its_types_say() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/typed_calls");
    let mut projects: Vec<_> = fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    projects.sort();
    let mut wrong = Vec::new();
    for project in &projects {
        let text = fs::read_to_string(project).unwrap();
        let files = files(&text);
        let root = tempfile::tempdir().unwrap();
        for (name, body) in &files {
            let path = root.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        let marks = wanted(&files);
        assert!(!marks.is_empty(), "{project:?} has no marks");
        let answers = answered(root.path(), &marks);
        for at in marks.keys().chain(answers.keys()).collect::<BTreeSet<_>>() {
            if marks.get(at) != answers.get(at) {
                wrong.push(format!("{} {}:{} wants {:?}, has {:?}", project.file_stem().unwrap().to_string_lossy(), at.0, at.1, marks.get(at).unwrap_or(&Vec::new()), answers.get(at).unwrap_or(&Vec::new())));
            }
        }
    }
    assert!(wrong.is_empty(), "{} lines differ:\n{}", wrong.len(), wrong.join("\n"));
}
