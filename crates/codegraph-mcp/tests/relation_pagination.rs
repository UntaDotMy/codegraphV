//! Caller/callee pagination: `offset` pages past the 100-row limit cap, the
//! note names the exact next offset, and non-test rows sort before test rows.
use codegraph_core::CodeGraph;
use codegraph_mcp::{render, tools::TOOLS_JSON};
use serde_json::{json, Value};
use std::fs;

const CALLERS: usize = 105;

/// @param dir: project root receiving the fixture files.
fn project(dir: &std::path::Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("src/lib.ts"), "export function helper() { return 1; }\n").unwrap();
    let callers: String = (0..CALLERS)
        .map(|i| format!("export function caller{i:03}() {{ return helper(); }}\n"))
        .collect();
    fs::write(
        dir.join("src/callers.ts"),
        format!("import {{ helper }} from './lib';\n{callers}"),
    )
    .unwrap();
    // Alphabetically first, but a test row: it must sort after production rows.
    fs::write(
        dir.join("src/a.test.ts"),
        "import { helper } from './lib';\nexport function testCaller() { return helper(); }\n",
    )
    .unwrap();
    let callees: String = (0..CALLERS)
        .map(|i| format!("export function callee{i:03}() {{ return {i}; }}\n"))
        .collect();
    let calls: String = (0..CALLERS).map(|i| format!("callee{i:03}();")).collect();
    fs::write(
        dir.join("src/hub.ts"),
        format!("{callees}export function hub() {{ {calls} }}\n"),
    )
    .unwrap();
}

/// @param data: relation data; @param key: direction key holding the rows.
fn names(data: &Value, key: &str) -> Vec<String> {
    data[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn offset_pages_past_the_hundred_row_cap() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let total = CALLERS + 1;

    let first = render::relation_data(&cg, &json!({"symbol": "helper", "limit": 100}), true).unwrap();
    assert_eq!(first["total"], total);
    assert_eq!(first["offset"], 0);
    assert_eq!(first["nextOffset"], 100);
    assert_eq!(first["truncated"], true);
    let first_names = names(&first, "callers");
    assert_eq!(first_names.len(), 100);
    assert_eq!(first_names[0], "caller000");
    assert_eq!(first_names[99], "caller099");
    assert!(!first_names.iter().any(|n| n == "testCaller"), "test rows sort last: {first_names:?}");
    let text = render::relations(&cg, &json!({"symbol": "helper", "limit": 100}), true)
        .unwrap()
        .message();
    assert!(
        text.contains(&format!("Showing 1-100 of {total}; pass offset 100 for the next page.")),
        "{text}"
    );

    let second = render::relation_data(
        &cg,
        &json!({"symbol": "helper", "limit": 100, "offset": 100}),
        true,
    )
    .unwrap();
    assert_eq!(second["offset"], 100);
    assert_eq!(second["nextOffset"], Value::Null);
    assert_eq!(second["truncated"], false);
    let second_names = names(&second, "callers");
    assert_eq!(
        second_names,
        ["caller100", "caller101", "caller102", "caller103", "caller104", "testCaller"]
    );
    // Per-definition rows page identically to the union rows.
    assert_eq!(names(&second["definitions"][0], "callers"), second_names);
    assert_eq!(second["definitions"][0]["nextOffset"], Value::Null);
    let text = render::relations(
        &cg,
        &json!({"symbol": "helper", "limit": 100, "offset": 100}),
        true,
    )
    .unwrap()
    .message();
    assert!(text.contains(&format!("Showing 101-{total} of {total}.")), "{text}");
    assert!(text.contains("- testCaller (function)"), "{text}");

    // Callees page the same way.
    let callees = render::relation_data(
        &cg,
        &json!({"symbol": "hub", "limit": 100, "offset": 100}),
        false,
    )
    .unwrap();
    assert_eq!(callees["total"], CALLERS);
    assert_eq!(names(&callees, "callees")[0], "callee100");
    assert_eq!(names(&callees, "callees").len(), CALLERS - 100);
    cg.close();
}

#[test]
fn offset_zero_matches_the_old_answer_and_the_limit_still_caps() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();

    let omitted = render::relation_data(&cg, &json!({"symbol": "helper"}), true).unwrap();
    let zero = render::relation_data(&cg, &json!({"symbol": "helper", "offset": 0}), true).unwrap();
    assert_eq!(omitted, zero);
    assert_eq!(names(&zero, "callers").len(), 20, "default limit stays 20");
    let negative = render::relation_data(&cg, &json!({"symbol": "helper", "offset": -5}), true).unwrap();
    assert_eq!(negative["offset"], 0);
    assert_eq!(names(&negative, "callers"), names(&zero, "callers"));

    let capped = render::relation_data(&cg, &json!({"symbol": "helper", "limit": 500}), true).unwrap();
    assert_eq!(capped["limit"], 100);
    assert_eq!(names(&capped, "callers").len(), 100);
    cg.close();
}

#[test]
fn an_offset_past_the_end_shows_an_empty_page_with_the_total() {
    let dir = tempfile::tempdir().unwrap();
    project(dir.path());
    let cg = CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    let total = CALLERS + 1;
    for offset in [total, 999] {
        let data = render::relation_data(
            &cg,
            &json!({"symbol": "helper", "limit": 100, "offset": offset}),
            true,
        )
        .unwrap();
        assert_eq!(data["total"], total);
        assert_eq!(data["offset"], offset);
        assert_eq!(data["nextOffset"], Value::Null);
        assert_eq!(data["truncated"], false);
        assert!(names(&data, "callers").is_empty());
        assert!(names(&data["definitions"][0], "callers").is_empty());
        let text = render::relations(
            &cg,
            &json!({"symbol": "helper", "limit": 100, "offset": offset}),
            true,
        )
        .unwrap()
        .message();
        assert!(
            text.contains(&format!("Showing 0 of {total}; offset {offset} is past the end.")),
            "{text}"
        );
        assert!(!text.contains("No recorded relationships."), "{text}");
    }
    cg.close();
}

#[test]
fn the_tool_schemas_advertise_a_non_negative_integer_offset() {
    let tools: Vec<Value> = serde_json::from_str(TOOLS_JSON).unwrap();
    for name in ["codegraphV_callers", "codegraphV_callees"] {
        let tool = tools.iter().find(|t| t["name"] == name).unwrap();
        let offset = &tool["inputSchema"]["properties"]["offset"];
        assert_eq!(offset["type"], "integer", "{name}");
        assert_eq!(offset["minimum"], 0, "{name}");
    }
}
