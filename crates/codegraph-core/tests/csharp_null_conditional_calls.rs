//! Upstream da7089da (their #2906): a C# call through a null-conditional or null-forgiving receiver,
//! `_maybe?.Send("b")` or `_maybe!.Send("c")`, calls the member a plain `.` would. The extractor kept
//! the receiver's raw text, `_maybe?.Send`, which no receiver rule reads, so every such call went
//! unlinked. The chain is now spelled with plain dots, and the receiver is typed as `_maybe.Send`
//! is: a field, a property or a parameter declared `Mailer?`. Ported from
//! `__tests__/csharp-null-conditional-calls.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_extract::extract_source;
use codegraph_types::{EdgeKind, Language};
use std::fs;

const CONSUMER: &str = "public class Mailer\n{\n    public void Send(string to) { }\n}\n\npublic class Queue\n{\n    public void Send(string to) { }\n}\n\npublic class Consumer\n{\n    private readonly Mailer _mailer = new Mailer();\n    private Mailer? _maybe;\n    private Mailer? Maybe { get; set; }\n\n    public void Plain() { _mailer.Send(\"a\"); }\n    public void NullConditional() { _maybe?.Send(\"b\"); }\n    public void NullForgiving() { _maybe!.Send(\"c\"); }\n    public void ThisNullConditional() { this._maybe?.Send(\"d\"); }\n    public void Property() { Maybe?.Send(\"e\"); }\n    public void Parameter(Mailer? m) { m?.Send(\"f\"); }\n    public void Wrapped()\n    {\n        _maybe\n            ?.Send(\"g\");\n    }\n}\n";

#[test]
fn records_null_conditional_receivers_with_plain_dots() {
    let result = extract_source("Consumer.cs", CONSUMER, Language::CSharp).unwrap();
    let mut names: Vec<String> = result
        .unresolved_references
        .iter()
        .filter(|r| r.reference_kind.as_str() == "calls")
        .map(|r| r.reference_name.split_whitespace().collect::<String>())
        .collect();
    names.sort();
    assert_eq!(names, ["Maybe.Send", "_mailer.Send", "_maybe.Send", "_maybe.Send", "_maybe.Send", "m.Send", "this._maybe.Send"]);
}

/// (Wrapped's receiver sits alone on the line above `?.Send(…)`. It links no better than the same
/// call written with a plain `.`: the chain keeps its line break.)
#[test]
fn links_maybe_send_and_its_kin_to_mailer_s_send_never_queue_s() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("App.csproj"),
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework><Nullable>enable</Nullable></PropertyGroup></Project>\n",
    )
    .unwrap();
    fs::write(dir.path().join("Consumer.cs"), CONSUMER).unwrap();
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let mut sends: Vec<String> = Vec::new();
    for target in cg.get_all_nodes().unwrap().into_iter().filter(|n| n.file_path == "Consumer.cs" && n.name == "Send") {
        for e in cg.get_incoming_edges(&target.id).unwrap().into_iter().filter(|e| e.kind == EdgeKind::Calls) {
            sends.push(format!("{} -> {}", cg.get_node(&e.source).unwrap().unwrap().name, target.qualified_name));
        }
    }
    sends.sort();
    assert_eq!(
        sends,
        [
            "NullConditional -> Mailer::Send",
            "NullForgiving -> Mailer::Send",
            "Parameter -> Mailer::Send",
            "Plain -> Mailer::Send",
            "Property -> Mailer::Send",
            "ThisNullConditional -> Mailer::Send",
        ]
    );
}
