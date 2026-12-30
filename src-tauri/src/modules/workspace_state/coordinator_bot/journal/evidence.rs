//! Activity links refer to the original message. No attachment is read here.
use super::*;
use crate::modules::workspace_state::task_list::{Entry, EntryKind};

fn request(task: u32, entry: &Entry) -> Option<String> {
    let key = entry.key.as_deref().filter(|key| !key.is_empty())?;
    match entry.kind {
        EntryKind::Comment => Some(format!("comment/{task}/{key}")),
        EntryKind::Answer => {
            let revision = key
                .strip_prefix(&format!("answer/{task}/"))?
                .parse::<u64>()
                .ok()?;
            (key == format!("answer/{task}/{revision}")).then(|| key.to_owned())
        }
        _ => None,
    }
}

impl Writer {
    fn source(&self, task: u32, entry: &Entry) -> Option<TaskMessageSource> {
        let count = entry.images.filter(|&n| n > 0)?;
        let request = request(task, entry)?;
        let (_, turn, seq) = self.index.requests.get(&request)?;
        let pos = self.index.positions.get(seq)?;
        let record = self.disk.read(*pos).ok()?;
        let ChatItem::User { images, .. } = record.item else {
            return None;
        };
        if record.seq != *seq
            || record.turn.as_ref() != Some(turn)
            || record.request.as_ref() != Some(&request)
            || images.len() != count as usize
            || images
                .iter()
                .any(|id| self.index.images.get(id) != Some(turn))
        {
            return None;
        }
        Some(TaskMessageSource {
            entry: entry.id,
            turn: turn.clone(),
            seq: *seq,
        })
    }
}

impl TaskActivity {
    /// Called only after the caller's read permission and task have been checked.
    /// The task remains readable if its journal is no longer available.
    pub(in super::super::super) fn link_messages(&mut self, c: &Context) {
        self.sources.clear();
        if !self.entries.iter().any(|e| e.images.is_some())
            || !directory(&c.workspace, &c.space).is_ok_and(|dir| dir.is_dir())
        {
            return;
        }
        let Ok(handle) = connect(&c.workspace, &c.space) else {
            return;
        };
        let Ok(w) = handle.lock() else { return };
        if w.space != c.space || w.read_only {
            return;
        }
        self.sources = self
            .entries
            .iter()
            .filter_map(|entry| w.source(self.task, entry))
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::workspace_state::task_list::SetBy;
    use base64::{engine::general_purpose::STANDARD, Engine};

    #[test]
    fn evidence_addresses_survive_restart_and_keep_images_in_the_journal() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Context {
            workspace: tmp.path().join("workspace.json"),
            space: SpaceKey {
                id: "s".into(),
                root: "/a".into(),
            },
            activation: 1,
            caller: Caller::Desktop("main".into()),
        };
        let mut journal = open(&c.workspace, &c.space).unwrap();
        let mut bytes = vec![];
        png::Encoder::new(&mut bytes, 2, 1)
            .write_header()
            .unwrap()
            .write_image_data(&[0, 0])
            .unwrap();
        let png = STANDARD.encode(bytes);
        let mut activity = TaskActivity {
            task: 2,
            entries: vec![],
            earlier: false,
            sources: vec![],
        };
        let mut addresses = vec![];
        for (id, kind, token, request) in [
            (1, EntryKind::Comment, "abc", "comment/2/abc"),
            (2, EntryKind::Answer, "answer/2/8", "answer/2/8"),
        ] {
            let turn = format!("turn-{id}");
            let key = TurnKey {
                space: c.space.clone(),
                activation: 1,
                generation: 1,
                turn: turn.clone(),
            };
            let images = [
                journal.stage(&c, &png).unwrap(),
                journal.stage(&c, &png).unwrap(),
            ];
            let message = Message {
                text: "same words",
                images: &images,
                caller: Some(&c),
            };
            let receipt = journal
                .submit(request, message, &key, "desktop", ChatEngine::Codex, None)
                .unwrap();
            addresses.push((id, turn, receipt.seq, images));
            let mut entry = Entry::new(kind, SetBy::Person, 1, "same words");
            entry.key = Some(token.into());
            entry.id = id;
            entry.images = Some(2);
            activity.entries.push(entry);
        }
        drop(journal);
        activity.link_messages(&c);
        assert_eq!(activity.sources.len(), 2);
        let journal = open(&c.workspace, &c.space).unwrap();
        for (address, (id, turn, seq, images)) in activity.sources.iter().zip(addresses) {
            assert_eq!(
                (address.entry, &address.turn, address.seq),
                (id, &turn, seq)
            );
            let encoded = serde_json::to_string(address).unwrap();
            assert!(!encoded.contains(&images[0]) && !encoded.contains(&png));
            let page = journal.page(Some(seq + 1)).unwrap();
            let row = page.records.last().unwrap();
            assert_eq!(row.turn.as_deref(), Some(turn.as_str()));
            assert!(matches!(&row.item, ChatItem::User{images:actual,..} if actual==&images));
            assert_eq!(journal.images(&turn, &images).unwrap().len(), 2);
        }
        let mut other = c.clone();
        other.space.id.push('2');
        activity.link_messages(&other);
        assert!(activity.sources.is_empty());
        activity.task = 3;
        activity.link_messages(&c);
        assert!(activity.sources.is_empty());
        activity.task = 2;
        activity.entries[0].images = Some(1);
        activity.entries[1].key = None;
        activity.link_messages(&c);
        assert!(activity.sources.is_empty());
        c.space.root = "/b".into();
        activity.link_messages(&c);
        assert!(activity.sources.is_empty());
    }
}
