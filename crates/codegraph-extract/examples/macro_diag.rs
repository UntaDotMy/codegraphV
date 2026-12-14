//! DIAGNOSTIC ONLY — sequential counters + ablation harness for PR #201
//! (never-merge branch, `index-diagnostics` feature required).
//!
//! RED stub: the benchmark is locked. The harness lands in the GREEN commit,
//! and even then it runs only under the separately approved protocol in
//! `diagnostics/protocol.json` — GREEN is not permission to benchmark.
fn main() {
    eprintln!("macro_diag: benchmark locked (RED stub)");
    std::process::exit(2);
}
