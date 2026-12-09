//! Object-literal registry dispatch: a dispatcher that indexes a registry by a runtime key
//! (`new this.commands[command]().execute()`) links to each registered handler's callable entry.
//! Ported from `__tests__/object-registry-synthesizer.test.ts`, plus the dispatch spread over lines.
use codegraph_core::CodeGraph;
use std::fs;

/// `source -> target (target file)` for every object-registry edge, sorted.
fn registry_edges(files: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        fs::write(dir.path().join(rel), content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let nodes = cg.store().get_all_nodes().unwrap();
    let node = |id: &str| nodes.iter().find(|n| n.id == id).unwrap();
    let mut out: Vec<String> = nodes
        .iter()
        .flat_map(|n| cg.store().get_outgoing_edges(&n.id, &[], None).unwrap())
        .filter(|e| e.metadata.as_ref().and_then(|m| m.get("synthesizedBy")).and_then(|v| v.as_str()) == Some("object-registry"))
        .map(|e| {
            let (s, t) = (node(&e.source), node(&e.target));
            format!("{} -> {} ({})", s.name, t.name, t.file_path)
        })
        .collect();
    out.sort();
    out
}

const COMMANDS: (&str, &str) = (
    "commands.ts",
    "export class AddCommand { execute() { return 'add'; } }\nexport class RemoveCommand { execute() { return 'remove'; } }\nexport class MoveCommand { execute() { return 'move'; } }\n",
);

/// A look-alike registry only ever accessed statically: never `registry[var]`, so no edges.
const STATIC: (&str, &str) = (
    "static.ts",
    "import { AddCommand, RemoveCommand } from './commands';\nconst table = { add: AddCommand, remove: RemoveCommand };\nexport function direct() { return new table.add().execute(); }\n",
);

fn manager(dispatch: &str) -> String {
    format!(
        "import {{ AddCommand, RemoveCommand, MoveCommand }} from './commands';\n\nconst Cmd = {{ ADD: 'add', REMOVE: 'remove', MOVE: 'move' }};\n\nclass CommandManager {{\n  commands = {{\n    [Cmd.ADD]: AddCommand,\n    [Cmd.REMOVE]: RemoveCommand,\n    [Cmd.MOVE]: MoveCommand,\n  }};\n\n  executeCommand(command: string) {{\n    return {dispatch};\n  }}\n}}\n"
    )
}

const EXPECTED: [&str; 3] = [
    "executeCommand -> execute (commands.ts)",
    "executeCommand -> execute (commands.ts)",
    "executeCommand -> execute (commands.ts)",
];

#[test]
fn a_dispatch_links_to_every_registered_commands_execute() {
    let manager = manager("new this.commands[command]().execute()");
    assert_eq!(registry_edges(&[COMMANDS, ("manager.ts", manager.as_str()), STATIC]), EXPECTED);
}

#[test]
fn a_dispatch_spread_over_lines_links_the_same_way() {
    let manager = manager("new this.commands[\n      command\n    ]().execute()");
    assert_eq!(registry_edges(&[COMMANDS, ("manager.ts", manager.as_str()), STATIC]), EXPECTED);
}

#[test]
fn a_registry_never_indexed_by_a_runtime_key_links_nothing() {
    assert_eq!(registry_edges(&[COMMANDS, STATIC]), Vec::<String>::new());
}
