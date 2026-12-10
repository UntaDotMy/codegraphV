//! Branch guards in a JavaScript or JSX file that uses a reserved word as a JSX name.
//!
//! Extraction renames `class`, `for`, `default` and the other reserved words a JSX name can be
//! before it parses a `.js` or `.jsx` file (upstream 3974d58a, #104), because the grammar reads
//! `<div class="x">` as a broken class declaration and loses the code around it. The branch-guard
//! reader parsed the same text without that rename, so a call next to such markup lost the `if`
//! it sits in: explore's call paths showed it unconditional. Each case has a `className` /
//! `htmlFor` twin the grammar always read, as the control.
use codegraph_graph::branch_guards::{guard_label, guards_in_source};

fn label(source: &str, language: &str, line: u32) -> String {
    guard_label(&guards_in_source(source, language, line, None))
}

/// Markup above the function: the broken parse runs on into it.
fn markup_above(attribute: &str) -> String {
    [
        &format!("export const Fancy = () => <label {attribute}=\"name\">x</label>;"),
        "",
        "export function load(open) {",
        "  if (open) {",
        "    helper('a');",
        "  }",
        "}",
    ]
    .join("\n")
}

/// Markup after the call, in the same component.
fn markup_below(attribute: &str) -> String {
    [
        "export function Title({ open }) {",
        "  if (open) {",
        "    helper('a');",
        "  }",
        &format!("  return <div {attribute}=\"title\">x</div>;"),
        "}",
    ]
    .join("\n")
}

/// `(case, got)` for every case whose label is not `open`, so one run shows them all.
fn misses(attributes: [&str; 2]) -> Vec<String> {
    let mut out = Vec::new();
    for language in ["jsx", "javascript"] {
        for (shape, source, line) in [("above", markup_above(attributes[0]), 5), ("below", markup_below(attributes[1]), 3)] {
            let got = label(&source, language, line);
            if got != "open" {
                out.push(format!("{language} {shape} ({}): {got:?}", if shape == "above" { attributes[0] } else { attributes[1] }));
            }
        }
    }
    out
}

#[test]
fn a_call_beside_markup_that_uses_a_reserved_word_keeps_its_guard() {
    let misses = misses(["for", "class"]);
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}

#[test]
fn the_same_call_beside_markup_the_grammar_always_read_keeps_its_guard() {
    let misses = misses(["htmlFor", "className"]);
    assert!(misses.is_empty(), "\n{}", misses.join("\n"));
}
