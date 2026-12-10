//! Upstream 96ad32c5 (their #3408): a value cut for display keeps whole characters. A constant's
//! signature is `= ` and the first hundred UTF-16 units of its initializer, then `...` when the
//! initializer is that long. Where the hundredth unit is the first half of a surrogate pair, the
//! cut stops before the pair, and that is still a cut, so it is marked. The TypeScript case is
//! upstream's (`__tests__/js-object-literal-members.test.ts`); the Dart one covers Dart's own copy
//! of the cut, which upstream's commit folded into the shared helper too.
use codegraph_extract::extract_source;
use codegraph_types::Language;

fn signatures(file: &str, source: &str, language: Language) -> Vec<(String, String)> {
    let result = extract_source(file, source, language).unwrap();
    result.nodes.into_iter().filter_map(|n| n.signature.map(|s| (n.name, s))).collect()
}

fn signature_of(sigs: &[(String, String)], name: &str) -> String {
    sigs.iter().find(|(n, _)| n == name).unwrap_or_else(|| panic!("{name} should have a signature")).1.clone()
}

fn check(file: &str, source: &str, language: Language) {
    let sigs = signatures(file, source, language);
    // The hundredth unit of the value is the first half of the pair: stop before it, marked.
    assert_eq!(signature_of(&sigs, "SPLIT"), format!("= \"{}...", "y".repeat(98)));
    // The pair ends at the hundredth: kept whole.
    assert_eq!(signature_of(&sigs, "WHOLE"), format!("= \"{}😀...", "z".repeat(97)));
    // As before: a hundred units are marked, ninety-nine are not.
    assert_eq!(signature_of(&sigs, "EXACT"), format!("= \"{}\"...", "w".repeat(98)));
    assert_eq!(signature_of(&sigs, "SHORT"), format!("= \"{}\"", "v".repeat(97)));
    for (name, sig) in &sigs {
        assert!(!sig.contains('\u{fffd}'), "{name}'s signature holds a replacement mark: {sig}");
    }
}

fn source(keyword: &str) -> String {
    let tail = "😀 and more text after the pair";
    format!(
        "{keyword} SPLIT = \"{}{tail}\";\n{keyword} WHOLE = \"{}{tail}\";\n{keyword} EXACT = \"{}\";\n{keyword} SHORT = \"{}\";\n",
        "y".repeat(98),
        "z".repeat(97),
        "w".repeat(98),
        "v".repeat(97),
    )
}

#[test]
fn a_typescript_constant_s_signature_stops_before_a_pair_the_cut_would_split_and_is_marked_cut() {
    check("cut.ts", &source("export const"), Language::TypeScript);
}

#[test]
fn a_dart_constant_s_signature_stops_before_a_pair_the_cut_would_split_and_is_marked_cut() {
    check("cut.dart", &source("const"), Language::Dart);
}
