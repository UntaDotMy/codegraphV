//! JavaScript's string, number and regular-expression semantics, for the ports of the agent-eval
//! scripts (`scripts/agent-eval/*.mjs`): their printed reports must match Node's byte for byte.
//!
//! Lengths and slices count UTF-16 code units, as `String.prototype.length` does. Numbers print as
//! `Number.prototype.toString`, `toFixed` and `toLocaleString('en-US')` print them. Regular
//! expressions are PCRE2 with UTF on and Unicode properties off, so `\w`, `\d` and `\b` are ASCII
//! as in a JavaScript regex without the `u` flag; JavaScript's `\s`, multiline `^` and `$`, and
//! non-multiline `$` are written out with the constants below.

use pcre2::bytes::{Captures, Regex, RegexBuilder};
use serde_json::Value;

/// The characters JavaScript's `\s` matches (and `trim` removes): ASCII whitespace, the Unicode
/// space separators, the line and paragraph separators and U+FEFF; not U+0085, which Unicode's
/// White_Space and so Rust's `char::is_whitespace` include.
pub const SPACE: &str =
    r"[\t\n\x{0B}\f\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
/// JavaScript's `\S`.
pub const NOT_SPACE: &str =
    r"[^\t\n\x{0B}\f\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
/// Where `^` matches under JavaScript's `m` flag: the start, or after `\n`, `\r`, U+2028 or U+2029.
pub const LINE_START: &str = r"(?:\A|(?<=[\n\r\x{2028}\x{2029}]))";
/// Where `$` matches under JavaScript's `m` flag: the end, or before a line terminator.
pub const LINE_END: &str = r"(?=[\n\r\x{2028}\x{2029}]|\z)";
/// JavaScript's `.` without the `s` flag: anything but a line terminator.
pub const DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

/// A JavaScript-style regular expression, written in PCRE2 syntax with the constants above.
pub fn regex(pattern: &str) -> Regex {
    RegexBuilder::new()
        .utf(true)
        .build(pattern)
        .unwrap_or_else(|e| panic!("{pattern}: {e}"))
}

// A match error (a match or depth limit) panics: read as "no match" it would print a wrong figure,
// and pcre2's match iterator returns the same error again without advancing.
fn failed(re: &Regex, error: pcre2::Error) -> ! {
    panic!("{}: {error}", re.as_str())
}

/// `re.test(text)`.
pub fn test(re: &Regex, text: &str) -> bool {
    re.is_match(text.as_bytes())
        .unwrap_or_else(|e| failed(re, e))
}

/// Every match of a global regex, in order (`text.matchAll(re)`).
pub fn captures<'t>(re: &Regex, text: &'t str) -> Vec<Captures<'t>> {
    re.captures_iter(text.as_bytes())
        .map(|m| m.unwrap_or_else(|e| failed(re, e)))
        .collect()
}

/// The first match (`re.exec(text)` without the `g` flag).
pub fn first<'t>(re: &Regex, text: &'t str) -> Option<Captures<'t>> {
    re.captures(text.as_bytes())
        .unwrap_or_else(|e| failed(re, e))
}

/// Group `i` of a match, or "" when it did not take part.
pub fn group<'t>(caps: &Captures<'t>, i: usize) -> &'t str {
    caps.get(i)
        .map(|m| std::str::from_utf8(m.as_bytes()).expect("a UTF-mode match ends on a char"))
        .unwrap_or("")
}

/// `s.length`.
pub fn len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// `s.slice(0, n)`. A cut through a surrogate pair leaves a lone surrogate, which Node prints as
/// U+FFFD; so does this.
pub fn head(s: &str, n: usize) -> String {
    let units: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&units)
}

/// `s.padStart(n)`.
pub fn pad_start(s: &str, n: usize) -> String {
    format!("{}{s}", " ".repeat(n.saturating_sub(len(s))))
}

/// `s.padEnd(n)`.
pub fn pad_end(s: &str, n: usize) -> String {
    format!("{s}{}", " ".repeat(n.saturating_sub(len(s))))
}

/// Is `c` one of the characters JavaScript's `\s` matches?
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0B}'
            | '\u{0C}'
            | '\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `s.trim()`.
pub fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `Math.round(x)`: halves round up, toward +∞.
pub fn round(x: f64) -> f64 {
    let floor = x.floor();
    if x - floor >= 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// `String(x)` for a number.
pub fn number(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if x == 0.0 {
        return "0".into();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    // Shortest round-trip digits and the decimal exponent: x = 0.d1d2…dk × 10^n.
    let exp = format!("{:e}", x.abs());
    let (mantissa, e) = exp.split_once('e').expect("LowerExp writes an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i64;
    let n = e.parse::<i64>().expect("an integer exponent") + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let e = if e >= 0 {
            format!("+{e}")
        } else {
            e.to_string()
        };
        if k == 1 {
            format!("{digits}e{e}")
        } else {
            format!("{}.{}e{e}", &digits[..1], &digits[1..])
        }
    };
    format!("{sign}{body}")
}

/// `x.toFixed(digits)`: rounds the exact binary value, an exact half away from zero (Rust's
/// `{:.N}` rounds an exact half to even).
pub fn to_fixed(x: f64, digits: usize) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.abs() >= 1e21 {
        return number(x);
    }
    // Every f64 is a binary fraction with at most 1,074 decimal places, so this is exact.
    let exact = format!("{:.1100}", x.abs());
    let (int, frac) = exact.split_once('.').expect("a fixed-point format");
    let mut kept: Vec<u8> = int.bytes().chain(frac.bytes().take(digits)).collect();
    if frac.as_bytes()[digits] >= b'5' {
        let mut i = kept.len();
        loop {
            if i == 0 {
                kept.insert(0, b'1');
                break;
            }
            i -= 1;
            if kept[i] == b'9' {
                kept[i] = b'0';
            } else {
                kept[i] += 1;
                break;
            }
        }
    }
    let point = kept.len() - digits;
    let text = String::from_utf8(kept).expect("ASCII digits");
    let sign = if x < 0.0 { "-" } else { "" };
    if digits == 0 {
        format!("{sign}{text}")
    } else {
        format!("{sign}{}.{}", &text[..point], &text[point..])
    }
}

/// `x.toLocaleString('en-US')`: thousands separated by commas, at most three decimals.
pub fn locale(x: f64) -> String {
    if !x.is_finite() {
        return number(x);
    }
    let fixed = to_fixed(x, 3);
    let (sign, fixed) = match fixed.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", fixed.as_str()),
    };
    let (int, frac) = fixed.split_once('.').expect("three decimals");
    let frac = frac.trim_end_matches('0');
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(c);
    }
    let sign = if grouped == "0" && frac.is_empty() { "" } else { sign };
    if frac.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{frac}")
    }
}

/// `JSON.stringify(s)` for a string.
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `JSON.stringify(v)` for a value `JSON.parse` produced. Object keys come out in serde_json's
/// order, not the source's; every caller here only measures the length, which the order does not
/// change.
pub fn stringify(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n
            .as_f64()
            .filter(|x| x.is_finite())
            .map(number)
            .unwrap_or_else(|| "null".into()),
        Value::String(s) => quote(s),
        Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(stringify).collect();
            format!("[{}]", inner.join(","))
        }
        Value::Object(map) => {
            let inner: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}:{}", quote(k), stringify(v)))
                .collect();
            format!("{{{}}}", inner.join(","))
        }
    }
}

/// `String(v)`, with `None` for `undefined`.
pub fn string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => number(n.as_f64().unwrap_or(f64::NAN)),
        Some(Value::String(s)) => s.clone(),
        // `Array.prototype.join` writes null and undefined as "".
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                item => string(Some(item)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// `v ?? fallback`: `None` and `null` are nullish.
pub fn nullish(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| !v.is_null())
}

/// Is `v` truthy?
pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// `v || 0` for a number field.
pub fn number_or_zero(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// `v.length` of a string field read as `(v || '')`: 0 when absent or not a string.
pub fn text_len(v: Option<&Value>) -> usize {
    v.and_then(Value::as_str).map(len).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_and_slices_count_utf16_units() {
        assert_eq!(len("a→😀"), 4);
        assert_eq!(head("a😀b", 2), "a\u{FFFD}");
        assert_eq!(head("a😀b", 3), "a😀");
        assert_eq!(pad_start("😀", 4), "  😀");
        assert_eq!(pad_end("→", 3), "→  ");
    }

    #[test]
    fn to_fixed_rounds_an_exact_half_away_from_zero() {
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(0.0625, 3), "0.063");
        assert_eq!(to_fixed(0.125, 2), "0.13");
        // 1.005 is below its decimal spelling in binary, so it rounds down.
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(9.95, 1), "9.9");
        assert_eq!(to_fixed(99.96, 1), "100.0");
        assert_eq!(to_fixed(-0.04, 1), "-0.0");
        assert_eq!(to_fixed(-0.0, 1), "0.0");
        assert_eq!(to_fixed(40.0, 1), "40.0");
    }

    #[test]
    fn math_round_takes_halves_up() {
        assert_eq!(round(2.5), 3.0);
        assert_eq!(round(-2.5), -2.0);
        assert_eq!(round(0.49999999999999994), 0.0);
    }

    #[test]
    fn numbers_print_as_javascript_prints_them() {
        assert_eq!(number(1.0), "1");
        assert_eq!(number(0.1), "0.1");
        assert_eq!(number(-12.5), "-12.5");
        assert_eq!(number(1e21), "1e+21");
        assert_eq!(number(1.5e-7), "1.5e-7");
        assert_eq!(number(0.000001), "0.000001");
        assert_eq!(number(123456789012.0), "123456789012");
    }

    #[test]
    fn locale_groups_thousands() {
        assert_eq!(locale(0.0), "0");
        assert_eq!(locale(999.0), "999");
        assert_eq!(locale(1000.0), "1,000");
        assert_eq!(locale(1234567.0), "1,234,567");
        assert_eq!(locale(-4500.0), "-4,500");
        assert_eq!(locale(1234.5678), "1,234.568");
    }

    #[test]
    fn stringify_writes_integers_without_a_fraction() {
        let v: Value = serde_json::from_str(r#"{"a":1.0,"b":"x\"\u0001"}"#).unwrap();
        assert_eq!(stringify(&v), r#"{"a":1,"b":"x\"\u0001"}"#);
    }

    #[test]
    fn javascript_space_includes_bom_and_excludes_nel() {
        let re = regex(&format!(r"\A{SPACE}\z"));
        assert!(test(&re, "\u{FEFF}"));
        assert!(test(&re, "\u{A0}"));
        assert!(!test(&re, "\u{85}"));
        assert!(is_space('\u{FEFF}') && !is_space('\u{85}'));
        assert_eq!(trim("\u{FEFF} x \u{85}"), "x \u{85}");
    }

    #[test]
    fn word_classes_and_boundaries_are_ascii() {
        assert!(!test(&regex(r"\A\w\z"), "é"));
        assert!(!test(&regex(r"\A\d\z"), "٣"));
        // `\b` sees no word character on either side of "é".
        assert!(!test(&regex(r"\bé"), "é"));
    }

    #[test]
    fn z_ends_the_text_where_pcre_dollar_would_stop_before_a_final_newline() {
        assert!(test(&regex(r"a$"), "a\n"));
        assert!(!test(&regex(r"a\z"), "a\n"));
    }

    #[test]
    fn multiline_anchors_stop_at_every_javascript_line_terminator() {
        let re = regex(&format!(r"{LINE_START}x{LINE_END}"));
        for text in ["a\nx", "a\rx", "a\u{2028}x", "a\u{2029}x", "x\rb", "x\u{2028}b"] {
            assert!(test(&re, text), "{text:?}");
        }
        assert!(!test(&re, "a\u{85}x"));
        assert!(!test(&re, "ax"));
    }
}
