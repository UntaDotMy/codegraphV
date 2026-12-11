//! The prompt hook's graph-free checks: which prompts are not the user's (notifications, agent and
//! cross-session messages, turn-taking replies), and which names a prompt writes as code. Since
//! 0.0.15 the hook answers only a name written as code, so the structural-keyword tables that
//! used to gate a full explore are gone.

use codegraph_jsre::Re;
use std::sync::LazyLock;

/// Doc/data/asset file extensions — a `name.ext` of this kind is a file reference, not a code
/// symbol, so it must not trip the member-access signal.
static DOC_DATA_EXT: LazyLock<Re> =
    LazyLock::new(|| Re::new(r"\.(md|markdown|txt|rst|json|ya?ml|toml|lock|csv|tsv|log|ini|cfg|conf|env|xml|html?|png|jpe?g|gif|svg|pdf)$", "i"));

/// Identifier-shaped tokens in `prompt` — camelCase / PascalCase-with-inner-cap, snake_case, a
/// `name(` call, or the two sides of an `a.b` member access. Naming a symbol is a code question
/// whatever the surrounding human language, and these shapes almost never occur in ordinary
/// prose, so they catch the common "<symbol> 的调用链?" / "where is <symbol> 定義" prompts no
/// keyword list would.
///
/// These are *candidates*, not a verdict: a tech brand like `JavaScript` or `GitHub` is
/// identifier-shaped too, so the front-load hook checks each token against the actual index and
/// only fires when one is a real symbol here — otherwise a brand-name prompt would inject ~16KB
/// of low-relevance context (issue #994 follow-up). A doc/data filename ("README.md") is excluded
/// from the member-access form since it's a file reference, not a symbol.
pub fn extract_code_tokens(prompt: &str) -> Vec<String> {
    if prompt.is_empty() {
        return Vec::new();
    }
    let mut out: indexmap::IndexSet<String> = indexmap::IndexSet::new();
    // camelCase / PascalCase-with-inner-cap (getUserId, parseToken, UserService) or snake_case
    // (article_publish, get_user) — a whole identifier run that has an inner lower→upper
    // transition or an underscore flanked by alphanumerics.
    static IDENT: LazyLock<Re> = LazyLock::new(|| Re::new(r"[A-Za-z_$][\w$]*", "g"));
    static INNER_CAP: LazyLock<Re> = LazyLock::new(|| Re::new(r"[a-z][A-Z]", ""));
    static SNAKE: LazyLock<Re> = LazyLock::new(|| Re::new(r"[A-Za-z0-9]_[A-Za-z0-9]", ""));
    for m in IDENT.captures_iter(prompt) {
        let w = m.text(0).unwrap_or("");
        if INNER_CAP.is_match(w) || SNAKE.is_match(w) {
            out.insert(w.to_string());
        }
    }
    // call form: an identifier directly before '(' — parseToken(, render(). No whitespace before
    // '(' so prose like "the function (entry point)" doesn't trip it.
    static CALL: LazyLock<Re> = LazyLock::new(|| Re::new(r"([A-Za-z_$][\w$]*)\(", "g"));
    for m in CALL.captures_iter(prompt) {
        if let Some(name) = m.text(1) {
            out.insert(name.to_string());
        }
    }
    // member access on identifiers (user.login) — but not a doc/data filename.
    static MEMBER: LazyLock<Re> = LazyLock::new(|| Re::new(r"([A-Za-z_$][\w$]*)\.([A-Za-z_$][\w$]*)", "g"));
    for m in MEMBER.captures_iter(prompt) {
        if !DOC_DATA_EXT.is_match(m.text(0).unwrap_or("")) {
            out.insert(m.text(1).unwrap_or("").to_string());
            out.insert(m.text(2).unwrap_or("").to_string());
        }
    }
    out.into_iter().collect()
}

/// Claude Code injects `<task-notification>…</task-notification>` blocks as `user` messages when
/// a background agent finishes, and UserPromptSubmit hooks receive them exactly like typed
/// prompts (#1832). The whole prompt must be that single envelope; a user question that merely
/// mentions the marker is still a prompt.
pub fn is_task_notification(prompt: &str) -> bool {
    static RE: LazyLock<Re> = LazyLock::new(|| Re::new(r"^\s*<task-notification>[\s\S]*</task-notification>\s*$", ""));
    RE.is_match(prompt)
}

/// Claude Code hands a subagent's report back to the parent session as a `<agent-message
/// from="…">…</agent-message>` prompt, which UserPromptSubmit hooks also receive (#2184). Same
/// rule as [`is_task_notification`]: only a prompt that is entirely that envelope is skipped.
pub fn is_agent_message(prompt: &str) -> bool {
    static RE: LazyLock<Re> = LazyLock::new(|| Re::new(r"^\s*<agent-message(?:\s[^>]*)?>[\s\S]*</agent-message>\s*$", ""));
    RE.is_match(prompt)
}

/// Words a turn-taking reply is made of: "continue", "ok, go ahead", "yes please proceed".
const TURN_TAKING_WORDS: &[&str] = &[
    "continue", "proceed", "resume", "go", "ahead", "on", "carry", "keep", "going", "yes", "yeah",
    "yep", "ok", "okay", "sure", "please", "pls", "thanks", "thank", "you", "do", "it", "next",
    "again", "retry", "lgtm", "sounds", "good", "great", "perfect", "fine", "cool", "alright",
    "and", "now",
    // Short approvals: "thanks, that looks good", "the plan is ready, go ahead".
    "that", "is", "the", "looks", "plan", "ready",
];

/// A prompt made only of turn-taking words (at most six) is a reply to the agent, not a request
/// about code. The prose tier would match a rare word of it ("continue") against indexed name
/// segments (`ident_continue`) and inject unrelated symbols. Whole-prompt only: "continue the
/// refund work" is a request.
pub fn is_turn_taking_reply(prompt: &str) -> bool {
    let words: Vec<String> = prompt
        // `_` stays inside a word, so an identifier such as `is_ready` is one word, not `is` + `ready`.
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        // List numbering ("1.yes 2.ok") answers the agent's numbered question; it is no subject.
        .filter(|w| !w.is_empty() && !w.bytes().all(|b| b.is_ascii_digit()))
        .map(str::to_lowercase)
        .collect();
    !words.is_empty() && words.len() <= 6 && words.iter().all(|w| TURN_TAKING_WORDS.contains(&w.as_str()))
}

/// A message another local Claude Code session sends to this one arrives as a
/// `<cross-session-message from="…">…</cross-session-message>` prompt, which UserPromptSubmit
/// hooks also receive (#2635). Same rule as [`is_task_notification`].
pub fn is_cross_session_message(prompt: &str) -> bool {
    static RE: LazyLock<Re> =
        LazyLock::new(|| Re::new(r"^\s*<cross-session-message(?:\s[^>]*)?>[\s\S]*</cross-session-message>\s*$", ""));
    RE.is_match(prompt)
}

const SYSTEM_REMINDER_CLOSE: &str = "</system-reminder>";

/// The prompt the user typed, without the `<system-reminder>…</system-reminder>` blocks Claude
/// Code's desktop app puts in front of it (#2635): every complete block becomes a newline and the
/// rest is trimmed; a `<system-reminder>` the user only mentions, with no closing tag, stays.
pub fn strip_system_reminders(prompt: &str) -> String {
    // The attribute run stops at `<`, so a tag left open in pasted text can't make the scan
    // quadratic; only the text up to the last closing tag can hold a complete block.
    static BLOCK: LazyLock<Re> =
        LazyLock::new(|| Re::new(r"<system-reminder(?:\s[^<>]*)?>[\s\S]*?</system-reminder>", ""));
    let Some(end) = prompt.rfind(SYSTEM_REMINDER_CLOSE) else {
        return codegraph_types::jscompat::js_trim(prompt).to_string();
    };
    let head_end = end + SYSTEM_REMINDER_CLOSE.len();
    let head = BLOCK.replace_all(&prompt[..head_end], |_| Some("\n".to_string()));
    codegraph_types::jscompat::js_trim(&(head + &prompt[head_end..])).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_tokens() {
        assert_eq!(extract_code_tokens("call parseToken(x) and user.login in README.md"), vec!["parseToken", "user", "login"]);
        assert!(extract_code_tokens("hello world").is_empty());
    }

    #[test]
    fn envelopes() {
        assert!(is_task_notification("<task-notification>done</task-notification>"));
        assert!(!is_task_notification("see <task-notification>x</task-notification> please"));
        assert!(is_agent_message("<agent-message from=\"a\">hi</agent-message>"));
        assert!(is_cross_session_message("<cross-session-message from=\"s\">x</cross-session-message>"));
        assert!(!is_cross_session_message("about <cross-session-message> tags"));
        assert_eq!(
            strip_system_reminders("<system-reminder>linked</system-reminder>
<system-reminder a=\"1\">x</system-reminder> how does login work "),
            "how does login work"
        );
        assert_eq!(strip_system_reminders(" mention <system-reminder> only "), "mention <system-reminder> only");
        assert!(is_task_notification(&strip_system_reminders(
            "<system-reminder>s</system-reminder><task-notification>done</task-notification>"
        )));
    }

    /// Short approvals that are turn-taking replies, not requests: "thanks, that looks good" and
    /// "the plan is ready, go ahead" injected `looks_like_cpp` and `is_ready` before this.
    #[test]
    fn approval_replies_are_turn_taking() {
        assert!(is_turn_taking_reply("thanks, that looks good"));
        assert!(is_turn_taking_reply("the plan is ready, go ahead"));
    }

    /// Imperatives and content words stay requests, including with an approval word around them.
    #[test]
    fn turn_taking_does_not_swallow_requests() {
        assert!(!is_turn_taking_reply("verify the checksum logic"));
        assert!(!is_turn_taking_reply("the frontload plan is ready"));
        assert!(!is_turn_taking_reply("fix the frontload bug"));
        assert!(!is_turn_taking_reply("looks good, check the cursor target"));
        // An identifier is one word: `is_ready` must not split into the two glue words `is` + `ready`.
        assert!(!is_turn_taking_reply("is_ready"));
        assert!(!is_turn_taking_reply("do is_ready"));
    }
}
