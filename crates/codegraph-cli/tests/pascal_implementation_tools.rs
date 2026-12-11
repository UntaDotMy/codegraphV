//! Upstream 06803b28 (#3453): `codegraphV node` and `codegraphV explore` show a Delphi method's
//! implementation, not its declaration in the class. Ported from
//! `__tests__/pascal-implementation-tools.test.ts` (its SDK cases are in codegraph-core's
//! `pascal_wave.rs`, its MCP cases in codegraph-mcp's `pascal_implementation_tools.rs`).
use std::{path::Path, process::Command};

const QUERY: &str = "TWorker.AfterDisconnect TWorker.Stop TWorker.Reset";

fn run(root: &Path, args: &[&str]) -> String {
    let home = tempfile::tempdir().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(args)
        .current_dir(root)
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("LOCALAPPDATA", home.path())
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_NO_DAEMON", "1")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// The unit: the implementation far below the class.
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

fn indexed() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("Demo.pas"), source()).unwrap();
    run(dir.path(), &["init", "--yes"]);
    dir
}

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

/// CLI node returns the implementation rather than the class declaration
#[test]
fn node_returns_the_implementation_rather_than_the_class_declaration() {
    let dir = indexed();
    assert_after_disconnect_body(&run(dir.path(), &["node", "TWorker.AfterDisconnect"]));
}

/// CLI explore returns the implementation calls and bodies
#[test]
fn explore_returns_the_implementation_calls_and_bodies() {
    let dir = indexed();
    let text = run(dir.path(), &["explore", QUERY]);
    assert_after_disconnect_body(&text);
    for line in ["418\t  WriteLn('Stop');", "423\t  WriteLn('Reset');"] {
        assert!(text.contains(line), "missing {line:?} in:\n{text}");
    }
}
