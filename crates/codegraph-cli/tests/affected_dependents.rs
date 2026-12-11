//! `affected` answers "what depends on this change", not only "which tests to run" (real-usage
//! report 0.0.14, finding 12: `affected lib/model.ts` said "0 affected test files" while main.ts
//! imported it). `--tests-only` keeps the test-selection output scripts pipe into a runner.
use serde_json::Value;
use std::{path::Path, process::Command};

fn cli(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(args)
        .current_dir(dir)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env("CODEGRAPHV_DAEMON", "0")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn affected_lists_dependent_source_files_and_tests_apart() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("lib")).unwrap();
    std::fs::write(dir.path().join("lib/model.ts"), "export function odds(r: number) { return r * 2; }\n").unwrap();
    std::fs::write(dir.path().join("main.ts"), "import { odds } from './lib/model';\nexport const board = odds(3);\n").unwrap();
    std::fs::write(dir.path().join("lib/model.test.ts"), "import { odds } from './model';\nodds(1);\n").unwrap();
    cli(dir.path(), &["init", "."]);

    let text = cli(dir.path(), &["affected", "lib/model.ts"]);
    assert!(text.contains("1 dependent source file:\nmain.ts"), "{text}");
    assert!(text.contains("1 affected test file:\nlib/model.test.ts"), "{text}");

    let tests_only = cli(dir.path(), &["affected", "lib/model.ts", "--tests-only"]);
    assert_eq!(tests_only.trim_end(), "1 affected test files:\nlib/model.test.ts");
    assert_eq!(cli(dir.path(), &["affected", "lib/model.ts", "--tests-only", "--quiet"]).trim_end(), "lib/model.test.ts");
    assert_eq!(cli(dir.path(), &["affected", "lib/model.ts", "--quiet"]).trim_end(), "main.ts\nlib/model.test.ts");

    let json: Value = serde_json::from_str(&cli(dir.path(), &["affected", "lib/model.ts", "--json"])).unwrap();
    assert_eq!(json["affectedFiles"], serde_json::json!(["main.ts"]), "{json}");
    assert_eq!(json["affectedTests"], serde_json::json!(["lib/model.test.ts"]), "{json}");
}
