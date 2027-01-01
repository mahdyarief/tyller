//! What may start work, and where its answer goes. The host already handles its
//! own three. Events of a service pass `Inbox`, which no service feeds yet.
#![cfg_attr(not(test), allow(dead_code))]
use super::destinations::{find, Destination, Service, Thread};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};

const SEEN: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Trigger {
    /// The owner writes in the chat, answers or comments on a task.
    Owner,
    /// A task or one of its workers changes.
    Task,
    /// A reminder is due.
    Time,
    Service {
        service: String,
        event: String,
    },
}

impl Trigger {
    /// The line for the owner when nothing would ever fire.
    pub(super) fn check(&self, services: &[Box<dyn Service>]) -> Result<(), String> {
        let Self::Service { service, event } = self else {
            return Ok(());
        };
        if find(services, service)?.triggers().contains(&&event[..]) {
            return Ok(());
        }
        Err(format!("{service} cannot tell Tyller about {event}."))
    }
}

/// One event as a service reported it. The text is data of its sender.
pub(super) struct Event {
    pub id: String,
    pub event: String,
    pub actor: String,
    pub thread: Thread,
    pub text: String,
}

/// A service that feeds this has to save it before it acts on an event.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Inbox {
    /// The threads the owner named, and nobody left.
    joined: BTreeSet<Thread>,
    /// Service and account of everybody who may start work.
    trusted: BTreeSet<(String, String)>,
    seen: VecDeque<(String, String)>,
}

impl Inbox {
    pub(super) fn trust(&mut self, service: &str, actor: &str) {
        self.trusted.insert((service.into(), actor.into()));
    }
    pub(super) fn join(&mut self, thread: Thread) {
        self.joined.insert(thread);
    }
    pub(super) fn leave(&mut self, thread: &Thread) {
        self.joined.remove(thread);
    }
    /// Asked again before a reply is sent: the thread may have been left meanwhile.
    pub(super) fn reply_to(&self, thread: &Thread) -> Option<Destination> {
        let joined = self.joined.contains(thread);
        joined.then(|| Destination::Thread(thread.clone()))
    }
    /// The place for the one answer to this event, or None when it starts nothing.
    pub(super) fn accept(
        &mut self,
        services: &[Box<dyn Service>],
        event: &Event,
    ) -> Result<Option<Destination>, String> {
        let service = &event.thread.service;
        Trigger::Service {
            service: service.clone(),
            event: event.event.clone(),
        }
        .check(services)?;
        let actor = (service.clone(), event.actor.clone());
        let id = (service.clone(), event.id.clone());
        let Some(to) = self.reply_to(&event.thread) else {
            return Ok(None);
        };
        if !self.trusted.contains(&actor) || self.seen.contains(&id) {
            return Ok(None);
        }
        self.seen.push_back(id);
        if self.seen.len() > SEEN {
            self.seen.pop_front();
        }
        Ok(Some(to))
    }
}

#[cfg(test)]
#[path = "triggers_tests.rs"]
mod tests;
