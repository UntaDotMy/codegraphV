//! React Native's `.m` shim for a module written in Swift, made readable (upstream
//! `objc-rn-extern.ts`, f84c70ad, #3506).
//!
//! A Swift class reaches JavaScript through a few lines of Objective-C that are all macros:
//!
//! ```text
//! @interface RCT_EXTERN_MODULE(CaptureView, RCTEventEmitter)
//! RCT_EXTERN_METHOD(start:(NSString *)name resolver:(RCTPromiseResolveBlock)resolve)
//! RCT_EXPORT_VIEW_PROPERTY(isActive, BOOL);
//! + (BOOL)requiresMainQueueSetup { return NO; }
//! @end
//! ```
//!
//! `RCT_EXTERN_MODULE(Name, Super)` expands to an interface for `Name`, closed at once, and then
//! `@implementation Name (RCTExternModule)`: what follows, up to `@end`, is the body of an
//! implementation. The grammar sees none of that. It reads an interface named `RCT_EXTERN_MODULE`
//! and then lines it cannot parse, and recovers from them: the class was named for the macro, a
//! method written after the macros came out as a function on the first macro's line or not at all,
//! and nothing in its body was read. The recovery also takes the square of the lines it recovers
//! from, inside the parser: thirty-two thousand `RCT_EXTERN_METHOD` lines ran out the parse budget
//! and left the file with nothing.
//!
//! So the parser is given what the macros mean, at the same length, every line and column where it
//! was:
//!
//! - The head becomes `@implementation` and the native class's name, which is the second argument
//!   of `RCT_EXTERN_REMAP_MODULE(jsName, Name, Super)`. The name stays where it is written.
//! - Each of React Native's macros in the body that has no body of its own (`RCT_EXTERN_METHOD(…)`,
//!   `RCT_EXPORT_VIEW_PROPERTY(…)`, with the `;` some files end it with) is blanked. They declare
//!   nothing the tree could show: the Swift method a macro exposes is found from the file's text by
//!   the React Native bridge, which reads the file as written.
//! - A macro followed by `{` (`RCT_CUSTOM_VIEW_PROPERTY(…) { … }`) is left as in any other
//!   implementation, and so is everything else: a method, and whatever its body calls.
//!
//! Comments and strings are stepped over, so a head or a macro that is only mentioned is not one. A
//! shim that does not close (`@end`), or whose head does not name a class, is left as written.
//!
//! It runs on the shadow (`shadow.rs`): a byte is a UTF-16 unit, and every delimiter it reads is
//! ASCII.

fn is_name(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// ECMAScript's `\s` on the shadow (where a non-ASCII space is `\x0B`).
fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C)
}

fn find(s: &[u8], from: usize, pat: &[u8]) -> Option<usize> {
    s.get(from..)?.windows(pat.len()).position(|w| w == pat).map(|p| from + p)
}

/// Where the comment, string or character literal that starts at `at` ends (the index after it),
/// or `at` when none starts there. A literal ends with its line when it is not closed on it.
fn skip_comment_or_literal(s: &[u8], at: usize) -> usize {
    match s[at] {
        b'/' => match s.get(at + 1) {
            Some(b'/') => find(s, at, b"\n").unwrap_or(s.len()),
            Some(b'*') => find(s, at + 2, b"*/").map_or(s.len(), |end| end + 2),
            _ => at,
        },
        quote @ (b'"' | b'\'') => {
            let mut i = at + 1;
            while i < s.len() {
                let d = s[i];
                if d == b'\\' {
                    i += 1;
                } else if d == quote {
                    return i + 1;
                } else if d == b'\n' {
                    return i;
                }
                i += 1;
            }
            s.len()
        }
        _ => at,
    }
}

/// The index of the `)` that closes the `(` at `open`.
fn closing_paren(s: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut i = open;
    while i < s.len() {
        let past = skip_comment_or_literal(s, i);
        if past > i {
            i = past;
            continue;
        }
        match s[i] {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// `@interface RCT_EXTERN_MODULE(` or `@interface RCT_EXTERN_REMAP_MODULE(` at `at`: its length,
/// and whether it is the remap form.
fn shim_head(s: &[u8], at: usize) -> Option<(usize, bool)> {
    let rest = s[at..].strip_prefix(b"@interface")?;
    let gap = rest.iter().take_while(|&&c| c == b' ' || c == b'\t').count();
    if gap == 0 {
        return None;
    }
    let rest = rest[gap..].strip_prefix(b"RCT_EXTERN_")?;
    let (remap, rest) = match rest.strip_prefix(b"REMAP_") {
        Some(rest) => (true, rest),
        None => (false, rest),
    };
    let rest = rest.strip_prefix(b"MODULE")?;
    let space = rest.iter().take_while(|&&c| is_space(c)).count();
    if rest.get(space) != Some(&b'(') {
        return None;
    }
    let remap_len = if remap { "REMAP_".len() } else { 0 };
    Some(("@interface".len() + gap + "RCT_EXTERN_".len() + remap_len + "MODULE".len() + space + 1, remap))
}

/// Where the native class's name is written among a shim head's arguments, `s[from..to]`: the
/// first of `RCT_EXTERN_MODULE(Name, Super)`, the second of `RCT_EXTERN_REMAP_MODULE(jsName, Name,
/// Super)`. None when what is there is not a name.
fn class_name_span(s: &[u8], from: usize, to: usize, remap: bool) -> Option<(usize, usize)> {
    let mut start = from;
    if remap {
        start = from + s[from..to].iter().position(|&c| c == b',')? + 1;
    }
    while start < to && is_space(s[start]) {
        start += 1;
    }
    let mut end = start;
    while end < to && is_name(s[end]) {
        end += 1;
    }
    if end == start || s[start].is_ascii_digit() {
        return None;
    }
    // Then the next argument, or the head's end.
    let mut after = end;
    while after < to && is_space(s[after]) {
        after += 1;
    }
    (after == to || s[after] == b',').then_some((start, end))
}

/// One of React Native's macros: `RCT_EXTERN_METHOD`, `_RCT_EXTERN_REMAP_METHOD`,
/// `RCT_EXPORT_VIEW_PROPERTY` (`^_?RCT_[A-Z0-9_]+$`).
fn is_rn_macro(word: &[u8]) -> bool {
    let word = word.strip_prefix(b"_").unwrap_or(word);
    word.len() > 4 && word.starts_with(b"RCT_") && word[4..].iter().all(|&c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

/// The spans to blank in a shim's body, which starts at `from`: each bodiless macro of React
/// Native's that stands among the body's declarations. One written inside a method's braces is
/// part of that method's code and stays. Returns where the body's `@end` is; None when it has none
/// or a macro's parentheses do not close.
fn scan_shim_body(s: &[u8], from: usize, spans: &mut Vec<(usize, usize)>) -> Option<usize> {
    let mut braces = 0usize;
    let mut i = from;
    while i < s.len() {
        let past = skip_comment_or_literal(s, i);
        if past > i {
            i = past;
            continue;
        }
        let c = s[i];
        if c == b'@' {
            if s[i..].starts_with(b"@end") && !s.get(i + 4).is_some_and(|&c| is_name(c)) {
                return Some(i);
            }
            i += 1;
            continue;
        }
        if c == b'{' || c == b'}' {
            braces = if c == b'{' { braces + 1 } else { braces.saturating_sub(1) };
            i += 1;
            continue;
        }
        if !is_name(c) {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        while end < s.len() && is_name(s[end]) {
            end += 1;
        }
        if braces > 0 || (c != b'_' && c != b'R') {
            // Inside a method, or not `_…` or `R…`: no macro of React Native's to blank.
            i = end;
            continue;
        }
        let mut open = end;
        while open < s.len() && (s[open] == b' ' || s[open] == b'\t') {
            open += 1;
        }
        if s.get(open) != Some(&b'(') || !is_rn_macro(&s[i..end]) {
            i = end;
            continue;
        }
        let close = closing_paren(s, open)?;
        // What follows the invocation: a body (leave the macro), a `;` (its own), or the next thing.
        let mut after = close + 1;
        while after < s.len() && is_space(s[after]) {
            after += 1;
        }
        if s.get(after) == Some(&b'{') {
            i = close + 1;
            continue;
        }
        let mut stop = close + 1;
        while stop < s.len() && (s[stop] == b' ' || s[stop] == b'\t') {
            stop += 1;
        }
        stop = if s.get(stop) == Some(&b';') { stop + 1 } else { close + 1 };
        spans.push((i, stop));
        i = stop;
    }
    None
}

/// `text` with everything but its line ends blanked, appended to `out`.
fn push_blanked(out: &mut Vec<u8>, text: &[u8]) {
    out.extend(text.iter().map(|&c| if c == b'\n' || c == b'\r' { c } else { b' ' }));
}

/// `source` with each React Native extern shim rewritten as the implementation its macros expand
/// to (see the module comment). The same length, with every line end where it was; `source` itself
/// when it holds no shim.
pub(crate) fn rewrite_rct_extern_shims(source: &str) -> String {
    if !source.contains("RCT_EXTERN_") {
        return source.to_string();
    }
    let s = source.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut done = 0;
    let mut changed = false;
    let mut i = 0;
    while i < s.len() {
        let past = skip_comment_or_literal(s, i);
        if past > i {
            i = past;
            continue;
        }
        if s[i] != b'@' {
            i += 1;
            continue;
        }
        let Some((head_len, remap)) = shim_head(s, i) else {
            i += 1;
            continue;
        };
        let open = i + head_len - 1;
        let close = closing_paren(s, open);
        let name = close.and_then(|close| class_name_span(s, open + 1, close, remap));
        let mut spans = Vec::new();
        let end = match (name, close) {
            (Some(_), Some(close)) => scan_shim_body(s, close + 1, &mut spans),
            _ => None,
        };
        let (Some((name_start, name_end)), Some(close), Some(end)) = (name, close, end) else {
            i += head_len;
            continue;
        };
        // `@implementation` is shorter than the least a head has before its name.
        out.extend_from_slice(&s[done..i]);
        out.extend_from_slice(b"@implementation");
        push_blanked(&mut out, &s[i + "@implementation".len()..name_start]);
        out.extend_from_slice(&s[name_start..name_end]);
        push_blanked(&mut out, &s[name_end..=close]);
        done = close + 1;
        for (from, to) in spans {
            out.extend_from_slice(&s[done..from]);
            push_blanked(&mut out, &s[from..to]);
            done = to;
        }
        changed = true;
        i = end + "@end".len();
    }
    if !changed {
        return source.to_string();
    }
    out.extend_from_slice(&s[done..]);
    String::from_utf8(out).unwrap_or_else(|_| source.to_string())
}

#[cfg(test)]
mod tests {
    //! Upstream's `the rewrite of a React Native extern shim` cases (`objc-rn-extern-shims.test.ts`).
    use super::rewrite_rct_extern_shims as rewrite;

    const MODULE_SHIM: &str = "#import <React/RCTBridgeModule.h>\n#import <React/RCTEventEmitter.h>\n\n@interface RCT_EXTERN_MODULE(CaptureView, RCTEventEmitter)\n\nRCT_EXTERN_METHOD(start:(NSString *)name\n                  resolver:(RCTPromiseResolveBlock)resolve\n                  rejecter:(RCTPromiseRejectBlock)reject)\nRCT_EXTERN_METHOD(stop)\nRCT_EXTERN__BLOCKING_SYNCHRONOUS_METHOD(getValue)\nRCT_EXTERN_METHOD(configure:(NSDictionary *)options);\n\n+ (BOOL)requiresMainQueueSetup\n{\n  return NO;\n}\n\n@end\n";

    const VIEW_MANAGER_SHIM: &str = "#import <React/RCTViewManager.h>\n\n@interface RCT_EXTERN_REMAP_MODULE (CameraView, CameraViewManager, RCTViewManager)\n\n// Module Functions\nRCT_EXTERN_METHOD(getCameraPermissionStatus : (RCTPromiseResolveBlock)resolve reject : (RCTPromiseRejectBlock)reject);\n\n// Camera View Properties\nRCT_EXPORT_VIEW_PROPERTY(isActive, BOOL);\nRCT_EXPORT_VIEW_PROPERTY(onError, RCTDirectEventBlock);\nRCT_REMAP_VIEW_PROPERTY(zoom, zoomFactor, NSNumber)\n\nRCT_EXTERN_METHOD(startRecording : (nonnull NSNumber*)node options : (NSDictionary*)options);\n\n@end\n";

    /// Everything but line ends, as the rewrite blanks it.
    fn blank(text: &str) -> String {
        text.chars().map(|c| if c == '\n' || c == '\r' { c } else { ' ' }).collect()
    }

    fn lines(text: &str) -> Vec<String> {
        text.split('\n').map(str::to_string).collect()
    }

    fn words(line: &str) -> Vec<&str> {
        line.split_whitespace().collect()
    }

    #[test]
    fn writes_the_head_as_the_implementation_of_the_class_the_name_where_it_stood() {
        let out = lines(&rewrite(MODULE_SHIM));
        let head = "@interface RCT_EXTERN_MODULE(CaptureView, RCTEventEmitter)";
        let at = head.find("CaptureView").unwrap();
        let expected = format!("@implementation{}CaptureView{}", " ".repeat(at - "@implementation".len()), " ".repeat(", RCTEventEmitter)".len()));
        assert_eq!(out[3], expected);
        assert_eq!(out[3].find("CaptureView"), Some(at));
    }

    #[test]
    fn blanks_each_bodiless_macro_under_it_with_its_own_semicolon_and_nothing_else() {
        let before = lines(MODULE_SHIM);
        let after = lines(&rewrite(MODULE_SHIM));
        assert_eq!(after.len(), before.len());
        for i in [5, 6, 7, 8, 9, 10] {
            assert_eq!(after[i], blank(&before[i]), "line {}", i + 1);
        }
        for i in [0, 1, 2, 4, 11, 12, 13, 14, 15, 16, 17] {
            assert_eq!(after[i], before[i], "line {}", i + 1);
        }
    }

    #[test]
    fn names_the_native_class_of_a_remapped_module_its_second_argument_and_blanks_view_properties_too() {
        let before = lines(VIEW_MANAGER_SHIM);
        let after = lines(&rewrite(VIEW_MANAGER_SHIM));
        assert_eq!(words(&after[2]), ["@implementation", "CameraViewManager"]);
        assert_eq!(after[2].find("CameraViewManager"), before[2].find("CameraViewManager"));
        for i in [5, 8, 9, 10, 12] {
            assert_eq!(after[i], blank(&before[i]), "line {}", i + 1);
        }
        // Comments stay: they are what documents the lines under them.
        assert_eq!(after[4], "// Module Functions");
        assert_eq!(after[7], "// Camera View Properties");
        assert_eq!(after[14], "@end");
    }

    #[test]
    fn keeps_the_length_and_every_line_end() {
        let mixed = format!(
            "{MODULE_SHIM}\n{VIEW_MANAGER_SHIM}\n@implementation Other\nRCT_EXPORT_MODULE()\nRCT_EXPORT_VIEW_PROPERTY(color, UIColor)\n- (void)run {{ }}\n@end\n"
        );
        for (what, source) in [("a module shim", MODULE_SHIM.to_string()), ("a view manager shim", VIEW_MANAGER_SHIM.to_string()), ("two shims and an ordinary implementation", mixed)] {
            for crlf in [false, true] {
                let text = if crlf { source.replace('\n', "\r\n") } else { source.clone() };
                let out = rewrite(&text);
                assert_ne!(out, text, "{what} crlf={crlf}");
                assert_eq!(out.len(), text.len(), "{what} crlf={crlf}");
                for (i, (a, b)) in text.bytes().zip(out.bytes()).enumerate() {
                    if a == b'\n' || a == b'\r' {
                        assert_eq!(b, a, "{what} crlf={crlf} offset {i}");
                    }
                }
                assert!(!out.contains("RCT_EXTERN_"), "{what} crlf={crlf}");
            }
        }
    }

    #[test]
    fn leaves_alone_what_follows_the_shim_an_ordinary_implementation_and_its_macros() {
        let ordinary = "@implementation Other\nRCT_EXPORT_MODULE()\nRCT_EXPORT_VIEW_PROPERTY(color, UIColor)\nRCT_EXTERN_METHOD(odd)\n- (void)run { }\n@end\n";
        assert!(rewrite(&format!("{MODULE_SHIM}\n{ordinary}")).ends_with(ordinary));
    }

    #[test]
    fn leaves_a_macro_that_has_a_body_and_reads_on_to_the_end_after_it() {
        let source = "@interface RCT_EXTERN_MODULE(Box, RCTViewManager)\nRCT_CUSTOM_VIEW_PROPERTY(color, UIColor, BoxView)\n{\n  view.color = json;\n}\nRCT_EXTERN_METHOD(open)\n@end\n";
        let after = lines(&rewrite(source));
        assert_eq!(after[1], "RCT_CUSTOM_VIEW_PROPERTY(color, UIColor, BoxView)");
        assert_eq!(after[5], blank("RCT_EXTERN_METHOD(open)"));
        assert_eq!(after[6], "@end");
    }

    #[test]
    fn leaves_a_macro_written_inside_a_method_it_is_that_methods_code() {
        let source = "@interface RCT_EXTERN_MODULE(Timer, NSObject)\nRCT_EXTERN_METHOD(tick)\n- (NSNumber *)elapsed\n{\n  RCT_PROFILE_BEGIN_EVENT(0, @\"elapsed\", nil);\n  return RCT_IS_READY(self) ? @1 : @0;\n}\nRCT_EXTERN_METHOD(tock)\n@end\n";
        let before = lines(source);
        let after = lines(&rewrite(source));
        for i in [2, 3, 4, 5, 6, 8] {
            assert_eq!(after[i], before[i], "line {}", i + 1);
        }
        for i in [1, 7] {
            assert_eq!(after[i], blank(&before[i]), "line {}", i + 1);
        }
    }

    #[test]
    fn steps_over_comments_and_strings_a_macro_or_an_end_only_mentioned_is_not_one() {
        let source = "@interface RCT_EXTERN_MODULE(Notes, NSObject)\n// RCT_EXTERN_METHOD(old:(NSString *)x) was removed; @end is further down\n/* RCT_EXTERN_METHOD(older)\n   @end */\nRCT_EXTERN_METHOD(current)\n- (NSString *)label { return @\"RCT_EXTERN_METHOD(text) @end\"; }\n@end\n";
        let before = lines(source);
        let after = lines(&rewrite(source));
        for i in [1, 2, 3, 5, 6] {
            assert_eq!(after[i], before[i], "line {}", i + 1);
        }
        assert_eq!(after[4], blank(&before[4]));
    }

    #[test]
    fn returns_the_source_itself_when_there_is_no_shim_to_rewrite() {
        for source in [
            "",
            "@interface Plain : NSObject\n- (void)run;\n@end\n",
            // The macros with no extern module around them.
            "@implementation Plain\nRCT_EXPORT_MODULE()\nRCT_EXTERN_METHOD(odd)\n- (void)run { }\n@end\n",
            // Only mentioned.
            "// @interface RCT_EXTERN_MODULE(Foo, NSObject)\n@interface Foo : NSObject\n@end\n",
            "/* @interface RCT_EXTERN_MODULE(Foo, NSObject)\nRCT_EXTERN_METHOD(x)\n@end */\n",
            "NSString *doc = @\"@interface RCT_EXTERN_MODULE(Foo, NSObject) @end\";\n",
            // Not closed, not named, or with a macro that does not close.
            "@interface RCT_EXTERN_MODULE(Foo, NSObject)\nRCT_EXTERN_METHOD(x)\n",
            "@interface RCT_EXTERN_MODULE()\nRCT_EXTERN_METHOD(x)\n@end\n",
            "@interface RCT_EXTERN_MODULE(1Foo, NSObject)\n@end\n",
            "@interface RCT_EXTERN_REMAP_MODULE(OnlyOne)\n@end\n",
            "@interface RCT_EXTERN_MODULE(Foo, NSObject)\nRCT_EXTERN_METHOD(x:(NSString *)y\n@end\n",
            "@interface RCT_EXTERN_MODULE(Foo, NSObject\n@end\n",
        ] {
            assert_eq!(rewrite(source), source, "{source:?}");
        }
    }

    #[test]
    fn reads_a_head_written_over_two_lines_and_a_remapped_module_with_no_javascript_name() {
        let two_lines = "@interface RCT_EXTERN_MODULE(Wide,\n                             NSObject)\nRCT_EXTERN_METHOD(go)\n@end\n";
        let rewritten = lines(&rewrite(two_lines));
        let squeezed: Vec<String> = rewritten.iter().map(|l| words(l).join(" ")).collect();
        assert_eq!(squeezed, ["@implementation Wide", "", "", "@end", ""]);
        assert_eq!(rewritten[0].find("Wide"), two_lines.find("Wide"));
        assert_eq!(rewritten.iter().map(String::len).collect::<Vec<_>>(), lines(two_lines).iter().map(String::len).collect::<Vec<_>>());
        let unnamed = "@interface RCT_EXTERN_REMAP_MODULE(, Inner, NSObject)\n@end\n";
        assert_eq!(words(&lines(&rewrite(unnamed))[0]), ["@implementation", "Inner"]);
    }

    #[test]
    fn takes_the_time_of_the_file_not_of_its_square() {
        let body: String = (0..120_000).map(|i| format!("RCT_EXTERN_METHOD(thing{i}:(NSString *)name)\n")).collect();
        let big = format!("@interface RCT_EXTERN_MODULE(Big, NSObject)\n{body}@end\n");
        let started = std::time::Instant::now();
        let out = rewrite(&big);
        assert!(started.elapsed().as_millis() < 10_000);
        assert_eq!(out.len(), big.len());
        let out_lines = lines(&out);
        assert!(out_lines[1..out_lines.len() - 2].iter().all(|l| l.trim().is_empty()));
    }
}
