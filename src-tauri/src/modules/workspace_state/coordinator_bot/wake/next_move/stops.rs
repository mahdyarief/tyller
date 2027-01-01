//! What stopped the checks of a task. The next check is told, and only the same
//! reason twice, or three checks in all, is something for the owner.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]
use super::*;
use std::sync::{LazyLock, Mutex};

const SAME: u32 = 2;
const ALL: u32 = 3;
const TOLD_CHARS: usize = 600;
const HALTED: &str = "You stopped its check";
const UNSTARTED: &str = "no check could start";
/// A turn that ended without its transition leaves its refusals here.
const TURNS: usize = 64;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Stop {
    /// The newest worker report or word of the owner that it checked.
    seq: u64,
    why: String,
    same: u32,
    all: u32,
    told: String,
}

/// Which tool was refused and what Tyller answered.
pub(in super::super) struct Refusal {
    tool: String,
    text: String,
}

pub(in super::super) type Refusals = HashMap<Option<u32>, Refusal>;

static REFUSED: LazyLock<Mutex<HashMap<String, Refusals>>> = LazyLock::new(Default::default);

/// Keeps the last refusal of a turn for each task until the turn ends. The same
/// tool working later answers it.
pub(crate) fn heard(turn: &str, task: Option<u32>, tool: &str, refused: Option<&str>) {
    let Ok(mut all) = REFUSED.lock() else { return };
    let Some(text) = refused else {
        if let Some(own) = all.get_mut(turn) {
            own.retain(|id, r| r.tool != tool || id.is_some() && *id != task);
        }
        return;
    };
    if all.len() >= TURNS && !all.contains_key(turn) {
        all.clear();
    }
    let refusal = Refusal {
        tool: tool.into(),
        text: text.chars().take(TOLD_CHARS).collect(),
    };
    all.entry(turn.into()).or_default().insert(task, refusal);
}

/// The refusals of a turn that is over.
pub(in super::super) fn take(turn: &str) -> Refusals {
    let all = REFUSED.lock();
    all.ok()
        .and_then(|mut all| all.remove(turn))
        .unwrap_or_default()
}

impl Refusal {
    /// In words for the owner.
    fn plain(&self) -> &'static str {
        match self.text.split(':').next().unwrap_or_default() {
            "request_names_task" => "its step did not name this task",
            "review_scope" => "it tried a step outside this task",
            "task_held" => "a reminder, a request or a pull request still holds the task open",
            "candidate_required" => "integrate all required commits in the parent worktree and repeat review and tests there",
            "tests_failed" | "tests_missing" => "correct failures, review the changes and rerun required tests",
            "test_policy" => "keep the recorded test requirement",
            "phase_open" => "a phase of the task or its closing summary is missing",
            "steps_open" => "parts of the task are still open",
            "stale_context" => "the task changed while it worked",
            "not_granted" => "it has no right for the next step",
            "queue_full" | "list_too_large" => "too many tasks or approvals are open",
            "model_not_allowed" => "the model it chose is not allowed",
            "note_required" | "question_missing" | "wait_unnamed" => "it left out what it found",
            "effect_uncertain" => "it is not known whether its last step worked",
            "criteria_changed" => "it changed what done means while closing",
            "worker_running" => "a worker still runs on the task",
            "not_found" | "worker_idle" | "ambiguous_name" => "its worker could not be reached",
            _ => "Tyller refused its last step",
        }
    }
}

/// Why a turn that is over settled nothing. None when Tyller itself cut it.
pub(in super::super) fn ended(state: TurnState, reason: Option<&str>) -> Option<String> {
    if crate::modules::workspace_state::session_ending() || reason == Some("restart") {
        return None;
    }
    Some(match state {
        TurnState::Failed => format!("its agent stopped: {}", transition::failure(reason)),
        TurnState::Uncertain => "its agent stopped in the middle".into(),
        TurnState::Cancelled => "its check was cancelled".into(),
        _ => "it ended its check without a result".into(),
    })
}

impl Moves {
    fn stop(&mut self, task: u32, seq: u64) -> &mut Stop {
        let new = Stop {
            seq,
            why: String::new(),
            same: 0,
            all: 0,
            told: String::new(),
        };
        let stop = self.stops.entry(task).or_insert_with(|| new.clone());
        if stop.seq != seq {
            *stop = new;
        }
        stop
    }

    /// A check of this task ended and settled nothing.
    pub(in super::super) fn stopped(
        &mut self,
        (task, seq): (u32, u64),
        why: String,
        refusals: &Refusals,
    ) {
        let refusal = refusals.get(&Some(task)).or(refusals.get(&None));
        let stop = self.stop(task, seq);
        let why = refusal.map_or(why, |r| r.plain().into());
        stop.same = if stop.why == why { stop.same + 1 } else { 1 };
        stop.all += 1;
        stop.told = match refusal {
            Some(r) => format!("{} was refused: {}", r.tool, r.text),
            None => why.clone(),
        };
        stop.why = why;
    }

    /// Another turn was refused a step for this task. The next check hears it.
    pub(in super::super) fn hint(&mut self, (task, seq): (u32, u64), refusal: &Refusal) {
        self.stop(task, seq).told = format!("{} was refused: {}", refusal.tool, refusal.text);
    }

    pub(super) fn halt(&mut self, task: u32, seq: u64, started: bool) {
        let stop = self.stop(task, seq);
        stop.why = if started { HALTED } else { UNSTARTED }.into();
        stop.same = SAME;
    }

    pub(super) fn told(&self, task: u32) -> Option<&str> {
        let told = self.stops.get(&task).map(|stop| stop.told.as_str());
        told.filter(|told| !told.is_empty())
    }

    /// Why no further check may help, in one line for the owner.
    pub(super) fn spent(&self, task: u32, seq: u64) -> Option<String> {
        let stop = self.stops.get(&task).filter(|stop| stop.seq == seq)?;
        let times = if stop.all > SAME {
            "three times"
        } else {
            "twice"
        };
        let why = &stop.why;
        match why.as_str() {
            _ if stop.same < SAME && stop.all < ALL => None,
            HALTED => Some(HALTED.into()),
            UNSTARTED => Some(format!("The Coordinator could not go on: {why}")),
            _ => Some(format!(
                "The Coordinator tried {times} and could not go on: {why}"
            )),
        }
    }
}
