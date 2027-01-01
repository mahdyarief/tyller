//! What a finished turn owes the chat: one whole answer, or nothing at all.
//! The host decides that from the turn itself. No text of a model asks for it.

/// How an engine ends a turn that wrote progress but no answer.
pub(super) const NO_ANSWER: &str = "no_answer";

/// Only the model reads this, below what woke it. The chat shows just the facts.
pub(super) const WOKEN: &str = "\nFollow up only on what these updates change. If they change nothing the owner waits for, end the turn without any text.";

/// Words other tools use for "nothing to say". Tyller never asks for one, so
/// a line that holds nothing else is noise.
const SILENCE: &str = "NO_REPLY";

/// The text without a last line that only asks for silence. `partial` also
/// holds back the start of such a line.
pub(super) fn shown(text: &str, partial: bool) -> &str {
    let text_end = text.trim_end();
    let start = text_end.rfind('\n').map_or(0, |i| i + 1);
    let line = text_end[start..].trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let unfinished = partial && line.len() > 2 && SILENCE.starts_with(line);
    if line == SILENCE || unfinished {
        text[..start].trim_end()
    } else {
        text
    }
}

/// A saved reply as the owner reads it. The chat turns this marker into a button.
pub(super) fn plain(text: &str) -> &str {
    text.trim_end()
        .strip_suffix("[[worker-permission]]")
        .unwrap_or(text)
}

/// Saving a note does not make the words before it a progress update.
pub(super) fn aside(tool: &str) -> bool {
    matches!(
        tool,
        "memory_remember" | "memory_update" | "memory_forget" | "memory_write"
    )
}

/// Why a turn failed that ended without an answer, or None when nobody waits
/// for one: the host started it, and a report it left open is named elsewhere.
pub(super) fn missing(automatic: bool) -> Option<&'static str> {
    (!automatic).then_some("incomplete_reply")
}

#[test]
fn only_a_last_line_that_is_nothing_else_asks_for_silence() {
    for text in ["NO_REPLY", " **NO_REPLY**\n", "[[NO_REPLY]]", "`NO_REPLY`."] {
        assert_eq!(shown(text, false), "", "{text}");
    }
    assert_eq!(shown("Closed.\n\nNO_REPLY", false), "Closed.");
    for text in [
        "The bot prints NO_REPLY",
        "NO_REPLY\nis a marker",
        "No reply yet",
        "NO",
        "",
    ] {
        assert_eq!(shown(text, false), text);
    }
    assert_eq!(shown("Closed.\nNO_RE", true), "Closed.");
    assert_eq!(shown("Closed.\nNO_RE", false), "Closed.\nNO_RE");
    assert_eq!(shown("NO", true), "NO");
    assert_eq!(plain("May I?\n[[worker-permission]]\n"), "May I?\n");
}
