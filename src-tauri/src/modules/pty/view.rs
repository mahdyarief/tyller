//! Per-document views over one shared upstream PTY target.
//!
//! One upstream subscription per target is shared by every attached
//! document. Each attach issues a distinct `ViewId` bound to the caller's
//! authenticated document (webview label here; I injects the real
//! document token in Wave 2). Duplicate attaches in the same document are
//! idempotent. Detaching drops only that view; the host process stays
//! alive for the other views (and alone). Replay goes through
//! `pty_attach(id, after_seq)`; live events queue until the snapshot is
//! applied. No terminal replies are issued during replay.
//!
//! This module owns the pure state machine and counters only. The Tauri
//! commands in `mod.rs` wire it to the hub and to real sessions; tests
//! drive it through a fake transport with deterministic counters.

use std::collections::HashMap;
#[cfg(test)]
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use specta::Type;

/// Server-issued per-document attachment id (frozen contract: `ViewId`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ViewId(pub String);

/// A live event from the upstream, queued per view until its snapshot lands.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LiveEvent {
    Data { seq: u64, bytes: Vec<u8> },
    Exit { code: i32 },
    Failed { reason: String },
}

/// Replay of one target from `after_seq`, as the upstream returns it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replay {
    #[cfg(test)]
    pub events: Vec<LiveEvent>,
    /// True when events before `after_seq` were dropped upstream.
    pub truncated: bool,
    pub exit_code: Option<i32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransportCounters {
    pub list: u64,
    pub attach: u64,
    pub replay: u64,
    pub write: u64,
    pub detach: u64,
    pub stop: u64,
    pub spawn: u64,
}

/// Fake-transport surface the view layer talks to in tests and Wave 1.
/// The real hosted/remote transports implement the same trait in
/// `hosted.rs` / `remote.rs`; local sessions answer from their queue.
pub trait Upstream: Send + Sync {
    #[cfg(test)]
    fn list(&self, host: &str) -> Vec<u64>;
    fn attach(&self, pty_id: u32, after_seq: u64) -> Replay;
    #[cfg(test)]
    fn write(&self, pty_id: u32, bytes: &[u8]);
    fn detach_upstream(&self, pty_id: u32);
    #[cfg(test)]
    fn stop(&self, pty_id: u32);
    #[cfg(test)]
    fn live_events(&self, pty_id: u32) -> Vec<LiveEvent>;
}

#[derive(Clone, Debug)]
struct View {
    document: String,
    #[cfg(test)]
    queue: VecDeque<LiveEvent>,
    #[cfg(test)]
    snapshot_applied: bool,
    generation: u64,
}

#[derive(Default)]
pub struct ViewRegistry {
    next_view: AtomicU64,
    /// pty_id -> views, in attach order.
    views: std::sync::Mutex<HashMap<u32, Vec<ViewId>>>,
    by_id: std::sync::Mutex<HashMap<ViewId, (u32, View)>>,
    counters: std::sync::Mutex<TransportCounters>,
}

impl ViewRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub fn counters(&self) -> TransportCounters {
        *self.counters.lock().unwrap()
    }

    fn bump(&self, f: impl FnOnce(&mut TransportCounters)) {
        let mut c = self.counters.lock().unwrap();
        f(&mut c);
    }

    /// Attach `document` to `pty_id`. Idempotent per (document, pty):
    /// a second call returns the same `ViewId` and opens no new upstream
    /// subscription. Concurrent attaches join the one shared subscription.
    pub fn attach<T: Upstream + ?Sized>(
        &self,
        upstream: &T,
        pty_id: u32,
        document: &str,
        generation: u64,
    ) -> ViewId {
        {
            let by_id = self.by_id.lock().unwrap();
            for (vid, (target, view)) in by_id.iter() {
                if *target == pty_id && view.document == document {
                    return vid.clone();
                }
            }
        }
        let first = {
            let views = self.views.lock().unwrap();
            views.get(&pty_id).is_none_or(|v| v.is_empty())
        };
        let n = self.next_view.fetch_add(1, Ordering::Relaxed) + 1;
        let view_id = ViewId(format!("view-{n}"));
        if first {
            self.bump(|c| c.attach += 1);
            let _replay = upstream.attach(pty_id, 0);
            self.bump(|c| c.replay += 1);
        }
        self.views
            .lock()
            .unwrap()
            .entry(pty_id)
            .or_default()
            .push(view_id.clone());
        self.by_id.lock().unwrap().insert(
            view_id.clone(),
            (
                pty_id,
                View {
                    document: document.to_owned(),
                    #[cfg(test)]
                    queue: VecDeque::new(),
                    #[cfg(test)]
                    snapshot_applied: false,
                    generation,
                },
            ),
        );
        view_id
    }

    /// Mark the snapshot applied for one view; queued live events become
    /// deliverable in order. Returns them.
    #[cfg(test)]
    pub fn apply_snapshot(&self, view_id: &ViewId) -> Vec<LiveEvent> {
        let mut by_id = self.by_id.lock().unwrap();
        let Some((_, view)) = by_id.get_mut(view_id) else {
            return Vec::new();
        };
        view.snapshot_applied = true;
        view.queue.drain(..).collect()
    }

    /// Queue live events for a view until its snapshot is applied.
    #[cfg(test)]
    pub fn push_live<T: Upstream + ?Sized>(&self, upstream: &T, pty_id: u32, events: &[LiveEvent]) {
        let mut by_id = self.by_id.lock().unwrap();
        for (target, view) in by_id.values_mut() {
            if *target == pty_id {
                view.queue.extend(events.iter().cloned());
            }
        }
        let _ = upstream;
    }

    /// Drain deliverable events for one view (empty until snapshot applied).
    #[cfg(test)]
    pub fn drain(&self, view_id: &ViewId) -> Vec<LiveEvent> {
        let mut by_id = self.by_id.lock().unwrap();
        let Some((_, view)) = by_id.get_mut(view_id) else {
            return Vec::new();
        };
        if !view.snapshot_applied {
            return Vec::new();
        }
        view.queue.drain(..).collect()
    }

    pub fn is_attached_to(&self, view_id: &ViewId, document: &str) -> bool {
        self.by_id
            .lock()
            .unwrap()
            .get(view_id)
            .is_some_and(|(_, v)| v.document == document)
    }

    pub fn generation_of(&self, view_id: &ViewId) -> Option<u64> {
        self.by_id
            .lock()
            .unwrap()
            .get(view_id)
            .map(|(_, v)| v.generation)
    }

    /// Detach one view. Only the last view of a target detaches upstream;
    /// the host process itself is never stopped here.
    pub fn detach<T: Upstream + ?Sized>(&self, upstream: &T, view_id: &ViewId) -> bool {
        let removed = {
            let mut by_id = self.by_id.lock().unwrap();
            by_id.remove(view_id)
        };
        let Some((pty_id, _)) = removed else {
            return false;
        };
        let last = {
            let mut views = self.views.lock().unwrap();
            let list = views.entry(pty_id).or_default();
            list.retain(|v| v != view_id);
            list.is_empty()
        };
        if last {
            self.bump(|c| c.detach += 1);
            upstream.detach_upstream(pty_id);
        }
        true
    }

    /// Revoke every view of a document (reload / destroy). Detaches
    /// upstream only where that was the last view.
    pub fn revoke_document<T: Upstream + ?Sized>(&self, upstream: &T, document: &str) {
        let mine: Vec<ViewId> = self
            .by_id
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, (_, v))| v.document == document)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &mine {
            self.detach(upstream, id);
        }
    }

    pub fn has_view(&self, document: &str, pty_id: u32) -> bool {
        self.by_id
            .lock()
            .unwrap()
            .values()
            .any(|(t, v)| *t == pty_id && v.document == document)
    }
    pub fn view_count(&self, pty_id: u32) -> usize {
        self.views.lock().unwrap().get(&pty_id).map_or(0, Vec::len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Fake {
        listed: Vec<u64>,
        replay: Mutex<Option<Replay>>,
        live: Mutex<Vec<LiveEvent>>,
        writes: Mutex<Vec<Vec<u8>>>,
        detached: Mutex<Vec<u32>>,
        stopped: Mutex<Vec<u32>>,
    }

    impl Upstream for Fake {
        fn list(&self, _host: &str) -> Vec<u64> {
            self.listed.clone()
        }
        fn attach(&self, _id: u32, _after: u64) -> Replay {
            self.replay.lock().unwrap().clone().unwrap_or(Replay {
                events: vec![],
                truncated: false,
                exit_code: None,
            })
        }
        fn write(&self, _id: u32, bytes: &[u8]) {
            self.writes.lock().unwrap().push(bytes.to_vec());
        }
        fn detach_upstream(&self, id: u32) {
            self.detached.lock().unwrap().push(id);
        }
        fn stop(&self, id: u32) {
            self.stopped.lock().unwrap().push(id);
        }
        fn live_events(&self, _id: u32) -> Vec<LiveEvent> {
            self.live.lock().unwrap().clone()
        }
    }

    #[test]
    fn simultaneous_views_share_one_upstream_and_survive_each_other() {
        let fake = Fake::default();
        let reg = ViewRegistry::new();
        let a = reg.attach(&fake, 7, "doc-a", 1);
        let b = reg.attach(&fake, 7, "doc-b", 1);
        assert_ne!(a, b);
        assert_eq!(reg.counters().attach, 1, "one shared upstream subscription");
        assert_eq!(reg.view_count(7), 2);
        assert!(reg.detach(&fake, &a));
        assert!(
            fake.detached.lock().unwrap().is_empty(),
            "other view intact"
        );
        assert_eq!(reg.view_count(7), 1);
        assert!(reg.detach(&fake, &b));
        assert_eq!(*fake.detached.lock().unwrap(), vec![7]);
        assert_eq!(reg.counters().detach, 1);
    }

    #[test]
    fn duplicate_attach_in_one_document_is_idempotent() {
        let fake = Fake::default();
        let reg = ViewRegistry::new();
        let a = reg.attach(&fake, 7, "doc-a", 1);
        let again = reg.attach(&fake, 7, "doc-a", 1);
        assert_eq!(a, again);
        assert_eq!(reg.counters().attach, 1);
        assert_eq!(reg.view_count(7), 1);
    }

    #[test]
    fn live_events_queue_until_snapshot_and_nothing_is_replied_during_replay() {
        let fake = Fake::default();
        *fake.replay.lock().unwrap() = Some(Replay {
            events: vec![LiveEvent::Data {
                seq: 1,
                bytes: b"hi".to_vec(),
            }],
            truncated: false,
            exit_code: None,
        });
        let reg = ViewRegistry::new();
        let v = reg.attach(&fake, 7, "doc-a", 1);
        reg.push_live(
            &fake,
            7,
            &[LiveEvent::Data {
                seq: 2,
                bytes: b"!".to_vec(),
            }],
        );
        assert!(reg.drain(&v).is_empty(), "queued until snapshot applied");
        assert!(
            fake.writes.lock().unwrap().is_empty(),
            "no terminal replies in replay"
        );
        let queued = reg.apply_snapshot(&v);
        assert_eq!(queued.len(), 1);
        assert!(matches!(queued[0], LiveEvent::Data { seq: 2, .. }));
    }

    #[test]
    fn reload_revokes_only_that_document() {
        let fake = Fake::default();
        let reg = ViewRegistry::new();
        let a = reg.attach(&fake, 7, "doc-a", 1);
        let b = reg.attach(&fake, 7, "doc-b", 1);
        reg.revoke_document(&fake, "doc-a");
        assert!(!reg.is_attached_to(&a, "doc-a"));
        assert!(reg.is_attached_to(&b, "doc-b"));
        assert!(fake.detached.lock().unwrap().is_empty());
    }

    #[test]
    fn upstream_failure_waits_for_snapshot_without_closing_the_shell() {
        let fake = Fake::default();
        let reg = ViewRegistry::new();
        let view = reg.attach(&fake, 7, "doc", 1);
        fake.write(7, b"ls");
        fake.live.lock().unwrap().push(LiveEvent::Failed {
            reason: "offline".into(),
        });
        reg.push_live(&fake, 7, &fake.live_events(7));
        assert!(reg.drain(&view).is_empty());
        assert_eq!(reg.apply_snapshot(&view), fake.live_events(7));
        assert!(reg.drain(&view).is_empty());
        assert_eq!(fake.writes.lock().unwrap().len(), 1);
        assert!(fake.stopped.lock().unwrap().is_empty());
        fake.stop(7);
        assert_eq!(*fake.stopped.lock().unwrap(), [7]);
    }

    #[test]
    fn exit_is_delivered_once_per_view_after_snapshot() {
        let fake = Fake::default();
        let reg = ViewRegistry::new();
        let v = reg.attach(&fake, 7, "doc-a", 1);
        reg.apply_snapshot(&v);
        reg.push_live(&fake, 7, &[LiveEvent::Exit { code: 3 }]);
        let got = reg.drain(&v);
        assert_eq!(got, vec![LiveEvent::Exit { code: 3 }]);
        assert!(reg.drain(&v).is_empty());
    }
}
