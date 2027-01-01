//! The last reading of each account, and the readings that still run.

use std::sync::MutexGuard;

use super::super::profiles;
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

/// When a login file was written, and its size. Its content is never read.
pub(super) type Stamp = Option<(SystemTime, u64)>;

fn stamp(file: &Path) -> Stamp {
    let found = std::fs::metadata(file).ok()?;
    Some((found.modified().ok()?, found.len()))
}

/// The file of the CLI's own login, for an agent that declares one.
pub(super) fn default_login(agent: &Agent, deps: &Deps) -> Option<PathBuf> {
    if deps.account.is_some() {
        return None;
    }
    let home = deps.home.as_deref()?;
    Some(profiles::default_login(agent.accounts.as_ref()?, home))
}

/// What happened to the CLI's own login outside Tyller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::modules::agent_usage) enum DefaultLogin {
    #[default]
    Same,
    /// The file changed, and no reading succeeded since.
    Unchecked,
    /// The last reading is the first one with another plan.
    Changed,
}

#[derive(Default)]
pub(super) struct Slot {
    /// The added account it belongs to; none for the CLI's own login.
    pub(super) account: Option<String>,
    pub(super) reading: Option<Stored>,
    pub(super) last_attempt: Option<u64>,
    pub(super) hold: Option<Hold>,
    pub(super) in_flight: bool,
    pub(super) default_login: DefaultLogin,
    /// The login file as the reading found it; none before the first look.
    login: Option<Stamp>,
    /// The plan of the login that was replaced.
    old_plan: Option<String>,
    /// Counts the logins: a reading of an earlier one is not taken.
    pub(super) turn: u64,
    /// The last reading was dropped, because the file changed under it.
    repeated: bool,
}

impl Slot {
    /// True when the login file is not the one of the last look. Everything
    /// that is known belongs to the old login then, and is dropped.
    fn renew(&mut self, now: Stamp) -> bool {
        let old = self.login.replace(now);
        if old.is_none_or(|old| old == now) {
            return false;
        }
        let plan = self.reading.take().and_then(|reading| reading.plan);
        *self = Self {
            login: Some(now),
            old_plan: self.old_plan.take().or(plan),
            turn: self.turn + 1,
            default_login: DefaultLogin::Unchecked,
            ..Self::default()
        };
        true
    }

    pub(super) fn changed(&self, file: &Path) -> bool {
        self.login.is_some_and(|old| old != stamp(file))
    }

    /// Before the slot is used. A second change under a running reading waits
    /// for its end: a CLI that renews its login each time would never finish.
    pub(super) fn look(&mut self, file: Option<&Path>) {
        let Some(file) = file.filter(|_| !(self.in_flight && self.repeated)) else {
            return;
        };
        let running = self.in_flight;
        if self.renew(stamp(file)) {
            self.repeated = running;
        }
    }

    /// Whether a reading that ends now is of the login that is there.
    fn still_same(&mut self, file: Option<&Path>) -> bool {
        let Some(file) = file else {
            return true;
        };
        if self.repeated {
            self.login = Some(stamp(file));
            self.repeated = false;
            return true;
        }
        self.repeated = self.renew(stamp(file));
        !self.repeated
    }

    fn take(&mut self, reading: Stored, hold: Option<Hold>) {
        if reading.note.is_none() {
            let old = self.old_plan.take();
            let other = old.is_some() && reading.plan.is_some() && old != reading.plan;
            self.default_login = match other {
                true => DefaultLogin::Changed,
                false => DefaultLogin::Same,
            };
        }
        self.reading = Some(reading);
        self.hold = hold;
        self.in_flight = false;
    }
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
    turn: u64,
    login: Option<PathBuf>,
    previous: Option<Stored>,
    done: bool,
}

impl Flight {
    pub(super) fn new(
        agent: &'static Agent,
        (key, turn): (String, u64),
        login: Option<PathBuf>,
        previous: Option<Stored>,
    ) -> Self {
        Self {
            agent,
            key,
            turn,
            login,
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
        let mut slots = slots();
        let slot = slots.by_key.get_mut(&self.key);
        if let Some(slot) = slot.filter(|slot| slot.turn == self.turn) {
            if slot.still_same(self.login.as_deref()) {
                slot.take(reading, hold);
            }
        }
        self.done = true;
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let mut slots = slots();
        let slot = slots.by_key.get_mut(&self.key);
        if let Some(slot) = slot.filter(|slot| slot.turn == self.turn) {
            slot.in_flight = false;
        }
    }
}
