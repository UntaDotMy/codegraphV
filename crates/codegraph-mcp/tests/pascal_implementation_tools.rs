//! Upstream 06803b28 (#3453): a Delphi method's declaration and implementation are one symbol whose
//! range covers the body, so `codegraphV_node` and `codegraphV_explore` show the implementation and
//! its parameterless calls. Ported from `__tests__/pascal-implementation-tools.test.ts` (its SDK
//! cases are in codegraph-core's `pascal_wave.rs`; its CLI cases in codegraph-cli's tests).
use codegraph_core::CodeGraph;
use codegraph_mcp::render;
use serde_json::json;
use std::collections::HashMap;

const QUERY: &str = "TWorker.AfterDisconnect TWorker.Stop TWorker.Reset";

/// The unit: the implementation far below the class, so a whole-file excerpt can't hide a
/// declaration-only range.
fn source() -> String {
    let mut lines: Vec<String> = [
        "unit Demo;", "", "interface", "", "type", "  TWorker = class", "  public", "    procedure Stop;",
        "    procedure Reset;", "    procedure AfterDisconnect;", "  end;", "", "implementation", "",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    lines.extend(std::iter::repeat_n(
        "// Padding keeps the implementation outside a declaration-centered source excerpt.".to_string(),
        400,
    ));
    lines.extend(
        [
            "", "procedure TWorker.Stop;", "begin", "  WriteLn('Stop');", "end;", "", "procedure TWorker.Reset;", "begin",
            "  WriteLn('Reset');", "end;", "", "procedure TWorker.AfterDisconnect;", "begin", "  Stop;", "  Reset;",
            "  WriteLn('AfterDisconnect');", "end;", "", "end.", "",
        ]
        .iter()
        .map(|s| s.to_string()),
    );
    lines.join("\n")
}

fn indexed() -> (tempfile::TempDir, CodeGraph) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Demo.pas"), source()).unwrap();
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    (dir, cg)
}

/// A name or a trail entry is not enough: these must be rendered source lines.
fn assert_after_disconnect_body(text: &str) {
    for line in [
        "426\tprocedure TWorker.AfterDisconnect;",
        "428\t  Stop;",
        "429\t  Reset;",
        "430\t  WriteLn('AfterDisconnect');",
        "431\tend;",
    ] {
        assert!(text.contains(line), "missing {line:?} in:\n{text}");
    }
}

/// MCP node returns the implementation including its parameterless calls
#[test]
fn node_returns_the_implementation_including_its_parameterless_calls() {
    let (_dir, cg) = indexed();
    let result = render::node(&cg, &json!({"symbol": "TWorker.AfterDisconnect", "includeCode": true})).unwrap();
    assert!(!result.is_error, "{}", result.message());
    assert_after_disconnect_body(&result.message());
}

/// MCP explore returns every named method implementation
#[test]
fn explore_returns_every_named_method_implementation() {
    let (_dir, cg) = indexed();
    let result = render::explore(&cg, &json!({"query": QUERY}), &mut HashMap::new()).unwrap();
    assert!(!result.is_error, "{}", result.message());
    let text = result.message();
    assert_after_disconnect_body(&text);
    for line in ["416\tprocedure TWorker.Stop;", "418\t  WriteLn('Stop');", "421\tprocedure TWorker.Reset;", "423\t  WriteLn('Reset');"] {
        assert!(text.contains(line), "missing {line:?} in:\n{text}");
    }
}
