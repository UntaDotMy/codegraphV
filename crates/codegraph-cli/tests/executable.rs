use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};
fn binary() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command.env_remove("CODEGRAPHV_MCP_TOOLS");
    command
}
fn run(root: &std::path::Path, args: &[&str]) -> String {
    let result = binary().args(args).current_dir(root).output().unwrap();
    assert!(
        result.status.success(),
        "{args:?}: {}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}
#[test]
fn executable_indexes_queries_syncs_and_serves_jsonrpc_without_node() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function finish(){return 42;}\nexport function start(){return finish();}\n",
    )
    .unwrap();
    // Not initialized: the answer is still JSON, and the exit is 1.
    let initial = binary().args(["status", "--json"]).current_dir(dir.path()).output().unwrap();
    assert_eq!(initial.status.code(), Some(1));
    let initial: Value = serde_json::from_slice(&initial.stdout).unwrap();
    assert_eq!(initial["initialized"], false);
    let index: Value = serde_json::from_str(&run(dir.path(), &["init", "--yes"])).unwrap();
    assert_eq!(index["success"], true);
    assert_eq!(index["filesIndexed"], 1);
    let query: Value =
        serde_json::from_str(&run(dir.path(), &["query", "finish", "--json"])).unwrap();
    assert_eq!(query[0]["node"]["name"], "finish");
    assert!(run(dir.path(), &["explore", "start finish"]).contains("Flow among named symbols"));
    let callers: Value =
        serde_json::from_str(&run(dir.path(), &["callers", "finish", "--json"])).unwrap();
    assert!(callers["callers"]
        .as_array()
        .unwrap()
        .iter()
        .any(|n| n["name"] == "start"));
    assert!(run(
        dir.path(),
        &["node", "--file", "app.ts", "--offset", "2", "--limit", "1"]
    )
    .contains("2\texport function start"));
    std::fs::write(
        dir.path().join("next.ts"),
        "export function next(){return 7;}\n",
    )
    .unwrap();
    run(dir.path(), &["sync", "--quiet"]);
    assert!(run(dir.path(), &["query", "next", "--json"]).contains("next.ts"));
    let mut child = binary()
        .args(["serve", "--mcp", "--no-watch"])
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"start finish"}}}),
        ] {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let messages: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).expect("stdout must contain only JSON-RPC"))
        .collect();
    assert_eq!(messages.len(), 3);
    assert!(messages[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("start"));
    run(dir.path(), &["uninit", "--force"]);
    assert!(!dir.path().join(".codegraphV").exists());
    assert!(dir.path().join("app.ts").exists());
}

#[test]
fn serve_accepts_no_telemetry_for_host_compatibility() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("main.ts"), "export const app = 1;\n").unwrap();
    run(dir.path(), &["init", "--yes"]);
    let mut child = binary()
        .args(["serve", "--mcp", "--no-watch", "--no-telemetry"])
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let message: Value = serde_json::from_str(String::from_utf8(output.stdout).unwrap().trim()).unwrap();
    assert_eq!(message["result"]["serverInfo"]["title"], "CodeGraphV");
}

#[test]
fn executable_continues_long_source_lines_with_columns_and_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let source = format!("// {}tail_marker\npub fn after() {{}}\n", "x".repeat(5000));
    std::fs::write(dir.path().join("long source.rs"), source).unwrap();
    run(dir.path(), &["init", "--yes"]);
    let first = run(dir.path(), &["explore", "long source.rs:1-1", "--column", "1"]);
    let command = first.split("Next fragment: `codegraphV ").nth(1).and_then(|s| s.split('`').next()).unwrap();
    let rest = command.strip_prefix(r#"explore "long source.rs:1-1" "#).unwrap_or_else(|| panic!("{command}"));
    let mut next = vec!["explore", "long source.rs:1-1"];
    next.extend(rest.split(' ').map(|word| word.trim_matches('"')));
    assert_eq!((next[2], next[4]), ("--column", "--source-hash"), "{command}");
    let second = run(dir.path(), &next);
    assert!(second.contains("tail_marker"), "{second}");
    assert!(second.contains("End of source line."), "{second}");
}
#[test]
fn print_config_never_writes_configuration() {
    let dir = tempfile::tempdir().unwrap();
    let text = run(
        dir.path(),
        &["install", "--print-config", "cursor", "--location", "local"],
    );
    let config: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(config["mcpServers"]["codegraphV"]["args"][1], "--mcp");
    assert!(!dir.path().join(".cursor").exists());
}

/// P1 (0.0.17) reverses BUG-99 for one-shot CLI reads: explore auto-syncs silently before
/// answering, so a file added after init is found without a manual sync. The MCP server
/// still catches up on open.
#[test]
fn cli_explore_auto_syncs_and_the_server_catches_up() {
    let dir = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let sandboxed = |args: &[&str]| {
        let mut c = binary();
        c.args(args).current_dir(dir.path());
        for var in ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_CONFIG_HOME"] {
            c.env(var, home.path());
        }
        c.env("CODEGRAPHV_NO_UPDATE_CHECK", "1");
        c
    };
    let ok = |c: &mut Command| {
        let out = c.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    std::fs::write(dir.path().join("app.ts"), "export function start(){return 1;}\n").unwrap();
    ok(sandboxed(&["init", "--yes"]).stdout(Stdio::piped()));
    std::fs::write(dir.path().join("later.ts"), "export function later(){return 2;}\n").unwrap();

    ok(&mut sandboxed(&["explore", "later start"]));
    let query = ok(&mut sandboxed(&["query", "later", "--json"]));
    assert!(query.contains("later.ts"), "CLI explore did not auto-sync: {query}");

    let mut child = sandboxed(&["serve", "--mcp", "--no-watch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for request in [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"codegraphV_explore","arguments":{"query":"later"}}}),
        ] {
            writeln!(stdin, "{request}").unwrap();
        }
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let query = ok(&mut sandboxed(&["query", "later", "--json"]));
    assert!(query.contains("later.ts"), "the MCP server did not catch up on open: {query}");
}

/// The server takes the pages it uses and not whole ones of 2 MB, unless Linux is set to give those to every program.
#[cfg(target_os = "linux")]
#[test]
fn a_server_asks_for_no_huge_pages() {
    let setting = std::fs::read_to_string("/sys/kernel/mm/transparent_hugepage/enabled").unwrap_or_default();
    if setting.contains("[always]") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.ts"), "export function start(){return 1;}\n").unwrap();
    run(dir.path(), &["init", "--yes"]);
    let mut child = binary().args(["serve", "--mcp", "--no-watch"]).current_dir(dir.path()).env("CODEGRAPHV_NO_DAEMON", "1").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}})).unwrap();
    let mut answer = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(child.stdout.take().unwrap()), &mut answer).unwrap();
    assert!(answer.contains("protocolVersion"), "{answer}");
    let memory = std::fs::read_to_string(format!("/proc/{}/smaps_rollup", child.id())).unwrap();
    drop(stdin);
    assert!(child.wait().unwrap().success());
    let huge = memory.lines().find_map(|line| line.strip_prefix("AnonHugePages:")).unwrap();
    assert_eq!(huge.trim(), "0 kB", "{memory}");
}

/// The browser viewer was dropped: `ui` and its alias `web` are no longer commands, so clap turns
/// them away (exit 2) instead of a handler that could start a server.
#[test]
fn ui_and_web_are_not_commands() {
    for name in ["ui", "web"] {
        let output = binary()
            .env_remove("CODEGRAPHV_UI")
            .arg(name)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "`{name}`: {stderr}");
        assert!(
            stderr.contains(&format!("unrecognized subcommand '{name}'")),
            "`{name}`: {stderr}"
        );
    }
}

// Upstream 636b6a2c: tree-sitter-ruby 0.23.1's scanner saved an open heredoc's word length in one
// byte, so a word of 256 characters or more came back short and the scanner's assertion aborted
// the whole process. Upstream's texts, built from strings so a CRLF checkout cannot move lengths.
fn ruby_append_without_space(word: &str) -> String {
    format!(
        "class Buffer\n  def write(out)\n    out <<\"{word}\"\n    flush(out)\n  end\n\n  def flush(out)\n    out.close\n  end\nend\n"
    )
}
fn ruby_code_without_quotes(n: usize) -> String {
    let mut s = String::new();
    let mut i = 0;
    while s.len() < n {
        s += &format!("  def method_{i}(a, b)\n    a + b * {i}\n  end\n");
        i += 1;
    }
    s
}
fn ruby_half_typed_opener(distance: Option<usize>) -> String {
    let head = "class Report\n  SQL = <<'";
    match distance {
        None => format!("{head}SQL\n{}end\n", ruby_code_without_quotes(400)),
        Some(d) => {
            let word: String = format!("SQL\n{}", ruby_code_without_quotes(d)).chars().take(d).collect();
            format!("{head}{word}'\n  NAME = 'report'\n  def run; NAME; end\nend\n")
        }
    }
}
fn ruby_long_heredoc_texts() -> Vec<(String, String)> {
    let mut texts = Vec::new();
    let lengths = [255, 256, 300].into_iter().chain(1010..=1030).chain([5_000, 100_000]);
    for n in lengths {
        texts.push((format!("out <<\"…\" with a word of {n} characters"), ruby_append_without_space(&"x".repeat(n))));
    }
    for n in [100, 300, 1_200] {
        texts.push((format!("SQL = <<'SQL with the next quote {n} characters on"), ruby_half_typed_opener(Some(n))));
    }
    texts.push(("SQL = <<'SQL with no quote after it".into(), ruby_half_typed_opener(None)));
    texts.push((
        "two long openers on one line".into(),
        format!("def f(out)\n  out <<\"{}\" <<\"{}\"\n  g(out)\nend\n", "a".repeat(300), "b".repeat(400)),
    ));
    texts.push((
        "three long openers on one line".into(),
        format!("def f(out)\n  out <<\"{}\" <<'{}' <<`{}`\n  g(out)\nend\n", "a".repeat(260), "b".repeat(270), "c".repeat(280)),
    ));
    texts.push((
        "a long opener inside the interpolation of a heredoc body".into(),
        format!("def report(out)\n  text = <<~EOS\n    head #{{out <<\"{}\"}} tail\n  EOS\n  out.puts(text)\nend\n", "x".repeat(300)),
    ));
    texts.push((
        "a clean quoted heredoc (control)".into(),
        "class Report\n  SQL = <<-'SQL'\n    select 1 from t where a = 'x'\n  SQL\n  def run; SQL; end\nend\n".into(),
    ));
    texts.push((
        "a clean squiggly heredoc (control)".into(),
        "class Mail\n  def body(name)\n    <<~TEXT\n      Hello #{name}, #{greeting(name)}\n    TEXT\n  end\nend\n".into(),
    ));
    texts.push(("a character outside ASCII in the long word".into(), ruby_append_without_space(&format!("é{}", "x".repeat(299)))));
    texts
}
const RUBY_CLEAN_AFTER: &str = "class After\n  def ping\n    pong\n  end\nend\n";

fn ruby_clean_file_indexed(root: &std::path::Path) -> bool {
    run(root, &["query", "ping", "--json"]).contains("after.rb")
}

#[test]
fn a_ruby_heredoc_word_of_256_characters_or_more_indexes_without_aborting() {
    let mut failures = Vec::new();
    for (name, text) in ruby_long_heredoc_texts() {
        for (ending, text) in [("LF", text.clone()), ("CRLF", text.replace('\n', "\r\n"))] {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("a.rb"), &text).unwrap();
            std::fs::write(dir.path().join("after.rb"), RUBY_CLEAN_AFTER).unwrap();
            let out = binary().args(["init", "--yes"]).current_dir(dir.path()).output().unwrap();
            if !out.status.success() {
                failures.push(format!("{name} ({ending}): index exited {:?}: {}", out.status.code(),
                    String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("")));
            } else if !ruby_clean_file_indexed(dir.path()) {
                failures.push(format!("{name} ({ending}): the clean file indexed with it has no `ping`"));
            }
        }
    }
    assert!(failures.is_empty(), "{} of the texts failed:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn a_sync_that_reads_a_long_ruby_heredoc_word_does_not_abort() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("after.rb"), RUBY_CLEAN_AFTER).unwrap();
    run(dir.path(), &["init", "--yes"]);
    std::fs::write(dir.path().join("a.rb"), ruby_append_without_space(&"x".repeat(300))).unwrap();
    std::fs::write(dir.path().join("later.rb"), "class Later\n  def pong; end\nend\n").unwrap();
    run(dir.path(), &["sync", "--quiet"]);
    assert!(run(dir.path(), &["query", "pong", "--json"]).contains("later.rb"));
    assert!(ruby_clean_file_indexed(dir.path()));
}

/// B-02: `query ""` used to return the first symbols in the index, and
/// `explore ""` errored in words but still exited 0. Both must now error,
/// exit non-zero, and print no symbol.
#[test]
fn empty_query_errors_with_a_nonzero_exit_and_no_symbols() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.ts"),
        "export function finish(){return 42;}\n",
    )
    .unwrap();
    run(dir.path(), &["init", "--yes"]);
    let query = binary().args(["query", ""]).current_dir(dir.path()).output().unwrap();
    assert_eq!(
        query.status.code(),
        Some(1),
        "query \"\" must exit 1: stdout={} stderr={}",
        String::from_utf8_lossy(&query.stdout),
        String::from_utf8_lossy(&query.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&query.stdout).contains("finish"),
        "query \"\" returned a symbol: {}",
        String::from_utf8_lossy(&query.stdout)
    );
    assert!(
        String::from_utf8_lossy(&query.stderr).contains("must be a non-empty string"),
        "query \"\" must name the problem: {}",
        String::from_utf8_lossy(&query.stderr)
    );
    let explore = binary().args(["explore", ""]).current_dir(dir.path()).output().unwrap();
    assert_eq!(
        explore.status.code(),
        Some(1),
        "explore \"\" must exit 1: stdout={} stderr={}",
        String::from_utf8_lossy(&explore.stdout),
        String::from_utf8_lossy(&explore.stderr)
    );
    assert!(
        !String::from_utf8_lossy(&explore.stdout).contains("finish"),
        "explore \"\" returned a symbol: {}",
        String::from_utf8_lossy(&explore.stdout)
    );
    assert!(
        String::from_utf8_lossy(&explore.stderr).contains("must be a non-empty string"),
        "explore \"\" must name the problem: {}",
        String::from_utf8_lossy(&explore.stderr)
    );
}

/// B-05-R1 (Part 2 S2): `explore "movies quantum"` must give movie.rs a source block.
/// The -ie stem (`movies` -> `movy`) never occurs literally in a file that says `movie`,
/// and `quantum` lives in its own file, so a raw-substring pre-filter drops movie.rs
/// before scoring and the file is listed without source. A single `explore "movies"`
/// must still find the file.
#[test]
fn explore_movies_quantum_gives_movie_rs_a_source_block() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("movie.rs"),
        "/// movie plays a video track for the viewer.\n\
         pub fn movie(title: &str) -> bool {\n    let viewer_sees_movie = true;\n    let _ = title;\n    viewer_sees_movie\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("quantum.rs"),
        "/// quantum state.\n\
         pub fn quantum() -> u32 {\n    1\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("other.rs"),
        "/// unrelated helper.\n\
         pub fn unrelated() -> u32 {\n    7\n}\n",
    )
    .unwrap();
    run(dir.path(), &["init", "--yes"]);
    let two_words = run(dir.path(), &["explore", "movies quantum"]);
    assert!(
        two_words.contains("movie.rs"),
        "explore \"movies quantum\" must name movie.rs: {two_words}"
    );
    assert!(
        two_words.contains("viewer_sees_movie"),
        "explore \"movies quantum\" must show movie.rs source, not just list it: {two_words}"
    );
    let one_word = run(dir.path(), &["explore", "movies"]);
    assert!(
        one_word.contains("movie.rs"),
        "explore \"movies\" must find the movie file: {one_word}"
    );
}

/// B-01: `explore "zzzxqqq_format"` must not return a real symbol (`format_escaped_str`)
/// with exit 0. Every query word must name something in the index; a word with no
/// posting is a miss: a diagnostic naming it, exit 1, and no symbol in the output.
#[test]
fn explore_nonsense_word_exits_1_with_diagnostic_and_no_symbol() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lib.rs"),
        "/// Escape control characters when serializing a string.\n\
         pub fn format_escaped_str(input: &str) -> String {\n    input.replace('\\\\', \"\\\\\\\\\")\n}\n",
    )
    .unwrap();
    run(dir.path(), &["init", "--yes"]);
    let output = binary()
        .args(["explore", "zzzxqqq_format"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(1),
        "explore \"zzzxqqq_format\" must exit 1: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("zzzxqqq"),
        "the diagnostic must name the word with no posting: {stdout}"
    );
    assert!(
        !stdout.contains("format_escaped_str"),
        "a nonsense query must not return a real symbol: {stdout}"
    );
}

/// B-01 Pilihan C: `explore "zzzxqqq format"` must now be vetoed too. Neither
/// word names a symbol or a file, so the prose word is gated as well: a
/// diagnostic naming the word with no posting, exit 1, and no symbol. The
/// single-word form (`explore "zzzxqqq"`) is vetoed the same way — it used to
/// answer "No indexed symbols or files match" with exit 0.
#[test]
fn explore_unanchored_prose_words_are_vetoed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("lib.rs"),
        "/// Escape control characters when serializing a string.\n\
         pub fn format_escaped_str(input: &str) -> String {\n    input.replace('\\\\', \"\\\\\\\\\")\n}\n",
    )
    .unwrap();
    run(dir.path(), &["init", "--yes"]);
    for query in ["zzzxqqq format", "zzzxqqq"] {
        let output = binary()
            .args(["explore", query])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(1),
            "explore {query:?} must exit 1: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("zzzxqqq"),
            "the diagnostic must name the word with no posting: {stdout}"
        );
        assert!(
            !stdout.contains("format_escaped_str"),
            "an unanchored query must not return a real symbol: {stdout}"
        );
    }
}

/// B-01 + B-05-R1 together: `explore "movies_format"` must NOT veto. Its first part
/// is a stem (`movies` -> `movy`) that lives only in a body, and its second part
/// names a real symbol — the gate passes and the symbol is returned, exit 0.
#[test]
fn explore_movies_format_is_not_vetoed_when_movie_is_body_only() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("show.rs"),
        "pub fn show() -> String {\n    let label = \"movie\";\n    label.to_string()\n}\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("format.rs"),
        "/// Escape control characters when serializing a string.\n\
         pub fn format_escaped_str(input: &str) -> String {\n    input.replace('\\\\', \"\\\\\\\\\")\n}\n",
    )
    .unwrap();
    run(dir.path(), &["init", "--yes"]);
    let out = run(dir.path(), &["explore", "movies_format"]);
    assert!(
        out.contains("format_escaped_str"),
        "explore \"movies_format\" must return the named symbol: {out}"
    );
    assert!(
        !out.contains("No indexed definition uses the word(s)"),
        "explore \"movies_format\" must not be vetoed: {out}"
    );
}

/// `install -t pi` through the built binary writes the MCP entry and the hooks extension
/// into a throwaway home; `--print-config pi` stays MCP-only and never mentions the
/// extension. Unix-only: the binary reads its home from $HOME there.
#[test]
#[cfg(unix)]
fn install_pi_writes_mcp_entry_and_hooks_extension() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let out = binary()
        .args(["install", "-t", "pi", "--yes"])
        .env("HOME", &home)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mcp_path = home.join(".pi/agent/mcp.json");
    let mcp: Value = serde_json::from_str(&std::fs::read_to_string(mcp_path).unwrap()).unwrap();
    assert_eq!(mcp["mcpServers"]["codegraphV"]["exposure"], "direct");
    let ext_path = home.join(".pi/agent/extensions/codegraphv-hooks.ts");
    let ext = std::fs::read_to_string(ext_path).unwrap();
    assert!(ext.contains(env!("CARGO_BIN_EXE_codegraphV")));
    assert!(!ext.contains("__CODEGRAPHV_BIN__"));
    let printed = binary()
        .args(["install", "--print-config", "pi"])
        .env("HOME", &home)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(printed.status.success(), "{}", String::from_utf8_lossy(&printed.stderr));
    let printed = String::from_utf8(printed.stdout).unwrap();
    assert!(printed.contains("mcpServers"));
    assert!(!printed.contains("extensions"));
}
