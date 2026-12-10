//! Upstream d509d2f5 (their #3388, part of #2906): the extractor records `GetMailer().Send("c")` as
//! the chain `GetMailer().Send`, and the chain resolver typed a bare inner call only in languages
//! where an unprefixed call constructs a class. C# now reads a bare inner call, or one after
//! `this.`/`base.`, as a method of the types around the call or their bases (or a `using static`
//! type), and looks the outer method up on the one return type they declare.
//! Ported from `__tests__/csharp-call-result-receiver.test.ts` (one engine here).
use codegraph_core::CodeGraph;
use codegraph_types::EdgeKind;
use std::fs;

const FILES: &[(&str, &str)] = &[
    ("App.csproj", "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework><Nullable>enable</Nullable></PropertyGroup></Project>\n"),
    ("Mail.cs", "namespace App;\n\npublic interface IMailer\n{\n    void Send(string to);\n}\n\npublic class Mailer : IMailer\n{\n    public void Send(string to) { }\n}\n\npublic class Queue\n{\n    public void Send(string to) { }\n}\n\npublic static class Factory\n{\n    public static Mailer Create() => new Mailer();\n}\n\npublic class Other\n{\n    public Queue GetMailer() => new Queue();\n}\n"),
    ("Consumer.cs", "using static App.Factory;\n\nnamespace App;\n\npublic class BaseConsumer\n{\n    protected Mailer Make() => new Mailer();\n}\n\npublic class Consumer : BaseConsumer\n{\n    private readonly Mailer _mailer = new Mailer();\n\n    private Mailer GetMailer() => _mailer;\n\n    private IMailer Pick() => _mailer;\n\n    private T Get<T>() where T : new() => new T();\n\n    public void Chained() { GetMailer().Send(\"c\"); }\n\n    public void ThisChained() { this.GetMailer().Send(\"d\"); }\n\n    public void Inherited() { Make().Send(\"e\"); }\n\n    public void BaseChained() { base.Make().Send(\"f\"); }\n\n    public void StaticUsing() { Create().Send(\"g\"); }\n\n    public void Interface() { Pick().Send(\"h\"); }\n\n    public void Generic() { Get<Mailer>().Send(\"j\"); }\n}\n\npublic class Unrelated\n{\n    public void Elsewhere() { GetMailer().Send(\"k\"); }\n}\n"),
];

/// `<caller> -> <callee>` for every call edge from Consumer.cs into a `Send` of Mail.cs.
fn sends() -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in FILES {
        fs::write(dir.path().join(rel), content).unwrap();
    }
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let mut out = Vec::new();
    for target in cg.get_all_nodes().unwrap().into_iter().filter(|n| n.file_path == "Mail.cs" && n.name == "Send") {
        for e in cg.get_incoming_edges(&target.id).unwrap().into_iter().filter(|e| e.kind == EdgeKind::Calls) {
            let s = cg.get_node(&e.source).unwrap().unwrap();
            if s.file_path != "Consumer.cs" {
                continue;
            }
            out.push(format!("{} -> {}", s.name, target.qualified_name));
        }
    }
    out.sort();
    out
}

#[test]
fn links_get_mailer_send_and_its_kin_to_the_returned_type_s_send() {
    assert_eq!(
        sends(),
        [
            "BaseChained -> App::Mailer::Send",
            "Chained -> App::Mailer::Send",
            "Inherited -> App::Mailer::Send",
            "Interface -> App::IMailer::Send",
            "StaticUsing -> App::Mailer::Send",
            "ThisChained -> App::Mailer::Send",
        ]
    );
}

#[test]
fn links_nothing_for_a_generic_method_s_type_parameter_or_a_method_of_a_type_the_call_is_not_in() {
    // `Get<Mailer>()` returns its `T`; `Unrelated` can't call Consumer's or Other's `GetMailer` bare.
    let stray: Vec<String> = sends().into_iter().filter(|e| e.starts_with("Generic ") || e.starts_with("Elsewhere ")).collect();
    assert!(stray.is_empty(), "{stray:?}");
}
