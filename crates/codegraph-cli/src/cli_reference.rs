//! The option reference on the documentation site, written from the commands' own definitions.

use crate::Cli;
use clap::{Arg, ArgAction, Command, CommandFactory};

const PAGE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../site/src/content/docs/reference/cli.md");
const START: &str = "<!-- options:start -->\n";
const END: &str = "<!-- options:end -->\n";

/// @param text: help text. @returns it as one Markdown table cell or paragraph that ends its sentence.
fn inline(text: &str) -> String {
    let mut out = text.split_whitespace().collect::<Vec<_>>().join(" ").replace('|', "\\|");
    if !out.is_empty() && !out.ends_with('.') {
        out.push('.');
    }
    out
}

/// @param command: a command. @returns its arguments and options that `--help` lists, without `--help` itself.
fn listed(command: &Command) -> impl Iterator<Item = &Arg> {
    command.get_arguments().filter(|arg| !arg.is_hide_set() && !matches!(arg.get_action(), ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong))
}

/// @param arg: an argument or option. @returns how it is typed, such as `-f, --file <FILE>`; `[NAME]` may be left out.
fn typed(arg: &Arg) -> String {
    let takes_value = arg.get_action().takes_values();
    let value = arg.get_value_names().map_or_else(|| arg.get_id().as_str().to_uppercase(), |names| names[0].to_string());
    if arg.is_positional() {
        let more = if matches!(arg.get_action(), ArgAction::Append) { "..." } else { "" };
        return if arg.is_required_set() { format!("<{value}>{more}") } else { format!("[{value}]{more}") };
    }
    let flags: Vec<String> =
        [arg.get_short().map(|c| format!("-{c}")), arg.get_long().map(|name| format!("--{name}"))].into_iter().flatten().collect();
    if takes_value { format!("{} <{value}>", flags.join(", ")) } else { flags.join(", ") }
}

/// @param arg: an argument or option. @returns what it does, with the values it takes and its default.
fn meaning(arg: &Arg) -> String {
    let mut out = inline(&arg.get_help().map(ToString::to_string).unwrap_or_default());
    if !arg.get_action().takes_values() {
        return out;
    }
    let choices: Vec<String> = arg.get_possible_values().iter().map(|v| format!("`{}`", v.get_name())).collect();
    if !choices.is_empty() {
        out.push_str(&format!(" One of {}.", choices.join(", ")));
    }
    let defaults: Vec<String> = arg.get_default_values().iter().map(|v| format!("`{}`", v.to_string_lossy())).collect();
    if !defaults.is_empty() && !out.contains("(default") {
        out.push_str(&format!(" Default: {}.", defaults.join(", ")));
    }
    out
}

/// @returns every listed command with its options, as Markdown.
fn reference() -> String {
    let mut out = String::from("\n");
    for command in Cli::command().get_subcommands().filter(|c| !c.is_hide_set()) {
        let about = inline(&command.get_about().map(ToString::to_string).unwrap_or_default());
        out.push_str(&format!("### codegraphV {}\n\n{about}\n\n", command.get_name()));
        let aliases: Vec<_> = command.get_all_aliases().map(|name| format!("`codegraphV {name}`")).collect();
        if !aliases.is_empty() {
            out.push_str(&format!("Also: {}.\n\n", aliases.join(", ")));
        }
        if listed(command).next().is_some() {
            out.push_str("| Option | Meaning |\n|---|---|\n");
            for arg in listed(command) {
                out.push_str(&format!("| `{}` | {} |\n", typed(arg), meaning(arg)));
            }
            out.push('\n');
        }
    }
    out
}

#[test]
fn every_option_says_what_it_does() {
    let mut silent = Vec::new();
    for command in Cli::command().get_subcommands().filter(|c| !c.is_hide_set()) {
        if command.get_about().is_none() {
            silent.push(command.get_name().to_owned());
        }
        silent.extend(listed(command).filter(|arg| arg.get_help().is_none()).map(|arg| format!("{} {}", command.get_name(), typed(arg))));
    }
    assert!(silent.is_empty(), "without help: {silent:?}");
}

/// Writes the page anew when `CODEGRAPHV_WRITE_REFERENCE` is set.
#[test]
fn the_sites_option_reference_is_the_commands_own() {
    let page = std::fs::read_to_string(PAGE).unwrap().replace("\r\n", "\n");
    let start = page.find(START).unwrap() + START.len();
    let end = page.find(END).unwrap();
    let expected = reference();
    if std::env::var_os("CODEGRAPHV_WRITE_REFERENCE").is_some() {
        std::fs::write(PAGE, format!("{}{expected}{}", &page[..start], &page[end..])).unwrap();
        return;
    }
    assert!(
        page[start..end] == expected,
        "site/src/content/docs/reference/cli.md is behind the commands; run CODEGRAPHV_WRITE_REFERENCE=1 cargo test -p codegraph-cli cli_reference"
    );
}
