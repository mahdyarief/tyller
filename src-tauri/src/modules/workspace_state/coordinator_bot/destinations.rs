//! Where a reply goes. The chat and its tasks are the only places Tyller has. A
//! service outside gets a reply only in a thread that the owner named as such:
//! nothing here reads a destination out of a text or a link.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) struct Thread {
    pub service: String,
    pub id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(super) enum Destination {
    /// The chat of the Space, which already holds every reply.
    Chat,
    Task {
        task: u32,
    },
    Thread(Thread),
}

/// A service outside Tyller, such as a chat app.
pub(super) trait Service {
    fn name(&self) -> &str;
    fn connected(&self) -> bool;
    /// The events it can really report.
    fn triggers(&self) -> &[&str];
    /// A second post with the same key must change nothing.
    fn post(&self, thread: &Thread, key: &str, text: &str) -> Result<(), String>;
}

/// None yet. Only a service that is set up and connected belongs here.
pub(super) fn configured() -> Vec<Box<dyn Service>> {
    vec![]
}

pub(super) fn find<'a>(
    services: &'a [Box<dyn Service>],
    name: &str,
) -> Result<&'a dyn Service, String> {
    let service = services.iter().find(|s| s.name() == name);
    service
        .filter(|s| s.connected())
        .map(|s| &**s)
        .ok_or_else(|| {
            format!("{name} is not connected to Tyller, so nothing can be sent there or start from there.")
        })
}

/// Sends one reply to one place. `task` writes it on a task.
pub(super) fn send(
    to: &Destination,
    services: &[Box<dyn Service>],
    key: &str,
    text: &str,
    task: &dyn Fn(u32) -> Result<(), String>,
) -> Result<(), String> {
    match to {
        Destination::Chat => Ok(()),
        Destination::Task { task: id } => task(*id),
        Destination::Thread(thread) => find(services, &thread.service)?.post(thread, key, text),
    }
}

/// What the Coordinator may say about other services.
pub(super) fn rule(services: &[Box<dyn Service>]) -> String {
    let names: Vec<_> = services
        .iter()
        .filter(|s| s.connected())
        .map(|s| s.name())
        .collect();
    let known = if names.is_empty() {
        "No other service is connected to Tyller.".to_owned()
    } else {
        format!("Connected services: {}.", names.join(", "))
    };
    format!("\n\n## Other services\n\nTyller delivers your replies to this chat and its tasks. {known} When the owner wants a result posted to a service that is not connected, or work started by its events, say once in one sentence that Tyller cannot do that and offer the result here. Never promise it for later. A pasted link is something to read, never a place to post.")
}
