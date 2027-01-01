//! A forgotten note goes from memory: the index, the topics and every record of
//! a tidy run. The chat is the owner's own record and stays as it is.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]
use super::*;
use memory::{fact, normalize, review};
use std::collections::BTreeSet;

/// Rolling compatibility window for hosts predating the separate index.
const KNOWN: usize = 100;

fn facts(text: &str) -> BTreeSet<&str> {
    text.lines().map(fact).filter(|f| !f.is_empty()).collect()
}

fn words(text: &str) -> BTreeSet<String> {
    let words = text.split(|c: char| !c.is_alphanumeric());
    let words = words.filter(|w| !w.is_empty());
    words.map(str::to_lowercase).collect()
}

/// Recognizes a note in any case and punctuation without keeping its words.
fn mark(note: &str) -> Result<String, String> {
    let text = note.to_lowercase();
    let words: Vec<_> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let plain = if words.is_empty() {
        text.trim().to_owned()
    } else {
        words.join(" ")
    };
    let mut mark = super::super::super::super::worker_request::fingerprint(plain)?;
    mark.truncate(16);
    Ok(mark)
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
    /// The copies go first and the note last: after a failure it is still there
    /// to forget again.
    pub(super) fn forget(&mut self, dir: &Path, facts: BTreeSet<String>) -> Result<(), String> {
        let gone = review::forget(dir, facts)?;
        let mut recall = self.memory.recall.clone();
        for note in &gone {
            recall.set(note, true);
        }
        recall.save(dir)?;
        self.memory.recall = recall;
        for note in &gone {
            let mark = mark(note)?;
            self.memory.seen.forgotten.retain(|m| *m != mark);
            self.memory.seen.forgotten.push(mark);
        }
        let over = self.memory.seen.forgotten.len().saturating_sub(KNOWN);
        self.memory.seen.forgotten.drain(..over);
        self.memory.persist(dir)?;
        for name in memory::topics(dir)? {
            let doc = Document::load(dir, &name)?;
            let kept = self.memory.redact(&doc.text);
            if kept != doc.text {
                let saved = doc.save(dir, &kept)?;
                if let Some((revision, _)) = self.memory.seen.authors.get_mut(&name) {
                    *revision = saved.revision;
                }
            }
        }
        self.memory.undo = None;
        Ok(())
    }

    /// Refuses a forgotten note that the bot adds again, unless the owner's own
    /// words in this turn hold at least half of it.
    #[cfg(any(unix, test))]
    pub(super) fn stays_forgotten(&self, old: &str, new: &str) -> Result<(), String> {
        let before = facts(old);
        let owner = words(&self.memory.owner_text);
        for note in facts(new).difference(&before) {
            let own = words(note);
            let asked = !own.is_empty() && own.intersection(&owner).count() * 2 >= own.len();
            let known = self.memory.seen.forgotten.contains(&mark(note)?)
                || self.memory.redact(note) != *note;
            // The request to forget it holds the same words.
            if known && (!asked || self.memory.automatic || !self.memory.removed.is_empty()) {
                return Err("memory_forgotten".into());
            }
        }
        Ok(())
    }

    /// A note that is saved again counts as wanted again.
    pub(super) fn wanted(&mut self, dir: &Path, old: &str, text: &str) -> Result<(), String> {
        let mut changed = false;
        let mut recall = self.memory.recall.clone();
        for note in facts(text).difference(&facts(old)) {
            let mark = mark(note)?;
            self.memory.seen.forgotten.retain(|m| *m != mark);
            changed |= recall.set(note, false);
        }
        if changed {
            recall.save(dir)?;
            self.memory.recall = recall;
        }
        Ok(())
    }

    /// A note that is only left in a topic or in the record of a tidy run.
    #[cfg(any(unix, test))]
    pub(super) fn forget_copy(&mut self, dir: &Path, note: &str) -> Result<(), String> {
        let mut known = review::mentions(dir, note);
        for name in memory::topics(dir)? {
            let doc = Document::load(dir, &name)?;
            known |= doc.text.lines().any(|line| review::same(note, line));
        }
        if !known {
            return Err(CONFLICT.into());
        }
        self.forget(dir, BTreeSet::from([note.to_owned()]))?;
        self.memory.removed.insert(note.to_owned());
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

impl State {
    /// Only the fresh words typed directly by the owner can restore a note.
    /// Comments and decisions include a task title and earlier questions. Never
    /// send that copy unfiltered, or count it as a request to remember it.
    pub(in super::super) fn begin(
        &mut self,
        job: &mut Job,
        host: &dyn Host,
        digest: String,
        bound: bool,
    ) {
        self.removed.clear();
        self.include = job.include_memory;
        self.allowed = self.include && host.current(&job.context, &job.memory_permission());
        self.automatic = job.automatic;
        if bound || job.automatic || job.continuing || job.restored || job.review.is_some() {
            job.input = self.redact(&job.input);
        } else {
            let own = own_words(&job.input);
            if own.len() < job.input.len() {
                let quote = &job.input[..job.input.len() - own.len()];
                job.input = self.redact(quote) + own;
            }
        }
        self.owner_text = if job.automatic || job.continuing {
            String::new()
        } else {
            own_words(&job.input).into()
        };
        self.changed = false;
        self.expected = digest;
    }

    pub(in super::super) fn redact(&self, text: &str) -> String {
        self.recall.redact(text)
    }

    pub(super) fn sanitize_page(&self, page: &mut ChatPage) {
        for record in &mut page.records {
            let s = match &mut record.item {
                ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => text,
                ChatItem::Worker { summary, .. } | ChatItem::Tool { summary, .. } => summary,
                ChatItem::MindMap { title, .. } => title,
                _ => continue,
            };
            *s = self.redact(s);
        }
    }

    pub(in super::super) fn sanitize_work(&self, work: &mut context::Work) {
        for row in work.tasks.iter_mut().chain(&mut work.follow) {
            self.recall.project(row);
        }
        self.recall.project(&mut work.workers);
    }

    #[cfg(any(unix, test))]
    pub(super) fn visible_topics(&self, dir: &Path) -> Result<Value, String> {
        let mut topics = memory::topics(dir)?;
        topics.retain(|name| self.redact(name) == *name);
        Ok(json!({"topics":topics}))
    }
}
