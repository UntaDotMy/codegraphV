//! The MCP tools' text, said as the CLI is used. The renderers write for an
//! agent calling MCP tools (`codegraphV_explore(query: "src/a.rs:1-9")`); a CLI
//! user following that advice would run a command that does not exist.

use regex::{Captures, Regex};
use std::sync::LazyLock;

/// MCP tool name (without its `codegraphV_` prefix) → the CLI command that answers it.
fn command_for(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "explore" => "explore",
        "node" => "node",
        "search" => "query",
        "callers" => "callers",
        "callees" => "callees",
        "impact" => "impact",
        "files" => "files",
        "status" => "status",
        "context" => "context",
        _ => return None,
    })
}

/// `codegraphV_explore(query: "…")`, the query a JSON/Rust-quoted string.
static CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"codegraphV_([a-z]+)\(query: ("(?:[^"\\]|\\.)*")\)"#).unwrap());
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"codegraphV_([a-z]+)\b").unwrap());

/// `text` with every MCP tool call or name it mentions written as the CLI command.
pub fn as_cli(text: &str) -> String {
    let calls = CALL.replace_all(text, |c: &Captures| match command_for(&c[1]) {
        Some(command) => format!("`codegraphV {command} {}`", &c[2]),
        None => c[0].to_string(),
    });
    NAME.replace_all(&calls, |c: &Captures| match command_for(&c[1]) {
        Some(command) => format!("`codegraphV {command}`"),
        None => c[0].to_string(),
    })
    .into_owned()
}

#[cfg(test)]
mod tests {
    use super::as_cli;

    #[test]
    fn a_tool_name_becomes_its_command() {
        assert_eq!(
            as_cli("No symbol found: x. Try codegraphV_explore with nearby symbol names."),
            "No symbol found: x. Try `codegraphV explore` with nearby symbol names."
        );
        assert_eq!(as_cli("see codegraphV_search"), "see `codegraphV query`");
    }

    #[test]
    fn a_call_becomes_the_command_with_its_query() {
        assert_eq!(
            as_cli(r#"continue with codegraphV_explore(query: "src/a.rs:277-283"), or repeat"#),
            r#"continue with `codegraphV explore "src/a.rs:277-283"`, or repeat"#
        );
        assert_eq!(
            as_cli(r#"codegraphV_explore(query: "say \"hi\"")"#),
            r#"`codegraphV explore "say \"hi\""`"#
        );
    }

    #[test]
    fn other_text_is_left_as_written() {
        for text in ["codegraphV_unknown stays", "the codegraphV/ directory", "CODEGRAPHV_MCP_TOOLS", "codegraphV_context_note"] {
            assert_eq!(as_cli(text), text);
        }
    }
}
