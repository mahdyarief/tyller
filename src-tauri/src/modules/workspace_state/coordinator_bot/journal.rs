use super::*;
use std::path::Path;

pub enum Durability {
    Checkpoint,
    Sync,
}

pub struct Receipt {
    pub turn: String,
    pub seq: u64,
    pub duplicate: bool,
}

pub struct Recovery {
    pub generation: u64,
    pub queued: Vec<String>,
    pub uncertain: Vec<String>,
    pub read_only: bool,
}

/// One writer per Space. Assign sequence, revision and timestamp inside the writer.
#[derive(Clone, Default)]
pub struct Choices {
    pub revision: u64,
    pub effort: Option<String>,
    pub remembered: HashMap<ChatEngine, Option<String>>,
    pub pending: Option<(u64, ChatChoice)>,
    pub floor: u64,
    pub conversation: Conversation,
}

#[derive(Clone, Default)]
pub struct Conversation {
    pub start: u64,
    // Only an interrupted turn can continue across an idle boundary.
    pub interrupted: Option<(String, u64)>,
}

pub struct Message<'a> {
    pub text: &'a str,
    pub images: &'a [String],
    pub caller: Option<&'a Context>,
}
pub trait Journal: Send {
    fn interruption(&self) -> Result<Option<restart::Break>, String> {
        Ok(None)
    }
    fn saved(&self, _turn: &str) -> Result<Option<restart::Saved>, String> {
        Ok(None)
    }
    fn stage(&self, _: &Context, _: &str) -> Result<String, String> {
        Err(ERROR.into())
    }
    fn images(&self, _: &str, _: &[String]) -> Result<Vec<media::Image>, String> {
        Err(ERROR.into())
    }
    #[cfg(test)]
    fn accept(
        &mut self,
        request: &str,
        text: &str,
        key: &TurnKey,
        source: &str,
        engine: ChatEngine,
        model: Option<&str>,
    ) -> Result<Receipt, String> {
        self.submit(
            request,
            Message {
                text,
                images: &[],
                caller: None,
            },
            key,
            source,
            engine,
            model,
        )
    }
    fn choices(&self) -> Result<Choices, String> {
        Ok(Choices::default())
    }
    fn recover(&mut self) -> Result<Recovery, String>;
    fn accepted_turn(&self, _: &str, _: u64, _: Message<'_>) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Sync before returning. Reject a reused request key with a different payload.
    fn submit(
        &mut self,
        request: &str,
        message: Message<'_>,
        key: &TurnKey,
        source: &str,
        engine: ChatEngine,
        model: Option<&str>,
    ) -> Result<Receipt, String>;
    fn append(&mut self, record: ChatRecord, durability: Durability) -> Result<u64, String>;
    fn read(&self, seq: u64) -> Result<Option<ChatRecord>, String>;
    /// Exclusive cursor. None selects the newest page. Return oldest first.
    fn page(&self, before: Option<u64>) -> Result<ChatPage, String>;
    fn search(&self, _query: &str, _before: Option<u64>) -> Result<ChatReply, String> {
        Err(ERROR.into())
    }
    fn metadata(&self, activation: u64) -> Result<(ChatEngine, ChatChanged), String> {
        let snapshot = self.snapshot(activation)?;
        Ok((snapshot.engine, snapshot.change))
    }
    fn snapshot(&self, activation: u64) -> Result<ChatSnapshot, String>;
}

mod closures;
mod disk;
#[cfg(unix)]
pub(super) mod history;
pub(super) mod media;
#[cfg(unix)]
pub(super) mod mindmap;
pub(super) mod receipts;
mod replay;
pub(super) mod restart;
mod search;
mod split;
#[cfg(test)]
mod tests;

use super::super::worker_request::fingerprint;
use disk::{Disk, Position};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, Weak},
};

const ERROR: &str = "journal_unavailable";
type Slot = OnceLock<Result<Mutex<Writer>, String>>;
type Writers = HashMap<PathBuf, Weak<Slot>>;
static WRITERS: LazyLock<Mutex<Writers>> = LazyLock::new(Default::default);

pub(in super::super) fn directory(workspace: &Path, space: &SpaceKey) -> Result<PathBuf, String> {
    let key = fingerprint((&space.id, &space.root))?;
    Ok(workspace.with_file_name(format!("coordinator-{key}")))
}

pub fn open(workspace: &Path, space: &SpaceKey) -> Result<Box<dyn Journal>, String> {
    Ok(Box::new(connect(workspace, space)?))
}

/// Host-only export to a user-selected parent. Never expires live history.
pub fn archive(workspace: &Path, space: &SpaceKey, parent: &Path) -> Result<PathBuf, String> {
    let handle = connect(workspace, space)?;
    let writer = handle.lock()?;
    writer
        .disk
        .archive(parent, &writer.index)
        .map_err(|_| ERROR.into())
}

fn connect(workspace: &Path, space: &SpaceKey) -> Result<Handle, String> {
    let dir = directory(workspace, space)?;
    let mut writers = WRITERS.lock().map_err(|_| ERROR)?;
    writers.retain(|_, w| w.strong_count() > 0);
    let shared = writers
        .get(&dir)
        .and_then(Weak::upgrade)
        .unwrap_or_else(|| {
            let slot = Arc::new(Slot::new());
            writers.insert(dir.clone(), Arc::downgrade(&slot));
            slot
        });
    drop(writers);
    shared
        .get_or_init(|| {
            let disk = Disk::open(&dir).map_err(|_| ERROR)?;
            let mut writer = Writer {
                space: space.clone(),
                disk,
                index: Index::default(),
                read_only: false,
            };
            writer.restore().map_err(|_| ERROR)?;
            writer.sweep();
            Ok(Mutex::new(writer))
        })
        .as_ref()
        .map_err(Clone::clone)?;
    Ok(Handle(shared))
}

pub fn remove(workspace: &Path, space: &SpaceKey) -> Result<(), String> {
    let dir = directory(workspace, space)?;
    let mut writers = WRITERS.lock().map_err(|_| ERROR)?;
    if writers.get(&dir).and_then(Weak::upgrade).is_some() {
        return Err("journal_busy".into());
    }
    writers.remove(&dir);
    disk::remove(&dir).map_err(|_| ERROR.into())
}

#[derive(Default, serde::Serialize)]
struct Index {
    #[serde(skip)]
    restart: restart::History,
    #[serde(skip)]
    choices: Choices,
    revision: u64,
    generation: u64,
    #[serde(skip)]
    images: HashMap<String, String>,
    requests: HashMap<String, (String, String, u64)>,
    states: HashMap<String, TurnState>,
    queued: Vec<String>,
    effects: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    tool_calls: HashMap<String, (String, Option<u64>)>,
    #[serde(skip)]
    engine: Option<ChatEngine>,
    #[serde(skip)]
    closed: HashMap<u32, (u64, u64)>,
    #[serde(skip)]
    mapped_turn: Option<String>,
    active: Option<String>,
    latest: Option<TurnState>,
    #[serde(skip)]
    latest_answer: HashMap<String, u64>,
    #[serde(skip)]
    positions: BTreeMap<u64, Position>,
}

struct Writer {
    space: SpaceKey,
    disk: Disk,
    index: Index,
    read_only: bool,
}

struct Handle(Arc<Slot>);
impl Handle {
    fn lock(&self) -> Result<MutexGuard<'_, Writer>, String> {
        self.0
            .get()
            .and_then(|result| result.as_ref().ok())
            .ok_or(ERROR)?
            .lock()
            .map_err(|_| ERROR.into())
    }
}

impl Journal for Handle {
    fn interruption(&self) -> Result<Option<restart::Break>, String> {
        Ok(self.lock()?.index.restart.interrupted.clone())
    }
    fn saved(&self, turn: &str) -> Result<Option<restart::Saved>, String> {
        self.lock()?.saved(turn)
    }
    fn stage(&self, c: &Context, data: &str) -> Result<String, String> {
        self.lock()?.stage(c, data)
    }
    fn images(&self, turn: &str, ids: &[String]) -> Result<Vec<media::Image>, String> {
        self.lock()?.images(ids, Some(turn))
    }
    fn accepted_turn(
        &self,
        request: &str,
        generation: u64,
        message: Message<'_>,
    ) -> Result<Option<String>, String> {
        let digest = media::digest(generation, message.text, message.images)?;
        media::check_owner(message.caller, message.images)?;
        Ok(self
            .lock()?
            .index
            .requests
            .get(request)
            .filter(|(old, _, _)| *old == digest)
            .map(|(_, turn, _)| turn.clone()))
    }
    fn choices(&self) -> Result<Choices, String> {
        Ok(self.lock()?.index.choices.clone())
    }
    fn recover(&mut self) -> Result<Recovery, String> {
        let w = self.lock()?;
        let i = &w.index;
        let mut uncertain: Vec<_> = i
            .states
            .iter()
            .filter(|(t, s)| **s == TurnState::Uncertain || i.effects.contains_key(*t))
            .map(|(t, _)| t.clone())
            .collect();
        uncertain.sort();
        Ok(Recovery {
            generation: i.generation,
            queued: i.queued.clone(),
            uncertain,
            read_only: w.read_only,
        })
    }

    fn submit(
        &mut self,
        request: &str,
        message: Message<'_>,
        key: &TurnKey,
        source: &str,
        engine: ChatEngine,
        model: Option<&str>,
    ) -> Result<Receipt, String> {
        let mut w = self.lock()?;
        let Message {
            text,
            images,
            caller,
        } = message;
        if key.space != w.space
            || request.trim().is_empty()
            || request.len() > 128
            || (text.trim().is_empty() && images.is_empty())
            || text.len() > INPUT_BYTES
            || key.turn.trim().is_empty()
            || key.turn.len() > 128
        {
            return Err("invalid_request".into());
        }
        let digest = media::digest(key.generation, text, images)?;
        media::check_owner(caller, images)?;
        if let Some((old, turn, seq)) = w.index.requests.get(request) {
            if old != &digest {
                return Err("request_conflict".into());
            }
            return Ok(Receipt {
                turn: turn.clone(),
                seq: *seq,
                duplicate: true,
            });
        }
        if w.index.generation != key.generation || w.index.states.contains_key(&key.turn) {
            return Err("stale_context".into());
        }
        w.images(images, None)?;
        let user = ChatRecord {
            version: 1,
            seq: 0,
            timestamp_ms: 0,
            revision: 0,
            turn: Some(key.turn.clone()),
            request: Some(request.into()),
            source: source.into(),
            engine,
            model: model.map(String::from),
            item: ChatItem::User {
                images: images.to_vec(),
                text: text.into(),
                fingerprint: digest,
            },
        };
        let queued = ChatRecord {
            item: ChatItem::Turn {
                state: TurnState::Queued,
                context: None,
                stats: None,
                reason: caller
                    .map(|c| restart::Origin::encode(c, key.generation))
                    .transpose()?,
            },
            ..user.clone()
        };
        let seq = w.write(vec![user, queued])?;
        Ok(Receipt {
            turn: key.turn.clone(),
            seq,
            duplicate: false,
        })
    }

    fn append(&mut self, record: ChatRecord, _durability: Durability) -> Result<u64, String> {
        let mut w = self.lock()?;
        if matches!(record.item, ChatItem::User { .. }) || !w.index.valid(&record) {
            return Err("invalid_record".into());
        }
        // Even checkpoints are durable, so a quiet stream needs no timer.
        w.write(vec![record])?;
        Ok(w.index.revision)
    }

    fn read(&self, seq: u64) -> Result<Option<ChatRecord>, String> {
        let w = self.lock()?;
        w.index
            .positions
            .get(&seq)
            .map(|p| w.disk.read(*p).map_err(|_| ERROR.into()))
            .transpose()
    }
    fn page(&self, before: Option<u64>) -> Result<ChatPage, String> {
        self.lock()?.page(before)
    }
    fn search(&self, query: &str, before: Option<u64>) -> Result<ChatReply, String> {
        self.lock()?.search(query, before)
    }
    fn metadata(&self, activation: u64) -> Result<(ChatEngine, ChatChanged), String> {
        Ok(self.lock()?.metadata(activation))
    }
    fn snapshot(&self, activation: u64) -> Result<ChatSnapshot, String> {
        let w = self.lock()?;
        let i = &w.index;
        let (engine, change) = w.metadata(activation);
        Ok(ChatSnapshot {
            image_support: Some(ImageSupport::Unsupported),
            cli_only: None,
            can_assign: false,
            can_stop: false,
            change,
            engine,
            available: false,
            active_turn: i.active.clone(),
            state: i
                .active
                .as_ref()
                .and_then(|t| i.states.get(t).copied())
                .or(i.latest),
            read_only: w.read_only,
            storage_warning: w.disk.bytes >= WARN_BYTES,
            page: w.page(None)?,
        })
    }
}

impl Writer {
    fn metadata(&self, activation: u64) -> (ChatEngine, ChatChanged) {
        (
            self.index.engine.unwrap_or(registry::DEFAULT),
            ChatChanged {
                activation_epoch: activation,
                generation: self.index.generation,
                revision: self.index.revision,
                ..Default::default()
            },
        )
    }

    fn page(&self, before: Option<u64>) -> Result<ChatPage, String> {
        let mut records = Vec::new();
        let mut next_before = None;
        let mut bytes = 64;
        for (_, pos) in self
            .index
            .positions
            .range(..before.unwrap_or(u64::MAX))
            .rev()
        {
            if records.len() == PAGE_RECORDS || bytes + pos.len > PAGE_BYTES {
                next_before = records.last().map(|r: &ChatRecord| r.seq);
                break;
            }
            let mut record = self.disk.read(*pos).map_err(|_| ERROR)?;
            if let ChatItem::Turn {
                state: TurnState::Queued,
                reason,
                ..
            } = &mut record.item
            {
                *reason = None;
            }
            if record.source == "tool" {
                if let ChatItem::EffectStarted { operation }
                | ChatItem::EffectEnded { operation, .. } = &mut record.item
                {
                    if let Some(n) = operation.find(' ') {
                        operation.truncate(n);
                    }
                }
            }
            if matches!(record.item, ChatItem::Choice { .. }) {
                continue;
            }
            if let (
                Some(turn),
                ChatItem::Assistant {
                    batch: Some(batch), ..
                },
            ) = (&record.turn, &record.item)
            {
                if self.index.latest_answer.get(turn) != Some(batch) {
                    continue;
                }
            }
            bytes += pos.len;
            records.push(record);
        }
        records.reverse();
        Ok(ChatPage {
            records,
            next_before,
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn simulate_full(workspace: &Path, space: &SpaceKey) {
    connect(workspace, space).unwrap().lock().unwrap().disk.full = true;
}
