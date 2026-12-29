//! Titles and notes: what is allowed, and how other text is made to fit.

use super::*;

pub(super) use tyller_control_protocol::public::agents::forbidden;
pub fn validate_title(title: &str) -> Result<(), TaskError> {
    let count = title.chars().count();
    if count == 0 {
        return Err(TaskError::new("invalid_input", "title is empty"));
    }
    if count > MAX_TITLE {
        return Err(TaskError::new("invalid_input", "title is too long"));
    }
    if title.chars().any(forbidden) {
        return Err(TaskError::new(
            "invalid_input",
            "title has forbidden characters",
        ));
    }
    Ok(())
}

pub fn validate_note(note: &str) -> Result<(), TaskError> {
    if note.chars().count() > MAX_NOTE {
        return Err(TaskError::new("invalid_input", "note is too long"));
    }
    if note.chars().any(forbidden) {
        return Err(TaskError::new(
            "invalid_input",
            "note has forbidden characters",
        ));
    }
    Ok(())
}

/// Plain text only, one line, within the limits.
fn clean_text(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .map(|c| if forbidden(c) { ' ' } else { c })
        .collect();
    line.trim().chars().take(max).collect()
}

/// Any text as one short line; `…` says that it was cut.
pub fn one_line(text: &str, max: usize) -> String {
    let plain: String = text
        .chars()
        .map(|c| if forbidden(c) { ' ' } else { c })
        .collect();
    let line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

pub(super) fn clean_title(title: &str) -> Option<String> {
    let cleaned = clean_text(title, MAX_TITLE);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

pub(super) fn clean_note_or(note: Option<&str>, fallback: &str) -> String {
    let cleaned = note
        .map(|text| clean_text(text, MAX_NOTE))
        .unwrap_or_default();
    if cleaned.trim().is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

pub(super) fn criteria_value(value: &str) -> Result<Option<String>, TaskError> {
    validate_note(value)?;
    Ok((!value.trim().is_empty()).then(|| value.to_owned()))
}
