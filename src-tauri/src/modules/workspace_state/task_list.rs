//! The task list one Space holds: pure rules, no lock, no app and no clock.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

mod archive;
mod create;
mod decisions;
pub use archive::*;
pub use create::*;
pub use decisions::*;
mod events;
pub mod flow;
mod history;
mod idle;
mod links;
mod lost;
mod parts;
mod rate;
mod request;
mod retention;
mod snooze;
mod success;
pub use snooze::snooze;
mod store;
mod text;

pub use events::*;
pub use history::{comment, comment_ended, message, report, Ended, Entry, EntryKind};
pub use idle::ask_idle;
pub use links::*;
pub use lost::{LOST_EVENT, LOST_NOTE};
pub use parts::{level, open_parts};
pub use rate::Rate;
pub use request::record_request;
pub use retention::*;
pub use store::*;
pub use success::check as check_success;
pub use text::*;

pub const MAX_OPEN: usize = 200;
/// The newest closed tasks that stay in the list. Older ones go to the archive.
pub const MAX_CLOSED: usize = 50;
pub const MAX_TITLE: usize = 80;
pub const MAX_NOTE: usize = 240;
pub const MAX_RUNS: usize = 8;
pub const MAX_PER_MINUTE: usize = 30;
pub const RATE_WINDOW_MS: u64 = 60_000;
const MAX_FORGOTTEN: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[serde(rename = "ListTaskStatus")]
pub enum Status {
    Planned,
    InProgress,
    Waiting,
    NeedsYou,
    Done,
    Canceled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::InProgress => "in_progress",
            Self::Waiting => "waiting",
            Self::NeedsYou => "needs_you",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "planned" => Some(Self::Planned),
            "in_progress" => Some(Self::InProgress),
            "waiting" => Some(Self::Waiting),
            "needs_you" => Some(Self::NeedsYou),
            "done" => Some(Self::Done),
            "canceled" => Some(Self::Canceled),
            _ => None,
        }
    }

    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
#[serde(rename = "TaskActor")]
pub enum SetBy {
    Agent,
    // Task lists saved before the rename.
    #[serde(alias = "terax")]
    Tyller,
    Person,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Approval,
    Question,
    Stop,
    Brief,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Approval => "approval",
            Self::Question => "question",
            Self::Stop => "stop",
            Self::Brief => "brief",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: u32,
    pub title: String,
    pub status: Status,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_means: Option<String>,
    #[serde(default)]
    pub runs: Vec<String>,
    pub set_by: SetBy,
    pub revision: u64,
    pub person_revision: u64,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prior_updates: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_run: Option<String>,
    /// A proposal for this task waits for the person. Kept in the file, as the
    /// proposal itself does not survive a restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proposed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task: Option<u32>,
    /// The worker of the parent task split this part off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub by_worker: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<Decision>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checked: bool,
    /// Commits and pull requests, the newest last.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Where its newest worker committed, for finding the pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The oldest first. A task from before it was kept has only what came since.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<Entry>,
    /// The owner is not asked about it before this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed: Option<u64>,
    /// Its kind, plan and phases. Without it the task is from before they were kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<flow::Flow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskList {
    pub next_id: u32,
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub forgotten: Vec<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    turns: std::collections::BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Cleanup::is_default")]
    pub cleanup: Cleanup,
    /// Tasks below this number are from before kinds and plans. A file from then
    /// has none, so loading it sets the number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds_from: Option<u32>,
}

impl TaskList {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            tasks: Vec::new(),
            forgotten: Vec::new(),
            turns: Default::default(),
            cleanup: Cleanup::default(),
            kinds_from: Some(1),
        }
    }

    pub fn task(&self, id: u32) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    pub fn open_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| !task.status.is_closed())
            .count()
    }

    pub fn closed_count(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.status.is_closed())
            .count()
    }

    pub fn run_task(&self, run_id: &str) -> Option<u32> {
        self.tasks
            .iter()
            .find(|task| task.runs.iter().any(|run| run == run_id))
            .map(|task| task.id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TaskError {
    pub code: &'static str,
    pub message: String,
    pub task: Option<Box<Task>>,
}

impl TaskError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            task: None,
        }
    }

    fn current(mut self, task: &Task) -> Self {
        self.task = Some(Box::new(task.clone()));
        self
    }
}

impl std::fmt::Display for TaskError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub task: Task,
    pub changed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub candidate: Option<super::worker_host::evidence::Verified>,
    pub title: Option<String>,
    pub note: Option<String>,
    pub done_means: Option<String>,
    pub status: Option<Status>,
    pub ask: Option<Decision>,
    pub checked: bool,
    /// Asked on a linked task in the same write.
    pub next: Option<NextSteps>,
    /// Added to those that the task has.
    pub links: Vec<String>,
    /// Replaces that of the task.
    pub flow: Option<flow::Flow>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerView {
    pub running: bool,
    pub reported_done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkerEvent {
    Started { run: String },
    Progress { run: String },
    ReportedDone { run: String },
    Failed { run: String, reason: Option<String> },
    Ended { run: String, reason: Option<String> },
    Stopped { run: String, by_coordinator: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunRecord {
    pub run_id: String,
    pub title: String,
    pub state: String,
    pub at: u64,
}

fn next_id(list: &mut TaskList) -> u32 {
    let highest = list.tasks.iter().map(|task| task.id).max().unwrap_or(0);
    let id = list.next_id.max(highest.saturating_add(1)).max(1);
    list.next_id = id.saturating_add(1);
    id
}

fn remember_forgotten(list: &mut TaskList, ids: &[String]) {
    for id in ids {
        if id.is_empty() {
            continue;
        }
        list.forgotten.retain(|existing| existing != id);
        list.forgotten.push(id.clone());
    }
    if list.forgotten.len() > MAX_FORGOTTEN {
        let drop = list.forgotten.len() - MAX_FORGOTTEN;
        list.forgotten.drain(..drop);
    }
}

fn record_run(task: &mut Task, run: &str) -> Vec<String> {
    let mut dropped = Vec::new();
    if run.is_empty() || task.runs.iter().any(|existing| existing == run) {
        return dropped;
    }
    task.runs.push(run.to_owned());
    while task.runs.len() > MAX_RUNS {
        dropped.push(task.runs.remove(0));
    }
    dropped
}

/// A start makes its run the newest, also when it was known before, and
/// clears a reported-done mark.
fn start_run(task: &mut Task, run: &str) -> Vec<String> {
    let mut dropped = Vec::new();
    if run.is_empty() {
        return dropped;
    }
    task.runs.retain(|existing| existing != run);
    task.runs.push(run.to_owned());
    while task.runs.len() > MAX_RUNS {
        dropped.push(task.runs.remove(0));
    }
    task.reported_run = None;
    dropped
}

fn is_newest_run(task: &Task, run: &str) -> bool {
    task.current_run()
        .is_some_and(|newest| newest.as_str() == run)
}

fn lookup(list: &TaskList, id: u32) -> Result<usize, TaskError> {
    list.tasks
        .iter()
        .position(|task| task.id == id)
        .ok_or_else(|| TaskError::new("not_found", "task not found"))
}

fn apply_change(
    old: &Task,
    change: &Change,
    set_by: SetBy,
    now: u64,
    person: bool,
) -> Result<Option<Task>, TaskError> {
    change.title.as_deref().map(validate_title).transpose()?;
    change.note.as_deref().map(validate_note).transpose()?;
    let title = change.title.clone().unwrap_or_else(|| old.title.clone());
    let note = change.note.clone().unwrap_or_else(|| old.note.clone());
    let done_means = match &change.done_means {
        Some(text) => text::criteria_value(text)?,
        None => old.done_means.clone(),
    };
    let status = change.status.unwrap_or(old.status);
    if status == Status::NeedsYou && note.trim().is_empty() && !person {
        return Err(TaskError::new("note_required", "needs you requires a note"));
    }
    let mut links = old.links.clone();
    let linked = add_links(&mut links, &change.links)?;
    let mut flow = change.flow.clone().or_else(|| old.flow.clone());
    if let Some(flow) = flow.as_mut().filter(|_| status != Status::Done) {
        flow.summary = None;
    }
    let same_text = !linked
        && flow == old.flow
        && title == old.title
        && note == old.note
        && done_means == old.done_means;
    if same_text && status == old.status && change.ask.is_none() && !change.checked {
        return Ok(None);
    }
    Ok(Some(Task {
        decision: Decision::for_change(old, change, status),
        checked: change.checked,
        title,
        note,
        done_means,
        links,
        flow,
        status,
        set_by,
        revision: old.revision.saturating_add(1),
        person_revision: if person {
            old.person_revision.saturating_add(1)
        } else {
            old.person_revision
        },
        updated_at: now,
        ..old.clone()
    }))
}

/// A person may do anything, including reopening a closed task. Their change
/// raises `revision` and `person_revision`.
pub fn person_update(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    change: Change,
    now: u64,
) -> Result<Update, TaskError> {
    let index = lookup(list, id)?;
    let old = list.tasks[index].clone();
    if old.revision != revision {
        return Err(TaskError::new("stale_context", "task changed").current(&old));
    }
    let Some(task) = apply_change(&old, &change, SetBy::Person, now, true)? else {
        return Ok(Update {
            task: old,
            changed: false,
        });
    };
    store::replace(list, index, task)
}

/// An agent writes within the facts: a closed-by-person task is final, a
/// running worker limits Done, Canceled and Planned, and Needs you needs a
/// note. An update that changes nothing writes nothing.
pub fn agent_update(
    list: &mut TaskList,
    id: u32,
    revision: u64,
    change: Change,
    worker: WorkerView,
    now: u64,
) -> Result<Update, TaskError> {
    let index = lookup(list, id)?;
    let old = list.tasks[index].clone();
    if old.revision != revision {
        return Err(TaskError::new("stale_context", "task changed").current(&old));
    }
    if old.pending_group() && change.ask.is_none() {
        return Err(
            TaskError::new("owner_answer_pending", "answer the open questions first").current(&old),
        );
    }
    if old.set_by == SetBy::Person && old.status.is_closed() {
        return Err(TaskError::new("task_closed", "task was closed by a person").current(&old));
    }
    if let Some(status) = change.status {
        if (matches!(status, Status::Done | Status::Canceled)
            || change.ask.as_ref().is_some_and(|d| d.confirm))
            && worker.running
            && !worker.reported_done
        {
            return Err(TaskError::new("worker_running", "a worker still runs").current(&old));
        }
        if status == Status::Planned && worker.running {
            return Err(TaskError::new("worker_running", "a worker still runs").current(&old));
        }
    }
    let closed = change.status.unwrap_or(old.status).is_closed();
    if let Some(flow) = change.flow.as_ref().filter(|_| closed) {
        flow.check_contract(&old)?;
    }
    if change.confirms_done(&old) {
        success::check(list, &old, &change)?;
    }
    let Some(task) = apply_change(&old, &change, SetBy::Agent, now, false)? else {
        return Ok(Update {
            task: old,
            changed: false,
        });
    };
    let Some(next) = change.next else {
        return store::replace(list, index, task);
    };
    let mut staged = list.clone();
    let update = store::replace(&mut staged, index, task)?;
    offer_next(&mut staged, &update.task, next, now)?;
    *list = staged;
    Ok(update)
}

#[cfg(test)]
mod tests;
