//! Finished and running tasks per Space, beside the team file.
use super::super::task_list::{
    self, Change, Rate, Reason, RunRecord, SetBy, Shown, Status, Task as ListTask, TaskError,
    TaskList, Update, WorkerEvent, WorkerView,
};
use super::delegation::Coordinator;
use super::panel_topic::closing::{only_worker, Closing};
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

mod attempts;
mod disk;
mod lists;
mod pages;
mod retention;
mod runs;
mod views;
pub(super) use retention::Around;

pub(super) use attempts::*;
pub(super) use disk::*;
pub(super) use lists::*;
pub(in super::super) use pages::page;
pub(super) use views::*;

pub(super) const MAX_FINISHED: usize = 50;
const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Task {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<(u32, u32, u32)>,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<placement::Summary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
    pub title: String,
    pub tab_name: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The name of the added account it ran with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<String>,
    pub started_at: u64,
    pub ended_at: u64,
}

impl Task {
    pub(super) fn json(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(object) = value.as_object_mut() {
            object.remove("pane");
        }
        value
    }

    pub(super) fn running(id: &str, run: &Live) -> Self {
        Self {
            pane: (!run.taken_over).then_some((run.tab, run.pane, run.pty)),
            task_id: id.to_owned(),
            checkout: run.talk.checkout.clone(),
            retry_of: run.retry_of.clone(),
            title: run.title.clone(),
            tab_name: run.name.clone(),
            provider: run.provider.clone(),
            model: run.model.clone(),
            account: run.talk.account().map(|a| a.label.clone()),
            role: run.role.clone(),
            state: "running".into(),
            report: run.report.clone(),
            artifact: run.artifact.as_ref().and_then(|r| r.path.clone()),
            started_at: run.started_at,
            ended_at: run.updated_at,
        }
    }

    pub(super) fn finished(id: &str, run: &Live, state: &str, now: u64) -> Self {
        Self {
            task_id: id.to_owned(),
            pane: None,
            checkout: run.talk.checkout.clone().map(|mut c| {
                c.exited = run.talk.ended();
                c
            }),
            retry_of: run.retry_of.clone(),
            title: run.title.clone(),
            tab_name: run.name.clone(),
            provider: run.provider.clone(),
            model: run.model.clone(),
            account: run.talk.account().map(|a| a.label.clone()),
            role: run.role.clone(),
            state: state.to_owned(),
            report: run.report.clone(),
            artifact: run.artifact.as_ref().and_then(|r| r.path.clone()),
            started_at: run.started_at,
            ended_at: now,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    tasks: Vec<Task>,
}

/// `leave` state of a stop that a person asked for; plain "stopped" is the
/// coordinator's.
pub(super) const STOPPED_BY_PERSON: &str = "stopped_by_person";

/// Why the terminal of a worker's tab is gone. Never written to disk.
pub(super) struct EndedTab {
    pub space: String,
    pub run: String,
    pub tab: u32,
    pub pane: u32,
    pub pty: u32,
    /// "coordinator", "person", "followup" or "itself".
    pub by: &'static str,
    pub reported: bool,
    pub at: u64,
    /// Why the host closes this tab; looked at once.
    pub close: Option<&'static str>,
    /// It may close once its task is.
    pub with_task: bool,
}

impl EndedTab {
    pub(super) fn place(&self) -> (u32, u32, u32) {
        (self.tab, self.pane, self.pty)
    }
    pub(super) fn json(&self) -> Value {
        json!({"tabId":self.tab,"pane":self.pane,"runId":self.run,"by":self.by,
            "reported":self.reported,"at":self.at})
    }
}

#[derive(Default)]
pub(super) struct Tasks {
    ended: Vec<EndedTab>,
    /// Finished runs the coordinator stopped.
    by_coordinator: HashSet<String>,
    pub(super) finished: HashMap<String, Vec<Task>>,
    paths: HashMap<String, PathBuf>,
    loaded: HashSet<String>,
    dirty: HashSet<String>,
}

impl Tasks {
    /// First load per Space; later calls keep the entries in memory.
    pub(super) fn ensure(&mut self, space: &str, path: PathBuf) {
        if self
            .paths
            .insert(space.to_owned(), path.clone())
            .is_some_and(|old| old != path)
        {
            self.loaded.remove(space);
        }
        if !self.loaded.insert(space.to_owned()) {
            return;
        }
        let mut entries = saved(&path);
        entries.retain(|task| {
            matches!(
                task.state.as_str(),
                "done" | "stopped" | "failed" | "ended" | "unknown"
            )
        });
        entries.sort_by_key(|entry| std::cmp::Reverse((entry.ended_at, entry.started_at)));
        entries.truncate(MAX_FINISHED);
        self.finished.insert(space.to_owned(), entries);
    }

    pub(super) fn is_loaded(&self, space: &str) -> bool {
        self.loaded.contains(space)
    }

    pub(super) fn forget(&mut self, space: &str) {
        self.finished.remove(space);
        self.paths.remove(space);
        self.loaded.remove(space);
        self.dirty.remove(space);
    }

    pub(super) fn finished(&self, space: &str) -> &[Task] {
        self.finished
            .get(space)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    /// Keeps why a run's terminal is gone, after its record is in the list.
    /// `closed`: so is its task.
    pub(super) fn ended_run(
        &mut self,
        id: &str,
        run: &Live,
        requested: Option<&str>,
        closed: bool,
        now: u64,
    ) {
        let by = match requested {
            Some("stopped") => "coordinator",
            Some(STOPPED_BY_PERSON) => "person",
            Some("done") => "followup",
            _ => "itself",
        };
        if by == "coordinator" {
            self.by_coordinator.insert(id.to_owned());
        }
        let mut kept = std::mem::take(&mut self.by_coordinator);
        kept.retain(|id| self.contains_finished(id));
        self.by_coordinator = kept;
        let reported =
            run.complete || matches!(run.report_state.as_deref(), Some("done" | "failed"));
        let own = reported && !run.manual && !run.taken_over;
        self.ended.retain(|e| e.pane != run.pane);
        self.ended.push(EndedTab {
            space: run.space.clone(),
            run: id.to_owned(),
            tab: run.tab,
            pane: run.pane,
            pty: run.pty,
            by,
            reported,
            at: now,
            close: match by {
                "person" if own => Some("the owner stopped it after its report"),
                "coordinator" if own && closed && run.goes_alone() => {
                    Some("the Coordinator stopped it and its task is closed")
                }
                _ => None,
            },
            with_task: run.goes_alone() && !run.hidden,
        });
    }

    pub(super) fn stopped_by_coordinator(&self, id: &str) -> bool {
        self.by_coordinator.contains(id)
    }

    pub(super) fn ended_tabs(&self) -> &[EndedTab] {
        &self.ended
    }

    pub(super) fn close_tab(&mut self, run: &str, why: &'static str) {
        for ended in self.ended.iter_mut().filter(|e| e.run == run) {
            ended.close = Some(why);
        }
    }

    /// Everything this Space has to keep of its workers is on disk.
    pub(super) fn is_saved(&self, space: &str) -> bool {
        self.loaded.contains(space) && !self.dirty.contains(space)
    }

    /// Drops the records whose pane is gone or holds another terminal, and
    /// names the tabs to close: only that worker's pane, still in its Space.
    pub(super) fn sweep_ended(&mut self, model: &Workspace) -> Vec<Closing> {
        let mut close = Vec::new();
        self.ended.retain_mut(|e| {
            let shown = terminal_leaf(model, e.tab, e.pane)
                .is_some_and(|(t, _)| super::continuation::shows(&t.tree, e.pane, e.pty));
            let why = e.close.take();
            if let Some(why) = why.filter(|_| only_worker(model, &e.space, e.place())) {
                close.push(Closing {
                    tab: e.tab,
                    run: e.run.clone(),
                    why,
                });
            }
            shown
        });
        close
    }

    pub(super) fn contains_finished(&self, id: &str) -> bool {
        self.finished
            .values()
            .any(|list| list.iter().any(|task| task.task_id == id))
    }

    pub(super) fn touch(&mut self, space: &str) {
        self.dirty.insert(space.to_owned());
    }

    fn retry_paths(&mut self, failed: &[PathBuf]) {
        for (space, path) in &self.paths {
            if failed.contains(path) {
                self.dirty.insert(space.clone());
            }
        }
    }

    /// Newest first; a task is in the list once.
    pub(super) fn finish(&mut self, space: &str, task: Task) {
        let list = self.finished.entry(space.to_owned()).or_default();
        list.retain(|t| t.task_id != task.task_id);
        list.insert(0, task);
        list.truncate(MAX_FINISHED);
        self.dirty.insert(space.to_owned());
    }

    fn take_dirty(&mut self) -> Vec<(String, PathBuf)> {
        let spaces: Vec<String> = self.dirty.drain().collect();
        spaces
            .into_iter()
            .filter_map(|space| {
                let path = self.paths.get(&space)?.clone();
                Some((space, path))
            })
            .collect()
    }

    fn encode(&self, finished: Vec<Task>, running: Vec<Task>) -> Vec<u8> {
        let mut tasks = running;
        tasks.extend(finished);
        let mut file = File { tasks };
        let mut bytes = serde_json::to_vec(&file).unwrap_or_default();
        if bytes.len() > MAX_BYTES {
            // Running records come first, followed by the newest outcomes.
            let mut size = bytes.len();
            while size > MAX_BYTES {
                let Some(last) = file.tasks.pop() else { break };
                size = size.saturating_sub(serde_json::to_vec(&last).unwrap_or_default().len() + 1);
            }
            bytes = serde_json::to_vec(&file).unwrap_or_default();
        }
        bytes
    }
}

impl Workers {
    /// Write the changed Spaces. The workers lock is not held here, and a
    /// failed write never blocks a worker.
    pub(super) fn take_task_writes(&mut self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut writes = self.tasklists.take_writes(&self.live);
        let dirty = self.tasks.take_dirty();
        let finished_writes: Vec<(PathBuf, Vec<u8>)> = dirty
            .into_iter()
            .filter_map(|(space, path)| {
                if self.tasklists.is_blocked(&space) {
                    self.tasks.touch(&space);
                    return None;
                }
                let running: Vec<Task> = self
                    .live
                    .iter()
                    .filter(|(_, run)| run.space == space)
                    .map(|(id, run)| Task::running(id, run))
                    .collect();
                let finished = self.tasks.finished(&space).to_vec();
                Some((path, self.tasks.encode(finished, running)))
            })
            .collect();
        writes.extend(finished_writes);
        writes
    }

    pub(super) fn ensure_tasklist(&mut self, space: &str, path: PathBuf) {
        let finished = self.tasks.finished(space).to_vec();
        let live: Vec<RunRecord> = self
            .live
            .iter()
            .filter(|(_, run)| run.space == space)
            .map(|(id, run)| RunRecord {
                run_id: id.clone(),
                title: run.title.clone(),
                state: "running".into(),
                at: run.started_at,
            })
            .collect();
        let coordinator_live = self.coordinators.get(space).is_some_and(|c| c.live);
        self.tasklists
            .ensure(space, path, &finished, &live, coordinator_live, clock());
        self.prune_finished_reach();
    }

    pub(super) fn retry_failed_writes(&mut self, failed: &[PathBuf]) {
        self.tasks.retry_paths(failed);
        self.tasklists.retry_paths(failed);
    }
}

static FLUSH: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Orders every take-and-write of task files. Never take it while the workers
/// or workspace lock is held.
pub(super) fn lock_flush() -> std::sync::MutexGuard<'static, ()> {
    FLUSH.lock().unwrap_or_else(|error| error.into_inner())
}

/// Writes and marks a failed Space dirty again for the next change or wake.
/// Returns whether what a task list shows changed: it became unsaved or saved
/// again, or old closed tasks left it for the archive.
pub(super) fn flush_after_lock(
    workers: &std::sync::Mutex<Workers>,
    writes: Vec<(PathBuf, Vec<u8>)>,
) -> bool {
    let written: Vec<PathBuf> = writes.iter().map(|(path, _)| path.clone()).collect();
    if written.is_empty() {
        return false;
    }
    let failed = flush(writes);
    workers.lock().is_ok_and(|mut host| {
        host.retry_failed_writes(&failed);
        host.tasklists.note_written(&written, &failed)
    })
}

/// Tells the caller when what it was shown is not in the file yet.
pub(super) fn tell_unsaved(workers: &std::sync::Mutex<Workers>, space: &str, reply: &mut Value) {
    let unsaved = workers
        .lock()
        .is_ok_and(|host| host.tasklists.is_unsaved(space));
    if let Some(reply) = reply.as_object_mut().filter(|_| unsaved) {
        reply.insert("unsaved".into(), json!(true));
    }
}

/// Takes and writes under the one flush mutex.
/// Asked under the workers lock: a write that begins later sees what is known now.
pub(super) fn is_saving() -> bool {
    matches!(FLUSH.try_lock(), Err(std::sync::TryLockError::WouldBlock))
}

pub(super) fn flush_tasks(workers: &std::sync::Mutex<Workers>) -> bool {
    let _order = lock_flush();
    let writes = workers
        .lock()
        .map(|mut host| host.take_task_writes())
        .unwrap_or_default();
    flush_after_lock(workers, writes)
}

/// More than `MAX_OPEN`, so a retry on a full list still finds its task.
const MAX_REMEMBERED: usize = 256;

#[derive(Default)]
struct SpaceTasks {
    path: PathBuf,
    list: TaskList,
    dirty: bool,
    /// Pages on their way to disk; their tasks are still in the list.
    moves: Vec<task_list::Move>,
    /// There are closed tasks outside the list.
    archived: bool,
    /// When the first automatic cleanup will remove something.
    announced: Option<u64>,
    /// How often tasks were removed, so that a page drops what it read before.
    cleaned: u32,
    /// The last write failed: the file is older than what everyone sees.
    unsaved: bool,
    creates: HashMap<String, (String, u32)>,
    create_order: VecDeque<String>,
    spawn_tasks: HashMap<String, u32>,
    spawn_order: VecDeque<String>,
    rates: HashMap<Option<u32>, Rate>,
}

#[derive(Default)]
pub(super) struct TaskLists {
    spaces: HashMap<String, SpaceTasks>,
    blocked: HashSet<String>,
    /// Runs that reported or ended, whose commits were not looked for yet.
    pub(super) reported: Vec<(String, u32, String)>,
}

#[cfg(test)]
#[test]
fn retry_history_keeps_newest_results_within_the_read_budget() {
    let mut run = super::tests::live("space");
    run.retry_of = Some("earlier".into());
    run.report = Some("\\".repeat(2048));
    run.title = "界".repeat(80);
    let records = (0..MAX_FINISHED)
        .map(|i| Task::finished(&i.to_string(), &run, "failed", 1))
        .collect();
    let bytes = Tasks::default().encode(records, vec![Task::running("current", &run); 12]);
    assert!(bytes.len() <= MAX_BYTES);
    let file: File = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(file.tasks[12].task_id, "0");
    assert!(file.tasks.len() < MAX_FINISHED + 12);
}
