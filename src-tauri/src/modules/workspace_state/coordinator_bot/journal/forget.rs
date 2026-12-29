//! Takes the words of forgotten notes out of the records themselves. A segment
//! is replaced as a whole, so a crash leaves the old or the new one.
use super::*;
use memory::Words;
use std::io;

/// Texts that are stored in pieces: a long message, and a reply as it came in.
type Whole = (Option<String>, Option<(Option<u64>, bool)>);

fn whole(r: &mut ChatRecord) -> Option<(Whole, &mut String)> {
    let turn = r.turn.clone();
    match &mut r.item {
        ChatItem::User { text, .. } => Some(((turn, None), text)),
        ChatItem::Assistant {
            text,
            batch,
            partial,
            ..
        } => Some(((turn, Some((*batch, *partial))), text)),
        _ => None,
    }
}

fn clean(item: &mut ChatItem, words: &Words, undos: &[String]) -> bool {
    match item {
        ChatItem::MemoryUpdated { fact, undo, .. } => {
            let over = undos.contains(undo);
            if over {
                undo.clear();
            }
            if words.is(fact) {
                *fact = "Forgotten note".into();
                return true;
            }
            words.clean(fact) || over
        }
        ChatItem::Tool { summary, .. } | ChatItem::Worker { summary, .. } => words.clean(summary),
        ChatItem::MindMap { title, .. } => words.clean(title),
        ChatItem::EffectEnded {
            receipt: Some(receipt),
            ..
        } => words.clean(receipt),
        ChatItem::Closed(c) => {
            let texts = [Some(&mut c.title), Some(&mut c.result)];
            let more = [c.decision.as_mut(), c.verdict.as_mut()];
            let mut any = false;
            for text in texts.into_iter().chain(more).flatten() {
                any |= words.clean(text);
            }
            any
        }
        _ => false,
    }
}

impl super::Writer {
    // shortcut: reads the whole journal into memory, index by turn when it outgrows the storage warning
    pub(super) fn forget(&mut self, words: &Words, undos: &[String]) -> io::Result<()> {
        if self.read_only {
            return Err(io::ErrorKind::ReadOnlyFilesystem.into());
        }
        let mut segments = vec![];
        let mut texts: HashMap<Whole, String> = HashMap::new();
        for segment in 0..=self.disk.segment {
            let path = self.disk.path(segment);
            if !path.try_exists()? {
                continue;
            }
            let mut rows = vec![];
            for line in std::fs::read(path)?.split_inclusive(|b| *b == b'\n') {
                let (first, mut record) = disk::decode(line)?;
                if let Some((key, text)) = whole(&mut record) {
                    texts.entry(key).or_default().push_str(text);
                }
                rows.push((first, record));
            }
            segments.push((segment, rows));
        }
        texts.retain(|_, text| words.clean(text));
        let mut at: HashMap<Whole, usize> = HashMap::new();
        let mut generation = 1;
        for (segment, mut rows) in segments {
            let mut changed = false;
            for (_, r) in &mut rows {
                match r.item {
                    ChatItem::Choice { pending: false, .. } => generation += 1,
                    ChatItem::EngineChanged { generation: g, .. } => generation = g,
                    _ => (),
                }
                changed |= clean(&mut r.item, words, undos);
                let Some((key, text)) = whole(r) else {
                    continue;
                };
                let Some(full) = texts.get(&key) else {
                    continue;
                };
                let start = at.entry(key).or_default();
                let part = &full[*start..*start + text.len()];
                *start += text.len();
                changed |= text != part;
                part.clone_into(text);
                self.sign(r, full, generation)?;
            }
            if changed {
                let last = segment == self.disk.segment;
                let (size, positions) = self.disk.rewrite(segment, &rows)?;
                self.index.positions.extend(positions);
                if last {
                    self.disk.offset = size;
                }
            }
        }
        self.disk.checkpoint(&self.index)
    }

    /// A message is stored with a digest of its text.
    fn sign(&mut self, r: &mut ChatRecord, text: &str, generation: u64) -> io::Result<()> {
        let ChatItem::User {
            images,
            fingerprint,
            ..
        } = &mut r.item
        else {
            return Ok(());
        };
        let known = r
            .request
            .as_ref()
            .and_then(|id| self.index.requests.get_mut(id));
        let (digest, _, first) = known.ok_or(io::ErrorKind::InvalidData)?;
        // Only the first piece names the images.
        if *first == r.seq {
            *digest = media::digest(generation, text, images).map_err(io::Error::other)?;
        }
        fingerprint.clone_from(digest);
        Ok(())
    }
}
