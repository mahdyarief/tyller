//! A made-up agent. Shared code names it nowhere, so the tests that start it
//! prove that a new agent needs only its entry.

use super::*;

pub(super) const WORKER: Worker = Worker {
    id: "test-agent",
    // The first one exists on every Unix, so a test can really resolve it.
    by_hand: Some(&["/bin/sh", "test-agent --pick"]),
    snapshot: true,
    model: false,
    resume: false,
    saved: false,
    past_title: Some("Test agent"),
};
