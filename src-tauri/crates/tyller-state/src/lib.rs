pub mod agents;
pub mod explorer;
pub mod history;
mod hub;
pub mod palette;
mod poll;
pub mod review;
pub mod scm;
pub mod settings;
pub mod settings_store;
pub mod shortcuts;
pub mod themes;
pub mod updater;
pub mod workspace;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::mem::size_of;
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::task::Poll;
use std::task::Waker;

use serde::Serialize;
use serde_json::Value;
use specta::Type;

pub use poll::PollError;

const MAX_TOPIC_BYTES: usize = 256;
const MAX_SUBSCRIPTIONS: usize = 256;
const MAX_PENDING_TOPICS: usize = 64;
const MAX_PENDING_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Type)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum Change {
    Replace(Value),
    Entities(Entities),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Type)]
pub struct Entities {
    pub upsert: BTreeMap<String, Value>,
    pub remove: BTreeSet<String>,
}

impl Change {
    fn retained_bytes(&self) -> usize {
        match self {
            Self::Replace(value) => retained_value_bytes(value),
            Self::Entities(entities) => {
                entities.upsert.iter().map(entry_bytes).sum::<usize>()
                    + entities
                        .remove
                        .iter()
                        .map(|id| ENTRY_OVERHEAD + id.capacity())
                        .sum::<usize>()
            }
        }
    }
}

type SharedObject = BTreeMap<String, Arc<Value>>;

#[derive(Clone)]
enum TopicValue {
    Object(Arc<SharedObject>),
    Other(Arc<Value>),
}

impl TopicValue {
    fn matches(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Object(shared), Value::Object(object)) => {
                shared.len() == object.len()
                    && object.iter().all(|(key, value)| {
                        shared.get(key).is_some_and(|entry| entry.as_ref() == value)
                    })
            }
            (Self::Other(shared), value) => shared.as_ref() == value,
            (Self::Object(_), _) => false,
        }
    }

    fn into_value(self) -> Value {
        match self {
            Self::Object(object) => Value::Object(
                object
                    .iter()
                    .map(|(id, value)| (id.clone(), value.as_ref().clone()))
                    .collect(),
            ),
            Self::Other(value) => Arc::unwrap_or_clone(value),
        }
    }
}

enum SharedChange {
    Replace(TopicValue),
    Entities {
        upsert: SharedObject,
        remove: BTreeSet<String>,
    },
}

impl SharedChange {
    fn new(change: Change) -> Self {
        match change {
            Change::Replace(Value::Object(object)) => {
                Self::Replace(TopicValue::Object(Arc::new(share_entries(object))))
            }
            Change::Replace(value) => Self::Replace(TopicValue::Other(Arc::new(value))),
            Change::Entities(Entities { upsert, remove }) => Self::Entities {
                upsert: share_entries(upsert),
                remove,
            },
        }
    }

    fn apply(self, topics: &mut HashMap<String, TopicValue>, topic: &str) {
        match self {
            Self::Replace(value) => {
                topics.insert(topic.to_owned(), value);
            }
            Self::Entities { upsert, remove } => {
                let value = topics
                    .entry(topic.to_owned())
                    .or_insert_with(|| TopicValue::Object(Arc::default()));
                if !matches!(value, TopicValue::Object(_)) {
                    *value = TopicValue::Object(Arc::default());
                }
                let TopicValue::Object(object) = value else {
                    unreachable!();
                };
                // A live snapshot shares the map. Copy its keys and handles without copying payloads.
                let object = Arc::make_mut(object);
                for id in remove {
                    object.remove(&id);
                }
                object.extend(upsert);
            }
        }
    }
}

fn share_entries(entries: impl IntoIterator<Item = (String, Value)>) -> SharedObject {
    entries
        .into_iter()
        .map(|(id, value)| (id, Arc::new(value)))
        .collect()
}

// A small object can allocate a whole B-tree node for one entry.
const ENTRY_OVERHEAD: usize = 1024;
const PENDING_TOPIC_OVERHEAD: usize = 128;

fn entry_bytes((key, value): (&String, &Value)) -> usize {
    ENTRY_OVERHEAD + key.capacity() + retained_value_bytes(value)
}

/// Conservative estimate used to bound retained state-stream payloads.
pub fn retained_value_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.capacity(),
        Value::Array(items) => {
            items.capacity() * size_of::<Value>()
                + items.iter().map(retained_value_bytes).sum::<usize>()
        }
        Value::Object(items) => items.iter().map(entry_bytes).sum(),
        _ => 0,
    }
}

enum PendingChange {
    Replace(Arc<Value>),
    Entries {
        entries: PendingEntries,
        replace: bool,
    },
}

#[derive(Default)]
struct PendingEntries {
    upsert: BTreeMap<String, (Arc<Value>, usize)>,
    remove: BTreeSet<String>,
    bytes: usize,
}

impl PendingEntries {
    fn new(upsert: &SharedObject, remove: BTreeSet<String>) -> Self {
        let mut bytes = remove.iter().map(|id| ENTRY_OVERHEAD + id.capacity()).sum();
        let upsert = upsert
            .iter()
            .map(|(id, value)| {
                let id = id.clone();
                let cost = entry_bytes((&id, value));
                bytes += cost;
                (id, (value.clone(), cost))
            })
            .collect();
        Self {
            upsert,
            remove,
            bytes,
        }
    }

    fn merge(&mut self, upsert: &SharedObject, remove: &BTreeSet<String>, replace: bool) {
        for id in remove {
            if let Some((_, cost)) = self.upsert.remove(id) {
                self.bytes -= cost;
            }
            if !replace && self.remove.insert(id.clone()) {
                self.bytes += ENTRY_OVERHEAD + id.len();
            }
        }
        for (id, value) in upsert {
            if let Some(id) = self.remove.take(id) {
                self.bytes -= ENTRY_OVERHEAD + id.capacity();
            }
            let cost = ENTRY_OVERHEAD + id.len() + retained_value_bytes(value);
            if let Some((_, old_cost)) = self.upsert.insert(id.clone(), (value.clone(), cost)) {
                self.bytes -= old_cost;
            }
            self.bytes += cost;
        }
    }
}

impl PendingChange {
    fn new(change: &SharedChange) -> Self {
        match change {
            SharedChange::Replace(TopicValue::Object(object)) => Self::Entries {
                entries: PendingEntries::new(object, BTreeSet::new()),
                replace: true,
            },
            SharedChange::Replace(TopicValue::Other(value)) => Self::Replace(value.clone()),
            SharedChange::Entities { upsert, remove } => Self::Entries {
                entries: PendingEntries::new(upsert, remove.clone()),
                replace: false,
            },
        }
    }

    fn merge(&mut self, next: &SharedChange) {
        match (self, next) {
            (old, replace @ SharedChange::Replace(_)) => *old = Self::new(replace),
            (Self::Entries { entries, replace }, SharedChange::Entities { upsert, remove }) => {
                entries.merge(upsert, remove, *replace);
            }
            (old, SharedChange::Entities { upsert, remove }) => {
                let mut entries = PendingEntries::default();
                entries.merge(upsert, remove, true);
                *old = Self::Entries {
                    entries,
                    replace: true,
                };
            }
        }
    }

    fn retained_bytes(&self) -> usize {
        match self {
            Self::Replace(value) => retained_value_bytes(value),
            Self::Entries { entries, .. } => entries.bytes,
        }
    }

    fn into_change(self) -> Change {
        match self {
            Self::Replace(value) => Change::Replace(Arc::unwrap_or_clone(value)),
            Self::Entries { entries, replace } => {
                let upsert = entries
                    .upsert
                    .into_iter()
                    .map(|(id, (value, _))| (id, Arc::unwrap_or_clone(value)));
                if replace {
                    Change::Replace(Value::Object(upsert.collect()))
                } else {
                    Change::Entities(Entities {
                        upsert: upsert.collect(),
                        remove: entries.remove,
                    })
                }
            }
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Type)]
pub struct Frame {
    pub topic: String,
    pub rev: u64,
    #[serde(flatten)]
    pub change: Change,
}

#[derive(Debug, PartialEq, Serialize, Type)]
pub struct Response {
    pub rev: u64,
    pub snapshot: bool,
    pub frames: Vec<Frame>,
}

#[derive(Default)]
pub struct StateHub {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    topics: HashMap<String, TopicValue>,
    private_topics: HashMap<String, HashMap<String, TopicValue>>,
    windows: HashMap<String, Window>,
    generation: u64,
}

struct Window {
    generation: u64,
    rev: u64,
    topics: BTreeSet<String>,
    snapshot: bool,
    pending: Vec<(String, PendingChange, usize)>,
    pending_bytes: usize,
    polling: bool,
    waker: Option<Waker>,
}

pub struct StatePoll<'a> {
    hub: &'a StateHub,
    label: String,
    generation: u64,
    since: u64,
}

#[cfg(test)]
#[path = "../tests/unit/hub.rs"]
mod tests;
