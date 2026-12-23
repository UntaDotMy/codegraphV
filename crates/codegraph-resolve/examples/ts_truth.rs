//! ts_truth ROOT DB TRUTH.json [-u N] [-w N] [-t FILE:LINE[:NAME]]: the checker against the TypeScript compiler
use codegraph_db::{OpenOptions, Store};
use codegraph_extract::tsast::{Field, Id, K};
use codegraph_resolve::ctx::Ctx;
use codegraph_resolve::ts_types::{bare, callee, callee_name, check::{Checker, Look, Place, LIB}, named_at, names::At, show};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

fn main() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(run).unwrap().join().unwrap();
}

fn run() {
    let args: Vec<String> = std::env::args().collect();
    // @param f: an option.
    let opt = |f: &str| args.iter().position(|a| a == f).map(|i| args[i + 1].clone());
    let store = Rc::new(Store::open(&args[2], OpenOptions::default()).unwrap());
    let ctx = Ctx::new(args[1].clone(), store);
    ctx.warm_caches();
    if let Some(e) = opt("-e") {
        for e in e.split(";;") {
            let mut p = e.splitn(3, ':');
            let (path, line, text) = (p.next().unwrap(), p.next().unwrap().parse::<u32>().unwrap(), p.next().unwrap());
            let checker = Checker::new(&ctx);
            let id = checker.file_id(path);
            let file = checker.file(id).expect("read");
            for node in 0..file.ast.len() as Id {
                if file.ast.line_of(file.ast.range(node).0) == line && file.ast.text(node).starts_with(text) && file.ast.text(node).len() < text.len() + 3 {
                    let checker = Checker::new(&ctx);
                    let at = At { file: id, node };
                    println!("{line} {:?} {} : {}   expected {}", file.ast.kind(node), file.ast.text(node), show(&checker, &checker.ask(|| checker.type_of(at))), show(&checker, &checker.ask(|| checker.expected(at))));
                }
            }
        }
        return;
    }
    if args[3] == "orders" {
        return orders(&ctx);
    }
    let truth: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(&args[3]).unwrap()).unwrap();
    let mut by_file: BTreeMap<&str, Vec<&serde_json::Value>> = BTreeMap::new();
    for r in &truth {
        by_file.entry(r["file"].as_str().unwrap()).or_default().push(r);
    }
    let only = opt("-t").map(|t| { let p: Vec<String> = t.split(':').map(str::to_string).collect(); (p[0].clone(), p[1].parse::<u64>().unwrap(), p.get(2).cloned()) });
    let filter = opt("-f");
    let mut n: BTreeMap<(String, &str), usize> = BTreeMap::new();
    let (mut unknown, mut wrong) = (Vec::new(), Vec::new());
    let start = std::time::Instant::now();
    let mut slow = Vec::new();
    for (path, rows) in by_file {
        if only.as_ref().is_some_and(|o| !path.ends_with(&o.0)) { continue }
        let first = Checker::new(&ctx);
        let id = first.file_id(path);
        let Some(file) = first.file(id) else { println!("cannot read {path}"); continue };
        let ast = &file.ast;
        let mut calls: HashMap<(u64, String, bool), Vec<Id>> = HashMap::new();
        for node in 0..ast.len() as Id {
            if !matches!(ast.kind(node), K::Call | K::New) { continue }
            let Some(name) = callee_name(ast, node) else { continue };
            let Some(c) = ast.child(node, Field::Function).or_else(|| ast.child(node, Field::Constructor)) else { continue };
            let c = bare(ast, c);
            let last = ast.child(c, Field::Property).unwrap_or(c);
            calls.entry((ast.line_of(ast.range(last).0) as u64, name.to_string(), ast.kind(node) == K::New)).or_default().push(node);
        }
        for list in calls.values_mut() { list.sort_by_key(|c| { let f = bare(ast, ast.child(*c, Field::Function).or_else(|| ast.child(*c, Field::Constructor)).unwrap()); ast.range(ast.child(f, Field::Property).unwrap_or(f)).0 }); }
        let mut taken: HashMap<(u64, String, bool), usize> = HashMap::new();
        let mut rows: Vec<_> = rows.clone();
        rows.sort_by_key(|r| r["line"].as_u64());
        for r in rows {
            let state = r["state"].as_str().unwrap();
            let Some(name) = r["callee"].as_str() else { continue };
            let key = (r["nameLine"].as_u64().unwrap(), name.to_string(), r["isNew"].as_bool().unwrap());
            if state == "unknown" { continue }
            if only.as_ref().is_some_and(|o| o.1 != key.0 || o.2.as_ref().is_some_and(|n| *n != key.1)) { continue }
            let Some(list) = calls.get(&key) else { *n.entry((state.into(), "no call")).or_default() += 1; if only.is_some() { println!("no call {key:?}") } continue };
            let _ = &mut taken;
            let decls: Vec<(String, u64)> = r["decls"].as_array().map(|d| d.iter().map(|d| (d["file"].as_str().unwrap_or("").to_string(), d["line"].as_u64().unwrap_or(0))).collect()).unwrap_or_default();
            let mut verdict = "unknown";
            let mut got = String::new();
            for call in list {
                let t = std::time::Instant::now();
                let checker = Checker::new(&ctx);
                let warm = opt("-c").map(|_| { let warm = format!("{:?}", checker.ask(|| callee(&checker, At { file: id, node: *call }))); checker.forget(); warm });
                for _ in 0..opt("-r").map_or(0, |n| n.parse::<u32>().unwrap()) {
                    let checker = Checker::new(&ctx);
                    checker.forget();
                    checker.ask(|| callee(&checker, At { file: id, node: *call }));
                }
                let checker = Checker::new(&ctx);
                let look = checker.ask(|| callee(&checker, At { file: id, node: *call }));
                let effort = checker.effort();
                if warm.is_some_and(|w| w != format!("{look:?}")) { println!("COLD {path}:{} {name}", key.0) }
                slow.push((effort, t.elapsed().as_millis(), format!("{path}:{} {name}", key.0)));
                let makes = ast.kind(*call) == K::New;
                let callee_node = bare(ast, ast.child(*call, Field::Function).or_else(|| ast.child(*call, Field::Constructor)).unwrap());
                let object = ast.child(callee_node, Field::Object);
                if only.is_some() || opt("-x").is_some() {
                    let checker = Checker::new(&ctx);
                    if let Some(o) = object { got = format!("[{}: {}] ", ast.text(o).chars().take(40).collect::<String>().replace('\n', " "), show(&checker, &checker.type_of(At { file: id, node: o }))); }
                }
                let v = match &look {
                    Look::Outside => "outside",
                    Look::Unknown => "unknown",
                    Look::Missing => "missing",
                    Look::Found(places) => {
                        let checker = Checker::new(&ctx);
                        let at: Vec<(String, u64)> = places.iter().filter_map(|p| named_at(&checker, p, makes)).map(|(at, _)| (if at.file == LIB { "LIB".into() } else { checker.path(at.file) }, checker.file(at.file).map_or(0, |f| f.ast.line_of(f.ast.range(at.node).0) as u64))).collect();
                        got += &format!("{at:?}");
                        if at.iter().any(|a| decls.contains(a)) { "right" } else if !at.is_empty() && at.iter().all(|a| a.0 == "LIB") { "outside" } else { "declared" }
                    }
                };
                verdict = v;
                if v == "right" || (state == "external" && v == "outside") { break }
            }
            *n.entry((state.into(), verdict)).or_default() += 1;
            let line = format!("{path}:{} {name} want {:?} {verdict} {got}", key.0, &decls[..decls.len().min(2)]);
            if only.is_some() { println!("{state} {line}") }
            if filter.as_ref().is_some_and(|f| !line.contains(f.as_str())) { continue }
            match (state, verdict) {
                ("known", "right") | ("external", "outside") => {}
                ("known", "unknown" | "missing") => unknown.push(line),
                ("known" | "external", "declared" | "outside") => wrong.push(line),
                _ => {}
            }
        }
    }
    println!("{n:?} in {:?}", start.elapsed());
    slow.sort_by(|a, b| b.cmp(a));
    println!("deepest {:?}", slow.iter().max_by_key(|s| s.0.deepest));
    println!("most steps {:?}", slow.iter().max_by_key(|s| s.0.steps));
    println!("longest {:?}", slow.iter().max_by_key(|s| s.1));
    println!("hardest {} {:?}", slow.len(), &slow[..slow.len().min(6)]);
    // @param v: lines; @param k: how many to show.
    let sample = |v: &Vec<String>, k: usize| { let step = (v.len() / k.max(1)).max(1); v.iter().step_by(step).take(k).for_each(|l| println!("  {}", l.chars().take(330).collect::<String>())); };
    if let Some(k) = opt("-u") { println!("UNKNOWN {}", unknown.len()); sample(&unknown, k.parse().unwrap()); }
    if let Some(k) = opt("-w") { println!("WRONG {}", wrong.len()); sample(&wrong, k.parse().unwrap()); }
}

/// Whether every call gets the same answer asked in the order of the files, backwards, and on its own.
/// @param ctx: the view of the project.
fn orders(ctx: &Ctx) {
    let mut calls: Vec<(String, At)> = Vec::new();
    for path in ctx.get_all_files().iter() {
        let checker = Checker::new(ctx);
        let id = checker.file_id(path);
        let Some(file) = checker.file(id) else { continue };
        for node in 0..file.ast.len() as Id {
            if matches!(file.ast.kind(node), K::Call | K::New) {
                calls.push((format!("{path}:{} {}", file.ast.line_of(file.ast.range(node).0), file.ast.text(node).chars().take(60).collect::<String>().replace('\n', " ")), At { file: id, node }));
            }
        }
    }
    // @param look: an answer.
    let shown = |look: Look| match look {
        Look::Found(places) => format!("{:?}", places.iter().map(|p| match p { Place::Name(at) | Place::Member(at, _) | Place::Expr(at) => *at, Place::Module(file) => At { file: *file, node: 0 } }).collect::<Vec<_>>()),
        other => format!("{other:?}"),
    };
    // @param at: a call.
    let ask = |at: At| { let checker = Checker::new(ctx); shown(checker.ask(|| callee(&checker, at))) };
    let forget = || Checker::new(ctx).forget();
    forget();
    let start = std::time::Instant::now();
    let forth: Vec<String> = calls.iter().map(|(_, at)| ask(*at)).collect();
    println!("{} calls forth in {:?}", calls.len(), start.elapsed());
    forget();
    let mut back: Vec<String> = calls.iter().rev().map(|(_, at)| ask(*at)).collect();
    back.reverse();
    let mut alone = Vec::new();
    let mut most = (Default::default(), 0u128, "");
    for (name, at) in &calls {
        forget();
        let start = std::time::Instant::now();
        let checker = Checker::new(ctx);
        alone.push(shown(checker.ask(|| callee(&checker, *at))));
        most = most.max((checker.effort(), start.elapsed().as_millis(), name));
    }
    let differ: Vec<usize> = (0..calls.len()).filter(|i| forth[*i] != back[*i] || forth[*i] != alone[*i]).collect();
    println!("hardest alone {most:?}\n{} differ", differ.len());
    for i in differ.iter().take(12) {
        // @param s: a text.
        let cut = |s: &str| s.chars().take(160).collect::<String>();
        println!("{}\n  forth {}\n  back  {}\n  alone {}", calls[*i].0, cut(&forth[*i]), cut(&back[*i]), cut(&alone[*i]));
    }
}
