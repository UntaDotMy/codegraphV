//! `callees` lists what a function calls apart from the types and values it only refers to
//! (real-usage report 0.0.14, finding 14: `callees scoreProtocol` gave 6 called functions mixed
//! with 8 types and a constant, so over half the "callees" were not callable).
use codegraph_mcp::render::relations;
use serde_json::json;

#[test]
fn callees_put_calls_first_and_list_references_apart() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("model.ts"),
        "export const MODEL = 3;\n\
         export interface Snapshot { a: number }\n\
         export function launchValue(s: Snapshot): number { return s.a; }\n\
         export function scoreProtocol(s: Snapshot): number { return launchValue(s) + MODEL; }\n",
    )
    .unwrap();
    let mut cg = codegraph_core::CodeGraph::init(dir.path().to_str().unwrap()).unwrap();
    cg.index_all(&Default::default(), None, None).unwrap();
    let text = relations(&cg, &json!({"symbol": "scoreProtocol"}), false).unwrap().message();
    cg.close();

    let split = text.find("References (not calls)").unwrap_or_else(|| panic!("no references section: {text}"));
    let (calls, references) = text.split_at(split);
    assert!(calls.contains("- launchValue (function)"), "{text}");
    for name in ["Snapshot", "MODEL"] {
        assert!(!calls.contains(name), "{name} is not a call: {text}");
        assert!(references.contains(&format!("- {name} (")), "{name} missing: {text}");
    }
}
