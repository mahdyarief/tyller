//! The task list one Space holds: pure rules, no lock, no app and no clock.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_OPEN: usize = 60;
pub const MAX_CLOSED: usize = 50;
pub const MAX_TITLE: usize = 80;
pub const MAX_NOTE: usize = 240;
pub const MAX_RUNS: usize = 8;
pub const MAX_PER_MINUTE: usize = 30;
pub const RATE_WINDOW_MS: u64 = 60_000;
const MAX_FORGOTTEN: usize = 100;
const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
    #[serde(default)]
    pub runs: Vec<String>,
    pub set_by: SetBy,
    pub revision: u64,
    pub person_revision: u64,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_run: Option<String>,
    /// A proposal for this task waits for the person. Kept in the file, as the
    /// proposal itself does not survive a restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proposed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskList {
    pub next_id: u32,
    pub tasks: Vec<Task>,
    #[serde(default)]
    pub forgotten: Vec<String>,
}

impl Default for TaskList {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskList {
    pub fn new() -> Self {
        Self { next_id: 1, tasks: Vec::new(), forgotten: Vec::new() }
    }

    pub fn task(&self, id: u32) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    pub fn open_count(&self) -> usize {
        self.tasks.iter().filter(|task| !task.status.is_closed()).count()
    }

    pub fn closed_count(&self) -> usize {
        self.tasks.iter().filter(|task| task.status.is_closed()).count()
    }

    pub fn run_task(&self, run_id: &str) -> Option<u32> {
        self.tasks
            .iter()
            .find(|task| task.runs.iter().any(|run| run == run_id))
            .map(|task| task.id)
    }
}

/// What a person sees for a task: an open approval, question, stop request
/// or brief shows Needs you while the stored status stays as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub status: Status,
    pub reason: Option<Reason>,
}

pub fn shown_status(task: &Task, needs: Option<Reason>) -> Shown {
    match needs {
        Some(reason) if !task.status.is_closed() => Shown {
            status: Status::NeedsYou,
            reason: Some(reason),
        },
        _ => Shown { status: task.status, reason: None },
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
        Self { code, message: message.into(), task: None }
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
    pub title: Option<String>,
    pub note: Option<String>,
    pub status: Option<Status>,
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

#[derive(Clone, Debug, Default)]
pub struct Rate {
    stamps: Vec<u64>,
}

impl Rate {
    /// 30 creates and updates a minute per pane. `now` is passed in.
    pub fn allow(&mut self, now: u64) -> bool {
        self.stamps.retain(|&t| now.saturating_sub(t) < RATE_WINDOW_MS);
        if self.stamps.len() >= MAX_PER_MINUTE {
            return false;
        }
        self.stamps.push(now);
        true
    }
}

fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c as u32,
            0x200E..=0x200F | 0x202A..=0x202E | 0x2066..=0x2069
        )
}

pub fn validate_title(title: &str) -> Result<(), TaskError> {
    let count = title.chars().count();
    if count == 0 {
        return Err(TaskError::new("invalid_input", "title is empty"));
    }
    if count > MAX_TITLE {
        return Err(TaskError::new("invalid_input", "title is too long"));
    }
    if title.chars().any(forbidden) {
        return Err(TaskError::new("invalid_input", "title has forbidden characters"));
    }
    Ok(())
}

pub fn validate_note(note: &str) -> Result<(), TaskError> {
    if note.chars().count() > MAX_NOTE {
        return Err(TaskError::new("invalid_input", "note is too long"));
    }
    if note.chars().any(forbidden) {
        return Err(TaskError::new("invalid_input", "note has forbidden characters"));
    }
    Ok(())
}

/// Plain text only, one line, within the limits.
fn clean_text(text: &str, max: usize) -> String {
    let line: String = text
        .chars()
        .map(|c| if forbidden(c) { ' ' } else { c })
        .collect();
    line.trim().chars().take(max).collect()
}

fn clean_title(title: &str) -> Option<String> {
    let cleaned = clean_text(title, MAX_TITLE);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn clean_note_or(note: Option<&str>, fallback: &str) -> String {
    let cleaned = note.map(|text| clean_text(text, MAX_NOTE)).unwrap_or_default();
    if cleaned.trim().is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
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
    task.runs.last().is_some_and(|newest| newest == run)
}

fn trim_closed(list: &mut TaskList) {
    let mut closed: Vec<(u64, u32)> = list
        .tasks
        .iter()
        .filter(|task| task.status.is_closed())
        .map(|task| (task.updated_at, task.id))
        .collect();
    if closed.len() <= MAX_CLOSED {
        return;
    }
    closed.sort_unstable();
    let drop_ids: Vec<u32> = closed[..closed.len() - MAX_CLOSED]
        .iter()
        .map(|(_, id)| *id)
        .collect();
    let mut forgotten = Vec::new();
    for task in &list.tasks {
        if task.status.is_closed() && drop_ids.contains(&task.id) {
            forgotten.extend(task.runs.iter().cloned());
        }
    }
    list.tasks
        .retain(|task| !task.status.is_closed() || !drop_ids.contains(&task.id));
    remember_forgotten(list, &forgotten);
}

fn lookup(list: &TaskList, id: u32) -> Result<usize, TaskError> {
    list.tasks
        .iter()
        .position(|task| task.id == id)
        .ok_or_else(|| TaskError::new("not_found", "task not found"))
}

pub fn create(
    list: &mut TaskList,
    title: &str,
    note: &str,
    now: u64,
) -> Result<Task, TaskError> {
    validate_title(title)?;
    validate_note(note)?;
    if list.open_count() >= MAX_OPEN {
        return Err(TaskError::new("queue_full", "close tasks first"));
    }
    let id = next_id(list);
    let task = Task {
        id,
        title: title.to_owned(),
        status: Status::Planned,
        note: note.to_owned(),
        runs: Vec::new(),
        set_by: SetBy::Agent,
        revision: 1,
        person_revision: 0,
        created_at: now,
        updated_at: now,
        reported_run: None,
        proposed: false,
    };
    list.tasks.push(task.clone());
    Ok(task)
}

fn apply_change(
    old: &Task,
    change: &Change,
    set_by: SetBy,
    now: u64,
    person: bool,
) -> Result<Option<Task>, TaskError> {
    if let Some(title) = &change.title {
        validate_title(title)?;
    }
    if let Some(note) = &change.note {
        validate_note(note)?;
    }
    let title = change.title.clone().unwrap_or_else(|| old.title.clone());
    let note = change.note.clone().unwrap_or_else(|| old.note.clone());
    let status = change.status.unwrap_or(old.status);
    if status == Status::NeedsYou && note.trim().is_empty() && !person {
        return Err(TaskError::new("note_required", "needs you requires a note"));
    }
    if title == old.title && note == old.note && status == old.status {
        return Ok(None);
    }
    Ok(Some(Task {
        title,
        note,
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
        return Ok(Update { task: old, changed: false });
    };
    list.tasks[index] = task.clone();
    trim_closed(list);
    Ok(Update { task, changed: true })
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
    if old.set_by == SetBy::Person && old.status.is_closed() {
        return Err(TaskError::new("task_closed", "task was closed by a person").current(&old));
    }
    if let Some(status) = change.status {
        if matches!(status, Status::Done | Status::Canceled)
            && worker.running
            && !worker.reported_done
        {
            return Err(TaskError::new("worker_running", "a worker still runs").current(&old));
        }
        if status == Status::Planned && worker.running {
            return Err(TaskError::new("worker_running", "a worker still runs").current(&old));
        }
    }
    let Some(task) = apply_change(&old, &change, SetBy::Agent, now, false)? else {
        return Ok(Update { task: old, changed: false });
    };
    list.tasks[index] = task.clone();
    trim_closed(list);
    Ok(Update { task, changed: true })
}

/// Table C: what Tyller writes when a worker reports or ends. Tyller never
/// reopens a closed task.
pub fn worker_event(
    list: &mut TaskList,
    id: u32,
    event: WorkerEvent,
    coordinator_live: bool,
    now: u64,
) -> Result<Update, TaskError> {
    let index = lookup(list, id)?;
    let old = list.tasks[index].clone();
    if old.status.is_closed() {
        return Ok(Update { task: old, changed: false });
    }
    let mut task = old.clone();
    let mut explicit_note: Option<String> = None;
    let dropped: Vec<String>;
    let unchanged = |task: Task| Ok(Update { task, changed: false });
    match event {
        WorkerEvent::Started { run } => {
            dropped = start_run(&mut task, &run);
            task.status = Status::InProgress;
            if old.set_by == SetBy::Tyller {
                explicit_note = Some(String::new());
            }
        }
        WorkerEvent::Progress { run } => {
            if !is_newest_run(&task, &run) {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            task.reported_run = None;
            task.status = Status::InProgress;
            if old.set_by == SetBy::Tyller {
                explicit_note = Some(String::new());
            }
        }
        WorkerEvent::ReportedDone { run } => {
            if !is_newest_run(&task, &run) {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            task.reported_run = Some(run);
            if coordinator_live {
                task.status = Status::Waiting;
                explicit_note = Some("Reported, coordinator checks it".to_owned());
            } else {
                task.status = Status::Done;
            }
        }
        WorkerEvent::Failed { run, reason } => {
            if !is_newest_run(&task, &run) {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            let note = clean_note_or(reason.as_deref(), "Failed");
            task.status = if coordinator_live { Status::Waiting } else { Status::NeedsYou };
            explicit_note = Some(note);
        }
        WorkerEvent::Ended { run, reason } => {
            if !is_newest_run(&task, &run)
                || (task.reported_run.as_deref() == Some(run.as_str())
                    && task.status != Status::InProgress)
            {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            let note = clean_note_or(reason.as_deref(), "Result unknown");
            task.status = if coordinator_live { Status::Waiting } else { Status::NeedsYou };
            explicit_note = Some(note);
        }
        WorkerEvent::Stopped { run, by_coordinator } => {
            if !is_newest_run(&task, &run)
                || (task.reported_run.as_deref() == Some(run.as_str())
                    && task.status != Status::InProgress)
            {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            task.status = Status::Waiting;
            let note = if by_coordinator { "Stopped by the coordinator" } else { "Stopped" };
            explicit_note = Some(note.to_owned());
        }
    }
    if let Some(note) = explicit_note {
        task.note = note;
    }
    if task == old {
        return Ok(Update { task: old, changed: false });
    }
    task.set_by = SetBy::Tyller;
    task.revision = old.revision.saturating_add(1);
    task.updated_at = now;
    if !dropped.is_empty() {
        remember_forgotten(list, &dropped);
    }
    list.tasks[index] = task.clone();
    trim_closed(list);
    Ok(Update { task, changed: true })
}

/// A run that failed before it started is linked to its task and fails it.
pub fn link_failed(
    list: &mut TaskList,
    id: u32,
    run: &str,
    reason: Option<&str>,
    coordinator_live: bool,
    now: u64,
) -> Result<Update, TaskError> {
    let index = lookup(list, id)?;
    let old = list.tasks[index].clone();
    if old.status.is_closed() {
        return Ok(Update { task: old, changed: false });
    }
    let mut task = old.clone();
    let dropped = record_run(&mut task, run);
    task.note = clean_note_or(reason, "Failed");
    task.status = if coordinator_live { Status::Waiting } else { Status::NeedsYou };
    if task == old {
        return Ok(Update { task: old, changed: false });
    }
    task.set_by = SetBy::Tyller;
    task.revision = old.revision.saturating_add(1);
    task.updated_at = now;
    if !dropped.is_empty() {
        remember_forgotten(list, &dropped);
    }
    list.tasks[index] = task.clone();
    trim_closed(list);
    Ok(Update { task, changed: true })
}

/// Clears the closed tasks, keeping their run ids so import cannot bring
/// them back. Returns the closed tasks removed.
pub fn clear_closed(list: &mut TaskList) -> usize {
    let mut forgotten = Vec::new();
    let mut cleared = 0;
    for task in &list.tasks {
        if task.status.is_closed() {
            cleared += 1;
            forgotten.extend(task.runs.iter().cloned());
        }
    }
    if cleared == 0 {
        return 0;
    }
    list.tasks.retain(|task| !task.status.is_closed());
    remember_forgotten(list, &forgotten);
    cleared
}

/// The coordinator ended: its own tasks without a worker, and every
/// In progress task without a live run, wait for the person.
pub fn coordinator_ended(list: &mut TaskList, live_runs: &[String], now: u64) -> usize {
    let mut changed = 0;
    for task in &mut list.tasks {
        if task.status.is_closed()
            || (task.status == Status::Waiting && task.note == "Coordinator ended")
        {
            continue;
        }
        let own = task.set_by == SetBy::Agent && task.runs.is_empty();
        let inactive = task.status == Status::InProgress
            && !task.runs.iter().any(|run| live_runs.contains(run));
        if own || inactive {
            task.status = Status::Waiting;
            task.note = "Coordinator ended".to_owned();
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            changed += 1;
        }
    }
    changed
}

/// After a restart no worker without a live run is attached, so
/// In progress becomes Waiting. Without a bound coordinator nobody waits for
/// the answer to its Needs you either: that waits too, with its note, so the
/// question stays readable. A lost proposal is left to `follow_proposals`.
pub fn after_restart(
    list: &mut TaskList,
    live_runs: &[String],
    coordinator_live: bool,
    now: u64,
) -> usize {
    let mut changed = 0;
    for task in &mut list.tasks {
        if task.status == Status::NeedsYou
            && task.set_by == SetBy::Agent
            && !task.proposed
            && !coordinator_live
        {
            task.status = Status::Waiting;
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            changed += 1;
        } else if task.status == Status::InProgress
            && !task.runs.iter().any(|run| live_runs.contains(run))
        {
            task.status = Status::Waiting;
            task.note = "Tyller restarted, result unknown".to_owned();
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            changed += 1;
        }
    }
    changed
}

/// Marks the tasks in `open`, which have a proposal waiting. A task whose
/// proposal is gone while the coordinator's Needs you still stands was never
/// answered, so it stops asking. Returns whether anything changed.
pub fn follow_proposals(list: &mut TaskList, open: &[u32], now: u64) -> bool {
    let mut changed = false;
    for task in &mut list.tasks {
        let proposed = open.contains(&task.id);
        if task.proposed == proposed {
            continue;
        }
        task.proposed = proposed;
        changed = true;
        if !proposed && task.status == Status::NeedsYou && task.set_by == SetBy::Agent {
            task.status = Status::Waiting;
            task.note = "Approval request expired".to_owned();
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
        }
    }
    changed
}

/// Each run without a task gets one. Running twice adds nothing.
pub fn import_runs(list: &mut TaskList, records: &[RunRecord], now: u64) -> usize {
    let mut known: std::collections::HashSet<String> = list
        .tasks
        .iter()
        .flat_map(|task| task.runs.iter().cloned())
        .chain(list.forgotten.iter().cloned())
        .collect();
    let mut added = 0;
    for record in records {
        if record.run_id.is_empty() || !known.insert(record.run_id.clone()) {
            continue;
        }
        let id = next_id(list);
        let title = clean_title(&record.title).unwrap_or_else(|| "Worker run".to_owned());
        let (status, note) = match record.state.as_str() {
            "done" => (Status::Done, ""),
            "stopped" => (Status::Canceled, ""),
            "failed" => (Status::Canceled, "Failed"),
            "running" => (Status::InProgress, ""),
            _ => (Status::Canceled, "Result unknown"),
        };
        let at = if record.at == 0 { now } else { record.at };
        list.tasks.push(Task {
            id,
            title,
            status,
            note: note.to_owned(),
            runs: vec![record.run_id.clone()],
            set_by: SetBy::Tyller,
            revision: 1,
            person_revision: 0,
            created_at: at,
            updated_at: at,
            reported_run: None,
            proposed: false,
        });
        added += 1;
    }
    if added > 0 {
        trim_closed(list);
    }
    added
}

pub fn tasklist_path(workspace: &Path, space: &str, root: &str) -> Result<PathBuf, String> {
    let key = super::worker_request::fingerprint((space, root))?;
    Ok(workspace.with_file_name(format!("tasklist-{key}.json")))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;

/// Unknown fields are accepted. A damaged file is kept as `.bad` before a
/// new one is written. An open or read error other than a missing file
/// renames nothing and answers `Err`.
pub fn load(path: &Path) -> Result<TaskList, Unreadable> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TaskList::new())
        }
        Err(_) => return Err(Unreadable),
    };
    let mut bytes = Vec::new();
    if file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes).is_err() {
        return Err(Unreadable);
    }
    let parsed = if bytes.len() <= MAX_BYTES {
        serde_json::from_slice::<TaskList>(&bytes).ok()
    } else {
        None
    };
    let Some(mut list) = parsed else {
        quarantine(path);
        return Ok(TaskList::new());
    };
    let highest = list.tasks.iter().map(|task| task.id).max().unwrap_or(0);
    list.next_id = list.next_id.max(highest.saturating_add(1)).max(1);
    Ok(list)
}

fn bad_path(path: &Path, number: usize) -> PathBuf {
    let mut bad = path.as_os_str().to_os_string();
    bad.push(".bad");
    if number > 0 {
        bad.push(format!(".{number}"));
    }
    PathBuf::from(bad)
}

/// Keeps at most three damaged files: `.bad`, `.bad.1`, `.bad.2`.
fn quarantine(path: &Path) {
    let mut chosen = bad_path(path, 0);
    for number in 0..=2 {
        let candidate = bad_path(path, number);
        if number == 2 || !candidate.exists() {
            chosen = candidate;
            break;
        }
    }
    if chosen.exists() {
        let _ = std::fs::remove_file(&chosen);
    }
    let _ = std::fs::rename(path, chosen);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_task(list: &mut TaskList, title: &str, at: u64) -> Task {
        create(list, title, "", at).unwrap()
    }

    #[test]
    fn create_starts_planned_and_the_61st_open_is_refused() {
        let mut list = TaskList::new();
        for i in 1..=MAX_OPEN {
            let task = create(&mut list, &format!("Task {i}"), "", 100 + i as u64).unwrap();
            assert_eq!(task.id as usize, i);
            assert_eq!(task.status, Status::Planned);
            assert_eq!(task.set_by, SetBy::Agent);
        }
        assert_eq!(list.open_count(), 60);
        let err = create(&mut list, "Task 61", "", 200).unwrap_err();
        assert_eq!(err.code, "queue_full");
        assert_eq!(err.message, "close tasks first");
        assert_eq!(list.tasks.len(), 60);
    }

    #[test]
    fn closed_tasks_are_capped_and_ids_are_never_reused() {
        let mut list = TaskList::new();
        for i in 0..55u64 {
            let task = with_task(&mut list, &format!("T{i}"), 1000 + i);
            person_update(
                &mut list,
                task.id,
                task.revision,
                Change { status: Some(Status::Done), ..Change::default() },
                2000 + i,
            )
            .unwrap();
        }
        assert_eq!(list.closed_count(), MAX_CLOSED);
        assert_eq!(list.open_count(), 0);
        assert!(list.task(1).is_none());
        assert!(list.task(5).is_none());
        assert!(list.task(6).is_some());
        assert!(list.task(55).is_some());
        let next = create(&mut list, "Next", "", 3000).unwrap();
        assert_eq!(next.id, 56);
    }

    #[test]
    fn title_and_note_limits_and_bad_characters() {
        let mut list = TaskList::new();
        assert!(validate_title("").is_err());
        assert!(validate_title(&"x".repeat(80)).is_ok());
        assert!(validate_title(&"x".repeat(81)).is_err());
        assert!(validate_note(&"x".repeat(240)).is_ok());
        assert!(validate_note(&"x".repeat(241)).is_err());
        for bad in ["a\nb", "a\rb", "a\u{0000}b", "a\u{200e}b", "a\u{202e}b", "a\u{2066}b"] {
            let err = create(&mut list, bad, "", 1).unwrap_err();
            assert_eq!(err.code, "invalid_input", "{bad:?}");
            assert!(validate_note(bad).is_err());
        }
        assert!(list.tasks.is_empty());
    }

    #[test]
    fn stale_revision_returns_the_current_task() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        let stale = Change { status: Some(Status::Done), ..Change::default() };
        let err = agent_update(
            &mut list,
            task.id,
            task.revision + 1,
            stale.clone(),
            WorkerView::default(),
            20,
        )
        .unwrap_err();
        assert_eq!(err.code, "stale_context");
        assert_eq!(err.task.as_deref().unwrap().revision, task.revision);
        let err = person_update(&mut list, task.id, 0, stale, 20).unwrap_err();
        assert_eq!(err.code, "stale_context");
    }

    #[test]
    fn person_change_raises_both_revisions_and_reopens() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        let done = person_update(
            &mut list,
            task.id,
            task.revision,
            Change { status: Some(Status::Done), ..Change::default() },
            20,
        )
        .unwrap();
        assert!(done.changed);
        assert_eq!(done.task.set_by, SetBy::Person);
        assert_eq!(done.task.revision, task.revision + 1);
        assert_eq!(done.task.person_revision, 1);
        let same = person_update(
            &mut list,
            task.id,
            done.task.revision,
            Change { status: Some(Status::Done), ..Change::default() },
            30,
        )
        .unwrap();
        assert!(!same.changed);
        assert_eq!(same.task.revision, done.task.revision);
        assert_eq!(same.task.updated_at, done.task.updated_at);
        let reopened = person_update(
            &mut list,
            task.id,
            done.task.revision,
            Change { status: Some(Status::Planned), ..Change::default() },
            40,
        )
        .unwrap();
        assert_eq!(reopened.task.status, Status::Planned);
        assert_eq!(reopened.task.person_revision, 2);
    }

    #[test]
    fn a_person_closed_task_is_final_for_agents() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        let closed = person_update(
            &mut list,
            task.id,
            task.revision,
            Change { status: Some(Status::Canceled), ..Change::default() },
            20,
        )
        .unwrap();
        for next in [Status::Planned, Status::InProgress, Status::Waiting, Status::Done, Status::Canceled] {
            let err = agent_update(
                &mut list,
                task.id,
                closed.task.revision,
                Change { status: Some(next), ..Change::default() },
                WorkerView::default(),
                30,
            )
            .unwrap_err();
            assert_eq!(err.code, "task_closed", "{next:?}");
            assert_eq!(err.task.unwrap().status, Status::Canceled);
        }
    }

    #[test]
    fn agent_update_respects_a_running_worker_and_requires_a_note() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        let running = WorkerView { running: true, reported_done: false };
        for status in [Status::Done, Status::Canceled, Status::Planned] {
            let err = agent_update(
                &mut list,
                task.id,
                task.revision,
                Change { status: Some(status), ..Change::default() },
                running,
                20,
            )
            .unwrap_err();
            assert_eq!(err.code, "worker_running", "{status:?}");
        }
        let reported = WorkerView { running: true, reported_done: true };
        let ok = agent_update(
            &mut list,
            task.id,
            task.revision,
            Change { status: Some(Status::Done), ..Change::default() },
            reported,
            30,
        )
        .unwrap();
        assert_eq!(ok.task.status, Status::Done);

        let task = create(&mut list, "Second", "", 40).unwrap();
        let err = agent_update(
            &mut list,
            task.id,
            task.revision,
            Change { status: Some(Status::NeedsYou), ..Change::default() },
            WorkerView::default(),
            50,
        )
        .unwrap_err();
        assert_eq!(err.code, "note_required");
        let ok = agent_update(
            &mut list,
            task.id,
            task.revision,
            Change {
                status: Some(Status::NeedsYou),
                note: Some("Which CSV?".into()),
                ..Change::default()
            },
            WorkerView::default(),
            60,
        )
        .unwrap();
        assert_eq!(ok.task.status, Status::NeedsYou);
        assert_eq!(ok.task.note, "Which CSV?");
    }

    #[test]
    fn agent_update_that_changes_nothing_writes_nothing() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        let same = agent_update(
            &mut list,
            task.id,
            task.revision,
            Change { title: Some("Fix CSV import".into()), ..Change::default() },
            WorkerView::default(),
            20,
        )
        .unwrap();
        assert!(!same.changed);
        assert_eq!(same.task.revision, task.revision);
        assert_eq!(same.task.updated_at, 10);
    }

    #[test]
    fn table_c_worker_started_and_progress_make_in_progress() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        let first = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "run-1".into() },
            true,
            20,
        )
        .unwrap();
        assert!(first.changed);
        assert_eq!(first.task.status, Status::InProgress);
        assert_eq!(first.task.set_by, SetBy::Tyller);
        assert_eq!(first.task.runs, vec!["run-1"]);
        let second = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Progress { run: "run-1".into() },
            true,
            30,
        )
        .unwrap();
        assert!(!second.changed);
    }

    #[test]
    fn table_c_worker_done_waits_for_a_live_coordinator() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "run-1".into() }, true, 15).unwrap();
        let update = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "run-1".into() },
            true,
            20,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::Waiting);
        assert_eq!(update.task.note, "Reported, coordinator checks it");

        let other = create(&mut list, "Second", "", 30).unwrap();
        worker_event(&mut list, other.id, WorkerEvent::Started { run: "run-2".into() }, false, 35).unwrap();
        let update = worker_event(
            &mut list,
            other.id,
            WorkerEvent::ReportedDone { run: "run-2".into() },
            false,
            40,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::Done);
    }

    #[test]
    fn table_c_worker_failed_or_ended_with_and_without_a_coordinator() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "run-1".into() }, true, 15).unwrap();
        let update = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Failed { run: "run-1".into(), reason: Some("Tests failed".into()) },
            true,
            20,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::Waiting);
        assert_eq!(update.task.note, "Tests failed");

        let second = create(&mut list, "Second", "", 30).unwrap();
        worker_event(&mut list, second.id, WorkerEvent::Started { run: "run-2".into() }, true, 35).unwrap();
        let update = worker_event(
            &mut list,
            second.id,
            WorkerEvent::Ended { run: "run-2".into(), reason: None },
            true,
            40,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::Waiting);
        assert_eq!(update.task.note, "Result unknown");

        let third = create(&mut list, "Third", "", 50).unwrap();
        worker_event(&mut list, third.id, WorkerEvent::Started { run: "run-3".into() }, false, 55).unwrap();
        let update = worker_event(
            &mut list,
            third.id,
            WorkerEvent::Failed { run: "run-3".into(), reason: None },
            false,
            60,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::NeedsYou);
        assert_eq!(update.task.note, "Failed");

        let fourth = create(&mut list, "Fourth", "", 70).unwrap();
        worker_event(&mut list, fourth.id, WorkerEvent::Started { run: "run-4".into() }, false, 75).unwrap();
        let update = worker_event(
            &mut list,
            fourth.id,
            WorkerEvent::Ended { run: "run-4".into(), reason: Some("Exit 1".into()) },
            false,
            80,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::NeedsYou);
        assert_eq!(update.task.note, "Exit 1");
    }

    #[test]
    fn table_c_worker_stopped_leaves_a_canceled_task_alone() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "run-1".into() }, true, 15).unwrap();
        let update = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Stopped { run: "run-1".into(), by_coordinator: false },
            true,
            20,
        )
        .unwrap();
        assert_eq!(update.task.status, Status::Waiting);
        assert_eq!(update.task.note, "Stopped");

        let task = create(&mut list, "Second", "", 30).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "run-2".into() }, true, 35).unwrap();
        let task = list.task(task.id).unwrap().clone();
        let canceled = person_update(
            &mut list,
            task.id,
            task.revision,
            Change { status: Some(Status::Canceled), ..Change::default() },
            40,
        )
        .unwrap();
        let update = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Stopped { run: "run-2".into(), by_coordinator: false },
            true,
            50,
        )
        .unwrap();
        assert!(!update.changed);
        assert_eq!(update.task.status, Status::Canceled);
        assert_eq!(update.task.revision, canceled.task.revision);
    }

    #[test]
    fn table_c_coordinator_ended_and_agent_done() {
        let mut list = TaskList::new();
        let own = create(&mut list, "Own work", "", 10).unwrap();
        let with_worker = create(&mut list, "With worker", "", 10).unwrap();
        worker_event(
            &mut list,
            with_worker.id,
            WorkerEvent::Started { run: "run-1".into() },
            true,
            11,
        )
        .unwrap();
        let person_task = create(&mut list, "Person task", "", 10).unwrap();
        person_update(
            &mut list,
            person_task.id,
            person_task.revision,
            Change { title: Some("Person titled".into()), ..Change::default() },
            12,
        )
        .unwrap();
        let done = create(&mut list, "Done work", "", 10).unwrap();
        agent_update(
            &mut list,
            done.id,
            done.revision,
            Change { status: Some(Status::Done), ..Change::default() },
            WorkerView::default(),
            13,
        )
        .unwrap();
        let ended = coordinator_ended(&mut list, &["run-1".to_owned()], 20);
        assert_eq!(ended, 1);
        let own = list.task(own.id).unwrap();
        assert_eq!(own.status, Status::Waiting);
        assert_eq!(own.note, "Coordinator ended");
        assert_eq!(own.set_by, SetBy::Tyller);
        assert_eq!(list.task(with_worker.id).unwrap().status, Status::InProgress);
        assert_eq!(list.task(person_task.id).unwrap().status, Status::Planned);
        assert_eq!(list.task(done.id).unwrap().status, Status::Done);
        assert_eq!(coordinator_ended(&mut list, &["run-1".to_owned()], 21), 0);
    }

    #[test]
    fn restart_makes_in_progress_wait_and_shown_status_follows_open_needs() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "run-1".into() },
            true,
            20,
        )
        .unwrap();
        assert_eq!(after_restart(&mut list, &[], false, 30), 1);
        let task = list.task(task.id).cloned().unwrap();
        assert_eq!(task.status, Status::Waiting);
        assert_eq!(task.note, "Tyller restarted, result unknown");
        assert_eq!(after_restart(&mut list, &[], false, 31), 0);
        for (reason, expected) in [
            (Reason::Approval, "approval"),
            (Reason::Question, "question"),
            (Reason::Stop, "stop"),
            (Reason::Brief, "brief"),
        ] {
            let shown = shown_status(&task, Some(reason));
            assert_eq!(shown.status, Status::NeedsYou);
            assert_eq!(shown.reason.map(Reason::as_str), Some(expected));
        }
        assert_eq!(shown_status(&task, None).status, Status::Waiting);

        let done = Task {
            status: Status::Done,
            ..task.clone()
        };
        let shown = shown_status(&done, Some(Reason::Approval));
        assert_eq!(shown.status, Status::Done);
        assert_eq!(shown.reason, None);
    }

    #[test]
    fn import_is_repeatable_and_maps_the_old_states() {
        let mut list = TaskList::new();
        let records = vec![
            RunRecord { run_id: "r1".into(), title: "One".into(), state: "done".into(), at: 100 },
            RunRecord { run_id: "r2".into(), title: "Two".into(), state: "stopped".into(), at: 110 },
            RunRecord { run_id: "r3".into(), title: "Three".into(), state: "failed".into(), at: 120 },
            RunRecord { run_id: "r4".into(), title: "Four".into(), state: "ended".into(), at: 130 },
            RunRecord { run_id: "r5".into(), title: "Five".into(), state: "unknown".into(), at: 140 },
            RunRecord { run_id: "r6".into(), title: "Six".into(), state: "running".into(), at: 150 },
            RunRecord { run_id: String::new(), title: "Ignored".into(), state: "done".into(), at: 160 },
        ];
        assert_eq!(import_runs(&mut list, &records, 999), 6);
        assert_eq!(import_runs(&mut list, &records, 1000), 0);
        assert_eq!(list.tasks.len(), 6);
        let state = |id| {
            let task = list.task(id).unwrap();
            (id, task.status, task.note.as_str(), task.runs[0].as_str())
        };
        assert_eq!(state(1), (1, Status::Done, "", "r1"));
        assert_eq!(state(2), (2, Status::Canceled, "", "r2"));
        assert_eq!(state(3), (3, Status::Canceled, "Failed", "r3"));
        assert_eq!(state(4), (4, Status::Canceled, "Result unknown", "r4"));
        assert_eq!(state(5), (5, Status::Canceled, "Result unknown", "r5"));
        assert_eq!(state(6), (6, Status::InProgress, "", "r6"));
        assert_eq!(list.run_task("r3"), Some(3));
        assert_eq!(list.task(1).unwrap().updated_at, 100);
        // A run already named by a task is not imported again.
        let task = create(&mut list, "Existing", "", 200).unwrap();
        worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "r7".into() },
            true,
            201,
        )
        .unwrap();
        let more = vec![
            RunRecord { run_id: "r7".into(), title: "Seven".into(), state: "done".into(), at: 300 },
        ];
        assert_eq!(import_runs(&mut list, &more, 400), 0);
    }

    #[test]
    fn import_cleans_titles_and_truncates_to_eight_runs() {
        let mut list = TaskList::new();
        let records = vec![RunRecord {
            run_id: "r1".into(),
            title: format!("  bad\u{202e}title\n{}  ", "x".repeat(100)),
            state: "done".into(),
            at: 1,
        }];
        assert_eq!(import_runs(&mut list, &records, 1), 1);
        let task = list.task(1).unwrap();
        assert!(!task.title.chars().any(forbidden));
        assert_eq!(task.title.chars().count(), MAX_TITLE);
        let empty = vec![RunRecord { run_id: "r2".into(), title: "   ".into(), state: "done".into(), at: 2 }];
        import_runs(&mut list, &empty, 2);
        assert_eq!(list.task(2).unwrap().title, "Worker run");

        let task = create(&mut list, "Many runs", "", 10).unwrap();
        for i in 0..12 {
            let update = worker_event(
                &mut list,
                task.id,
                WorkerEvent::Started { run: format!("run-{i}") },
                true,
                20 + i as u64,
            )
            .unwrap();
            if i == 0 {
                assert_eq!(update.task.revision, task.revision + 1);
            }
        }
        let task = list.task(task.id).unwrap();
        assert_eq!(task.runs.len(), MAX_RUNS);
        assert_eq!(task.runs.first().map(String::as_str), Some("run-4"));
        assert_eq!(task.runs.last().map(String::as_str), Some("run-11"));
    }

    #[test]
    fn unknown_fields_load_and_a_damaged_file_is_kept_as_bad() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasklist-test.json");
        let json = r#"{
            "nextId": 3,
            "future": {"anything": true},
            "tasks": [{
                "id": 2,
                "title": "Kept",
                "status": "in_progress",
                "note": "",
                "runs": ["r1"],
                "setBy": "turbo",
                "revision": 4,
                "personRevision": 1,
                "createdAt": 10,
                "updatedAt": 20,
                "extra": 1
            }]
        }"#;
        // setBy "turbo" is unknown: the file is damaged, not silently guessed.
        let mut list = load(&path).unwrap();
        assert!(list.tasks.is_empty());

        std::fs::write(&path, json).unwrap();
        list = load(&path).unwrap();
        assert!(list.tasks.is_empty(), "unknown enum value is not guessed");
        let bad = PathBuf::from(format!("{}.bad", path.display()));
        assert!(bad.exists());
        assert!(!path.exists());
        let _ = std::fs::remove_file(&bad);

        let valid = r#"{
            "nextId": 3,
            "future": {"anything": true},
            "tasks": [{
                "id": 2,
                "title": "Kept",
                "status": "in_progress",
                "note": "",
                "runs": ["r1"],
                "setBy": "agent",
                "revision": 4,
                "personRevision": 1,
                "createdAt": 10,
                "updatedAt": 20,
                "extra": 1
            }]
        }"#;
        std::fs::write(&path, valid).unwrap();
        list = load(&path).unwrap();
        assert_eq!(list.next_id, 3);
        assert_eq!(list.tasks.len(), 1);
        assert_eq!(list.tasks[0].title, "Kept");
        assert_eq!(list.tasks[0].status, Status::InProgress);
    }

    #[test]
    fn damaged_json_is_kept_as_bad() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasklist-test.json");
        std::fs::write(&path, b"{not json").unwrap();
        let list = load(&path).unwrap();
        assert!(list.tasks.is_empty());
        let bad = dir.path().join("tasklist-test.json.bad");
        assert_eq!(std::fs::read(&bad).unwrap(), b"{not json");
        assert!(!path.exists());
    }

    #[test]
    fn later_damaged_files_keep_the_earlier_bad_files_and_three_at_most() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasklist-test.json");
        for i in 1..=4 {
            std::fs::write(&path, format!("bad{i}")).unwrap();
            let list = load(&path).unwrap();
            assert!(list.tasks.is_empty());
            assert!(!path.exists());
        }
        let kept: Vec<String> = ["bad", "bad.1", "bad.2"]
            .iter()
            .map(|suffix| {
                std::fs::read_to_string(dir.path().join(format!("tasklist-test.json.{suffix}")))
                    .unwrap()
            })
            .collect();
        assert_eq!(kept, vec!["bad1".to_owned(), "bad2".to_owned(), "bad4".to_owned()]);
    }

    #[test]
    fn load_round_trip_keeps_the_shape() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let path = tasklist_path(&workspace, "space", "/root").unwrap();
        assert!(path.to_string_lossy().contains("tasklist-"));
        assert_ne!(path, tasklist_path(&workspace, "other", "/root").unwrap());
        assert_ne!(path, tasklist_path(&workspace, "space", "/other").unwrap());

        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "check rows", 10).unwrap();
        worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "run-1".into() },
            true,
            20,
        )
        .unwrap();
        std::fs::write(&path, serde_json::to_vec(&list).unwrap()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded, list);
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["tasks"][0]["setBy"], "tyller");
        assert_eq!(raw["tasks"][0]["status"], "in_progress");
        assert_eq!(raw["nextId"], 2);
    }

    #[test]
    fn rate_allows_thirty_a_minute_per_pane() {
        let mut rate = Rate::default();
        for i in 0..30 {
            assert!(rate.allow(1000), "{i}");
        }
        assert!(!rate.allow(1000));
        assert!(!rate.allow(60_999), "the window is one minute");
        assert!(rate.allow(61_000), "the stamps left the window");
        // The panes keep their own tally.
        let mut other = Rate::default();
        assert!(other.allow(1000));
    }

    #[test]
    fn older_run_events_do_not_move_a_task_with_a_newer_run() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "A".into() }, true, 20).unwrap();
        let b = worker_event(&mut list, task.id, WorkerEvent::Started { run: "B".into() }, true, 30).unwrap();
        assert_eq!(b.task.runs, vec!["A", "B"]);
        let baseline = b.task.clone();
        let events = [
            WorkerEvent::ReportedDone { run: "A".into() },
            WorkerEvent::Failed { run: "A".into(), reason: Some("old failed".into()) },
            WorkerEvent::Ended { run: "A".into(), reason: None },
            WorkerEvent::Stopped { run: "A".into(), by_coordinator: false },
            WorkerEvent::Progress { run: "A".into() },
        ];
        for (i, event) in events.into_iter().enumerate() {
            let update = worker_event(&mut list, task.id, event, true, 40 + i as u64).unwrap();
            assert!(!update.changed, "old run event {i} changed the task");
            assert_eq!(update.task, baseline);
        }
        let done = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "B".into() },
            true,
            60,
        )
        .unwrap();
        assert!(done.changed);
        assert_eq!(done.task.status, Status::Waiting);
        assert_eq!(done.task.note, "Reported, coordinator checks it");
    }

    #[test]
    fn started_makes_a_known_run_the_newest_again() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "A".into() }, true, 20).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "B".into() }, true, 30).unwrap();
        let again = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "A".into() },
            true,
            40,
        )
        .unwrap();
        assert!(again.changed);
        assert_eq!(again.task.runs, vec!["B", "A"]);
        assert_eq!(again.task.status, Status::InProgress);
        let done = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "A".into() },
            true,
            50,
        )
        .unwrap();
        assert_eq!(done.task.status, Status::Waiting);

        // A new start of the same run clears the reported marker.
        let restarted = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "A".into() },
            true,
            60,
        )
        .unwrap();
        assert_eq!(restarted.task.status, Status::InProgress);
        let ended = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Ended { run: "A".into(), reason: None },
            true,
            70,
        )
        .unwrap();
        assert!(ended.changed);
        assert_eq!(ended.task.status, Status::Waiting);
        assert_eq!(ended.task.note, "Result unknown");
    }

    #[test]
    fn ended_after_reported_done_changes_nothing() {
        let mut list = TaskList::new();
        let task = create(&mut list, "With coordinator", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "A".into() }, true, 20).unwrap();
        let reported = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "A".into() },
            true,
            30,
        )
        .unwrap();
        assert_eq!(reported.task.note, "Reported, coordinator checks it");
        for (i, live) in [true, false].into_iter().enumerate() {
            let ended = worker_event(
                &mut list,
                task.id,
                WorkerEvent::Ended { run: "A".into(), reason: None },
                live,
                40 + i as u64,
            )
            .unwrap();
            assert!(!ended.changed);
            assert_eq!(ended.task.status, Status::Waiting);
            assert_eq!(ended.task.revision, reported.task.revision);
        }

        let task = create(&mut list, "No coordinator", "", 50).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "B".into() }, false, 55).unwrap();
        let done = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "B".into() },
            false,
            60,
        )
        .unwrap();
        assert_eq!(done.task.status, Status::Done);
        let ended = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Ended { run: "B".into(), reason: None },
            false,
            65,
        )
        .unwrap();
        assert!(!ended.changed);
        assert_eq!(ended.task.status, Status::Done);

        let task = create(&mut list, "Moved on", "", 70).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "C".into() }, true, 75).unwrap();
        let reported = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "C".into() },
            true,
            80,
        )
        .unwrap();
        let moved = agent_update(
            &mut list,
            task.id,
            reported.task.revision,
            Change {
                status: Some(Status::NeedsYou),
                note: Some("Which file?".into()),
                ..Change::default()
            },
            WorkerView::default(),
            85,
        )
        .unwrap();
        let ended = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Ended { run: "C".into(), reason: None },
            true,
            90,
        )
        .unwrap();
        assert!(!ended.changed);
        assert_eq!(ended.task.status, Status::NeedsYou);
        assert_eq!(ended.task.note, "Which file?");
        assert_eq!(ended.task.revision, moved.task.revision);
    }

    #[test]
    fn stopped_after_reported_done_stays_reported() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Check backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "A".into() }, true, 20).unwrap();
        let reported = worker_event(
            &mut list,
            task.id,
            WorkerEvent::ReportedDone { run: "A".into() },
            true,
            30,
        )
        .unwrap();
        assert_eq!((reported.task.status, reported.task.note.as_str()), (Status::Waiting, "Reported, coordinator checks it"));
        let stopped = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Stopped { run: "A".into(), by_coordinator: false },
            true,
            40,
        )
        .unwrap();
        assert!(!stopped.changed);
        assert_eq!(stopped.task.status, Status::Waiting);
        assert_eq!(stopped.task.note, "Reported, coordinator checks it");
        assert_eq!(stopped.task.revision, reported.task.revision);
    }

    #[test]
    fn forgotten_run_ids_are_kept_and_skipped_on_import() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasklist-test.json");
        let mut list = TaskList::new();
        let task = create(&mut list, "Many runs", "", 10).unwrap();
        for i in 0..10 {
            worker_event(
                &mut list,
                task.id,
                WorkerEvent::Started { run: format!("run-{i}") },
                true,
                20 + i as u64,
            )
            .unwrap();
        }
        let kept = list.task(task.id).unwrap();
        assert_eq!(kept.runs.len(), MAX_RUNS);
        assert_eq!(kept.runs.first().map(String::as_str), Some("run-2"));
        assert_eq!(list.forgotten, vec!["run-0", "run-1"]);
        let records: Vec<RunRecord> = (0..10)
            .map(|i| RunRecord {
                run_id: format!("run-{i}"),
                title: "Old".into(),
                state: "done".into(),
                at: 1,
            })
            .collect();
        assert_eq!(import_runs(&mut list, &records, 500), 0);

        std::fs::write(&path, serde_json::to_vec(&list).unwrap()).unwrap();
        let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(raw["forgotten"], serde_json::json!(["run-0", "run-1"]));
        let mut loaded = load(&path).unwrap();
        assert_eq!(loaded.forgotten, vec!["run-0", "run-1"]);
        assert_eq!(import_runs(&mut loaded, &records, 501), 0);
        let fresh = vec![RunRecord {
            run_id: "run-10".into(),
            title: "Fresh".into(),
            state: "done".into(),
            at: 2,
        }];
        assert_eq!(import_runs(&mut loaded, &fresh, 502), 1);

        let mut many = TaskList::new();
        let task = create(&mut many, "Many", "", 1).unwrap();
        for i in 0..115 {
            worker_event(
                &mut many,
                task.id,
                WorkerEvent::Started { run: format!("r-{i:03}") },
                true,
                10 + i as u64,
            )
            .unwrap();
        }
        assert_eq!(many.forgotten.len(), 100);
        assert_eq!(many.forgotten.first().map(String::as_str), Some("r-007"));
        assert_eq!(many.forgotten.last().map(String::as_str), Some("r-106"));
    }

    #[test]
    fn trimmed_and_cleared_closed_tasks_forget_their_runs() {
        let mut list = TaskList::new();
        for i in 0..55u64 {
            let task = create(&mut list, &format!("T{i}"), "", 100 + i).unwrap();
            worker_event(
                &mut list,
                task.id,
                WorkerEvent::Started { run: format!("run-{i}") },
                true,
                200 + i,
            )
            .unwrap();
            let revision = list.task(task.id).unwrap().revision;
            person_update(
                &mut list,
                task.id,
                revision,
                Change { status: Some(Status::Done), ..Change::default() },
                300 + i,
            )
            .unwrap();
        }
        assert_eq!(list.closed_count(), MAX_CLOSED);
        assert!(list.task(1).is_none());
        for i in 0..5 {
            assert!(list.forgotten.contains(&format!("run-{i}")), "run-{i}");
        }
        let trimmed: Vec<RunRecord> = (0..5)
            .map(|i| RunRecord {
                run_id: format!("run-{i}"),
                title: "Old".into(),
                state: "done".into(),
                at: 1,
            })
            .collect();
        assert_eq!(import_runs(&mut list, &trimmed, 400), 0);

        let open = create(&mut list, "Open", "", 401).unwrap();
        let next_before = list.next_id;
        let cleared = clear_closed(&mut list);
        assert_eq!(cleared, MAX_CLOSED);
        assert_eq!(list.tasks.len(), 1);
        assert_eq!(list.tasks[0].id, open.id);
        assert_eq!(list.next_id, next_before, "ids are not reused");
        assert_eq!(list.closed_count(), 0);
        assert!(list.forgotten.contains(&"run-54".to_string()));
        let all: Vec<RunRecord> = (0..55)
            .map(|i| RunRecord {
                run_id: format!("run-{i}"),
                title: "Old".into(),
                state: "done".into(),
                at: 1,
            })
            .collect();
        assert_eq!(import_runs(&mut list, &all, 500), 0);
        assert_eq!(clear_closed(&mut list), 0);
    }

    #[test]
    fn progress_after_reported_done_lets_a_later_exit_wait_again() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "A".into() }, true, 20).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::ReportedDone { run: "A".into() }, true, 30).unwrap();
        let progress = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Progress { run: "A".into() },
            true,
            40,
        )
        .unwrap();
        assert_eq!(progress.task.status, Status::InProgress);
        assert_eq!(progress.task.reported_run, None);
        assert_eq!(progress.task.note, "");
        let ended = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Ended { run: "A".into(), reason: None },
            true,
            50,
        )
        .unwrap();
        assert!(ended.changed);
        assert_eq!(ended.task.status, Status::Waiting);
        assert_eq!(ended.task.note, "Result unknown");

        let moved = create(&mut list, "Moved on", "", 60).unwrap();
        worker_event(&mut list, moved.id, WorkerEvent::Started { run: "B".into() }, true, 61).unwrap();
        let reported = worker_event(
            &mut list,
            moved.id,
            WorkerEvent::ReportedDone { run: "B".into() },
            true,
            62,
        )
        .unwrap();
        person_update(
            &mut list,
            moved.id,
            reported.task.revision,
            Change { status: Some(Status::InProgress), ..Default::default() },
            63,
        )
        .unwrap();
        let stopped = worker_event(
            &mut list,
            moved.id,
            WorkerEvent::Stopped { run: "B".into(), by_coordinator: false },
            true,
            64,
        )
        .unwrap();
        assert!(stopped.changed);
        assert_eq!(stopped.task.status, Status::Waiting);
        assert_eq!(stopped.task.note, "Stopped");
    }

    #[test]
    fn tyller_notes_clear_on_started_and_progress_but_agent_notes_stay() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Build backend", "", 10).unwrap();
        worker_event(&mut list, task.id, WorkerEvent::Started { run: "A".into() }, true, 20).unwrap();
        let failed = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Failed { run: "A".into(), reason: Some("Tests failed".into()) },
            true,
            30,
        )
        .unwrap();
        assert_eq!(failed.task.note, "Tests failed");
        let started = worker_event(
            &mut list,
            task.id,
            WorkerEvent::Started { run: "B".into() },
            true,
            40,
        )
        .unwrap();
        assert_eq!(started.task.status, Status::InProgress);
        assert_eq!(started.task.note, "");

        let noted = create(&mut list, "Ask", "", 50).unwrap();
        let asked = agent_update(
            &mut list,
            noted.id,
            1,
            Change { status: Some(Status::NeedsYou), note: Some("Which CSV?".into()), ..Default::default() },
            WorkerView::default(),
            60,
        )
        .unwrap();
        assert_eq!(asked.task.note, "Which CSV?");
        let started = worker_event(
            &mut list,
            noted.id,
            WorkerEvent::Started { run: "C".into() },
            true,
            70,
        )
        .unwrap();
        assert_eq!(started.task.note, "Which CSV?", "an agent note is kept");
    }

    #[test]
    fn a_person_sets_needs_you_without_a_note() {
        let mut list = TaskList::new();
        let task = create(&mut list, "Fix CSV import", "", 10).unwrap();
        let updated = person_update(
            &mut list,
            task.id,
            task.revision,
            Change { status: Some(Status::NeedsYou), ..Default::default() },
            20,
        )
        .unwrap();
        assert!(updated.changed);
        assert_eq!(updated.task.status, Status::NeedsYou);
        assert_eq!(updated.task.note, "");
        let err = agent_update(
            &mut list,
            updated.task.id,
            updated.task.revision,
            Change { status: Some(Status::NeedsYou), ..Default::default() },
            WorkerView::default(),
            30,
        )
        .unwrap_err();
        assert_eq!(err.code, "note_required");
    }

    #[test]
    fn coordinator_ended_takes_in_progress_tasks_without_a_live_run() {
        let mut list = TaskList::new();
        let live = create(&mut list, "Live work", "", 10).unwrap();
        worker_event(&mut list, live.id, WorkerEvent::Started { run: "run-live".into() }, true, 11).unwrap();
        let gone = create(&mut list, "Gone work", "", 10).unwrap();
        worker_event(&mut list, gone.id, WorkerEvent::Started { run: "run-gone".into() }, true, 12).unwrap();
        let person = create(&mut list, "Person work", "", 10).unwrap();
        person_update(
            &mut list,
            person.id,
            person.revision,
            Change { status: Some(Status::InProgress), ..Default::default() },
            13,
        )
        .unwrap();
        let planned = create(&mut list, "Planned", "", 10).unwrap();
        person_update(
            &mut list,
            planned.id,
            planned.revision,
            Change { title: Some("Person planned".into()), ..Default::default() },
            14,
        )
        .unwrap();
        assert_eq!(coordinator_ended(&mut list, &["run-live".to_owned()], 20), 2);
        let live = list.task(live.id).unwrap();
        assert_eq!(live.status, Status::InProgress, "a live run keeps its task");
        for id in [gone.id, person.id] {
            let task = list.task(id).unwrap();
            assert_eq!(task.status, Status::Waiting);
            assert_eq!(task.note, "Coordinator ended");
        }
        assert_eq!(list.task(planned.id).unwrap().status, Status::Planned);
    }

    #[test]
    fn after_restart_keeps_only_tasks_with_a_live_run_in_progress() {
        let mut list = TaskList::new();
        let live = create(&mut list, "Live work", "", 10).unwrap();
        worker_event(&mut list, live.id, WorkerEvent::Started { run: "run-live".into() }, true, 11).unwrap();
        let old = create(&mut list, "Old work", "", 10).unwrap();
        worker_event(&mut list, old.id, WorkerEvent::Started { run: "run-old".into() }, true, 12).unwrap();
        assert_eq!(after_restart(&mut list, &["run-live".to_owned()], false, 20), 1);
        assert_eq!(list.task(live.id).unwrap().status, Status::InProgress);
        let old = list.task(old.id).unwrap();
        assert_eq!(old.status, Status::Waiting);
        assert_eq!(old.note, "Tyller restarted, result unknown");
    }

    /// A file from before `proposed`, or a spawn that did not name its task.
    #[test]
    fn a_coordinators_needs_you_waits_after_a_restart_and_can_still_be_moved() {
        let ask = |list: &mut TaskList, person: bool| {
            let task = create(list, "Assign another opencode worker", "", 10).unwrap();
            let change = Change {
                status: Some(Status::NeedsYou),
                note: Some("spawn 1 (pending_review)".into()),
                ..Default::default()
            };
            if person {
                person_update(list, task.id, task.revision, change, 11).unwrap();
            } else {
                agent_update(list, task.id, task.revision, change, WorkerView::default(), 11).unwrap();
            }
            task.id
        };
        let mut list = TaskList::new();
        let (agent, person) = (ask(&mut list, false), ask(&mut list, true));
        assert_eq!(after_restart(&mut list, &[], true, 20), 0, "its coordinator is bound");
        assert_eq!(after_restart(&mut list, &[], false, 20), 1);
        let task = list.task(agent).cloned().unwrap();
        assert_eq!((task.status, task.note.as_str()), (Status::Waiting, "spawn 1 (pending_review)"));
        assert_eq!(list.task(person).unwrap().status, Status::NeedsYou);

        // A resumed coordinator and the person can both move it on.
        let to = |status| Change { status: Some(status), ..Default::default() };
        let mut resumed = list.clone();
        for status in [Status::InProgress, Status::Done] {
            let revision = resumed.task(agent).unwrap().revision;
            let moved = agent_update(&mut resumed, agent, revision, to(status), WorkerView::default(), 30).unwrap();
            assert_eq!(moved.task.status, status);
        }
        let closed = person_update(&mut list, agent, task.revision, to(Status::Canceled), 30).unwrap();
        assert_eq!(closed.task.status, Status::Canceled);
        assert_eq!(clear_closed(&mut list), 1);
        assert!(list.task(agent).is_none());
    }

    #[test]
    fn only_a_missing_file_is_empty_and_an_unreadable_file_is_not_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.json");
        let list = load(&missing).unwrap();
        assert!(list.tasks.is_empty());
        assert!(list.forgotten.is_empty());
        assert!(!dir.path().join("missing.json.bad").exists());

        let path = dir.path().join("tasklist-dir.json");
        std::fs::create_dir(&path).unwrap();
        assert_eq!(load(&path), Err(Unreadable));
        assert!(path.is_dir(), "nothing is renamed on a read error");
        assert!(!dir.path().join("tasklist-dir.json.bad").exists());
    }
}
