//! Finished and running tasks per Space, beside the team file.
use super::super::task_list::{
    self, Change, Rate, Reason, RunRecord, SetBy, Shown, Status, Task as ListTask, TaskError,
    TaskList, Update, WorkerEvent, WorkerView,
};
use super::delegation::Coordinator;
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub(super) const MAX_FINISHED: usize = 50;
const MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Task {
    pub task_id: String,
    pub title: String,
    pub tab_name: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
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
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    pub(super) fn running(id: &str, run: &Live) -> Self {
        Self {
            task_id: id.to_owned(),
            title: run.title.clone(),
            tab_name: run.name.clone(),
            provider: run.provider.clone(),
            model: run.model.clone(),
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
            title: run.title.clone(),
            tab_name: run.name.clone(),
            provider: run.provider.clone(),
            model: run.model.clone(),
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
    /// The host may close this tab; looked at once.
    pub close: bool,
}

impl EndedTab {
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
    finished: HashMap<String, Vec<Task>>,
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
        let mut entries = read(&path);
        for task in &mut entries {
            if task.state == "running" {
                task.state = "unknown".into();
            }
        }
        entries.retain(|task| {
            matches!(
                task.state.as_str(),
                "done" | "stopped" | "failed" | "ended" | "unknown"
            )
        });
        entries.sort_by(|a, b| {
            (b.ended_at, b.started_at).cmp(&(a.ended_at, a.started_at))
        });
        entries.truncate(MAX_FINISHED);
        self.finished.insert(space.to_owned(), entries);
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
    pub(super) fn ended_run(&mut self, id: &str, run: &Live, requested: Option<&str>, now: u64) {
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
        let reported = run.complete
            || matches!(run.report_state.as_deref(), Some("done" | "failed"));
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
            // The next task goes on in that tab.
            close: !matches!(by, "itself" | "followup")
                && reported
                && !run.manual
                && !run.taken_over
                && !run.is_freebuff(),
        });
    }

    pub(super) fn stopped_by_coordinator(&self, id: &str) -> bool {
        self.by_coordinator.contains(id)
    }

    /// The terminal goes on with another run.
    pub(super) fn keep_open(&mut self, pane: u32) {
        self.ended.retain(|e| e.pane != pane);
    }

    pub(super) fn ended_tabs(&self) -> &[EndedTab] {
        &self.ended
    }

    /// Drops the records whose pane is gone or holds another terminal, and
    /// names the tabs to close: only that worker's pane, still in its Space.
    pub(super) fn sweep_ended(&mut self, model: &Workspace) -> Vec<u32> {
        let mut close = Vec::new();
        self.ended.retain_mut(|e| {
            let Some((terminal, meta)) = terminal_leaf(model, e.tab, e.pane) else {
                return false;
            };
            if !super::continuation::shows(&terminal.tree, e.pane, e.pty) {
                return false;
            }
            let alone = matches!(terminal.tree, tyller_state::workspace::PaneNode::Leaf { .. });
            if std::mem::take(&mut e.close) && alone && !terminal.private && meta.id == e.space {
                close.push(e.tab);
            }
            true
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

    pub(super) fn clear(&mut self, space: &str) -> bool {
        let Some(list) = self.finished.get_mut(space) else {
            return false;
        };
        if list.is_empty() {
            return false;
        }
        list.clear();
        self.dirty.insert(space.to_owned());
        true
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
        serde_json::to_vec(&File { tasks }).unwrap_or_default()
    }
}

impl Workers {
    /// Write the changed Spaces. The workers lock is not held here, and a
    /// failed write never blocks a worker.
    pub(super) fn take_task_writes(&mut self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut writes = self.tasklists.take_writes();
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
pub(super) fn flush_after_lock(workers: &std::sync::Mutex<Workers>, writes: Vec<(PathBuf, Vec<u8>)>) {
    let failed = flush(writes);
    if failed.is_empty() {
        return;
    }
    if let Ok(mut host) = workers.lock() {
        host.retry_failed_writes(&failed);
    }
}

/// Takes and writes under the one flush mutex.
pub(super) fn flush_tasks(workers: &std::sync::Mutex<Workers>) {
    let _order = lock_flush();
    let writes = workers
        .lock()
        .map(|mut host| host.take_task_writes())
        .unwrap_or_default();
    flush_after_lock(workers, writes);
}

const LIST_MAX_BYTES: usize = 256 * 1024;
const MAX_REMEMBERED: usize = 128;

#[derive(Default)]
struct SpaceTasks {
    path: PathBuf,
    list: TaskList,
    dirty: bool,
    creates: HashMap<String, (String, u32)>,
    create_order: VecDeque<String>,
    spawn_tasks: HashMap<String, u32>,
    spawn_order: VecDeque<String>,
    rates: HashMap<u32, Rate>,
}

#[derive(Default)]
pub(super) struct TaskLists {
    spaces: HashMap<String, SpaceTasks>,
    blocked: HashSet<String>,
}

fn remember<V>(
    map: &mut HashMap<String, V>,
    order: &mut VecDeque<String>,
    key: String,
    value: V,
) {
    if !map.contains_key(&key) {
        while order.len() >= MAX_REMEMBERED {
            let Some(old) = order.pop_front() else { break };
            map.remove(&old);
        }
        order.push_back(key.clone());
    }
    map.insert(key, value);
}

pub(super) fn error_code(error: TaskError) -> String {
    match error.code {
        "invalid_input" | "note_required" => "invalid_params".into(),
        code => code.into(),
    }
}

impl TaskLists {
    fn ensure(
        &mut self,
        space: &str,
        path: PathBuf,
        finished: &[Task],
        live: &[RunRecord],
        coordinator_live: bool,
        now: u64,
    ) {
        if self.spaces.get(space).is_some_and(|s| s.path == path) {
            return;
        }
        let Ok(mut list) = task_list::load(&path) else {
            self.spaces.remove(space);
            self.blocked.insert(space.to_owned());
            return;
        };
        self.blocked.remove(space);
        let mut dirty = false;
        let live_ids: Vec<String> = live.iter().map(|record| record.run_id.clone()).collect();
        if task_list::after_restart(&mut list, &live_ids, coordinator_live, now) > 0 {
            dirty = true;
        }
        let mut records: Vec<RunRecord> = finished
            .iter()
            .map(|task| RunRecord {
                run_id: task.task_id.clone(),
                title: task.title.clone(),
                state: task.state.clone(),
                at: task.ended_at,
            })
            .collect();
        records.extend_from_slice(live);
        if task_list::import_runs(&mut list, &records, now) > 0 {
            dirty = true;
        }
        self.spaces.insert(
            space.to_owned(),
            SpaceTasks {
                path,
                list,
                dirty,
                ..Default::default()
            },
        );
    }

    pub(super) fn forget(&mut self, space: &str) {
        self.spaces.remove(space);
        self.blocked.remove(space);
    }

    fn space_mut(&mut self, space: &str) -> &mut SpaceTasks {
        self.spaces.entry(space.to_owned()).or_default()
    }

    pub(super) fn tasks(&self, space: &str) -> &[ListTask] {
        self.spaces
            .get(space)
            .map(|s| s.list.tasks.as_slice())
            .unwrap_or_default()
    }

    pub(super) fn task(&self, space: &str, id: u32) -> Option<&ListTask> {
        self.spaces.get(space)?.list.task(id)
    }

    pub(super) fn open_count(&self, space: &str) -> usize {
        self.spaces
            .get(space)
            .map_or(0, |s| s.list.open_count())
    }

    pub(super) fn check_queue_room(&self, space: &str, new_tasks: usize) -> Result<(), String> {
        if new_tasks > 0 && self.open_count(space) + new_tasks > task_list::MAX_OPEN {
            return Err("queue_full".into());
        }
        Ok(())
    }

    pub(super) fn is_blocked(&self, space: &str) -> bool {
        self.blocked.contains(space)
    }

    pub(super) fn discard(&mut self, space: &str, id: u32) {
        let Some(s) = self.spaces.get_mut(space) else {
            return;
        };
        let before = s.list.tasks.len();
        s.list.tasks.retain(|task| task.id != id);
        if s.list.tasks.len() != before {
            s.dirty = true;
        }
    }

    pub(super) fn mark_declined(&mut self, space: &str, tasks: &[u32], now: u64) {
        let Some(s) = self.spaces.get_mut(space) else {
            return;
        };
        for id in tasks {
            let Some(task) = s.list.task(*id).cloned() else {
                continue;
            };
            let change = Change {
                note: Some("Declined".to_owned()),
                ..Default::default()
            };
            if let Ok(update) = task_list::person_update(&mut s.list, *id, task.revision, change, now) {
                if update.changed {
                    s.dirty = true;
                }
            }
        }
    }

    pub(super) fn retry_paths(&mut self, failed: &[PathBuf]) {
        for space in self.spaces.values_mut() {
            if failed.contains(&space.path) {
                space.dirty = true;
            }
        }
    }

    pub(super) fn run_task(&self, space: &str, run_id: &str) -> Option<u32> {
        self.spaces.get(space)?.list.run_task(run_id)
    }

    pub(super) fn worker(
        &self,
        space: &str,
        id: u32,
        live: &HashMap<String, Live>,
    ) -> WorkerView {
        match self.spaces.get(space) {
            Some(s) => worker_view(&s.list, id, live, space),
            None => WorkerView::default(),
        }
    }

    pub(super) fn restore(&mut self, space: &str, list: TaskList, dirty: bool) {
        if let Some(s) = self.spaces.get_mut(space) {
            s.list = list;
            s.dirty = dirty;
        }
    }

    pub(super) fn list_and_dirty(&self, space: &str) -> Option<(TaskList, bool)> {
        let s = self.spaces.get(space)?;
        Some((s.list.clone(), s.dirty))
    }

    pub(super) fn listed(&self, space: &str) -> Vec<(u32, u64)> {
        let Some(s) = self.spaces.get(space) else {
            return Vec::new();
        };
        let mut items: Vec<_> = s.list.tasks.iter().map(|t| (t.id, t.revision)).collect();
        items.sort_unstable();
        items
    }

    pub(super) fn create(
        &mut self,
        space: &str,
        title: &str,
        note: &str,
        now: u64,
    ) -> Result<ListTask, String> {
        let s = self.space_mut(space);
        let task = task_list::create(&mut s.list, title, note, now).map_err(error_code)?;
        s.dirty = true;
        Ok(task)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn agent_create(
        &mut self,
        space: &str,
        pane: u32,
        epoch: u64,
        request_id: &str,
        title: &str,
        note: &str,
        now: u64,
    ) -> Result<ListTask, String> {
        let content = super::super::worker_request::fingerprint((title, note)).unwrap_or_default();
        let key = format!("{pane}:{epoch}:{request_id}");
        let s = self.space_mut(space);
        if let Some((known, id)) = s.creates.get(&key) {
            if *known != content {
                return Err("request_conflict".into());
            }
            if let Some(task) = s.list.task(*id) {
                return Ok(task.clone());
            }
        }
        if !s.rates.entry(pane).or_default().allow(now) {
            return Err("rate_limited".into());
        }
        let task = task_list::create(&mut s.list, title, note, now).map_err(error_code)?;
        s.dirty = true;
        remember(
            &mut s.creates,
            &mut s.create_order,
            key,
            (content, task.id),
        );
        Ok(task)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn agent_update(
        &mut self,
        space: &str,
        pane: u32,
        id: u32,
        revision: u64,
        change: Change,
        worker: WorkerView,
        now: u64,
    ) -> Result<ListTask, String> {
        self.agent_update_detail(space, pane, id, revision, change, worker, now)
            .map_err(error_code)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn agent_update_detail(
        &mut self,
        space: &str,
        pane: u32,
        id: u32,
        revision: u64,
        change: Change,
        worker: WorkerView,
        now: u64,
    ) -> Result<ListTask, TaskError> {
        let s = self.space_mut(space);
        if !s.rates.entry(pane).or_default().allow(now) {
            return Err(TaskError {
                code: "rate_limited",
                message: "too many task changes".into(),
                task: None,
            });
        }
        let update = task_list::agent_update(&mut s.list, id, revision, change, worker, now)?;
        if update.changed {
            s.dirty = true;
        }
        Ok(update.task)
    }

    pub(super) fn update_person(
        &mut self,
        space: &str,
        id: u32,
        revision: u64,
        change: Change,
        now: u64,
    ) -> Result<Update, TaskError> {
        let s = self.space_mut(space);
        let update = task_list::person_update(&mut s.list, id, revision, change, now)?;
        if update.changed {
            s.dirty = true;
        }
        Ok(update)
    }

    pub(super) fn emit(
        &mut self,
        space: &str,
        id: u32,
        event: WorkerEvent,
        coordinator_live: bool,
        now: u64,
    ) -> Result<Update, TaskError> {
        if !self.spaces.contains_key(space) {
            let _ = self.space_mut(space);
        }
        let s = self.space_mut(space);
        let update = task_list::worker_event(&mut s.list, id, event, coordinator_live, now)?;
        if update.changed {
            s.dirty = true;
        }
        Ok(update)
    }

    fn create_for_run(&mut self, space: &str, title: &str, now: u64) -> Option<u32> {
        let s = self.spaces.get_mut(space)?;
        let clean = if task_list::validate_title(title).is_ok() {
            title.to_owned()
        } else {
            "Worker run".to_owned()
        };
        let task = task_list::create(&mut s.list, &clean, "", now)
            .or_else(|_| task_list::create(&mut s.list, "Worker run", "", now))
            .ok()?;
        s.dirty = true;
        Some(task.id)
    }

    pub(super) fn link_run(
        &mut self,
        space: &str,
        run_id: &str,
        title: &str,
        now: u64,
    ) -> Option<u32> {
        if !self.spaces.contains_key(space) {
            return None;
        }
        if let Some(id) = self.run_task(space, run_id) {
            return Some(id);
        }
        let id = self.create_for_run(space, title, now)?;
        let _ = self.emit(
            space,
            id,
            WorkerEvent::Started { run: run_id.to_owned() },
            true,
            now,
        );
        Some(id)
    }

    pub(super) fn run_event(
        &mut self,
        space: &str,
        run_id: &str,
        title: &str,
        event: WorkerEvent,
        coordinator_live: bool,
        now: u64,
    ) -> bool {
        if !self.spaces.contains_key(space) {
            return false;
        }
        let Some(id) = self.link_run(space, run_id, title, now) else {
            return false;
        };
        self.emit(space, id, event, coordinator_live, now)
            .is_ok_and(|update| update.changed)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_exit(
        &mut self,
        space: &str,
        run_id: &str,
        title: &str,
        report_state: Option<&str>,
        report: Option<&str>,
        state_arg: Option<&'static str>,
        ended: Option<String>,
        needs_person: bool,
        coordinator_live: bool,
        now: u64,
    ) {
        if !self.spaces.contains_key(space) {
            return;
        }
        let event = if matches!(state_arg, Some("stopped" | STOPPED_BY_PERSON)) {
            WorkerEvent::Stopped {
                run: run_id.to_owned(),
                by_coordinator: state_arg == Some("stopped"),
            }
        } else if report_state == Some("failed") {
            return;
        } else if state_arg == Some("failed") {
            WorkerEvent::Failed {
                run: run_id.to_owned(),
                reason: report.map(str::to_owned),
            }
        } else {
            WorkerEvent::Ended {
                run: run_id.to_owned(),
                reason: ended,
            }
        };
        let to_coordinator = coordinator_live && !needs_person;
        self.run_event(space, run_id, title, event, to_coordinator, now);
    }

    pub(super) fn check_start_task(
        &self,
        space: &str,
        hint: Option<u32>,
        person: bool,
        reviewed_closed: Option<&[u32]>,
    ) -> Result<(), String> {
        let Some(id) = hint else {
            return Ok(());
        };
        let task = self.task(space, id).ok_or("not_found")?;
        if task.status.is_closed() && task.set_by == SetBy::Person {
            if let Some(reviewed) = reviewed_closed {
                if !reviewed.contains(&id) {
                    return Err("stale_context".into());
                }
            }
            if !person {
                return Err("task_closed".into());
            }
        }
        Ok(())
    }

    pub(super) fn start_run(
        &mut self,
        space: &str,
        hint: Option<u32>,
        run_id: &str,
        title: &str,
        person: bool,
        now: u64,
    ) -> Result<u32, String> {
        self.check_start_task(space, hint, person, None)?;
        let id = match hint {
            Some(id) => {
                let s = self.space_mut(space);
                let task = s.list.task(id).cloned().ok_or("not_found")?;
                if task.status.is_closed() {
                    let change = Change {
                        status: Some(Status::Planned),
                        ..Default::default()
                    };
                    let outcome = if person {
                        task_list::person_update(&mut s.list, id, task.revision, change, now)
                    } else {
                        task_list::agent_update(
                            &mut s.list,
                            id,
                            task.revision,
                            change,
                            WorkerView::default(),
                            now,
                        )
                    };
                    outcome.map_err(error_code)?;
                    s.dirty = true;
                }
                id
            }
            None => {
                let s = self.space_mut(space);
                let clean = if task_list::validate_title(title).is_ok() {
                    title.to_owned()
                } else {
                    "Worker run".to_owned()
                };
                let task = task_list::create(&mut s.list, &clean, "", now).map_err(error_code)?;
                s.dirty = true;
                task.id
            }
        };
        let update = self.emit(
            space,
            id,
            WorkerEvent::Started {
                run: run_id.to_owned(),
            },
            true,
            now,
        )
        .map_err(error_code)?;
        if update.changed {
            self.space_mut(space).dirty = true;
        }
        Ok(id)
    }

    pub(super) fn complete_run(
        &mut self,
        space: &str,
        run_id: &str,
        live: &HashMap<String, Live>,
        now: u64,
    ) -> bool {
        let Some(s) = self.spaces.get_mut(space) else {
            return false;
        };
        let Some(id) = s.list.run_task(run_id) else {
            return false;
        };
        let Some(task) = s.list.task(id).cloned() else {
            return false;
        };
        if task.status.is_closed() {
            return false;
        }
        let worker = worker_view(&s.list, id, live, space);
        let change = Change {
            status: Some(Status::Done),
            note: (task.set_by == SetBy::Tyller).then(String::new),
            ..Default::default()
        };
        let update = task_list::agent_update(&mut s.list, id, task.revision, change, worker, now);
        match update {
            Ok(update) if update.changed => {
                s.dirty = true;
                true
            }
            _ => false,
        }
    }

    pub(super) fn coordinator_ended(&mut self, space: &str, live_runs: &[String], now: u64) -> usize {
        let Some(s) = self.spaces.get_mut(space) else {
            return 0;
        };
        let changed = task_list::coordinator_ended(&mut s.list, live_runs, now);
        if changed > 0 {
            s.dirty = true;
        }
        changed
    }

    pub(super) fn follow_proposals(&mut self, space: &str, open: &[u32], now: u64) {
        if let Some(s) = self.spaces.get_mut(space) {
            s.dirty |= task_list::follow_proposals(&mut s.list, open, now);
        }
    }

    pub(super) fn clear_closed(&mut self, space: &str) -> usize {
        let Some(s) = self.spaces.get_mut(space) else {
            return 0;
        };
        let cleared = task_list::clear_closed(&mut s.list);
        if cleared > 0 {
            s.dirty = true;
        }
        cleared
    }

    pub(super) fn link_failed(
        &mut self,
        space: &str,
        id: u32,
        run: &str,
        reason: Option<&str>,
        coordinator_live: bool,
        now: u64,
    ) -> Result<Update, TaskError> {
        let s = self.space_mut(space);
        let update = task_list::link_failed(&mut s.list, id, run, reason, coordinator_live, now)?;
        if update.changed {
            s.dirty = true;
        }
        Ok(update)
    }

    pub(super) fn remember_spawn(&mut self, space: &str, key: String, task: u32) {
        let s = self.space_mut(space);
        remember(&mut s.spawn_tasks, &mut s.spawn_order, key, task);
    }

    pub(super) fn spawned_task(&self, space: &str, key: &str) -> Option<u32> {
        self.spaces.get(space)?.spawn_tasks.get(key).copied()
    }

    pub(super) fn take_writes(&mut self) -> Vec<(PathBuf, Vec<u8>)> {
        let spaces: Vec<String> = self
            .spaces
            .iter()
            .filter(|(_, s)| s.dirty)
            .map(|(space, _)| space.clone())
            .collect();
        let mut writes = Vec::new();
        for space in spaces {
            let Some(s) = self.spaces.get_mut(&space) else {
                continue;
            };
            s.dirty = false;
            if s.path.as_os_str().is_empty() {
                continue;
            }
            let Ok(bytes) = serde_json::to_vec(&s.list) else {
                continue;
            };
            if bytes.len() > LIST_MAX_BYTES {
                continue;
            }
            writes.push((s.path.clone(), bytes));
        }
        writes
    }
}

pub(super) fn worker_view(
    list: &TaskList,
    id: u32,
    live: &HashMap<String, Live>,
    space: &str,
) -> WorkerView {
    let Some(task) = list.task(id) else {
        return WorkerView::default();
    };
    let mut running = false;
    let mut reported_all = true;
    let mut any_live = false;
    for run_id in &task.runs {
        let Some(run) = live.get(run_id) else {
            continue;
        };
        if run.space != space || run.hidden {
            continue;
        }
        any_live = true;
        if !run.complete {
            running = true;
        }
        let reported = task.reported_run.as_deref() == Some(run_id.as_str())
            || matches!(run.report_state.as_deref(), Some("done") | Some("failed"));
        if !reported {
            reported_all = false;
        }
    }
    WorkerView {
        running,
        reported_done: any_live && reported_all,
    }
}

pub(super) fn reasons(
    task: &ListTask,
    space: &str,
    live: &HashMap<String, Live>,
    viewer_session: Option<&str>,
    coordinator: Option<&Coordinator>,
    now: u64,
) -> Vec<Reason> {
    let mut found = Vec::new();
    if task.status.is_closed() {
        return found;
    }
    let c = coordinator.filter(|c| c.live);
    let runs: Vec<(&String, &Live)> = task
        .runs
        .iter()
        .filter_map(|id| {
            let run = live.get(id)?;
            (run.space == space && !run.hidden).then_some((id, run))
        })
        .collect();
    if let Some(c) = c {
        if c.proposals.values().any(|p| {
            p.until > now
                && p.member
                    .as_ref()
                    .and_then(|m| m.task)
                    .is_some_and(|id| id == task.id)
        }) {
            found.push(Reason::Approval);
        }
    }
    if runs
        .iter()
        .any(|(_, run)| run_status(run) == "question")
    {
        found.push(Reason::Question);
    }
    if let Some(c) = c {
        if c.stops.values().any(|stop| {
            stop.until > now
                && runs.iter().any(|(id, run)| {
                    let session = viewer_session.unwrap_or(&run.owner_session);
                    **id == stop.run && stop.matches(run, session, c.pty)
                })
        }) {
            found.push(Reason::Stop);
        }
    }
    if runs
        .iter()
        // While Tyller types the brief, there is nothing for the person to do.
        .any(|(_, run)| run_status(run) == "waiting_paste" && run.paste_state != Some("typing"))
    {
        found.push(Reason::Brief);
    }
    found
}

pub(super) fn task_json(task: &ListTask, reason: Option<Reason>, person_revision: bool) -> Value {
    let shown: Shown = task_list::shown_status(task, reason);
    let set_by = serde_json::to_value(task.set_by).unwrap_or(Value::Null);
    let mut value = json!({
        "id": task.id,
        "title": task.title,
        "status": shown.status.as_str(),
        "stored": task.status.as_str(),
        "note": task.note,
        "setBy": set_by,
        "revision": task.revision,
        "runs": task.runs,
        "createdAt": task.created_at,
        "updatedAt": task.updated_at,
    });
    if person_revision {
        value["personRevision"] = json!(task.person_revision);
    }
    if let Some(reason) = shown.reason {
        value["reason"] = json!(reason.as_str());
    }
    value
}

pub(super) fn agent_list_json(
    space: &str,
    lists: &TaskLists,
    live: &HashMap<String, Live>,
    coordinator: Option<&Coordinator>,
    now: u64,
) -> Value {
    let mut open: Vec<&ListTask> = lists
        .tasks(space)
        .iter()
        .filter(|task| !task.status.is_closed())
        .collect();
    open.sort_by_key(|task| task.id);
    let mut closed: Vec<&ListTask> = lists
        .tasks(space)
        .iter()
        .filter(|task| task.status.is_closed())
        .collect();
    closed.sort_by_key(|task| (std::cmp::Reverse(task.updated_at), std::cmp::Reverse(task.id)));
    closed.truncate(10);
    let tasks: Vec<Value> = open
        .into_iter()
        .chain(closed)
        .map(|task| {
            let reason = reasons(task, space, live, None, coordinator, now)
                .into_iter()
                .next();
            let mut value = task_json(task, reason, true);
            if !task.status.is_closed() && coordinator.is_some_and(|c| c.proposes(task.id, now)) {
                value["proposed"] = json!(true);
            }
            value
        })
        .collect();
    json!({"tasks": tasks})
}

fn read(path: &Path) -> Vec<Task> {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut bytes = Vec::new();
    if file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    if bytes.len() > MAX_BYTES {
        return Vec::new();
    }
    serde_json::from_slice::<File>(&bytes)
        .map(|file| file.tasks)
        .unwrap_or_default()
}

pub(super) fn flush(writes: Vec<(PathBuf, Vec<u8>)>) -> Vec<PathBuf> {
    let mut failed = Vec::new();
    for (path, bytes) in writes {
        if crate::modules::fs::file::write_atomic(&path, &bytes).is_err() {
            failed.push(path);
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
    }
    failed
}
