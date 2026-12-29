//! What the owner wants forgotten goes from every record at once. The copies go
//! first and the note last: after a failure it is still there to forget again.
use super::*;
use memory::{fact, normalize, review, Words};
use std::collections::BTreeSet;

fn facts(text: &str) -> BTreeSet<&str> {
    text.lines().map(fact).filter(|f| !f.is_empty()).collect()
}

/// The notes that a save takes away for good. A corrected one stays in its undo.
pub(super) fn gone(old: &Document, text: &str, by: By) -> Result<BTreeSet<String>, String> {
    if old.name != "index" || matches!(by, By::Undo | By::Tidy(_)) {
        return Ok(BTreeSet::new());
    }
    memory::check(text)?;
    let new = normalize(text)?;
    if new.len() > MEMORY_BYTES {
        return Err(INVALID.into());
    }
    let (before, after) = (facts(&old.text), facts(&new));
    let added: Vec<_> = after.difference(&before).collect();
    let corrected = |note: &str| match by {
        By::You => added.iter().any(|new| review::alike(note, new)),
        _ => !added.is_empty(),
    };
    let gone = before.difference(&after).filter(|note| !corrected(note));
    Ok(gone.map(|note| note.to_string()).collect())
}

impl Writer {
    pub(super) fn forget(&mut self, dir: &Path, facts: BTreeSet<String>) -> Result<(), String> {
        let mut facts = facts;
        let undos = review::forget(dir, &mut facts)?;
        let words = Words::new(&facts)?;
        self.journal.forget(&words, &undos)?;
        for name in memory::topics(dir)? {
            let doc = Document::load(dir, &name)?;
            let lines = doc.text.lines();
            let kept: Vec<_> = lines.filter(|line| !words.is(fact(line))).collect();
            if kept.len() < doc.text.lines().count() {
                let saved = doc.save(dir, &kept.join("\n"))?;
                if let Some((revision, _)) = self.memory.seen.authors.get_mut(&name) {
                    *revision = saved.revision;
                }
            }
        }
        self.wake.forget(&words);
        self.wake.save(self)?;
        self.memory.undo = None;
        // An open chat asks for whole pages again.
        self.windows = Default::default();
        if self.active.is_some() {
            self.memory.forgotten.push(words);
        }
        Ok(())
    }

    /// The reply about it may repeat the words. They go when the turn ends.
    pub(in super::super) fn forget_reply(&mut self) {
        let words = std::mem::take(&mut self.memory.forgotten);
        let failed = |w: &Words| self.journal.forget(w, &[]).is_err();
        self.memory.forgotten = words.into_iter().filter(failed).collect();
        if !self.memory.forgotten.is_empty() {
            log::warn!("A forgotten note may still stand in the last reply");
        }
        self.windows = Default::default();
    }

    /// A note that is only left in a topic or in the record of a tidy run.
    #[cfg(any(unix, test))]
    pub(super) fn forget_copy(&mut self, dir: &Path, note: &str) -> Result<(), String> {
        let words = Words::new(&BTreeSet::from([note.to_owned()]))?;
        let mut known = review::mentions(dir, &words);
        for name in memory::topics(dir)? {
            let doc = Document::load(dir, &name)?;
            known |= doc.text.lines().any(|line| words.is(fact(line)));
        }
        if !known {
            return Err(CONFLICT.into());
        }
        self.forget(dir, BTreeSet::from([note.to_owned()]))?;
        let turn = self.active.as_ref().map(|a| a.key.turn.clone());
        let seq = self.journal.page(None)?.records.last().map_or(0, |r| r.seq);
        self.memory.changed = true;
        self.memory.expected = memory::digest(dir)?;
        self.memory.seen.digest = self.memory.expected.clone();
        self.memory.cut(dir, seq, turn.clone())?;
        let row = ChatItem::MemoryUpdated {
            document: "index".into(),
            fact: "Fact removed".into(),
            undo: String::new(),
            first: false,
            author: Some(MemoryAuthor::Bot),
            change: Some(MemoryChange::Forgotten),
        };
        self.append(turn.as_deref(), row, Durability::Sync)?;
        self.refresh().map(|_| ())
    }
}
