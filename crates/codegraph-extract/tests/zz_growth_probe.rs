//! TEMPORARY probe (draft PR, never merged): prints extraction time at 1k..8k flat declarations
//! per language so CI shows whether growth is linear. Fails on purpose to print.
use codegraph_extract::extract_file;
use codegraph_types::Language;
use std::time::Instant;

fn series(file: &str, language: Language, declaration: impl Fn(usize) -> String) -> String {
    let time = |n: usize| {
        let text: String = (0..n).map(&declaration).collect();
        let started = Instant::now();
        extract_file(file, &text, language).unwrap();
        started.elapsed().as_secs_f64()
    };
    time(200);
    let t: Vec<f64> = [1000, 2000, 4000, 8000].iter().map(|&n| time(n)).collect();
    format!("{file}: 1k {:.3} 2k {:.3} 4k {:.3} 8k {:.3} | ratios {:.2} {:.2} {:.2}", t[0], t[1], t[2], t[3], t[1] / t[0], t[2] / t[1], t[3] / t[2])
}

#[test]
fn zz_growth_probe() {
    let out = [
        series("big.rs", Language::Rust, |k| format!("pub fn label{k}(count: i32) -> i32 {{\n    count\n}}\n\n")),
        series("big.py", Language::Python, |k| format!("def label{k}(count):\n    return count\n\n")),
        series("big.cpp", Language::Cpp, |k| format!("int label{k}(int count) {{\n  return count;\n}}\n\n")),
        series("big.ts", Language::TypeScript, |k| format!("export function label{k}(count: number) {{\n  return count;\n}}\n\n")),
    ];
    panic!("\n{}", out.join("\n"));
}
