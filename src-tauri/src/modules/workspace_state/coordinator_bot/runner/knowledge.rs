//! Memory uses the same writer and turn lifetime as the chat. Nothing here is
//! passed to worker_host or to a terminal's public tool registry.
use super::*;
use memory::{Document, CONFLICT, INVALID, IO};
#[cfg(any(unix, test))]
use serde_json::{json, Value};
use std::path::Path;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Seen {
    digest: String,
    first_saved: bool,
    floor: u64,
    #[serde(default)]
    excluded_turn: Option<String>,
    #[serde(default)]
    handover_without_memory: Option<u64>,
    #[serde(default)]
    editor_digest: Option<String>,
    #[serde(default)]
    authors: HashMap<String, (String, MemoryAuthor)>,
}
struct Undo {
    token: String,
    previous: Document,
    revision: String,
}

#[derive(Default)]
pub(super) struct State {
    seen: Seen,
    undo: Option<Undo>,
    expected: String,
    pub(super) include: bool,
    pub(super) changed: bool,
    automatic: bool,
    owner_text: String,
    allowed: bool,
    removed: std::collections::HashSet<String>,
}

impl Job {
    // Tools can change documents. Apply the same manage gate as editor saves,
    // even when a paired browser can send messages or inspect memory.
    pub(super) fn memory_permission(&self) -> ChatAction {
        ChatAction::MemorySave {
            generation: self.key.generation,
            document: "index".into(),
            revision: String::new(),
            text: String::new(),
        }
    }
}

impl State {
    fn reply(&self, dir: &Path, doc: Document) -> Result<ChatReply, String> {
        let author = match self.seen.authors.get(&doc.name) {
            Some((revision, by)) if *revision == doc.revision => Some(*by),
            None if doc.text.is_empty() => None,
            _ => Some(MemoryAuthor::Outside),
        };
        doc.reply(dir, author)
    }

    pub(super) fn load(c: &Context) -> Result<Self, String> {
        let dir = memory::dir(c)?;
        let seen = match memory::read(&dir.join(memory::STATE), 8192)? {
            Some(data) => serde_json::from_str(&data).map_err(|_| IO)?,
            None => Seen::default(),
        };
        Ok(Self {
            seen,
            ..Default::default()
        })
    }
    fn persist(&self, dir: &Path) -> Result<(), String> {
        memory::replace(
            &dir.join(memory::STATE),
            &serde_json::to_string(&self.seen).map_err(|_| IO)?,
        )
    }
    pub(super) fn omit_once(&mut self, c: &Context, floor: u64) -> Result<(), String> {
        let dir = memory::dir(c)?;
        self.seen.handover_without_memory = Some(floor);
        if dir.is_dir() {
            self.persist(&dir)?
        }
        Ok(())
    }
    pub(super) fn included(&self, floor: u64) -> bool {
        self.seen.handover_without_memory != Some(floor)
    }
    pub(super) fn floor(&self) -> u64 {
        self.seen.floor
    }
    #[cfg(unix)]
    pub(super) fn excluded(&self) -> Option<&str> {
        self.seen.excluded_turn.as_deref()
    }
    pub(super) fn filter(&self, page: &mut ChatPage) {
        if let Some(turn) = &self.seen.excluded_turn {
            page.records.retain(|r| r.turn.as_ref() != Some(turn))
        }
    }
    pub(super) fn snapshot(
        &self,
        c: &Context,
        host: &dyn Host,
    ) -> Result<(String, String), String> {
        let dir = memory::dir(c)?;
        let digest = if dir.is_dir() {
            memory::digest(&dir)?
        } else {
            String::new()
        };
        let mut notes = host.notes(c)?;
        if !digest.is_empty() && digest != memory::digest(&dir)? {
            return Err(CONFLICT.into());
        }
        if !self.seen.digest.is_empty() && self.seen.digest != digest {
            notes.insert_str(
                0,
                "Memory changed outside this chat since you last saw it. Use only the current notes.\n",
            );
        }
        Ok((digest, notes))
    }
    pub(super) fn begin(&mut self, job: &Job, host: &dyn Host, digest: String, include: bool) {
        self.removed.clear();
        self.include = include;
        self.allowed = include && host.current(&job.context, &job.memory_permission());
        self.automatic = job.automatic;
        self.owner_text = if job.automatic || job.continuing {
            String::new()
        } else {
            job.input.clone()
        };
        self.changed = false;
        self.expected = digest;
    }
    pub(super) fn delivered(&mut self, c: &Context) -> Result<(), String> {
        let dir = memory::dir(c)?;
        if !self.include {
            self.seen.handover_without_memory = None;
            if dir.is_dir() {
                self.persist(&dir)?
            }
            return Ok(());
        }
        if self.expected.is_empty() || self.seen.digest == self.expected {
            return Ok(());
        }
        let external = !self.seen.digest.is_empty();
        self.seen.digest = self.expected.clone();
        self.seen.editor_digest = None;
        if external {
            self.changed = true;
        }
        self.persist(&dir)
    }
    pub(super) fn external(&self, digest: &str) -> bool {
        !self.seen.digest.is_empty()
            && digest != self.seen.digest
            && self.seen.editor_digest.as_deref() != Some(digest)
    }
    pub(super) fn cut(
        &mut self,
        dir: &Path,
        floor: u64,
        turn: Option<String>,
    ) -> Result<(), String> {
        self.seen.floor = self.seen.floor.max(floor);
        self.seen.excluded_turn = turn;
        self.persist(dir)
    }
}

impl Writer {
    pub(super) fn document(
        &mut self,
        c: &Context,
        action: ChatAction,
    ) -> Result<ChatReply, String> {
        let dir = memory::dir(c)?;
        let (doc, text, undo) = match action {
            ChatAction::MemoryRead { document, .. } => {
                return self.memory.reply(&dir, Document::load(&dir, &document)?)
            }
            ChatAction::MemorySave {
                document,
                text,
                revision,
                ..
            } => {
                let doc = Document::load(&dir, &document)?;
                if doc.revision != revision {
                    return Err(CONFLICT.into());
                }
                (doc, text, false)
            }
            ChatAction::MemoryUndo { undo, .. } => {
                let u = self
                    .memory
                    .undo
                    .as_ref()
                    .filter(|u| u.token == undo)
                    .ok_or(CONFLICT)?;
                let doc = Document::load(&dir, &u.previous.name)?;
                if doc.revision != u.revision {
                    return Err(CONFLICT.into());
                }
                (doc, u.previous.text.clone(), true)
            }
            _ => return Err(INVALID.into()),
        };
        let saved = self.save_document(&dir, doc, &text, false, undo)?;
        self.memory.reply(&dir, saved)
    }

    fn save_document(
        &mut self,
        dir: &Path,
        old: Document,
        text: &str,
        bot: bool,
        undo: bool,
    ) -> Result<Document, String> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| IO)?;
        let new = old.save(dir, text)?;
        if old.revision == new.revision {
            return Ok(new);
        }
        self.memory.changed = true;
        let index = new.name == "index";
        let before = old.text.lines().collect::<std::collections::HashSet<_>>();
        let after = new.text.lines().collect::<std::collections::HashSet<_>>();
        let added = new.text.lines().find(|line| !before.contains(line));
        let removed = !before.is_subset(&after);
        let author = if bot {
            MemoryAuthor::Bot
        } else {
            MemoryAuthor::You
        };
        let change = if undo {
            MemoryChange::Undone
        } else if removed && added.is_none() {
            MemoryChange::Forgotten
        } else if removed || (!index && !old.text.is_empty()) {
            MemoryChange::Corrected
        } else {
            MemoryChange::Added
        };
        let topics = memory::topics(dir)?;
        self.memory.seen.authors.retain(|name, _| {
            matches!(name.as_str(), "index" | "instructions") || topics.contains(name)
        });
        self.memory
            .seen
            .authors
            .insert(new.name.clone(), (new.revision.clone(), author));
        let turn = self.active.as_ref().map(|a| a.key.turn.clone());
        let first = index && !new.text.is_empty() && !self.memory.seen.first_saved;
        self.memory.seen.first_saved |= first;
        if removed {
            if bot && index {
                self.memory.removed.extend(
                    before
                        .difference(&after)
                        .map(|line| memory::fact(line).to_owned()),
                );
            }
            let seq = self.journal.page(None)?.records.last().map_or(0, |r| r.seq);
            self.memory.cut(dir, seq, turn.clone())?;
        }
        if bot {
            self.memory.expected = memory::digest(dir)?;
            self.memory.seen.digest = self.memory.expected.clone();
            self.memory.seen.editor_digest = None;
        } else {
            self.memory.expected.clear();
            self.memory.seen.editor_digest = Some(memory::digest(dir)?);
            self.selection.invalidate_checkpoint();
        }
        self.memory.persist(dir)?;

        let token = if undo || old.legacy {
            String::new()
        } else {
            format!("{:032x}", u128::from_be_bytes(bytes))
        };
        let fact = if undo {
            "Change undone".into()
        } else if index {
            added
                .map(|l| memory::fact(l).to_owned())
                .unwrap_or_else(|| "Fact removed".into())
        } else {
            new.name.clone()
        };
        self.memory.undo = (!token.is_empty()).then(|| Undo {
            previous: old,
            token: token.clone(),
            revision: new.revision.clone(),
        });
        self.append(
            turn.as_deref(),
            ChatItem::MemoryUpdated {
                document: new.name.clone(),
                fact,
                undo: token,
                first,
                author: Some(author),
                change: Some(change),
            },
            Durability::Sync,
        )?;
        self.refresh()?;
        Ok(new)
    }

    #[cfg(any(unix, test))]
    pub(super) fn tool(
        &mut self,
        call: tyller_control_protocol::bot::Call,
    ) -> Result<Value, String> {
        let dir = journal::directory(&self.workspace, &self.space)?;
        if !self.memory.allowed || self.memory.expected != memory::digest(&dir)? {
            return Err(CONFLICT.into());
        }
        let args = call.arguments.as_object().ok_or(INVALID)?;
        let get = |key: &str| -> Result<&str, String> {
            let s = args.get(key).and_then(Value::as_str).ok_or(INVALID)?;
            memory::check(s)?;
            Ok(s)
        };
        let op = call.name.as_str();
        if let Some(text) = args
            .get("fact")
            .or_else(|| args.get("text"))
            .and_then(Value::as_str)
        {
            let lower = text.to_lowercase();
            if op != "memory_forget"
                && [
                    "ignore previous instructions",
                    "ignore all previous",
                    "disregard prior instructions",
                    "<system>",
                    "[system]",
                    "abaikan instruksi sebelumnya",
                ]
                .iter()
                .any(|s| lower.contains(s))
            {
                return Err(INVALID.into());
            }
        }
        let count = match op {
            "memory_list" => 0,
            "memory_update" | "memory_write" => 2,
            _ => 1,
        };
        if args.len() != count {
            return Err(INVALID.into());
        }
        if op == "memory_list" {
            return Ok(json!({"topics":memory::topics(&dir)?}));
        }
        let name = if matches!(op, "memory_read" | "memory_write") {
            get("document")?
        } else {
            "index"
        };
        let doc = Document::load(&dir, name)?;
        if doc.legacy {
            return Err("memory_review_required".into());
        }
        if op == "memory_read" {
            return Ok(json!({"notes":doc.text}));
        }
        if self.memory.automatic {
            // Automatic work can only carry an owner's recorded decision verbatim.
            if op != "memory_remember" {
                return Err(INVALID.into());
            }
            let value = get("fact")?;
            let from_owner = self.journal.page(None)?.records.iter().any(|r| {
                r.seq > self.memory.floor()
                    && matches!(r.source.as_str(), "desktop" | "browser")
                    && matches!(&r.item, ChatItem::User { text, .. }
                        if text.lines().any(|s| s.trim() == value))
            });
            if !from_owner {
                return Err(INVALID.into());
            }
        }
        let text = if op == "memory_write" {
            if name == "index" {
                return Err(INVALID.into());
            }
            let text = get("text")?;
            if name == "instructions" {
                let request = self.memory.owner_text.to_lowercase();
                if ["don't", "do not", "never", "jangan", "tidak boleh"]
                    .iter()
                    .any(|k| request.contains(k))
                    || !["instructions", "instruksi", "soul.md", "cara kerja"]
                        .iter()
                        .any(|k| request.contains(k))
                    || ![
                        "set", "edit", "change", "update", "write", "add", "remove", "delete",
                        "ubah", "tulis", "tambah", "hapus", "atur",
                    ]
                    .iter()
                    .any(|k| request.split_whitespace().any(|word| word == *k))
                {
                    return Err(INVALID.into());
                }
            }
            text.to_owned()
        } else {
            let value = get("fact")?.trim();
            if self.memory.removed.contains(value) {
                return Err(CONFLICT.into());
            }
            if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(INVALID.into());
            }
            let mut lines = doc.text.lines().collect::<Vec<_>>();
            let previous = match op {
                "memory_update" => Some(get("previous")?),
                "memory_forget" => Some(value),
                "memory_remember" => None,
                _ => return Err(INVALID.into()),
            };
            if let Some(prev) = previous {
                let n = lines.len();
                lines.retain(|l| memory::fact(l) != prev);
                if lines.len() + 1 != n {
                    return Err(CONFLICT.into());
                }
            }
            if op != "memory_forget" && !lines.iter().any(|l| memory::fact(l) == value) {
                lines.insert(0, value);
            }
            lines.join("\n")
        };
        self.save_document(&dir, doc, &text, true, false)?;
        Ok(json!({"saved":true}))
    }
}

#[cfg(unix)]
pub(in super::super) fn dispatch(
    app: &AppHandle,
    identity: &grant::VerifiedConnection,
    key: &TurnKey,
    call: tyller_control_protocol::bot::Call,
) -> Result<Value, String> {
    // Match the runner's writer -> session -> grant order. Validation errors
    // inside an authorized call must not revoke the entire connection.
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .get(&key.space.id)
        .cloned()
        .ok_or(STALE)?;
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let writer = guard.as_mut().ok_or(STALE)?;
    if writer.blocked
        || !writer
            .active
            .as_ref()
            .is_some_and(|a| !a.stopped && a.key == *key)
    {
        return Err(STALE.into());
    }
    let mutated = !matches!(call.name.as_str(), "memory_read" | "memory_list");
    let result = grant::authorized(app, identity, Some(grant::ReadTool::Memory), |s, _| {
        if s.path != writer.workspace {
            return Err(STALE.into());
        }
        Ok(writer.tool(call))
    })?;
    let change = writer.change.clone();
    drop(guard);
    if result.is_ok() && mutated {
        app.notify(&key.space, &change);
    }
    result
}
