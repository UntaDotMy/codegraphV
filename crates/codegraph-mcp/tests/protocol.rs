use codegraph_mcp::{render::explore_budget, session::Session, ToolHandler};
use serde_json::{json, Value};
fn request(session: &mut Session, id: u32, method: &str, params: Value) -> Value {
    session
        .process(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string())
        .into_iter()
        .next()
        .unwrap()
}

#[test]
fn invalid_tool_arguments_are_protocol_errors_and_session_recovers() {
    let mut session = Session::new(None, false);
    request(&mut session, 1, "initialize", json!({}));
    for args in [json!(null), json!([]), json!("query"), json!(42), json!(true)] {
        let result = request(&mut session, 2, "tools/call", json!({"name":"codegraphV_explore", "arguments":args}));
        assert_eq!(result["error"]["code"], -32602);
    }
    assert!(request(&mut session, 3, "ping", json!({}))["result"].is_object());
}

#[test]
fn project_path_accepts_a_file_in_an_indexed_project() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.ts");
    std::fs::write(&file, "export function target() { return 42; }\n").unwrap();
    codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap().close();
    let mut handler = ToolHandler::new(None, false);
    handler.catch_up = false;
    let result = handler.call("codegraphV_explore", &json!({"query":"target", "projectPath":file}));
    assert!(!result.is_error);
    assert!(result.message().contains("return 42"), "{}", result.message());
}

#[test]
fn file_project_path_keeps_the_sensitive_folder_refusal() {
    let file = if cfg!(windows) { std::path::Path::new(r"C:\Windows\win.ini") }
        else { std::path::Path::new("/etc/hosts") };
    if !file.is_file() { return; }
    let mut handler = ToolHandler::new(None, false);
    let from_file = handler.call("codegraphV_explore", &json!({"query":"target", "projectPath":file}));
    let from_dir = handler.call("codegraphV_explore", &json!({"query":"target", "projectPath":file.parent().unwrap()}));
    assert!(from_file.is_error && from_dir.is_error);
    assert_eq!(from_file.message(), from_dir.message());
    assert_eq!(handler.open_project_count(), 0);
}
#[test]
fn initialize_advertises_a_title_without_an_inline_icon() {
    let mut session = Session::new(None, false);
    let init = request(&mut session, 1, "initialize", json!({}));
    let info = &init["result"]["serverInfo"];
    assert_eq!(info["name"], "codegraphV");
    assert_eq!(info["title"], "CodeGraphV");
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert!(info.get("icons").is_none(), "no inline icon in the envelope: {info}");
}

#[test]
fn no_root_schema_keeps_project_path_compact_on_all_nine_tools() {
    let definitions = codegraph_mcp::tools::tool_definitions(true);
    assert_eq!(definitions.len(), 9);
    for definition in &definitions {
        let schema = &definition["inputSchema"];
        assert_eq!(schema["type"], "object", "{}", definition["name"]);
        assert_eq!(
            schema["properties"]["projectPath"],
            json!({}),
            "{}",
            definition["name"]
        );
        let required = schema["required"].as_array().cloned().unwrap_or_default();
        assert!(
            required.iter().all(|v| v != "projectPath"),
            "{}: {required:?}",
            definition["name"]
        );
    }
    for definition in &definitions {
        let schema = &definition["inputSchema"];
        let required = schema["required"].as_array().cloned().unwrap_or_default();
        for (name, property) in schema["properties"].as_object().unwrap() {
            if required.iter().any(|v| v == name) {
                assert_eq!(property["type"], "string", "{}: {name}", definition["name"]);
            } else if name == "column" {
                assert_eq!(property["type"], "integer", "{}: {name}", definition["name"]);
            } else {
                assert!(
                    property.get("type").is_none() && property.get("minimum").is_none(),
                    "{}: {name} keeps a compacted type or bound: {property}",
                    definition["name"]
                );
            }
            if name == "offset" {
                assert_eq!(property, &json!({}), "{}: offset", definition["name"]);
            }
        }
    }
    let files = definitions
        .iter()
        .find(|d| d["name"] == "codegraphV_files")
        .unwrap();
    assert_eq!(
        files["inputSchema"]["properties"]["format"]["enum"],
        json!(["tree", "flat", "grouped", "package"])
    );
    let compact = serde_json::to_string(&definitions).unwrap();
    assert!(
        compact.len() <= 1703,
        "no-root tools compact is {} bytes, over the 1703 budget",
        compact.len()
    );
    let indexed = codegraph_mcp::tools::tool_definitions(false);
    assert_eq!(indexed.len(), 9);
    for definition in &indexed {
        assert!(
            definition["inputSchema"]["properties"].get("projectPath").is_none(),
            "{}",
            definition["name"]
        );
    }
    for name in ["codegraphV_search", "codegraphV_callers", "codegraphV_callees"] {
        let tool = indexed.iter().find(|d| d["name"] == name).unwrap();
        let properties = &tool["inputSchema"]["properties"];
        assert_eq!(properties["limit"], json!({}), "{name}: limit");
        assert_eq!(properties["offset"]["type"], "integer", "{name}: offset");
        assert_eq!(properties["offset"]["minimum"], 0, "{name}: offset");
    }
    let search = indexed
        .iter()
        .find(|d| d["name"] == "codegraphV_search")
        .unwrap();
    assert_eq!(search["inputSchema"]["properties"]["kind"]["type"], "string");
    let indexed_files = indexed
        .iter()
        .find(|d| d["name"] == "codegraphV_files")
        .unwrap();
    assert_eq!(
        indexed_files["inputSchema"]["properties"]["format"]["type"],
        "string"
    );
}

#[test]
fn malformed_envelopes_and_unknown_protocol_versions_stay_recoverable() {
    let mut session = Session::new(None, false);
    for bad in [
        r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":1}"#,
        r#"{"jsonrpc":"2.0","id":{"nested":true},"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":"string"}"#,
    ] {
        assert_eq!(session.process(bad)[0]["error"]["code"], if bad.contains("params") { -32602 } else { -32600 }, "{bad}");
    }
    // An unsupported requested version is answered with the version this server implements.
    let init = request(&mut session, 1, "initialize", json!({"protocolVersion":"2099-01-01"}));
    assert_eq!(init["result"]["protocolVersion"], codegraph_mcp::session::PROTOCOL_VERSION);
    assert!(request(&mut session, 2, "ping", json!({}))["result"].is_object());
}

#[test]
fn protocol_handshake_roots_and_recoverable_misses() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new(Some(dir.path().to_string_lossy().into_owned()), false);
    assert_eq!(session.process("bad json")[0]["error"]["code"], -32700);
    assert_eq!(
        request(&mut session, 1, "initialize", json!({}))["result"]["protocolVersion"],
        "2024-11-05"
    );
    let tools = request(&mut session, 2, "tools/list", json!({}));
    assert!(!tools["result"]["tools"].as_array().unwrap().is_empty());
    let missed = request(
        &mut session,
        3,
        "tools/call",
        json!({"name":"codegraphV_explore","arguments":{"query":"start finish"}}),
    );
    assert_ne!(missed["result"]["isError"], true);
    assert!(missed["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("projectPath"));
    assert_eq!(
        request(&mut session, 4, "unknown", json!({}))["error"]["code"],
        -32601
    );
    assert_eq!(
        request(&mut session, 5, "tools/call", json!({"name":"unknown"}))["error"]["code"],
        -32602
    );
    assert!(session
        .process(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_empty());
    assert_eq!(
        request(&mut session, 6, "ping", json!({}))["result"],
        json!({})
    );
}
#[test]
fn roots_response_adopts_index_without_restarting_session() {
    let dir = tempfile::tempdir().unwrap();
    let cg = codegraph_core::CodeGraph::init(dir.path().to_str().unwrap()).unwrap();
    cg.close();
    let mut session = Session::new(None, false);
    let messages=session.process(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{"roots":{}}}}).to_string());
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1]["method"], "roots/list");
    let uri = url::Url::from_directory_path(dir.path()).unwrap();
    session.process(
        &json!({"jsonrpc":"2.0","id":"codegraph-roots","result":{"roots":[{"uri":uri.as_str()}]}})
            .to_string(),
    );
    assert!(session.handler.default_root().is_some());
    assert!(
        request(&mut session, 2, "tools/list", json!({}))["result"]["tools"][0]["inputSchema"]
            ["required"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v != "projectPath")
    );
}
#[test]
fn source_node_flow_and_read_windows_are_native() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.ts"),
        "export function finish(){ return 42; }\nexport function start(){ return finish(); }\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("other.ts"),
        "export function finish(value: string){ return value; }\n",
    )
    .unwrap();
    let cg = codegraph_core::CodeGraph::init_and_index(dir.path().to_str().unwrap(), None).unwrap();
    cg.close();
    let mut handler = ToolHandler::new(Some(dir.path().to_string_lossy().into_owned()), false);
    let node = handler.call(
        "codegraphV_node",
        &json!({"symbol":"finish","includeCode":true}),
    );
    assert!(!node.is_error);
    assert!(
        node.message().contains("Returning 2 in full"),
        "{}",
        node.message()
    );
    assert!(node.message().contains("return 42"));
    assert!(node.message().contains("return value"));
    let explore = handler.call("codegraphV_explore", &json!({"query":"start finish"}));
    assert!(!explore.is_error);
    assert!(
        explore.message().contains("Flow among named symbols"),
        "{}",
        explore.message()
    );
    assert!(explore.message().contains("already Read"));
    let file = handler.call("codegraphV_node", &json!({"file":"main.ts:2-2"}));
    assert!(file.message().contains("2\texport function start"));
    assert!(!file.message().contains("1\texport function finish"));
    let missing = handler.call("codegraphV_node", &json!({"symbol":"missing"}));
    assert!(!missing.is_error);
    assert!(missing.message().contains("No symbol found"));
}
#[test]
fn output_budgets_never_shrink() {
    let mut previous = explore_budget(0);
    for files in [
        149, 150, 499, 500, 4999, 5000, 14999, 15000, 24999, 25000, 100000,
    ] {
        let next = explore_budget(files);
        assert!(next.calls >= previous.calls);
        assert!(next.chars >= previous.chars);
        assert!(next.per_file >= previous.per_file);
        previous = next;
    }
}
#[test]
fn missing_project_is_guidance() {
    let mut handler = ToolHandler::new(Some("does-not-exist/codegraph-project".into()), false);
    assert!(
        !handler
            .call("codegraphV_explore", &json!({"query":"hello"}))
            .is_error
    );
}

/// Guard: `daemon/sync` is answered by the shared daemon only; a session of its own (stdio, or
/// `CODEGRAPHV_DAEMON=0`) does not know it, so the CLI syncs itself.
#[test]
fn a_session_of_its_own_does_not_take_a_sync_hand_off() {
    let mut session = Session::new(None, false);
    request(&mut session, 1, "initialize", json!({}));
    assert_eq!(
        request(&mut session, 2, "daemon/sync", json!({}))["error"]["code"],
        -32601
    );
}
