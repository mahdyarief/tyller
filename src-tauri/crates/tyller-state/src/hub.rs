//! Publishes topics and queues them for each window.

use std::collections::BTreeSet;
use std::sync::{MutexGuard, PoisonError};
use std::task::Waker;

use serde_json::Value;

use super::poll::PollError;
use super::{
    Change, Inner, PendingChange, SharedChange, StateHub, StatePoll, TopicValue, Window,
    MAX_PENDING_BYTES, MAX_PENDING_TOPICS, MAX_SUBSCRIPTIONS, MAX_TOPIC_BYTES,
    PENDING_TOPIC_OVERHEAD,
};

impl StateHub {
    /// Current retained global value for a topic, if any.
    pub fn value(&self, topic: &str) -> Option<Value> {
        let inner = self.inner.lock().unwrap();
        match inner.topics.get(topic)? {
            TopicValue::Object(map) => {
                let obj: serde_json::Map<String, Value> = map
                    .iter()
                    .map(|(k, v)| (k.clone(), (**v).clone()))
                    .collect();
                Some(Value::Object(obj))
            }
            TopicValue::Other(value) => Some((**value).clone()),
        }
    }

    /// Current retained value for a topic that may be private to `label`.
    pub fn value_for(&self, label: &str, topic: &str) -> Option<Value> {
        let inner = self.inner.lock().unwrap();
        let tv = inner.private_topics.get(label)?.get(topic)?;
        match tv {
            TopicValue::Object(map) => {
                let obj: serde_json::Map<String, Value> = map
                    .iter()
                    .map(|(k, v)| (k.clone(), (**v).clone()))
                    .collect();
                Some(Value::Object(obj))
            }
            TopicValue::Other(value) => Some((**value).clone()),
        }
    }
}

impl StateHub {
    pub(super) fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn publish(&self, topic: &str, change: Change) {
        let bytes = change.retained_bytes();
        self.publish_prepared([(topic, SharedChange::new(change), bytes)]);
    }

    /// Install related frames together so polls observe one completed refresh.
    pub fn publish_batch<'a>(&self, changes: impl IntoIterator<Item = (&'a str, Change)>) {
        let prepared: Vec<_> = changes
            .into_iter()
            .map(|(topic, change)| {
                let bytes = change.retained_bytes();
                (topic, SharedChange::new(change), bytes)
            })
            .collect();
        self.publish_prepared(prepared);
    }

    fn publish_prepared<'a>(
        &self,
        changes: impl IntoIterator<Item = (&'a str, SharedChange, usize)>,
    ) {
        let mut wakers = Vec::new();
        let mut inner = self.lock();
        for (topic, change, bytes) in changes {
            inner.queue_global(topic, &change, bytes, &mut wakers);
            change.apply(&mut inner.topics, topic);
        }
        drop(inner);
        for waker in wakers {
            waker.wake();
        }
    }

    /// Release the cached snapshot when its domain model is evicted.
    pub fn remove_topic(&self, topic: &str) {
        self.lock().topics.remove(topic);
    }

    /// Private topic snapshots survive a stream reconnect and are never queued to another window.
    pub fn publish_for<'a>(
        &self,
        label: &str,
        changes: impl IntoIterator<Item = (&'a str, Change)>,
    ) {
        let mut inner = self.lock();
        let Inner {
            private_topics,
            windows,
            topics: defaults,
            ..
        } = &mut *inner;
        let topics = private_topics.entry(label.to_owned()).or_default();
        let mut waker = None;
        for (topic, change) in changes {
            if let Change::Replace(next) = &change {
                if topics
                    .get(topic)
                    .is_some_and(|current| current.matches(next))
                {
                    continue;
                }
            } else if let Some(default) =
                defaults.get(topic).filter(|_| !topics.contains_key(topic))
            {
                topics.insert(topic.to_owned(), default.clone());
            }
            let bytes = change.retained_bytes();
            let change = SharedChange::new(change);
            if let Some(window) = windows.get_mut(label).filter(|w| w.topics.contains(topic)) {
                window.queue(topic, &change, bytes);
                if waker.is_none() {
                    waker = window.waker.take();
                }
            }
            change.apply(topics, topic);
        }
        drop(inner);
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub fn forget_private_topic(&self, label: &str, topic: &str) {
        let mut inner = self.lock();
        let Some(topics) = inner.private_topics.get_mut(label) else {
            return;
        };
        let Some(removed) = topics.remove(topic) else {
            return;
        };
        if topics.is_empty() {
            inner.private_topics.remove(label);
        }
        let waker = inner.windows.get_mut(label).and_then(|window| {
            if window.topics.contains(topic) {
                window.invalidate();
                window.waker.take()
            } else {
                None
            }
        });
        drop(inner);
        drop(removed);
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub fn forget_private_topics(&self, label: &str) {
        let mut inner = self.lock();
        let Some(removed) = inner.private_topics.remove(label) else {
            return;
        };
        let waker = inner.windows.get_mut(label).and_then(|window| {
            if window
                .topics
                .iter()
                .any(|topic| removed.contains_key(topic))
            {
                window.invalidate();
                window.waker.take()
            } else {
                None
            }
        });
        drop(inner);
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// Commit related topic replacements together, including the disappearance of deleted spaces.
    pub fn replace_topics(
        &self,
        updates: impl IntoIterator<Item = (String, Option<Value>)>,
    ) -> bool {
        let mut changed = false;
        let mut wakers = Vec::new();
        let mut inner = self.lock();
        for (topic, next) in updates {
            match (inner.topics.get(&topic), &next) {
                (Some(current), Some(next)) if current.matches(next) => continue,
                (None, None) => continue,
                _ => {}
            }
            changed = true;
            let removed = next.is_none();
            let change = Change::Replace(next.unwrap_or_default());
            let bytes = change.retained_bytes();
            let change = SharedChange::new(change);
            inner.queue_global(&topic, &change, bytes, &mut wakers);
            if removed {
                inner.topics.remove(&topic);
            } else {
                change.apply(&mut inner.topics, &topic);
            }
        }
        drop(inner);
        for waker in wakers {
            waker.wake();
        }
        changed
    }

    pub fn open_window(&self, label: &str) -> BTreeSet<String> {
        let mut inner = self.lock();
        inner.generation += 1;
        let generation = inner.generation;
        let old = inner.windows.insert(
            label.to_owned(),
            Window {
                generation,
                rev: 0,
                topics: BTreeSet::new(),
                snapshot: true,
                pending: Vec::new(),
                pending_bytes: 0,
                polling: false,
                waker: None,
            },
        );
        drop(inner);
        detached_topics(old)
    }

    pub fn close_window(&self, label: &str) -> BTreeSet<String> {
        let old = self.lock().windows.remove(label);
        detached_topics(old)
    }

    pub fn is_subscribed(&self, label: &str, topic: &str) -> bool {
        self.lock()
            .windows
            .get(label)
            .is_some_and(|w| w.topics.contains(topic))
    }

    pub fn set_subscribed(
        &self,
        label: &str,
        topic: String,
        subscribed: bool,
    ) -> Result<bool, &'static str> {
        if topic.is_empty() || topic.len() > MAX_TOPIC_BYTES {
            return Err("invalid state topic");
        }
        let mut inner = self.lock();
        let window = inner
            .windows
            .get_mut(label)
            .ok_or("state stream is closed")?;
        let changed = if subscribed {
            if window.topics.len() == MAX_SUBSCRIPTIONS && !window.topics.contains(&topic) {
                return Err("too many state subscriptions");
            }
            window.topics.insert(topic)
        } else {
            window.topics.remove(&topic)
        };
        let waker = if changed {
            window.invalidate();
            window.waker.take()
        } else {
            None
        };
        drop(inner);
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(changed)
    }

    pub fn begin_poll(&self, label: &str, since: u64) -> Result<StatePoll<'_>, PollError> {
        let mut inner = self.lock();
        let window = inner.windows.get_mut(label).ok_or(PollError::Closed)?;
        if window.polling {
            return Err(PollError::Outstanding);
        }
        window.polling = true;
        Ok(StatePoll {
            hub: self,
            label: label.to_owned(),
            generation: window.generation,
            since,
        })
    }
}

impl Inner {
    fn queue_global(
        &mut self,
        topic: &str,
        change: &SharedChange,
        bytes: usize,
        wakers: &mut Vec<Waker>,
    ) {
        for (label, window) in &mut self.windows {
            if window.topics.contains(topic)
                && !self
                    .private_topics
                    .get(label)
                    .is_some_and(|owned| owned.contains_key(topic))
            {
                window.queue(topic, change, bytes);
                wakers.extend(window.waker.take());
            }
        }
    }
}

impl Window {
    fn invalidate(&mut self) {
        self.snapshot = true;
        self.pending.clear();
        self.pending_bytes = 0;
    }

    fn queue(&mut self, topic: &str, change: &SharedChange, change_bytes: usize) {
        if self.snapshot {
            return;
        }
        if change_bytes > MAX_PENDING_BYTES {
            self.invalidate();
            return;
        }
        if let Some((_, pending, bytes)) = self.pending.iter_mut().find(|item| item.0 == topic) {
            self.pending_bytes -= *bytes;
            pending.merge(change);
            *bytes = PENDING_TOPIC_OVERHEAD + topic.len() + pending.retained_bytes();
            self.pending_bytes += *bytes;
        } else {
            let bytes = PENDING_TOPIC_OVERHEAD + topic.len() + change_bytes;
            self.pending
                .push((topic.to_owned(), PendingChange::new(change), bytes));
            self.pending_bytes += bytes;
        }
        if self.pending_bytes > MAX_PENDING_BYTES || self.pending.len() > MAX_PENDING_TOPICS {
            self.invalidate();
        }
    }
}

fn detached_topics(window: Option<Window>) -> BTreeSet<String> {
    let Some(window) = window else {
        return BTreeSet::new();
    };
    if let Some(waker) = window.waker {
        waker.wake();
    }
    window.topics
}
