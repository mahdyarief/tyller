//! Whether an agent has reached Tyller.

use super::*;

/// How long a started agent may be silent before `missing`, and how early an
/// exit without contact counts as `stopped_early`.
pub(in super::super) const REACH_WAIT_MS: u64 = 45_000;

pub(in super::super) const REACH_EARLY_MS: u64 = 10_000;

/// The reach value for one agent. `connected` needs a contact at or after
/// `since`; `waiting`, `missing` and `stopped_early` only apply when the
/// launch got the tool arguments.
pub(crate) fn reach_label(
    tools: bool,
    since: u64,
    contact: Option<u64>,
    ended_at: Option<u64>,
    now: u64,
) -> Option<&'static str> {
    if contact.is_some_and(|at| at >= since) {
        return Some("connected");
    }
    if !tools {
        return None;
    }
    if let Some(ended) = ended_at {
        return (ended.saturating_sub(since) <= REACH_EARLY_MS).then_some("stopped_early");
    }
    if now.saturating_sub(since) < REACH_WAIT_MS {
        Some("waiting")
    } else {
        Some("missing")
    }
}

/// A credential was accepted for `pty`; update the copy the panel reads and
/// wake the topic when that agent's answer changed (first contact or after a
/// takeover).
pub(crate) fn contact_changed(app: &AppHandle, pty: u32) {
    let contacts = app
        .try_state::<crate::modules::control::ControlState>()
        .map(|state| state.contacts());
    let Some(workers) = app.try_state::<Mutex<Workers>>() else {
        return;
    };
    let needs = {
        let Ok(mut host) = workers.lock() else {
            return;
        };
        match contacts {
            Some(contacts) => host.sync_contacts(contacts, pty),
            None => false,
        }
    };
    if needs {
        panel_topic::sync(app, None);
    }
}

impl Workers {
    /// Replaces the contact copy; true when that pty's answer for a tracked
    /// agent changed, so the panel topic has to be woken.
    pub(in super::super) fn sync_contacts(
        &mut self,
        contacts: HashMap<u32, u64>,
        pty: u32,
    ) -> bool {
        let old = std::mem::replace(&mut self.contacts, contacts);
        let new_at = self.contacts.get(&pty).copied();
        let changed = |floor: u64| {
            old.get(&pty).copied().is_none_or(|at| at < floor)
                && new_at.is_some_and(|at| at >= floor)
        };
        self.coordinators
            .values()
            .any(|c| c.pty == pty && changed(c.started_at))
            || self
                .live
                .values()
                .any(|r| r.pty == pty && changed(r.reach_since))
    }
}
