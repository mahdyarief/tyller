//! What happened to a task, kept in the task itself. It is saved with the change
//! it tells about and goes with the task to the archive and into a cleanup.

use super::*;

mod comment;
pub use comment::{comment, comment_ended, Ended};

const MAX_ENTRIES: usize = 80;
/// As saved. With `MAX_OPEN` tasks this stays well below the file limit.
const MAX_HISTORY: usize = 16 * 1024;
/// What an old entry keeps when a history gets too long.
const SHORT: usize = 160;
const MAX_REPORT: usize = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[serde(rename = "TaskEntryKind")]
pub enum EntryKind {
    Created,
    Status,
    /// With a worker: what it was told. Kinds are not added: an older build then
    /// reads no task at all.
    Note,
    Criteria,
    Worker,
    Report,
    Question,
    Answer,
    Comment,
    Reply,
    Links,
}

/// `outcome` is the verdict of a closing or an answer, the state of a report,
/// how the turn of a comment ended, or `failed` for a worker that never started.
/// `key` binds a reply to its comment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[serde(rename = "TaskEntry")]
pub struct Entry {
    pub id: u32,
    pub at: u64,
    pub by: SetBy,
    pub kind: EntryKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[specta(optional)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<u32>,
}

impl Entry {
    /// A message to a worker, not a new note.
    pub fn told(&self) -> bool {
        self.kind == EntryKind::Note && self.worker.is_some()
    }
    pub fn new(kind: EntryKind, by: SetBy, at: u64, text: &str) -> Self {
        Self {
            id: 0,
            at,
            by,
            kind,
            text: text.to_owned(),
            status: None,
            run: None,
            worker: None,
            outcome: None,
            key: None,
            images: None,
        }
    }
}

impl Task {
    // One timestamp per preceding revision, even for renames and cleared notes
    // that have no visible entry. Existing files start with an empty window.
    pub(super) fn remember_update(&mut self, at: u64) {
        if self.prior_updates.len() >= MAX_ENTRIES {
            self.prior_updates
                .drain(..=self.prior_updates.len() - MAX_ENTRIES);
        }
        self.prior_updates.push(at);
    }

    pub fn changed_by(&self, revision: u64, activity: u32, deadline: u64) -> bool {
        if self.revision <= revision {
            return false;
        }
        let prior = usize::try_from(self.revision - revision - 1).unwrap_or(usize::MAX);
        self.updated_at <= deadline
            || self
                .prior_updates
                .iter()
                .rev()
                .take(prior)
                .any(|&at| at <= deadline)
            || (prior > self.prior_updates.len()
                && self
                    .history
                    .iter()
                    .any(|e| e.id > activity && e.at <= deadline))
    }

    /// The number of the newest entry. It moves with every change of the history.
    pub fn activity(&self) -> u32 {
        self.history.last().map_or(0, |entry| entry.id)
    }

    /// The last thing that happened is a worker that never started.
    pub(super) fn start_failed(&self) -> bool {
        let last = self.history.last();
        last.is_some_and(|e| e.kind == EntryKind::Worker && e.outcome.is_some())
    }

    /// A run that was linked to the task but refused before a tab or process
    /// existed. `not_started` marks its Worker history entry with the exact
    /// `failed` outcome. A real worker keeps `outcome = None` on its start
    /// entry (its result lands on Report/Status entries), and a run that sent
    /// a report really started, so it is never classified here even if an
    /// outcome is later attached to its start entry.
    pub fn is_failed_start_run(&self, run: &str) -> bool {
        let marked = self.history.iter().any(|entry| {
            entry.kind == EntryKind::Worker
                && entry.run.as_deref() == Some(run)
                && entry.outcome.as_deref() == Some("failed")
        });
        let reported = self
            .history
            .iter()
            .any(|entry| entry.kind == EntryKind::Report && entry.run.as_deref() == Some(run));
        marked && !reported
    }

    /// The newest run that really started. A pre-spawn failure never shadows
    /// the live worker in status, review scope, reports or restart hand-over.
    /// When every run is such an attempt the newest id still names the failure.
    pub fn current_run(&self) -> Option<&String> {
        self.runs
            .iter()
            .rev()
            .find(|run| !self.is_failed_start_run(run.as_str()))
            .or_else(|| self.runs.last())
    }

    fn push(&mut self, mut entry: Entry) {
        entry.id = self.activity().saturating_add(1);
        self.history.push(entry);
        self.snoozed = None;
        fit(&mut self.history);
    }
}

/// The first entry of a new task. A history without it lost its beginning.
pub(super) fn born(mut task: Task) -> Task {
    let entry = Entry::new(EntryKind::Created, task.set_by, task.created_at, &task.note);
    task.push(entry);
    task
}

/// Adds what changed between `old` and `new`.
pub(super) fn record(old: &Task, new: &mut Task) {
    record_with_images(old, new, 0);
}

pub(super) fn record_with_images(old: &Task, new: &mut Task, images: usize) {
    if new.revision > old.revision {
        new.remember_update(old.updated_at);
    }
    let (by, at) = (new.set_by, new.updated_at);
    let entry = |kind, text: &str| Entry::new(kind, by, at, text);
    let mut added = Vec::new();
    if new.done_means != old.done_means {
        let text = new.done_means.as_deref().unwrap_or_default();
        added.push(entry(EntryKind::Criteria, text));
    }
    let goal = |task: &Task| Some(task.flow.as_ref()?.plan.as_ref()?.goal.clone());
    if let Some(goal) = goal(new).filter(|_| new.flow != old.flow && goal(old) != goal(new)) {
        added.push(entry(EntryKind::Note, &format!("Plan: {goal}")));
    }
    if new.runs.last() != old.runs.last() {
        added.push(Entry {
            run: new.runs.last().cloned(),
            ..entry(EntryKind::Worker, "")
        });
    }
    if let Some(d) = new
        .decision
        .as_ref()
        .filter(|_| new.decision != old.decision)
    {
        let row = old
            .decision
            .as_ref()
            .filter(|p| p.revision == d.revision)
            .and_then(|p| d.row_answer(p));
        match row.as_ref().or(d.answer.as_ref()) {
            None => added.push(entry(EntryKind::Question, &d.question)),
            // The closing says it with its verdict.
            Some(_) if d.closed => {}
            Some(answer) => added.push(Entry {
                key: (images > 0).then(|| format!("answer/{}/{}", new.id, d.revision)),
                images: (images > 0).then_some(images as u32),
                outcome: d.confirm.then(|| "changes_requested".to_owned()),
                ..entry(EntryKind::Answer, answer)
            }),
        }
    }
    if let Some(links) = new_links(&old.links, &new.links) {
        added.push(entry(EntryKind::Links, &links));
    }
    let closed = new.status.is_closed();
    // A start, a question, an answer or a report says where the task stands by itself.
    let told = added.iter().any(|entry| {
        matches!(
            entry.kind,
            EntryKind::Worker | EntryKind::Question | EntryKind::Answer
        )
    }) || old
        .history
        .last()
        .is_some_and(|last| last.kind == EntryKind::Report && last.at == at && by == SetBy::Tyller);
    if new.status != old.status && (closed || !told) {
        added.push(Entry {
            status: Some(new.status),
            outcome: new
                .verdict()
                .filter(|verdict| closed && matches!(*verdict, "checked" | "accepted"))
                .map(str::to_owned),
            ..entry(EntryKind::Status, &new.note)
        });
    } else if new.note != old.note && !told && !new.note.is_empty() {
        added.push(entry(EntryKind::Note, &new.note));
    }
    for entry in added {
        new.push(entry);
    }
}

/// The entry of this run says that it never started, and why.
pub(super) fn not_started(task: &mut Task, run: &str, reason: &str) {
    let last = task.history.last_mut();
    if let Some(entry) =
        last.filter(|e| e.kind == EntryKind::Worker && e.run.as_deref() == Some(run))
    {
        entry.outcome = Some("failed".to_owned());
        entry.text = reason.to_owned();
    }
}

fn new_links(old: &[String], new: &[String]) -> Option<String> {
    let new: Vec<&str> = new
        .iter()
        .filter(|link| !old.contains(link))
        .map(String::as_str)
        .collect();
    (!new.is_empty()).then(|| new.join("\n"))
}

/// Links that the host found by itself.
pub(super) fn linked(task: &mut Task, before: &[String], now: u64) {
    if let Some(links) = new_links(before, &task.links) {
        task.push(Entry::new(EntryKind::Links, SetBy::Tyller, now, &links));
    }
}

/// What a worker reported. Its name also goes to the entry of its start.
pub fn report(
    list: &mut TaskList,
    run: &str,
    worker: &str,
    message: Option<(&str, &str)>,
    now: u64,
) {
    let Some(id) = list.run_task(run) else { return };
    let Some(task) = list.tasks.iter_mut().find(|task| task.id == id) else {
        return;
    };
    for entry in task.history.iter_mut().rev() {
        if entry.run.as_deref() == Some(run) {
            entry.worker.get_or_insert_with(|| worker.to_owned());
        }
    }
    if let Some((state, text)) = message.filter(|_| !task.status.is_closed()) {
        task.push(Entry {
            run: Some(run.to_owned()),
            worker: Some(worker.to_owned()),
            outcome: Some(state.to_owned()),
            ..Entry::new(
                EntryKind::Report,
                SetBy::Tyller,
                now,
                &cut(text, MAX_REPORT),
            )
        });
    }
}

/// A message to the worker of this run. A repeated request adds nothing.
pub fn message(task: &mut Task, sent: Entry) {
    let known = |e: &Entry| e.told() && e.run == sent.run && e.key == sent.key;
    if task.history.iter().any(known) {
        return;
    }
    let snoozed = task.snoozed;
    task.push(sent);
    task.snoozed = snoozed;
}

/// Like `one_line`, but the lines stay.
fn cut(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut short: String = text.chars().take(max - 1).collect();
    short.push('…');
    short
}

/// Shortens the texts of the oldest entries, then drops the oldest entries.
fn fit(history: &mut Vec<Entry>) {
    history.drain(..history.len().saturating_sub(MAX_ENTRIES));
    let size = |entry: &Entry| serde_json::to_vec(entry).map_or(0, |bytes| bytes.len() + 1);
    let mut total: usize = history.iter().map(size).sum();
    let newest = history.len().saturating_sub(1);
    for entry in history.iter_mut().take(newest) {
        if total <= MAX_HISTORY {
            return;
        }
        let before = size(entry);
        entry.text = cut(&entry.text, SHORT);
        total -= before - size(entry);
    }
    while total > MAX_HISTORY && history.len() > 1 {
        total -= size(&history.remove(0));
    }
}

#[cfg(test)]
mod tests;
