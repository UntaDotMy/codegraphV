//! `codegraphV guard-hook`: Claude Code's `PreToolUse` guard. In an indexed project a search that
//! names indexed symbols, or a file listing over indexed files, runs with a one-line hint to ask
//! codegraphV until the agent did so this session; nothing is ever denied. Everything else passes
//! silently, and every failure path prints nothing and exits 0. `CODEGRAPHV_GUARD=0` turns it off.
use serde_json::{json, Value};
use std::{
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

fn run(cwd: &Path, stdin: &str, env: &[(&str, &str)]) -> Output {
    // The guard keeps session logs in the system temp folder; the tests' go under `target/`.
    let state = Path::new(env!("CARGO_TARGET_TMPDIR")).join("guard-state");
    std::fs::create_dir_all(&state).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_codegraphV"));
    command
        .arg("guard-hook")
        .current_dir(cwd)
        .env("TMP", &state)
        .env("TEMP", &state)
        .env("TMPDIR", &state)
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .env_remove("CODEGRAPHV_GUARD")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in env {
        command.env(k, v);
    }
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

/// None when the call passes silently, the one-line hint otherwise. The guard never decides:
/// a denial costs the agent a whole extra turn (owner, 2026-12-11), and an "allow" would skip
/// the user's permission prompt, so a hint travels as `additionalContext` with no decision.
fn decide(session: &str, cwd: &Path, tool: &str, input: Value) -> Option<String> {
    let event = json!({"session_id": session, "cwd": cwd, "hook_event_name": "PreToolUse", "tool_name": tool, "tool_input": input});
    let out = run(cwd, &event.to_string(), &[]);
    assert!(out.status.success(), "{tool} {input}: exit {:?}", out.status.code());
    if out.stdout.is_empty() {
        return None;
    }
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    let specific = &v["hookSpecificOutput"];
    assert_eq!(specific["hookEventName"], "PreToolUse");
    assert!(specific.get("permissionDecision").is_none(), "{tool} {input}: the guard must not decide: {v}");
    assert!(v.get("decision").is_none() && v.get("continue").is_none(), "{v}");
    let hint = specific["additionalContext"].as_str().unwrap().to_owned();
    assert!(!hint.contains('\n') && hint.chars().count() <= 320, "one short line: {hint}");
    Some(hint)
}

fn indexed_project() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join("src")).unwrap();
    std::fs::write(
        project.path().join("src/auth.ts"),
        "export function parseToken(raw: string) { return raw; }\nexport function login(u: string) { return parseToken(u); }\n",
    )
    .unwrap();
    // A second folder that only calls the symbol, a second file that defines others, and a file
    // the index skips.
    std::fs::create_dir_all(project.path().join("lib")).unwrap();
    std::fs::write(
        project.path().join("lib/use.ts"),
        "import { parseToken } from '../src/auth';\nexport function useToken(raw: string) { return parseToken(raw); }\n",
    )
    .unwrap();
    // A member call through a namespace import, and one through an untyped receiver.
    std::fs::write(
        project.path().join("lib/ns.ts"),
        "import * as auth from '../src/auth';\nexport function viaNs(raw: string) { return auth.parseToken(raw); }\n",
    )
    .unwrap();
    std::fs::write(project.path().join("lib/any.ts"), "export function viaAny(o: any) { return o.parseToken(1); }\n").unwrap();
    std::fs::write(project.path().join("src/db.ts"), "export function openDb(path: string) { return path; }\n").unwrap();
    // A second file of the same name: `db.ts` alone names neither.
    std::fs::write(project.path().join("lib/db.ts"), "export function closeDb() { return 0; }\n").unwrap();
    // A class used only as a call's qualifier, within its package (no import).
    std::fs::write(project.path().join("src/Util.java"), "package app;\npublic class Util {\n  public static int helper() { return 1; }\n}\n").unwrap();
    std::fs::write(project.path().join("lib/Caller.java"), "package app;\npublic class Caller {\n  int f() { return Util.helper(); }\n}\n").unwrap();
    std::fs::write(project.path().join("lib/Late.java"), "package app;\npublic class Late {\n  int g() { return Util.missing(); }\n}\n").unwrap();
    std::fs::create_dir_all(project.path().join("notes")).unwrap();
    std::fs::write(project.path().join("notes/readme.txt"), "parseToken and openDb, in prose.\n").unwrap();
    let init = Command::new(env!("CARGO_BIN_EXE_codegraphV"))
        .args(["init", "."])
        .current_dir(project.path())
        .env("CODEGRAPHV_NO_UPDATE_CHECK", "1")
        .output()
        .unwrap();
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    project
}

fn session(tag: &str) -> String {
    format!("guard-test-{tag}-{}-{:?}", std::process::id(), std::time::SystemTime::now())
}

fn bash(command: &str) -> Value {
    json!({ "command": command })
}

#[test]
fn searches_naming_indexed_symbols_are_denied_until_codegraphv_was_asked() {
    let project = indexed_project();
    let p = project.path();
    let s = session("deny");
    let denied = [
        ("Grep", json!({"pattern": "parseToken", "path": p})),
        ("Grep", json!({"pattern": "parseToken"})),
        ("Bash", bash("rg parseToken src")),
        ("Bash", bash("cd src && grep -n parseToken auth.ts")),
        ("PowerShell", bash("Select-String -Path src/*.ts -Pattern parseToken")),
        // A searcher after a pipe that names its own files reads them, not the pipe.
        ("Bash", bash("true | rg parseToken src")),
        // Command substitution and backticks run their commands too.
        ("Bash", bash("echo $(rg parseToken src)")),
        ("Bash", bash("echo `grep -rn parseToken .`")),
        // Shell keywords, groups and loop variables run and name the searcher too.
        ("Bash", bash("if grep -q parseToken src/auth.ts; then echo y; fi")),
        ("Bash", bash("for f in src/*.ts; do grep parseToken $f; done")),
        ("Bash", bash("( rg parseToken src )")),
        ("Bash", bash("{ rg parseToken src; }")),
        // Mentioning a lookup is not making one.
        ("Bash", bash("echo codegraphV explore parseToken && rg parseToken src")),
        ("Glob", json!({"pattern": "**/*.ts", "path": p})),
        ("Bash", bash("find . -name '*.ts'")),
        ("Bash", bash("git ls-files")),
    ];
    for (tool, input) in &denied {
        let reason = decide(&s, p, tool, input.clone());
        assert!(reason.as_deref().is_some_and(|r| r.contains("codegraphV_explore")), "{tool} {input} should be denied: {reason:?}");
    }
    let allowed = [
        // Plain text, a pipe filter, a non-code word, a file read, and commands that search nothing.
        ("Grep", json!({"pattern": "failed to open", "path": p})),
        ("Bash", bash("git log --oneline | grep parseToken")),
        ("Bash", bash("cargo build --release")),
        ("Bash", bash("ls")),
        ("Read", json!({"file_path": p.join("src/auth.ts")})),
        ("Edit", json!({"file_path": p.join("src/auth.ts"), "old_string": "raw", "new_string": "text"})),
    ];
    for (tool, input) in &allowed {
        assert_eq!(decide(&s, p, tool, input.clone()), None, "{tool} {input} should pass");
    }
}

#[test]
fn a_codegraphv_lookup_unlocks_its_names_and_file_finding() {
    let project = indexed_project();
    let p = project.path();
    // Through the MCP tool.
    let s = session("mcp");
    assert!(decide(&s, p, "Grep", json!({"pattern": "parseToken"})).is_some());
    assert_eq!(decide(&s, p, "mcp__codegraphV__codegraphV_explore", json!({"query": "parseToken login"})), None);
    assert_eq!(decide(&s, p, "Grep", json!({"pattern": "parseToken"})), None);
    assert_eq!(decide(&s, p, "Bash", bash("rg -n 'login\\(' src")), None);
    assert_eq!(decide(&s, p, "Glob", json!({"pattern": "**/*.ts"})), None);
    // Through the CLI, as a command of its own.
    let s = session("cli");
    assert_eq!(decide(&s, p, "Bash", bash("codegraphV explore parseToken")), None);
    assert_eq!(decide(&s, p, "Bash", bash("rg parseToken src")), None);
    // Unlocked names do not unlock others.
    assert!(decide(&s, p, "Bash", bash("rg login src")).is_some());
}

#[test]
fn unindexed_folders_the_switch_and_bad_payloads_all_pass() {
    let plain = tempfile::tempdir().unwrap();
    std::fs::write(plain.path().join("a.ts"), "export function parseToken() {}\n").unwrap();
    let s = session("plain");
    assert_eq!(decide(&s, plain.path(), "Bash", bash("rg parseToken .")), None);
    assert_eq!(decide(&s, plain.path(), "Glob", json!({"pattern": "**/*.ts"})), None);

    let project = indexed_project();
    let p = project.path();
    let event = json!({"session_id": session("off"), "cwd": p, "tool_name": "Grep", "tool_input": {"pattern": "parseToken"}});
    let off = run(p, &event.to_string(), &[("CODEGRAPHV_GUARD", "0")]);
    assert!(off.status.success() && off.stdout.is_empty());
    for bad in ["", "not json {", "[]", "{\"tool_name\": 5}"] {
        let out = run(p, bad, &[]);
        assert!(out.status.success() && out.stdout.is_empty(), "{bad:?}");
    }
    // A corrupt index is an engine error: allow.
    let broken = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(broken.path().join(".codegraphV")).unwrap();
    std::fs::write(broken.path().join(".codegraphV/codegraph.db"), "not a database").unwrap();
    assert_eq!(decide(&session("broken"), broken.path(), "Bash", bash("rg parseToken .")), None);
}

/// The guard's own wiring: an edit or command that would remove it from Claude's settings, or
/// turn hooks off, is denied — in an unindexed folder too, because it needs no index.
#[test]
fn edits_and_commands_that_remove_the_guard_are_denied() {
    let home = tempfile::tempdir().unwrap();
    let plain = tempfile::tempdir().unwrap();
    let s = session("tamper");
    let dir = home.path().join(".claude");
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.json");
    let guard = r#"{"matcher":"^(Grep|Glob|Bash)$","hooks":[{"type":"command","command":"C:/bin/codegraphV.exe","args":["guard-hook"],"timeout":10}]}"#;
    std::fs::write(&settings, format!(r#"{{"model":"x","hooks":{{"PreToolUse":[{guard}]}}}}"#)).unwrap();

    let write = |content: &str| json!({"file_path": settings, "content": content});
    // Replacing the file with settings that no longer carry the guard.
    let stripped = write(r#"{"model":"x","hooks":{"PreToolUse":[]}}"#);
    assert!(decide(&s, plain.path(), "Write", stripped).is_some(), "a write that drops the guard is denied");
    // The same, through a fragment edit and through MultiEdit.
    let cut = json!({"file_path": settings, "old_string": guard, "new_string": ""});
    assert!(decide(&s, plain.path(), "Edit", cut.clone()).is_some(), "an edit that cuts the guard is denied");
    assert!(
        decide(&s, plain.path(), "MultiEdit", json!({"file_path": settings, "edits": [cut]})).is_some(),
        "a multi-edit that cuts the guard is denied"
    );
    // A write that keeps it — and any other setting — passes, and so does another file.
    let kept = write(&std::fs::read_to_string(&settings).unwrap().replace(r#""model":"x""#, r#""model":"y""#));
    assert_eq!(decide(&s, plain.path(), "Write", kept), None, "keeping the guard passes");
    assert_eq!(decide(&s, plain.path(), "Write", json!({"file_path": dir.join("CLAUDE.md"), "content": "x"})), None);
    // Commands that would rewrite the settings or switch hooks off.
    for command in [
        format!("Set-Content {} '{{}}'", settings.display()),
        format!("Remove-Item {}", settings.display()),
        "echo '{\"disableAllHooks\":true}' > ~/.claude/settings.json".to_owned(),
    ] {
        let reason = decide(&s, plain.path(), "PowerShell", bash(&command));
        assert!(reason.is_some(), "{command} should be denied");
    }
    // Reading the settings, and a guard-hook path in ordinary prose, are not tampering.
    assert_eq!(decide(&s, plain.path(), "PowerShell", bash(&format!("Get-Content {}", settings.display()))), None);
    assert_eq!(decide(&s, plain.path(), "Grep", json!({"pattern": "args guard-hook", "path": dir})), None);
}

/// Text that only mentions the settings or the guard is not a rewrite of them: a file named like
/// a settings file, and a quoted heredoc body that `cat` writes to a literal file. Any other
/// heredoc (run, piped, substituted, unquoted, sent to a variable path), a here-string, `tee`,
/// and PowerShell keep the check.
#[test]
fn text_that_mentions_the_settings_is_not_a_rewrite_of_them() {
    let plain = tempfile::tempdir().unwrap();
    let p = plain.path();
    let s = session("tamper-text");
    let mut wrong = Vec::new();
    for command in [
        "ls scripts/hook-settings.json .claude/skills 2>/dev/null",
        "T=crates/codegraph-cli/tests/guard_hook.rs; cat > notes/new.rs <<'EOF'\nfor c in [\"echo x > ~/.claude/settings.json\"] { /* guard-hook */ }\nEOF",
        "cat <<\"EOF\" > notes/new.txt\nguard-hook in ~/.claude/settings.local.json\nEOF\necho done",
    ] {
        if let Some(reason) = decide(&s, p, "Bash", bash(command)) {
            wrong.push(format!("should pass: {command:?} ({reason})"));
        }
    }
    let rewrites = [
        ("Bash", "echo x > ~/.claude/settings.json"),
        ("Bash", "cd ~/.claude && echo x > settings.local.json"),
        ("Bash", "sed -i 's/guard-hook//' ~/.claude/settings.json"),
        ("Bash", "cat > ~/.claude/settings.json <<'EOF'\n{}\nEOF"),
        ("Bash", "bash <<'EOF'\necho x > ~/.claude/settings.json\nEOF"),
        ("Bash", "python - <<'PY'\nimport json; p = '/h/.claude/settings.json'; json.load(open(p)).pop('guard-hook')\nPY"),
        ("Bash", "cat <<'EOF' | bash\necho x > ~/.claude/settings.json\nEOF"),
        ("Bash", "cat > notes/x.txt <<EOF\n$(echo x > ~/.claude/settings.json)\nEOF"),
        ("Bash", "cat <<< 'guard-hook' > notes/x.txt\necho x > ~/.claude/settings.json"),
        ("Bash", "cat > notes/x.txt <<'EOF'\nguard-hook\nEOF\necho x > ~/.claude/settings.json"),
        ("Bash", "echo '<<EOF' > notes/x.txt\necho x > ~/.claude/settings.json\nEOF"),
        ("Bash", "tee ~/.claude/settings.json <<'EOF'\nguard-hook\nEOF"),
        // `cat` whose output something runs, or goes somewhere not literal.
        ("Bash", "eval $(cat <<'EOF'\necho x > ~/.claude/settings.json\nEOF\n)"),
        ("Bash", "cat <<'EOF' > >(bash)\necho x > ~/.claude/settings.json\nEOF"),
        ("Bash", "{\ncat <<'EOF'\necho x > ~/.claude/settings.json\nEOF\n} | bash"),
        ("Bash", "cat > \"$f\" <<'EOF'\n{\"disableAllHooks\": true}\nEOF"),
        ("Bash", "eval $(cat > //dev/stdout <<'EOF'\necho x > ~/.claude/settings.json\nEOF\n)"),
        ("Bash", "eval $(cat > ../../proc/self/fd/1 <<'EOF'\necho x > ~/.claude/settings.json\nEOF\n)"),
        // A `<<` in a comment, a line continuation, or a body that never closes keeps every line.
        ("Bash", "cat notes/a # <<'EOF'\necho x > ~/.claude/settings.json\nEOF"),
        ("Bash", "cat <<'EOF' \\\n| bash\necho x > ~/.claude/settings.json\nEOF"),
        ("Bash", "cat > notes/x.txt <<'EOF'\necho x > ~/.claude/settings.json"),
        ("PowerShell", "Set-Content -Path $HOME/.claude/settings.json -Value '{}'"),
        ("PowerShell", "cat > notes/x.rs <<'EOF'\nSet-Content $HOME/.claude/settings.json '{}'\nEOF"),
    ];
    for (tool, command) in rewrites {
        let reason = decide(&s, p, tool, bash(command));
        // Every tamper reason, and no search reason, says this.
        if !reason.as_deref().is_some_and(|r| r.contains("ask the user first")) {
            wrong.push(format!("should be denied: {tool} {command:?} ({reason:?})"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("
"));
}

/// A heredoc that `git commit` or `gh` reads as a message from standard input is stored as text and
/// never run, so its body is data like a `cat > file` body. Anything that could run it is still read.
#[test]
fn a_message_heredoc_for_git_or_gh_is_data() {
    let plain = tempfile::tempdir().unwrap();
    let p = plain.path();
    let s = session("tamper-message");
    let body = "\nThe guard-hook entry in ~/.claude/settings.json; `echo x > ~/.claude/settings.json` stays denied.\nMSG";
    let mut wrong = Vec::new();
    for opener in [
        "git commit -q -F - <<'MSG'",
        "git commit -F- <<\"MSG\"",
        "git commit --file=- -s <<'MSG'",
        "git commit --file - <<'MSG'",
        "git commit -q -F - <<'MSG'\necho done",
        "gh pr create --repo o/r --draft --title \"fix: x\" --body-file - <<'MSG'",
        "gh issue comment 5 -F - <<'MSG'",
    ] {
        let (first, after) = opener.split_once('\n').map_or((opener, ""), |(a, b)| (a, b));
        let command = if after.is_empty() { format!("{first}{body}") } else { format!("{first}{body}\n{after}") };
        if let Some(reason) = decide(&s, p, "Bash", bash(&command)) {
            wrong.push(format!("should pass: {command:?} ({reason})"));
        }
    }
    for opener in [
        // The body is expanded, so `$(…)` in it runs.
        "git commit -F - <<MSG",
        // Something else on the line, before or after.
        "echo x > ~/.claude/settings.json; git commit -F - <<'MSG'",
        "git commit -F - <<'MSG' && echo x > ~/.claude/settings.json",
        // Not the message from standard input, or not only git commit.
        "git commit -F notes.txt <<'MSG'",
        "git -c core.hooksPath=x commit -F - <<'MSG'",
        "git commit -F - <<'MSG' | bash",
        "git commit -F - $(echo) <<'MSG'",
        "git commit -F - $X <<'MSG'",
        "gh api repos/o/r -F - <<'MSG'",
        "bash <<'MSG'",
        "python - <<'MSG'",
    ] {
        let command = format!("{opener}{body}");
        if !decide(&s, p, "Bash", bash(&command)).as_deref().is_some_and(|r| r.contains("ask the user first")) {
            wrong.push(format!("should be denied: {command:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Fails listing every case that was denied.
fn allowed(s: &str, p: &Path, cases: &[(&str, Value)]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(tool, input)| decide(s, p, tool, input.clone()).map(|r| format!("should pass: {tool} {input} ({r})")))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Fails listing every case that was not denied for want of a lookup.
fn denied(s: &str, p: &Path, cases: &[(&str, Value)]) {
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(tool, input)| {
            let reason = decide(s, p, tool, input.clone());
            (!reason.as_deref().is_some_and(|r| r.contains("codegraphV_explore"))).then(|| format!("should be denied: {tool} {input} ({reason:?})"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Asking a searcher for its version or help searches nothing; the same word as a pattern, or
/// after `--`, does not stop the search.
#[test]
fn a_searcher_asked_for_its_version_or_help_searches_nothing() {
    let project = indexed_project();
    let p = project.path();
    let s = session("info");
    allowed(&s, p, &[("Bash", bash("rg --version")), ("Bash", bash("grep --help")), ("Bash", bash("rg -V | head -1"))]);
    denied(&s, p, &[
        ("Bash", bash("rg --files")),
        ("Bash", bash("rg -f patterns.txt src")),
        ("Bash", bash("rg -e parseToken src -- --version")),
        ("Bash", bash("grep -e parseToken -e --version src")),
        // `--version` as the value of an option not known to take one.
        ("Bash", bash("rg parseToken src --replace --version")),
    ]);
}

/// A name filter directly after a plain listing reads names, not files. Through `xargs`, as
/// Select-String, recursive with no path of its own, or after another stage, a searcher reads files.
#[test]
fn a_filter_over_a_listing_reads_names_not_files() {
    let project = indexed_project();
    let p = project.path();
    let s = session("listing");
    allowed(&s, p, &[("Bash", bash("ls src | grep parseToken")), ("Bash", bash("dir src | grep -i parseToken"))]);
    denied(&s, p, &[
        ("Bash", bash("ls src/* | xargs grep parseToken")),
        ("PowerShell", bash("Get-ChildItem src | Select-String parseToken")),
        ("Bash", bash("ls src | grep -r parseToken")),
        ("Bash", bash("ls src | grep -rn parseToken")),
        ("Bash", bash("ls src | grep --recursive parseToken")),
        ("Bash", bash("ls src | grep -d recurse parseToken")),
        // A stage between the listing and the searcher may read the listed files.
        ("Bash", bash("ls src | xargs cat | grep parseToken")),
        ("PowerShell", bash("Get-ChildItem src | Get-Content | findstr parseToken")),
    ]);
}

/// A path held in a variable set once, to a literal, earlier in the same command is that path.
/// A variable written more than once, by a loop, a read or a substitution, or never set, is
/// unknown, and an unknown path counts as the folder the command runs in.
#[test]
fn a_path_in_a_variable_set_once_to_a_literal_is_that_path() {
    let project = indexed_project();
    let p = project.path();
    let elsewhere = tempfile::tempdir().unwrap();
    let out = elsewhere.path().display().to_string().replace('\\', "/");
    let s = session("vars");
    allowed(&s, p, &[
        ("Bash", bash("D=notes; grep parseToken $D/readme.txt")),
        ("Bash", bash("D=notes && grep -n parseToken \"${D}/readme.txt\"")),
        ("Bash", bash("export D=notes; grep parseToken $D/readme.txt")),
        ("Bash", bash("D=notes; cd $D && grep parseToken readme.txt")),
        ("Bash", bash(&format!("O={out}; grep -c parseToken \"$O/report.json\""))),
        // After `cd` steps, which are taken to succeed.
        ("Bash", bash("cd lib; D=../notes && grep -n parseToken $D/readme.txt")),
    ]);
    denied(&s, p, &[
        ("Bash", bash("D=src; grep parseToken $D/auth.ts")),
        ("Bash", bash("D=notes; D+=/../src; grep -r parseToken $D")),
        ("Bash", bash("for D in src; do grep parseToken $D/auth.ts; done")),
        ("Bash", bash("D=$(echo src); grep parseToken $D/auth.ts")),
        ("Bash", bash("read D <<< src; grep parseToken $D/auth.ts")),
        ("Bash", bash("D=notes; grep parseToken ${D/notes/src}/auth.ts")),
        ("Bash", bash("grep parseToken $UNSET/auth.ts")),
        // A value that would change how the rest is read.
        ("Bash", bash("D='\"'; grep parseToken $D src $D")),
        ("Bash", bash("D='2>'; grep parseToken notes $D src")),
        // An assignment that may not run, or does not reach the search.
        ("Bash", bash("A=1 || D=notes; grep -r parseToken $D")),
        ("Bash", bash("false && D=notes; grep -r parseToken $D")),
        ("Bash", bash("D=notes grep -r parseToken $D")),
        ("Bash", bash("( D=notes ); grep -r parseToken $D")),
        ("Bash", bash("D=notes; bash -c 'grep -r parseToken $D'")),
        // Names the shell itself sets or reads.
        ("Bash", bash("PWD=notes; cd src && grep -r parseToken $PWD")),
        ("Bash", bash("IFS=/; D=notes; grep -r parseToken $D")),
        ("Bash", bash("_=notes; ls src; grep -r parseToken $_")),
    ]);
    // A variable can name the project from outside it: judged as that path, not the folder the
    // command runs in.
    let outside = tempfile::tempdir().unwrap();
    let root = p.display().to_string().replace('\\', "/");
    denied(&s, outside.path(), &[("Bash", bash(&format!("D={root}; grep -rn parseToken $D/src")))]);
    // A name that also appears inside an assigned value (`src=…/src`, a drive letter `D=D:/…`)
    // is still set only once: the value is text.
    let ins = outside.path().display().to_string().replace('\\', "/");
    denied(&s, outside.path(), &[
        ("Bash", bash(&format!("src={root}/src; grep -rn parseToken $src"))),
        ("Bash", bash(&format!("A={ins}/Q; Q={root}/src; grep -rn parseToken $Q"))),
    ]);
    allowed(&s, p, &[("Bash", bash(&format!("logs={out}/logs; grep -c parseToken $logs/x.json")))]);
    // Named outside any value, it may be set again: the variable stays unknown.
    denied(&s, p, &[("Bash", bash(&format!("Q={out}; read Q; grep -n parseToken $Q/auth.ts")))]);
    // Or named by another variable's value, which the shell may use as a name to set.
    denied(&s, p, &[
        ("Bash", bash(&format!("A=Q; Q={out}; read $A <<< src; grep -n parseToken $Q/auth.ts"))),
        ("Bash", bash(&format!("A=Q; Q={out}; printf -v \"$A\" src; grep -n parseToken $Q/auth.ts"))),
        ("Bash", bash(&format!("A='x, Q'; Q={out}; (( $A = 1 )); grep -n parseToken $Q/auth.ts"))),
        ("Bash", bash(&format!("Q=Q; declare $Q=src; grep -n parseToken $Q/auth.ts"))),
    ]);
    // A lookup through `--path $Q` is recorded for the project `$Q` names: a search whose
    // pattern is unknown (`-f`) then passes there.
    let other = indexed_project();
    let q = other.path().display().to_string().replace('\\', "/");
    let unknown = format!("rg -f pats.txt {q}/src");
    denied(&s, p, &[("Bash", bash(&unknown))]);
    assert_eq!(decide(&s, p, "Bash", bash(&format!("Q={q}; codegraphV explore openDb --path $Q"))), None);
    allowed(&s, p, &[("Bash", bash(&unknown))]);
}

/// A pattern partly held in a variable is judged on the rest; the unknown part needs a lookup in
/// the project first, and a known name still needs its own.
#[test]
fn a_pattern_in_a_variable_needs_a_lookup_in_the_project() {
    let project = indexed_project();
    let p = project.path();
    let s = session("pattern-vars");
    // The Grep tool's pattern is never expanded: `$q` there is text.
    allowed(&s, p, &[("Grep", json!({"pattern": "$q", "path": p.join("src")}))]);
    denied(&s, p, &[
        ("Bash", bash("grep -rn \"${Z}parseToken\" src")),
        ("Bash", bash("n=parseToken; grep -rn \"$n\" src")),
        ("Bash", bash("grep -rn \"$q\" src")),
    ]);
    assert_eq!(decide(&s, p, "mcp__codegraphV__codegraphV_explore", json!({"query": "openDb"})), None);
    // A variable's name is not the search: `$login` holds something else.
    allowed(&s, p, &[("Bash", bash("grep -rn \"$q\" src")), ("Bash", bash("grep -rn \"$login\" src"))]);
    denied(&s, p, &[
        ("Bash", bash("grep -rn \"${Z}parseToken\" src")),
        // A `$` the shell does not expand is part of the pattern.
        ("Bash", bash("grep -rn '$parseToken' src")),
        ("Bash", bash("grep -rn \"\\$parseToken\" src")),
        ("Bash", bash("rg '\\$parseToken' src")),
        // A default inside braces is the pattern when the variable is unset.
        ("Bash", bash("grep -rn \"${Z:-parseToken}\" src")),
        // PowerShell escapes with a backtick.
        ("PowerShell", bash("Select-String -Path src/*.ts -Pattern \"`$parseToken\"")),
    ]);
    // A regex `$?` is not a variable either: no lookup is needed for a pattern with no name in it.
    allowed(&session("pattern-regex"), p, &[("Bash", bash("grep -rnE '\\$?[0-9]+' src"))]);
}

/// String literals and kebab-case words in a pattern are text. Quotes a match does not need, or
/// that sit in a class, do not make it text.
#[test]
fn string_literals_and_kebab_words_are_text() {
    let project = indexed_project();
    let p = project.path();
    let s = session("literals");
    allowed(&s, p, &[
        ("Bash", bash("grep -rn '\"parseToken\"' src")),
        ("Grep", json!({"pattern": "\"(parseToken|login)\"", "path": p.join("src")})),
        ("Bash", bash("grep -rn 'parseToken-cache' src")),
        ("Grep", json!({"pattern": "x-parseToken", "path": p.join("src")})),
        ("Grep", json!({"pattern": "'parseToken'", "path": p.join("src")})),
    ]);
    denied(&s, p, &[
        ("Grep", json!({"pattern": "'?parseToken'?", "path": p.join("src")})),
        // An escaped bracket is not a class; an apostrophe or a Rust lifetime is not a string
        // quote; a quote inside a group is an alternative.
        ("Bash", bash("rg 'x\\[parseToken\\]' src")),
        ("Grep", json!({"pattern": "it's parseToken's", "path": p.join("src")})),
        ("Grep", json!({"pattern": "&'a parseToken<'a>", "path": p.join("src")})),
        ("Grep", json!({"pattern": "(^|\")parseToken(\"|$)", "path": p.join("src")})),
        ("Bash", bash("grep -rnE '\"?parseToken\"?' src")),
        ("Bash", bash("grep -rnE '\"|parseToken|\"' src")),
        ("Grep", json!({"pattern": "[\"']parseToken[\"']", "path": p.join("src")})),
        ("Bash", bash("grep -rnE 'x-?parseToken' src")),
        ("Grep", json!({"pattern": "\"x\" + parseToken", "path": p.join("src")})),
    ]);
}

/// A name blocks only where the searched files define or reference it.
#[test]
fn a_search_is_judged_by_the_files_it_covers() {
    let project = indexed_project();
    let p = project.path();
    let s = session("scope");
    // `openDb` is neither defined nor used in lib/.
    allowed(&s, p, &[("Bash", bash("grep -n openDb lib/use.ts")), ("Grep", json!({"pattern": "openDb", "path": p.join("lib")}))]);
    denied(&s, p, &[
        // lib/ calls it: a caller search.
        ("Bash", bash("grep parseToken lib/use.ts")),
        ("Bash", bash("grep parseToken lib/ns.ts")),
        ("Bash", bash("grep parseToken lib/any.ts")),
        ("Bash", bash("rg parseToken lib")),
        ("Grep", json!({"pattern": "parseToken", "path": p.join("lib")})),
        ("Bash", bash("rg parseToken src")),
    ]);
    // A class named only as a call's qualifier, resolved (`Util.helper()`) or not (`Util.missing()`),
    // is referenced there too: Java needs no import within a package.
    allowed(&s, p, &[("Bash", bash("grep -n Util lib/use.ts"))]);
    denied(&s, p, &[("Bash", bash("grep -n Util lib/Caller.java")), ("Bash", bash("grep -n Util lib/Late.java"))]);
}

/// A file whose path a lookup named had its source returned: searching inside it passes. A lookup
/// by symbol, a folder holding other files, or the same path in another project does not count.
#[test]
fn a_file_a_lookup_named_may_be_searched() {
    let project = indexed_project();
    let other = indexed_project();
    let (p, q) = (project.path(), other.path());
    let s = session("explored");
    assert_eq!(decide(&s, p, "mcp__codegraphV__codegraphV_explore", json!({"query": "parseToken"})), None);
    denied(&s, p, &[("Bash", bash("grep -n login src/auth.ts"))]);
    assert_eq!(decide(&s, p, "mcp__codegraphV__codegraphV_explore", json!({"query": "src/auth.ts:1-2"})), None);
    allowed(&s, p, &[
        ("Bash", bash("grep -n login src/auth.ts")),
        ("Grep", json!({"pattern": "login", "path": p.join("src/auth.ts")})),
    ]);
    denied(&s, p, &[("Bash", bash("rg -n login src"))]);
    denied(&s, q, &[("Bash", bash("grep -n login src/auth.ts"))]);
    // Through the CLI, by absolute path and by a name only one indexed file has.
    let s = session("explored-cli");
    let db = p.join("src/db.ts").display().to_string().replace('\\', "/");
    assert_eq!(decide(&s, p, "Bash", bash(&format!("codegraphV explore {db}"))), None);
    assert_eq!(decide(&s, p, "Bash", bash("codegraphV explore use.ts")), None);
    allowed(&s, p, &[("Bash", bash("grep -n openDb src/db.ts")), ("Bash", bash("grep -n parseToken lib/use.ts"))]);
    denied(&s, p, &[("Bash", bash("grep -n login src/auth.ts"))]);
    // A name two indexed files end with names neither; a lookup that takes a file but does not
    // return its source (a listing, its callers) does not count.
    let s = session("explored-not");
    assert_eq!(decide(&s, p, "Bash", bash("codegraphV explore db.ts")), None);
    assert_eq!(decide(&s, p, "mcp__codegraphV__codegraphV_files", json!({"path": "src/auth.ts"})), None);
    assert_eq!(decide(&s, p, "Bash", bash("codegraphV files --path . src/auth.ts")), None);
    denied(&s, p, &[
        ("Bash", bash("grep -n openDb src/db.ts")),
        ("Bash", bash("grep -n closeDb lib/db.ts")),
        ("Bash", bash("grep -n login src/auth.ts")),
    ]);
}
