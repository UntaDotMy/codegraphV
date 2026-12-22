//! The `mcp add` line in Crush's `crushrc`, a Bash script Crush runs when it starts
//! (crush.charm.land/configuration/commands#mcp-add), fenced so that uninstall finds it again.
use crate::{Brand, CODEGRAPHV};

/// The markers around `brand`'s line, as shell comments. @param brand: whose line it is.
fn fence(brand: &Brand) -> (String, String) {
    let name = brand.server.to_ascii_uppercase();
    (format!("# {name}_START"), format!("# {name}_END"))
}

/// `text` as one shell word. @param text: a path or an argument.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The command that registers the server. @param executable: this program. @param args: its arguments.
fn command(executable: &str, args: &[String]) -> String {
    let args: String = args.iter().map(|arg| format!(" --args {arg}")).collect();
    format!("mcp add {} --command {}{args}", CODEGRAPHV.server, quoted(executable))
}

/// Whether `line` registers `server`. @param line: a line of the script. @param server: the server's name.
fn adds(line: &str, server: &str) -> bool {
    let mut words = line.split_whitespace();
    words.next() == Some("mcp")
        && words.next() == Some("add")
        && words.next().is_some_and(|word| word.trim_matches(['\'', '"']) == server)
}

/// Where the fenced lines are, the fence included. @param lines: the script. @param brand: whose fence.
fn fenced(lines: &[&str], brand: &Brand) -> Option<std::ops::Range<usize>> {
    let (start, end) = fence(brand);
    let first = lines.iter().position(|line| line.trim() == start)?;
    let last = lines[first..].iter().position(|line| line.trim() == end)?;
    Some(first..first + last + 1)
}

/// The end of the shell word `text` starts with. @param text: what follows `--command `.
fn word_end(text: &str) -> usize {
    let mut quote = None;
    let mut escaped = false;
    for (at, char) in text.char_indices() {
        match (quote, char) {
            _ if escaped => escaped = false,
            (None | Some('"'), '\\') => escaped = true,
            (Some(open), _) if open == char => quote = None,
            (None, '\'' | '"') => quote = Some(char),
            (None, _) if char.is_whitespace() => return at,
            _ => {}
        }
    }
    text.len()
}

/// `line` with this program as its command, every other option as the user left it.
/// @param line: a fenced line. @param executable: this program.
fn with_command(line: &str, executable: &str) -> Option<String> {
    let at = line.find("--command ")? + "--command ".len();
    let rest = &line[at..];
    Some(format!("{}{}{}", &line[..at], quoted(executable), &rest[word_end(rest)..]))
}

/// Whether the script registers `brand`'s server. @param text: the script. @param brand: whose server.
pub fn has_server(text: &str, brand: &Brand) -> bool {
    text.lines().any(|line| adds(line, brand.server))
}

/// The script with the server registered, or `None` when the user's own line already does that.
/// @param text: the script. @param executable: this program. @param args: its arguments.
pub fn install(text: &str, executable: &str, args: &[String]) -> Option<String> {
    let eol = crate::markers::line_break_of(text);
    let (start, end) = fence(&CODEGRAPHV);
    let lines: Vec<&str> = text.lines().collect();
    if let Some(block) = fenced(&lines, &CODEGRAPHV) {
        let inside = &lines[block.start + 1..block.end - 1];
        let kept = inside.iter().enumerate().find_map(|(at, line)| Some((at, with_command(line, executable)?)));
        let mut all: Vec<String> = lines[..=block.start].iter().map(|line| line.to_string()).collect();
        match kept {
            Some((at, line)) => {
                all.extend(inside[..at].iter().map(|line| line.to_string()));
                all.push(line);
                all.extend(inside[at + 1..].iter().map(|line| line.to_string()));
            }
            None => all.push(command(executable, args)),
        }
        all.extend(lines[block.end - 1..].iter().map(|line| line.to_string()));
        let ending = if text.ends_with('\n') { eol } else { "" };
        return Some(all.join(eol) + ending);
    }
    if has_server(text, &CODEGRAPHV) {
        return None;
    }
    let gap = if text.is_empty() || text.ends_with('\n') { "" } else { eol };
    Some(format!("{text}{gap}{start}{eol}{}{eol}{end}{eol}", command(executable, args)))
}

/// The script without `brand`'s fenced lines; `None` when nothing else is left in it.
/// @param text: the script. @param brand: whose lines to remove.
pub fn remove(text: &str, brand: &Brand) -> Option<String> {
    let pieces: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(block) = fenced(&pieces, brand) else { return Some(text.into()) };
    let left = pieces[..block.start].concat() + &pieces[block.end..].concat();
    (!left.trim().is_empty()).then_some(left)
}
