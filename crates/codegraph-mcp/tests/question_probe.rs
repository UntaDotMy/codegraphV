//! Diagnosis for explore-eval, not a regression test: for each question of a question set, the
//! definitions `explore::question::answer` ranks first and where each target ranks, on indexes
//! `cargo xtask bench` built. Run by `.github/workflows/explore-eval.yml` on the tuning set only:
//!
//!     QUESTION_PROBE_WORK=<bench work dir> QUESTION_PROBE_SET=scripts/bench/questions.json \
//!       cargo test -p codegraph-mcp --test question_probe -- --ignored --nocapture

use codegraph_core::{CodeGraph, OpenOptions};
use serde_json::Value;

#[test]
#[ignore = "needs indexed corpora; run by explore-eval"]
fn rank_the_question_set() {
    let work = std::env::var("QUESTION_PROBE_WORK").expect("QUESTION_PROBE_WORK");
    let set = std::env::var("QUESTION_PROBE_SET").expect("QUESTION_PROBE_SET");
    let spec: Value = serde_json::from_str(&std::fs::read_to_string(set).unwrap()).unwrap();
    // The whole ranking, one JSON line per question, for scripts/bench/semantic_probe.py; and no
    // per-question print for a set that must not be tuned on.
    let mut out = std::env::var("QUESTION_PROBE_OUT").ok().map(|p| std::fs::File::create(p).unwrap());
    let quiet = std::env::var("QUESTION_PROBE_QUIET").is_ok();
    for repo in spec["repos"].as_array().unwrap() {
        let root = std::path::Path::new(&work).join(repo["name"].as_str().unwrap()).join("rust");
        let cg = CodeGraph::open(root.to_str().unwrap(), OpenOptions { read_only: true, ..Default::default() }).unwrap();
        for q in repo["queries"].as_array().unwrap() {
            let text = q["q"].as_str().unwrap();
            let words: Vec<String> = text
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .filter(|w| w.chars().count() >= 3)
                .filter(|w| !codegraph_search::query_utils::STOP_WORDS.contains(w.to_lowercase().as_str()))
                .map(str::to_owned)
                .collect();
            let ranked = codegraph_mcp::explore::question::answer(&cg, &words, 3000);
            if let Some(file) = out.as_mut() {
                let list: Vec<Value> = ranked.iter().map(|(n, _)| serde_json::json!({"name": n.name, "path": n.file_path})).collect();
                use std::io::Write;
                writeln!(file, "{}", serde_json::json!({"id": q["id"], "ranked": list})).unwrap();
            }
            if quiet {
                continue;
            }
            let place = |target: &str| {
                let (name, path) = target.split_once('@').unwrap();
                ranked.iter().position(|(n, _)| n.name == name && n.file_path == path).map_or("-".to_owned(), |i| (i + 1).to_string())
            };
            let targets: Vec<String> = q["targets"].as_array().unwrap().iter().map(|t| format!("{}={}", t.as_str().unwrap(), place(t.as_str().unwrap()))).collect();
            println!("{} {:?} targets {}", q["id"].as_str().unwrap(), words, targets.join(" "));
            for (n, score) in ranked.iter().take(8) {
                println!("    {score:7.2} {} ({}) {}:{}", n.name, n.kind, n.file_path, n.start_line);
            }
            // A target outside the first 8: what calls it, and where each caller ranks, to tell a
            // missing edge from a missing hop.
            let rank_of = |name: &str, path: &str| ranked.iter().position(|(n, _)| n.name == name && n.file_path == path).map_or("-".to_owned(), |i| (i + 1).to_string());
            for t in q["targets"].as_array().unwrap() {
                let (name, path) = t.as_str().unwrap().split_once('@').unwrap();
                if ranked.iter().take(8).any(|(n, _)| n.name == name && n.file_path == path) {
                    continue;
                }
                for def in cg.get_nodes_by_file(path).unwrap().into_iter().filter(|n| n.name == name) {
                    let callers: Vec<String> = cg.get_callers(&def.id, 1).unwrap().iter().map(|r| format!("{}@{}:{}#{}", r.node.name, r.node.file_path, r.node.start_line, rank_of(&r.node.name, &r.node.file_path))).collect();
                    println!("    miss {name}@{path}:{} callers [{}]", def.start_line, callers.join(", "));
                }
            }
        }
    }
}
