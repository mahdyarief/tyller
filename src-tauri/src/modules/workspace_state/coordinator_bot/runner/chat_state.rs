//! What the task board shows of a Space's Coordinator chat. The board reads it
//! under the workspace lock, where no writer lock may be taken, so every change
//! is copied here first.
use super::*;
use serde::Serialize;
use wake::closing::{Hold, HoldKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Activity {
    Idle,
    Queued,
    Working,
    /// An interrupted reply waits for Continue.
    Waiting,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChatState {
    pub activity: Activity,
    /// Absent when it began before Tyller could see it.
    pub since: Option<u64>,
    pub queued: usize,
}

/// A reminder the owner was told about, for the bell. In Unix seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct Told {
    pub task: u32,
    pub revision: u64,
    pub reason: String,
    pub at: u64,
}

struct Seen {
    told: Vec<Told>,
    holds: Vec<Hold>,
    space: SpaceKey,
    activation: u64,
    turn: Option<String>,
    state: ChatState,
}

static SEEN: LazyLock<Mutex<HashMap<String, Seen>>> = LazyLock::new(Default::default);

pub fn chat_state(space: &str, activation: u64) -> Option<ChatState> {
    let seen = SEEN.lock().ok()?;
    seen.get(space)
        .filter(|seen| seen.activation == activation)
        .map(|seen| seen.state)
}

pub fn told(space: &str, activation: u64) -> Vec<Told> {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    seen.get(space)
        .filter(|seen| seen.activation == activation)
        .map(|seen| seen.told.clone())
        .unwrap_or_default()
}

/// Why the Coordinator may not close this task yet. `dropped`: it ends the reminder with it.
pub fn held(
    space: &str,
    activation: u64,
    task: u32,
    dropped: bool,
    cached_pulls: bool,
) -> Option<String> {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen
        .get(space)
        .filter(|seen| seen.activation == activation)?;
    let counts = |h: &&Hold| {
        h.task == task
            && (cached_pulls || !matches!(h.kind, HoldKind::Pull(_)))
            && !(dropped && h.kind == HoldKind::Reminder)
    };
    Some(seen.holds.iter().find(counts)?.kind.reason())
}

/// Whether the pull request of a task was open when a person last read it.
pub fn pull_open(space: &str, task: u32) -> bool {
    let seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let open = |h: &Hold| h.task == task && matches!(h.kind, HoldKind::Pull(_));
    seen.get(space).is_some_and(|s| s.holds.iter().any(open))
}

/// The state as a turn would leave it, for tests of the board.
#[cfg(test)]
pub fn show_chat_state(space: &str, activation: u64, state: ChatState) {
    let seen = Seen {
        told: vec![],
        holds: vec![],
        space: SpaceKey {
            id: space.into(),
            root: String::new(),
        },
        activation,
        turn: None,
        state,
    };
    SEEN.lock().unwrap().insert(space.into(), seen);
}

pub(super) fn forget(space: &SpaceKey) {
    if let Ok(mut seen) = SEEN.lock() {
        if seen.get(&space.id).is_some_and(|s| s.space == *space) {
            seen.remove(&space.id);
        }
    }
}

impl Writer {
    fn activity(&self) -> Activity {
        if self.active.is_some() {
            return Activity::Working;
        }
        if self.blocked {
            return Activity::Failed;
        }
        if self.awaiting_continue() {
            return Activity::Waiting;
        }
        if !self.queue.is_empty() {
            return Activity::Queued;
        }
        let last = self.journal.snapshot(self.change.activation_epoch);
        match last.map(|snapshot| snapshot.state) {
            Ok(Some(TurnState::Failed | TurnState::Uncertain)) | Err(_) => Activity::Failed,
            Ok(Some(TurnState::AwaitingApproval)) => Activity::Waiting,
            Ok(_) => Activity::Idle,
        }
    }
}

/// Copies the state of one writer. Returns whether the board shows another one.
/// The caller holds no lock.
pub(super) fn note(slot: &Slot, now: u64) -> bool {
    let Ok(guard) = slot.lock() else { return false };
    let Some(w) = guard.as_ref() else {
        return false;
    };
    let activity = w.activity();
    let turn = w.active.as_ref().map(|active| active.key.turn.clone());
    let activation = w.change.activation_epoch;
    // Taken while the writer is held, so an older state never lands last.
    let Ok(mut seen) = SEEN.lock() else {
        return false;
    };
    let old = seen
        .get(&w.space.id)
        .filter(|s| s.space == w.space && s.activation == activation);
    let since = match old {
        Some(old) if old.state.activity == activity && old.turn == turn => old.state.since,
        None if !matches!(activity, Activity::Working | Activity::Queued) => None,
        _ => Some(now),
    };
    let state = ChatState {
        activity,
        since,
        queued: w.queue.len(),
    };
    let told = w.wake.reminders.told();
    let before = old.map(|s| (s.state, s.told.as_slice()));
    let changed = before != Some((state, told.as_slice()));
    seen.insert(
        w.space.id.clone(),
        Seen {
            told,
            holds: w.wake.holds(),
            space: w.space.clone(),
            activation,
            turn,
            state,
        },
    );
    changed
}

pub(super) fn follow(app: &AppHandle, space: &SpaceKey) {
    let slot = SPACES
        .lock()
        .ok()
        .and_then(|all| all.get(&space.id).cloned());
    if slot.is_some_and(|slot| note(&slot, drive::activity_time())) {
        super::super::super::worker_host::coordinator_changed(app);
    }
}
