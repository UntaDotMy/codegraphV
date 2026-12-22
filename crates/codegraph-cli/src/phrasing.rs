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

/// `codegraphV_node(file: "src/a.rs", offset: 40)`: each value a JSON/Rust-quoted string or a number.
static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"codegraphV_([a-z]+)\(((?:[a-zA-Z]+: (?:"(?:[^"\\]|\\.)*"|[0-9]+)(?:, )?)+)\)"#).unwrap()
});
static ARGUMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"([a-zA-Z]+): ("(?:[^"\\]|\\.)*"|[0-9]+)"#).unwrap());
/// The rest of a long line, its arguments as JSON.
static FRAGMENT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Call codegraphV_explore with these arguments\. Next fragment: (\{.*\})").unwrap());
static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"codegraphV_([a-z]+)\b").unwrap());

/// @param arguments: a call's arguments, `name: value, …`. @returns them for the CLI: what is asked about first, the rest as options (`maxFiles` is `--max-files`).
fn cli_arguments(arguments: &str) -> String {
    let (mut asked, mut options) = (String::new(), String::new());
    for argument in ARGUMENT.captures_iter(arguments) {
        let (name, value) = (&argument[1], &argument[2]);
        if matches!(name, "query" | "symbol") {
            asked = format!(" {value}");
            continue;
        }
        options.push_str(" --");
        for letter in name.chars() {
            if letter.is_ascii_uppercase() {
                options.push('-');
            }
            options.push(letter.to_ascii_lowercase());
        }
        options.push_str(&format!(" {value}"));
    }
    asked + &options
}

/// @param text: an answer. @returns it with every MCP tool call or name it mentions written as the CLI command. Fenced source stays as it is.
pub fn as_cli(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fence = "";
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end();
        let mark = &bare[..bare.len() - bare.trim_start_matches(if bare.starts_with('~') { '~' } else { '`' }).len()];
        if !fence.is_empty() {
            if mark == fence && bare == mark {
                fence = "";
            }
            out.push_str(line);
        } else if mark.len() >= 3 {
            fence = mark;
            out.push_str(line);
        } else {
            out.push_str(&advice(line));
        }
    }
    out
}

/// @param text: a line that is not source. @returns it with the CLI's commands.
fn advice(text: &str) -> String {
    let fragments = FRAGMENT.replace_all(text, |c: &Captures| match serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&c[1]) {
        Ok(next) => {
            let arguments: Vec<String> = next.iter().map(|(name, value)| format!("{name}: {value}")).collect();
            format!("Next fragment: codegraphV_explore({})", arguments.join(", "))
        }
        Err(_) => c[0].to_string(),
    });
    let calls = CALL.replace_all(&fragments, |c: &Captures| match command_for(&c[1]) {
        Some(command) => format!("`codegraphV {command}{}`", cli_arguments(&c[2])),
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
        assert_eq!(
            as_cli(r#"Continue with codegraphV_node(file: "src/a.rs", offset: 40)."#),
            r#"Continue with `codegraphV node --file "src/a.rs" --offset 40`."#
        );
        assert_eq!(
            as_cli(r#"codegraphV_explore(query: "src/a.rs:7-7", column: 1)"#),
            r#"`codegraphV explore "src/a.rs:7-7" --column 1`"#
        );
        assert_eq!(
            as_cli(r#"Call codegraphV_explore with these arguments. Next fragment: {"query":"a.ts:1-1","column":3701,"sourceHash":"68c0"}"#),
            r#"Next fragment: `codegraphV explore "a.ts:1-1" --column 3701 --source-hash "68c0"`"#
        );
        assert_eq!(as_cli(r#"codegraphV_search(query: "x", maxFiles: 3)"#), r#"`codegraphV query "x" --max-files 3`"#);
    }

    #[test]
    fn source_in_a_fence_is_left_as_written() {
        let source = "```rust\n     1\tcall(\"codegraphV_node(file: \\\"a\\\")\"); // codegraphV_explore\n```\n";
        assert_eq!(as_cli(&format!("codegraphV_node:\n{source}codegraphV_search\n")), format!("`codegraphV node`:\n{source}`codegraphV query`\n"));
        let nested = "~~~~md\n~~~\ncodegraphV_node\n~~~\n~~~~\n";
        assert_eq!(as_cli(nested), nested);
    }

    #[test]
    fn other_text_is_left_as_written() {
        for text in ["codegraphV_unknown stays", "the codegraphV/ directory", "CODEGRAPHV_MCP_TOOLS", "codegraphV_context_note"] {
            assert_eq!(as_cli(text), text);
        }
    }
}
