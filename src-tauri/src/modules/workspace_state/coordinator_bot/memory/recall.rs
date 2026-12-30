//! An index of contiguous words. Keep only digests and lengths, never the words.
//! The old state file stays small enough for older hosts to read on rollback.
use super::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const FILE: &str = "memory-recall.json";
const MAX: usize = 1024 * 1024;

type Hash = [u8; 16];
type Index = BTreeMap<u64, BTreeMap<usize, BTreeSet<Hash>>>;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(in super::super::super) struct Recall {
    words: Index,
    symbols: Index,
}

fn hash(s: &str) -> Hash {
    let mut hash = [0; 16];
    hash.copy_from_slice(&Sha256::digest(s)[..16]);
    hash
}

fn prefix(word: &str) -> u64 {
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash(word)[..8]);
    u64::from_be_bytes(bytes)
}

fn parts(text: &str, symbols: bool) -> impl Iterator<Item = (usize, &str)> {
    let separator = move |c: char| {
        if symbols {
            c.is_whitespace()
        } else {
            !c.is_alphanumeric()
        }
    };
    text.split(separator)
        .filter(|s| !s.is_empty())
        .map(|s| (s.as_ptr() as usize - text.as_ptr() as usize, s))
}

impl SpaceKey {
    pub(in super::super::super) fn recall(&self, workspace: &Path) -> Result<Recall, String> {
        Recall::load(&journal::directory(workspace, self)?)
    }
}

impl Recall {
    pub(in super::super) fn load(dir: &Path) -> Result<Self, String> {
        let Some(raw) = read(&dir.join(FILE), MAX)? else {
            return Ok(Self::default());
        };
        let this: Self = serde_json::from_str(&raw).map_err(|_| IO)?;
        for index in [&this.words, &this.symbols] {
            if index.values().any(|sizes| {
                sizes.is_empty()
                    || sizes
                        .iter()
                        .any(|(&n, set)| n == 0 || n > LIMIT || set.is_empty())
            }) {
                return Err(IO.into());
            }
        }
        Ok(this)
    }

    pub(super) fn revision(dir: &Path) -> Result<Option<String>, String> {
        read(&dir.join(FILE), MAX)?.map(fingerprint).transpose()
    }

    pub(in super::super) fn save(&self, dir: &Path) -> Result<(), String> {
        let raw = serde_json::to_string(self).map_err(|_| IO)?;
        if raw.len() > MAX {
            return Err(IO.into());
        }
        replace(&dir.join(FILE), &raw)
    }

    pub(in super::super) fn set(&mut self, note: &str, forget: bool) -> bool {
        let symbols = !note.chars().any(char::is_alphanumeric);
        let index = if symbols {
            &mut self.symbols
        } else {
            &mut self.words
        };
        let words: Vec<_> = parts(note, symbols)
            .map(|(_, s)| s.to_lowercase())
            .collect();
        let Some(word) = words.first() else {
            return false;
        };
        let key = prefix(word);
        let size = words.len();
        let digest = hash(&words.join(" "));
        if forget {
            return index
                .entry(key)
                .or_default()
                .entry(size)
                .or_default()
                .insert(digest);
        }
        let Some(sizes) = index.get_mut(&key) else {
            return false;
        };
        let Some(set) = sizes.get_mut(&size) else {
            return false;
        };
        let removed = set.remove(&digest);
        if set.is_empty() {
            sizes.remove(&size);
        }
        if sizes.is_empty() {
            index.remove(&key);
        }
        removed
    }

    pub(in super::super::super) fn redact(&self, text: &str) -> String {
        if self.words.is_empty() && self.symbols.is_empty() {
            return text.to_owned();
        }
        let mut spans = Vec::new();
        for (index, symbols) in [(&self.words, false), (&self.symbols, true)] {
            if index.is_empty() {
                continue;
            }
            let tokens: Vec<_> = parts(text, symbols).collect();
            for (i, &(start, word)) in tokens.iter().enumerate() {
                let Some(sizes) = index.get(&prefix(&word.to_lowercase())) else {
                    continue;
                };
                for (&size, hashes) in sizes.range(..=tokens.len() - i).rev() {
                    let phrase = &tokens[i..i + size];
                    let words: Vec<_> = phrase.iter().map(|(_, s)| s.to_lowercase()).collect();
                    if hashes.contains(&hash(&words.join(" "))) {
                        let (last, end) = phrase[size - 1];
                        spans.push((start, last + end.len()));
                        break;
                    }
                }
            }
        }
        spans.sort_unstable();
        let mut out = String::new();
        let mut cursor = 0;
        for (start, end) in spans {
            if start >= cursor {
                out.push_str(&text[cursor..start]);
                out.push('…');
            }
            cursor = cursor.max(end);
        }
        out.push_str(&text[cursor..]);
        out
    }

    /// Only private copies. Keep machine state and routing identifiers intact.
    pub(in super::super::super) fn project(&self, value: &mut Value) {
        match value {
            Value::Object(map) => {
                for (key, v) in map {
                    if !matches!(
                        key.as_str(),
                        "id" | "runId"
                            | "status"
                            | "state"
                            | "task"
                            | "next"
                            | "provider"
                            | "model"
                            | "setBy"
                            | "revision"
                            | "personRevision"
                            | "missing"
                    ) {
                        self.project(v);
                    }
                }
            }
            Value::Array(rows) => rows.iter_mut().for_each(|v| self.project(v)),
            Value::String(s) => *s = self.redact(s),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recall_overlap_case_long_text_and_comparison_cost() {
        let mut recall = Recall::default();
        let text = format!(
            "{}Öl\tcloud / River sky! Keep cloudy river.",
            "warm shade ".repeat(5900)
        );
        for n in 0..101 {
            recall.set(&format!("color{n} cloud"), true);
        }
        recall.set("ÖL Cloud River", true);
        recall.set("river SKY", true);
        let start = std::time::Instant::now();
        let out = recall.redact(&text);
        eprintln!(
            "projection of {} bytes, 103 phrases: {:?}",
            text.len(),
            start.elapsed()
        );
        assert!(out.ends_with("…! Keep cloudy river."));
        assert_eq!(recall.redact("Color0 CLOUD / color100 cloud."), "… / ….");
        assert_eq!(recall.redact("Color0 clouds"), "Color0 clouds");
    }

    #[test]
    fn recall_missing_sidecar_preserves_legacy_and_bad_data_blocks_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path();
        assert_eq!(Recall::load(path).unwrap().redact("old notes"), "old notes");
        for invalid in ["{", "{}", r#"{"words":{"1":{"0":[]}},"symbols":{}}"#] {
            disk::write(path.join(FILE), invalid).unwrap();
            assert!(Recall::load(path).is_err());
            assert_eq!(disk::read_to_string(path.join(FILE)).unwrap(), invalid);
        }
    }
}
