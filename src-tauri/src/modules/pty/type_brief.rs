//! Types the brief into an agent's terminal once it is ready for text.

// Without native-vt only the not_ready result is built.
#![cfg_attr(not(feature = "native-vt"), allow(dead_code))]

use std::thread;
use std::time::Duration;

use super::session::Session;

const POLL: Duration = Duration::from_millis(200);
const READY_READS: u32 = 3;
const READY_LIMIT: Duration = Duration::from_secs(30);
const PROVE_LIMIT: Duration = Duration::from_secs(5);
const QUEUE_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TypeBrief {
    Sent,
    Stopped,
    NotReady,
    Question,
    Trust,
    SignIn,
    Timeout,
    AfterPrompt(&'static str),
    Typed,
    Pasted,
}

impl TypeBrief {
    /// The pasteState word for a result that left the brief in the terminal.
    pub(crate) fn paste_state(self) -> Option<&'static str> {
        match self {
            Self::Sent | Self::Stopped => None,
            Self::NotReady | Self::Timeout => Some("not_ready"),
            Self::Question | Self::Trust | Self::SignIn => Some("question"),
            Self::Typed => Some("typed"),
            Self::Pasted | Self::AfterPrompt(_) => Some("pasted"),
        }
    }
}

#[cfg(feature = "native-vt")]
#[derive(Clone, Copy)]
struct Timing {
    poll: Duration,
    ready_reads: u32,
    ready_limit: Duration,
    proof_limit: Duration,
    queue_limit: Duration,
}

#[cfg(feature = "native-vt")]
const TIMING: Timing = Timing {
    poll: POLL,
    ready_reads: READY_READS,
    ready_limit: READY_LIMIT,
    proof_limit: PROVE_LIMIT,
    queue_limit: QUEUE_LIMIT,
};

fn prompt(matches: impl Fn(&str) -> bool) -> Option<TypeBrief> {
    if matches("trust") {
        Some(TypeBrief::Trust)
    } else if ["log in", "login", "sign in", "api key"]
        .into_iter()
        .any(&matches)
    {
        Some(TypeBrief::SignIn)
    } else if ["(y/n)", "[y/n]", "enter to", "to select"]
        .into_iter()
        .any(matches)
    {
        Some(TypeBrief::Question)
    } else {
        None
    }
}

fn before_prompt(screen: &str) -> Option<TypeBrief> {
    let screen = screen.to_lowercase();
    prompt(|phrase| screen.contains(phrase))
}

#[cfg(test)]
fn asks(screen: &str) -> bool {
    before_prompt(screen).is_some()
}

#[cfg(test)]
fn asks_after(screen: &str, before: &str, text: &str) -> bool {
    after_prompt(screen, before, text).is_some()
}

/// After the paste the screen also shows the task, so a phrase in it is not a
/// question unless it appears more often than in the screen before. Only the
/// longest end of the task that is on the screen is discounted once.
fn after_prompt(screen: &str, before: &str, text: &str) -> Option<TypeBrief> {
    let screen = cleaned(screen).to_lowercase();
    let before = cleaned(before).to_lowercase();
    let text = cleaned(text).to_lowercase();
    let shortest = text.chars().count().min(32);
    let end = text
        .char_indices()
        .map(|(i, _)| &text[i..])
        .take_while(|end| end.chars().count() >= shortest)
        .find(|end| screen.contains(*end))
        .unwrap_or("");
    let rest = if end.is_empty() {
        screen.clone()
    } else {
        screen.replacen(end, "\n", 1)
    };
    prompt(|phrase| {
        let phrase = cleaned(phrase);
        count(&rest, &phrase) > count(&before, &phrase)
    })
    .map(|kind| {
        TypeBrief::AfterPrompt(match kind {
            TypeBrief::Trust => "trust",
            TypeBrief::SignIn => "sign_in",
            _ => "input",
        })
    })
}

/// The text is on screen more often than before it was pasted, ignoring
/// whitespace and box lines, by its last 32 characters or a paste label.
pub(crate) fn shown(before: &str, after: &str, text: &str) -> bool {
    let (before, after, text) = (cleaned(before), cleaned(after), cleaned(text));
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(32);
    let tail: String = chars[start..].iter().collect();
    let tail_seen = !tail.is_empty() && count(&after, &tail) > count(&before, &tail);
    tail_seen || paste_labels(&after) > paste_labels(&before)
}

fn cleaned(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_whitespace() && !('\u{2500}'..='\u{259f}').contains(c))
        .collect()
}

fn count(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack.match_indices(needle).count()
}

fn paste_labels(value: &str) -> usize {
    let lower = value.to_lowercase();
    let (mut at, mut labels) = (0, 0);
    while let Some(found) = lower[at..].find("[paste") {
        let body = at + found + "[paste".len();
        let Some(end) = lower[body..].find(']') else {
            break;
        };
        if lower[body..body + end].chars().any(|c| c.is_ascii_digit()) {
            labels += 1;
        }
        at = body + end + 1;
    }
    labels
}

#[cfg(feature = "native-vt")]
impl Session {
    pub(crate) fn type_brief(&self, text: &str, still: impl Fn() -> bool) -> TypeBrief {
        self.type_brief_with(text, still, TIMING, true)
    }

    /// The same for a program that waits at its prompt after a turn. What a person
    /// typed before is sent, and its screen shows a conversation, no start question.
    pub(crate) fn type_message(&self, text: &str, still: impl Fn() -> bool) -> TypeBrief {
        self.forget_typed();
        self.type_brief_with(text, still, TIMING, false)
    }

    fn type_brief_with(
        &self,
        text: &str,
        still: impl Fn() -> bool,
        timing: Timing,
        starting: bool,
    ) -> TypeBrief {
        let started = std::time::Instant::now();
        let (mut last, mut equal): (Option<String>, u32) = (None, 0);
        let before = loop {
            if !still() {
                return TypeBrief::Stopped;
            }
            if self.typed() {
                return TypeBrief::Typed;
            }
            let mode = match self.native_mode(2004) {
                Ok(mode) => mode,
                Err(_) => return TypeBrief::NotReady,
            };
            let screen = match self.read_screen() {
                Ok(screen) => screen,
                Err(_) => return TypeBrief::NotReady,
            };
            equal = if last.as_deref() == Some(screen.as_str()) {
                equal + 1
            } else {
                1
            };
            last = Some(screen.clone());
            if mode && equal >= timing.ready_reads {
                break screen;
            }
            if started.elapsed() >= timing.ready_limit {
                return before_prompt(&screen).unwrap_or(TypeBrief::Timeout);
            }
            thread::sleep(timing.poll);
        };

        if !still() {
            return TypeBrief::Stopped;
        }
        if self.typed() {
            return TypeBrief::Typed;
        }
        if let Some(reason) = before_prompt(&before).filter(|_| starting) {
            return reason;
        }
        match self.queue_own_paste_blocking(text.to_owned(), &still, timing.queue_limit) {
            super::session::NativeWait::Written => {}
            super::session::NativeWait::Typed => return TypeBrief::Typed,
            super::session::NativeWait::Stopped => return TypeBrief::Stopped,
            super::session::NativeWait::TimedOut if !still() => return TypeBrief::Stopped,
            super::session::NativeWait::TimedOut => return TypeBrief::Pasted,
            super::session::NativeWait::Failed => {
                return if self.typed() {
                    TypeBrief::Typed
                } else {
                    TypeBrief::NotReady
                };
            }
        }

        let proof_start = std::time::Instant::now();
        let proven = loop {
            if !still() {
                return TypeBrief::Stopped;
            }
            if self.typed() {
                return TypeBrief::Pasted;
            }
            let screen = match self.read_screen() {
                Ok(screen) => screen,
                Err(_) => return TypeBrief::Pasted,
            };
            if let Some(reason) = after_prompt(&screen, &before, text) {
                return reason;
            }
            if shown(&before, &screen, text) {
                break true;
            }
            if proof_start.elapsed() >= timing.proof_limit {
                break false;
            }
            thread::sleep(timing.poll);
        };
        if !proven {
            return TypeBrief::Pasted;
        }

        if !still() {
            return TypeBrief::Stopped;
        }
        if self.typed() {
            return TypeBrief::Pasted;
        }
        let screen = match self.read_screen() {
            Ok(screen) => screen,
            Err(_) => return TypeBrief::Pasted,
        };
        if let Some(reason) = after_prompt(&screen, &before, text) {
            return reason;
        }
        if !still() {
            return TypeBrief::Stopped;
        }
        if self.typed() {
            return TypeBrief::Pasted;
        }
        let enter = super::native_input::NativeInput::Key {
            key: 58,
            action: 1,
            mods: 0,
            utf8: None,
            unshifted_codepoint: None,
            fallback: None,
        };
        match self.queue_native_blocking(enter, &still, timing.queue_limit) {
            super::session::NativeWait::Written => TypeBrief::Sent,
            super::session::NativeWait::Stopped => TypeBrief::Stopped,
            super::session::NativeWait::TimedOut if !still() => TypeBrief::Stopped,
            super::session::NativeWait::TimedOut => TypeBrief::Pasted,
            super::session::NativeWait::Typed => TypeBrief::Pasted,
            super::session::NativeWait::Failed if !still() => TypeBrief::Stopped,
            super::session::NativeWait::Failed => TypeBrief::Pasted,
        }
    }

    fn read_screen(&self) -> Result<String, String> {
        let rows = self
            .size_now()
            .map(|(_, rows)| rows)
            .filter(|rows| *rows > 0)
            .unwrap_or(24);
        let lines = u32::from(rows).min(300);
        match self.native_intent(super::native::NativeIntent::Tail { lines })? {
            Some(text) => Ok(text),
            None => Err("PTY uses the webview terminal".into()),
        }
    }
}

#[cfg(not(feature = "native-vt"))]
impl Session {
    pub(crate) fn type_brief(&self, _text: &str, _still: impl Fn() -> bool) -> TypeBrief {
        TypeBrief::NotReady
    }
    pub(crate) fn type_message(&self, _text: &str, _still: impl Fn() -> bool) -> TypeBrief {
        TypeBrief::NotReady
    }
}

#[cfg(all(test, unix, feature = "native-vt"))]
#[path = "tests/type_brief.rs"]
mod tests;

#[cfg(all(test, feature = "native-vt"))]
mod pure_tests {
    use super::*;

    #[test]
    fn shown_handles_wrapping_borders_wide_characters_labels_and_short_texts() {
        let text = "hello brave new world";
        let before = "READY";
        let wrapped = "│ hello brave │\n│ new world   │";
        assert!(shown(before, wrapped, text), "wrapping and borders");
        assert!(!shown(wrapped, wrapped, text), "not more often than before");
        assert!(
            shown(before, "│ 任务 do it │", "任务 do it"),
            "wide characters"
        );
        assert!(
            !shown(before, "│ hello brav │", text),
            "only the beginning visible"
        );

        let long =
            "a very long task description that is much longer than thirty two characters in all";
        let label = "Pasted text [Pasted text #1 +8 lines]";
        assert!(shown("", label, long), "a paste label with a number");
        assert!(!shown(label, label, long), "the label was already there");

        assert!(shown("", "hello", "hello"), "short text newly shown");
        assert!(
            !shown("hello", "hello", "hello"),
            "short text already there"
        );
        assert!(
            shown("hello", "hello hello", "hello"),
            "short text repeated"
        );
    }

    #[test]
    fn asks_recognises_every_phrase_in_any_case() {
        for phrase in [
            "trust",
            "(y/n)",
            "[y/n]",
            "log in",
            "login",
            "sign in",
            "api key",
            "enter to",
            "to select",
        ] {
            assert!(asks(phrase), "{phrase}");
            assert!(asks(&format!("  {}  ", phrase.to_uppercase())), "{phrase}");
        }
        assert!(!asks("Type your message and press return"));
    }

    #[test]
    fn a_question_is_not_hidden_by_a_task_off_the_screen() {
        let text = "fix the login page";
        let label = "[Pasted text #1 +8 lines]\nLogin required, press Enter";
        assert!(asks_after(label, "READY", text), "label replaces the task");
        assert!(asks_after(
            "Do you trust this folder?",
            "READY",
            "fix trust checks"
        ));
        assert!(!asks_after(
            "READY\u{2502} fix the login \u{2502}\n\u{2502} page \u{2502}",
            "READY",
            text
        ));
        assert!(!asks_after("[Pasted text #1 +8 lines]", "READY", text));
        assert!(asks_after(
            "READY fix the login page\nLog in? (y/n)",
            "READY",
            text
        ));
    }

    #[test]
    fn a_phrase_inside_the_pasted_task_is_not_a_question() {
        let before = "READY";
        let text = "fix the login page and trust the tests";
        let shown_task = "READY│ fix the login page │\n│ and trust the tests │".to_owned();
        assert!(!asks_after(&shown_task, before, text));
        let with_question = format!("{shown_task}\nLog in? (y/n) ");
        assert!(asks_after(&with_question, before, text));
        assert!(asks_after(
            &format!("{shown_task}\nDo you trust this folder?"),
            before,
            text
        ));
        assert!(asks_after("API key: ", before, "write the config"));
    }
}
