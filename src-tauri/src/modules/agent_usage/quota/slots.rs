//! The last reading of each account, and the readings that still run.

use std::sync::MutexGuard;

use super::*;

#[derive(Clone)]
pub(in crate::modules::agent_usage) struct Stored {
    pub(in crate::modules::agent_usage) quotas: Vec<Value>,
    pub(in crate::modules::agent_usage) note: Option<String>,
    pub(in crate::modules::agent_usage) plan: Option<String>,
    /// Counts for reuse. A refused reading is dated back, so it is not reused.
    pub(in crate::modules::agent_usage) at: u64,
    pub(in crate::modules::agent_usage) observed_at: u64,
}

#[derive(Clone)]
pub(in crate::modules::agent_usage) enum Hold {
    Until(u64),
    Cred(String),
}

#[derive(Default)]
pub(super) struct Slot {
    /// The added account it belongs to; none for the CLI's own login.
    pub(super) account: Option<String>,
    pub(super) reading: Option<Stored>,
    pub(super) last_attempt: Option<u64>,
    pub(super) hold: Option<Hold>,
    pub(super) in_flight: bool,
}

#[derive(Default)]
pub(super) struct Slots {
    pub(super) by_key: HashMap<String, Slot>,
    /// How often the login behind an account may have changed.
    generations: HashMap<String, u64>,
}

impl Slots {
    pub(super) fn key(&self, deps: &Deps, provider: &str) -> String {
        let account = deps.account.as_deref().unwrap_or_default();
        let generation = self.generations.get(account).copied().unwrap_or(0);
        format!("{}\0{account}\0{generation}", deps.key(provider))
    }
}

static STATE: OnceLock<Mutex<Slots>> = OnceLock::new();

pub(super) fn slots() -> MutexGuard<'static, Slots> {
    STATE
        .get_or_init(|| Mutex::new(Slots::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The account was removed, or someone may sign in to it now. What was read is
/// dropped, and so is the answer of a reading that still runs.
pub(in crate::modules::agent_usage) fn forget_account(account: &str) {
    let mut slots = slots();
    *slots.generations.entry(account.to_owned()).or_default() += 1;
    slots
        .by_key
        .retain(|_, slot| slot.account.as_deref() != Some(account));
}

/// One reading that runs. It writes only to the slot it was started for.
pub(super) struct Flight {
    agent: &'static Agent,
    key: String,
    previous: Option<Stored>,
    done: bool,
}

impl Flight {
    pub(super) fn new(agent: &'static Agent, key: String, previous: Option<Stored>) -> Self {
        Self {
            agent,
            key,
            previous,
            done: false,
        }
    }

    pub(super) fn finish(mut self, mut reading: Stored, hold: Option<Hold>) {
        // The last good reading stays, except after a sign-out: the next login
        // can be another person's.
        let signed_out =
            state_of(self.agent, reading.note.as_deref(), &[], 0) == AccountState::SignedOut;
        if let Some(previous) = self.previous.as_ref().filter(|_| !signed_out) {
            if reading.note.is_some() && reading.quotas.is_empty() {
                reading.quotas = previous.quotas.clone();
            }
            reading.plan = reading.plan.or_else(|| previous.plan.clone());
        }
        if let Some(slot) = slots().by_key.get_mut(&self.key) {
            slot.reading = Some(reading);
            slot.hold = hold;
            slot.in_flight = false;
        }
        self.done = true;
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Some(slot) = slots().by_key.get_mut(&self.key) {
            slot.in_flight = false;
        }
    }
}
