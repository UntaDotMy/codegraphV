//! py_truth ROOT DB FILE:LINE:TEXT[;;…]: the type that the checker of Python gives an expression.
use codegraph_db::{OpenOptions, Store};
use codegraph_resolve::ctx::Ctx;
use codegraph_resolve::py_types::{check::{at, Checker}, show};
use std::rc::Rc;

fn main() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(run).unwrap().join().unwrap();
}

fn run() {
    let args: Vec<String> = std::env::args().collect();
    let store = Rc::new(Store::open(&args[2], OpenOptions::default()).unwrap());
    let ctx = Ctx::new(args[1].clone(), store);
    ctx.warm_caches();
    for asked in args[3].split(";;") {
        let mut parts = asked.splitn(3, ':');
        let (path, line, text) = (parts.next().unwrap(), parts.next().unwrap().parse::<u32>().unwrap(), parts.next().unwrap());
        let checker = Checker::new(&ctx);
        let id = checker.file_id(path);
        let Some(file) = checker.file(id) else { println!("cannot read {path}"); continue };
        let ast = &file.ast;
        for node in 0..ast.len() as u32 {
            if ast.line_of(ast.range(node).0) == line && ast.text(node).starts_with(text) && ast.text(node).len() < text.len() + 3 {
                let checker = Checker::new(&ctx);
                println!("{line} {:?} {} : {}   written {}", ast.kind(node), ast.text(node), show(&checker, &checker.expr(at(id, node))), show(&Checker::new(&ctx), &Checker::new(&ctx).written(at(id, node))));
            }
        }
    }
}
