//! PHP's `preParse` (php.ts `phpBraceOffsetsAsBrackets`): a pre-8.0 string offset written with
//! braces read as the bracket one the grammar knows. Runs on the ASCII shadow, so a byte is a
//! UTF-16 unit and offsets are kept.

/// A PHP source's code, with inline HTML, comments, string contents and heredoc bodies turned to
/// spaces (newlines kept), offsets unchanged: what is left outside `<?php … ?>`, quotes and
/// comments is code.
fn php_code_only(source: &str) -> Vec<u8> {
    let src = source.as_bytes();
    let n = src.len();
    let mut out = src.to_vec();
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for b in out.iter_mut().take(to.min(n)).skip(from) {
            if *b != b'\n' && *b != b'\r' {
                *b = b' ';
            }
        }
    };
    let at = |k: usize| src.get(k).copied().unwrap_or(0);
    let mut i = 0;
    let mut in_php = false;
    while i < n {
        if !in_php {
            let open = source[i..].find("<?").map(|k| i + k);
            blank(&mut out, i, open.unwrap_or(n));
            let Some(open) = open else { break };
            in_php = true;
            i = open + 2;
            continue;
        }
        let c = src[i];
        if c == b'?' && at(i + 1) == b'>' {
            in_php = false;
            i += 2;
        } else if (c == b'/' && at(i + 1) == b'/') || (c == b'#' && at(i + 1) != b'[') {
            let mut j = i;
            while j < n && src[j] != b'\n' && !(src[j] == b'?' && at(j + 1) == b'>') {
                j += 1;
            }
            blank(&mut out, i, j);
            i = j;
        } else if c == b'/' && at(i + 1) == b'*' {
            let j = source[i + 2..].find("*/").map_or(n, |k| i + 2 + k + 2);
            blank(&mut out, i, j);
            i = j;
        } else if c == b'\'' || c == b'"' || c == b'`' {
            let mut j = i + 1;
            while j < n && src[j] != c {
                j += if src[j] == b'\\' { 2 } else { 1 };
            }
            blank(&mut out, i + 1, j.min(n));
            i = j + 1;
        } else if c == b'<' && src[i..].starts_with(b"<<<") {
            match heredoc_end(source, i) {
                Some(j) => {
                    blank(&mut out, i, j);
                    i = j;
                }
                None => i += 3,
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Where the heredoc or nowdoc that opens at `i` ends: past its closing label, or the end of the
/// source when none closes it. None when `<<<` opens no heredoc
/// (`^<<<[ \t]*(["']?)([A-Za-z_]\w*)\1\r?\n` over the next 200 units).
fn heredoc_end(source: &str, i: usize) -> Option<usize> {
    let head = &source.as_bytes()[i..(i + 200).min(source.len())];
    let mut k = 3;
    while k < head.len() && (head[k] == b' ' || head[k] == b'\t') {
        k += 1;
    }
    let quote = head.get(k).copied().filter(|q| *q == b'"' || *q == b'\'');
    if quote.is_some() {
        k += 1;
    }
    let label_start = k;
    if !head.get(k).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        return None;
    }
    while head.get(k).is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_') {
        k += 1;
    }
    let label = &source[i + label_start..i + k];
    if let Some(q) = quote {
        if head.get(k) != Some(&q) {
            return None;
        }
        k += 1;
    }
    if head.get(k) == Some(&b'\r') {
        k += 1;
    }
    if head.get(k) != Some(&b'\n') {
        return None;
    }
    let body_start = i + k + 1;
    // `^[ \t]*<label>\b`, multiline, from the body's start.
    let body = &source[body_start..];
    let mut line_start = 0;
    loop {
        let rest = &body[line_start..];
        let indent = rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let after = &rest[indent..];
        if after.starts_with(label) && !after[label.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
            return Some(body_start + line_start + indent + label.len());
        }
        match rest.find('\n') {
            Some(nl) => line_start += nl + 1,
            None => return Some(source.len()),
        }
    }
}

/// PHP before 8.0 also wrote a string offset with braces, `$code{0}` or `$this->name{0}`. The
/// grammar knows only brackets, and its recovery could drop the whole function around such an
/// offset (upstream #3299). Outside strings, comments and heredocs, braces right after a variable or
/// a property name can be nothing else, so they become brackets here, offsets kept. `${x}`, `{$x}`
/// and `$obj->{$name}` don't match.
pub(crate) fn php_brace_offsets_as_brackets(source: &str) -> String {
    let offset = codegraph_jsre::re!(r"(?:\$|->)[A-Za-z_]\w*\{", "g");
    if !offset.is_match(source) {
        return source.to_string();
    }
    let code = php_code_only(source);
    let code_text = String::from_utf8_lossy(&code);
    let mut out: Option<Vec<u8>> = None;
    for caps in offset.captures_iter(&code_text) {
        let Some(m) = caps.get(0) else { continue };
        let open = m.end() - 1;
        let mut depth = 0usize;
        let mut close = None;
        for (k, b) in code.iter().enumerate().skip(open) {
            if *b == b'{' {
                depth += 1;
            } else if *b == b'}' {
                depth -= 1;
                if depth == 0 {
                    close = Some(k);
                    break;
                }
            }
        }
        let Some(close) = close else { continue };
        let bytes = out.get_or_insert_with(|| source.as_bytes().to_vec());
        bytes[open] = b'[';
        bytes[close] = b']';
    }
    match out {
        // Only ASCII braces were swapped for ASCII brackets: still UTF-8.
        Some(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| source.to_string()),
        None => source.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_brace_offsets_as_brackets_outside_strings_comments_and_heredocs() {
        let src = "<?php\nfunction f($code) { return $code{0} . $this->name{1}; }\n// $x{0}\n$s = '$y{0}';\n$h = <<<EOT\n$z{0}\nEOT;\n${a}; {$b}; $o->{$n};\n";
        let want = "<?php\nfunction f($code) { return $code[0] . $this->name[1]; }\n// $x{0}\n$s = '$y{0}';\n$h = <<<EOT\n$z{0}\nEOT;\n${a}; {$b}; $o->{$n};\n";
        assert_eq!(php_brace_offsets_as_brackets(src), want);
    }

    #[test]
    fn leaves_a_source_without_brace_offsets_alone() {
        let src = "<?php\nfunction f() { return [1]; }\n";
        assert_eq!(php_brace_offsets_as_brackets(src), src);
    }
}
