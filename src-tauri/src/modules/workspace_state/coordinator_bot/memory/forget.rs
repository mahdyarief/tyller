//! The words of forgotten notes, found in any text that repeats them.
use super::*;
use regex::{Regex, RegexBuilder};
use std::collections::BTreeSet;

pub struct Words(Vec<Regex>);

/// The same number of bytes and of UTF-16 units. Offsets into the text stay
/// right, and so does a text that is stored in pieces.
fn dot(c: char) -> char {
    match c.len_utf8() {
        1 => '.',
        2 => '·',
        3 => '․',
        _ => '🔒',
    }
}

impl Words {
    pub fn new(facts: &BTreeSet<String>) -> Result<Self, String> {
        let find = |fact: &String| {
            let short = fact.trim_end_matches(['.', '!', '?']).trim_end();
            let text = if short.is_empty() { fact } else { short };
            let mut pattern = String::new();
            for word in text.split_whitespace() {
                if !pattern.is_empty() {
                    pattern.push_str(r"(?:\s|\\[nrt])+");
                }
                for c in word.chars() {
                    match c {
                        // A receipt holds JSON inside a text.
                        '"' => pattern.push_str(r#"\\?""#),
                        '\\' => pattern.push_str(r"\\\\?"),
                        _ => pattern.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
                    }
                }
            }
            let edge = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
            let start = if edge(text.chars().next()) { r"\b" } else { "" };
            let end = if edge(text.chars().last()) { r"\b" } else { "" };
            RegexBuilder::new(&format!("{start}{pattern}{end}"))
                .case_insensitive(true)
                .size_limit(50 << 20)
                .build()
                .map_err(|_| INVALID.to_owned())
        };
        facts.iter().map(find).collect::<Result<_, _>>().map(Self)
    }

    /// Whether the text says one of them and nothing else.
    pub fn is(&self, text: &str) -> bool {
        let text = text.trim_end_matches(['.', '!', '?']).trim();
        self.0
            .iter()
            .any(|r| r.find(text).is_some_and(|m| m.as_str() == text))
    }

    /// The text without them, or None when it has none.
    pub fn hide(&self, text: &str) -> Option<String> {
        let mut out = text.to_owned();
        for r in &self.0 {
            let clean = r.replace_all(&out, |c: &regex::Captures<'_>| {
                c[0].chars().map(dot).collect::<String>()
            });
            if let std::borrow::Cow::Owned(clean) = clean {
                out = clean;
            }
        }
        (out != text).then_some(out)
    }

    pub fn clean(&self, text: &mut String) -> bool {
        let hidden = self.hide(text);
        let found = hidden.is_some();
        if let Some(hidden) = hidden {
            *text = hidden;
        }
        found
    }
}

#[test]
fn a_repeated_note_is_hidden_and_offsets_stay() {
    let facts = [r#"Say "Café" 🌴 first."#, "Totals are CSV"].map(String::from);
    let words = Words::new(&facts.into()).unwrap();
    for text in [
        "ok, totals ARE\ncsv! Next",
        r#"{"question":"say \"café\" 🌴 first?"}"#,
        "Totals are CSV",
    ] {
        let clean = words.hide(text).unwrap();
        assert_eq!(clean.len(), text.len());
        assert_eq!(clean.encode_utf16().count(), text.encode_utf16().count());
        let lower = clean.to_lowercase();
        assert!(!lower.contains("csv") && !lower.contains("caf"), "{clean}");
        if text.starts_with('{') {
            serde_json::from_str::<serde_json::Value>(&clean).unwrap();
        }
    }
    assert!(words
        .hide("Subtotals are CSV files, totals are CSVs")
        .is_none());
    assert!(words.is("totals are CSV.") && !words.is("Totals are CSV files"));
}
