//! The task list of each Space: reading, writing and edits.

use super::*;

pub(super) fn remember<V>(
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

pub(in super::super) fn error_code(error: TaskError) -> String {
    match error.code {
        "invalid_input" | "note_required" => "invalid_params".into(),
        code if task_list::flow::CODES.contains(&code) => format!("{code}: {}", error.message),
        code => code.into(),
    }
}

impl SpaceTasks {
    /// Writes the list now. The caller holds the flush order.
    pub(super) fn save(&mut self) -> bool {
        if self.path.as_os_str().is_empty() {
            self.dirty = true;
            return true;
        }
        let saved = task_list::encode_list(&self.list)
            .is_ok_and(|bytes| flush(vec![(self.path.clone(), bytes)]).is_empty());
        if saved {
            self.dirty = false;
            self.unsaved = false;
        }
        saved
    }
}

impl TaskLists {
    pub(super) fn ensure(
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
        let mut dirty = task_list::unreadable_before(&path);
        let Ok(mut list) = task_list::load(&path) else {
            self.spaces.remove(space);
            self.blocked.insert(space.to_owned());
            return;
        };
        self.blocked.remove(space);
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
                archived: task_list::has_archive(&path),
                path,
                list,
                dirty,
                ..Default::default()
            },
        );
    }

    pub(in super::super) fn forget(&mut self, space: &str) {
        self.spaces.remove(space);
        self.blocked.remove(space);
    }

    pub(super) fn space_mut(&mut self, space: &str) -> &mut SpaceTasks {
        self.spaces.entry(space.to_owned()).or_default()
    }

    pub(in super::super) fn tasks(&self, space: &str) -> &[ListTask] {
        self.spaces
            .get(space)
            .map(|s| s.list.tasks.as_slice())
            .unwrap_or_default()
    }

    pub(in super::super) fn edit<T>(
        &mut self,
        space: &str,
        change: impl FnOnce(&mut TaskList) -> T,
    ) -> T {
        let s = self.space_mut(space);
        s.dirty = true;
        change(&mut s.list)
    }

    pub(in super::super) fn task(&self, space: &str, id: u32) -> Option<&ListTask> {
        self.spaces.get(space)?.list.task(id)
    }

    pub(in super::super) fn open_count(&self, space: &str) -> usize {
        self.spaces.get(space).map_or(0, |s| s.list.open_count())
    }

    pub(in super::super) fn check_queue_room(
        &self,
        space: &str,
        new_tasks: usize,
    ) -> Result<(), String> {
        if new_tasks > 0 && self.open_count(space) + new_tasks > task_list::MAX_OPEN {
            return Err("queue_full".into());
        }
        Ok(())
    }

    pub(in super::super) fn is_blocked(&self, space: &str) -> bool {
        self.blocked.contains(space)
    }

    pub(in super::super) fn discard(&mut self, space: &str, id: u32) {
        let Some(s) = self.spaces.get_mut(space) else {
            return;
        };
        let before = s.list.tasks.len();
        s.list.tasks.retain(|task| task.id != id);
        if s.list.tasks.len() != before {
            s.dirty = true;
        }
    }

    pub(in super::super) fn mark_declined(&mut self, space: &str, tasks: &[u32], now: u64) {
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
            if let Ok(update) =
                task_list::person_update(&mut s.list, *id, task.revision, change, now)
            {
                if update.changed {
                    s.dirty = true;
                }
            }
        }
    }

    pub(in super::super) fn retry_paths(&mut self, failed: &[PathBuf]) {
        for space in self.spaces.values_mut() {
            if failed.contains(&space.path) {
                space.dirty = true;
            }
        }
    }

    pub(in super::super) fn is_unsaved(&self, space: &str) -> bool {
        self.spaces.get(space).is_some_and(|s| s.unsaved)
    }

    /// The file has everything that is known of this Space's tasks.
    pub(in super::super) fn is_saved(&self, space: &str) -> bool {
        self.spaces
            .get(space)
            .is_some_and(|s| !s.dirty && !s.unsaved)
            && !self.is_blocked(space)
    }

    pub(in super::super) fn restore(&mut self, space: &str, list: TaskList, dirty: bool) {
        if let Some(s) = self.spaces.get_mut(space) {
            s.list = list;
            s.dirty = dirty;
        }
    }

    pub(in super::super) fn list_and_dirty(&self, space: &str) -> Option<(TaskList, bool)> {
        let s = self.spaces.get(space)?;
        Some((s.list.clone(), s.dirty))
    }

    pub(in super::super) fn listed(
        &self,
        space: &str,
        now: u64,
    ) -> Vec<(u32, u64, u32, Option<u64>)> {
        let Some(s) = self.spaces.get(space) else {
            return Vec::new();
        };
        let mut items: Vec<_> = s
            .list
            .tasks
            .iter()
            .map(|t| (t.id, t.revision, t.activity(), t.snoozed(now)))
            .collect();
        items.sort_unstable();
        items
    }

    pub(in super::super) fn create(
        &mut self,
        space: &str,
        title: &str,
        note: &str,
        now: u64,
    ) -> Result<ListTask, String> {
        self.create_with_criteria(space, title, note, "", now)
    }

    pub(in super::super) fn create_with_criteria(
        &mut self,
        space: &str,
        title: &str,
        note: &str,
        criteria: &str,
        now: u64,
    ) -> Result<ListTask, String> {
        let s = self.space_mut(space);
        let task = task_list::create_with_criteria(&mut s.list, title, note, criteria, now)
            .map_err(error_code)?;
        s.dirty = true;
        Ok(task)
    }

    /// The same request id answers with the task it made. The memory of it ends
    /// with the process, but so does the boot id every request must name.
    pub(in super::super) fn person_create(
        &mut self,
        space: &str,
        epoch: u64,
        request_id: &str,
        title: &str,
        note: &str,
        now: u64,
    ) -> Result<u32, String> {
        if self.is_blocked(space) {
            return Err("unavailable".into());
        }
        let content = super::super::super::worker_request::fingerprint((title, note))?;
        let key = format!("person:{epoch}:{request_id}");
        let s = self.space_mut(space);
        if let Some((known, id)) = s.creates.get(&key) {
            if *known != content {
                return Err("request_conflict".into());
            }
            return Ok(*id);
        }
        let before = s.list.clone();
        let task = task_list::person_create(&mut s.list, title, note, now).map_err(error_code)?;
        // The person must not see a task that a crash would lose.
        if !s.save() {
            s.list = before;
            return Err("Could not save the task. Check the disk and try again.".into());
        }
        remember(&mut s.creates, &mut s.create_order, key, (content, task.id));
        Ok(task.id)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn agent_create(
        &mut self,
        space: &str,
        pane: impl Into<Option<u32>>,
        epoch: u64,
        request_id: &str,
        title: &str,
        note: &str,
        criteria: &str,
        now: u64,
    ) -> Result<ListTask, String> {
        let content = super::super::super::worker_request::fingerprint((title, note, criteria))
            .unwrap_or_default();
        let pane = pane.into();
        let key = format!("{pane:?}:{epoch}:{request_id}");
        let made = self.spaces.get(space).and_then(|s| s.creates.get(&key));
        if let Some(id) = made.map(|(_, id)| *id) {
            self.recall(space, id)?;
        }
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
        let task = task_list::create_with_criteria(&mut s.list, title, note, criteria, now)
            .map_err(error_code)?;
        s.dirty = true;
        remember(&mut s.creates, &mut s.create_order, key, (content, task.id));
        Ok(task)
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn agent_update(
        &mut self,
        space: &str,
        pane: impl Into<Option<u32>>,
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
    pub(in super::super) fn agent_update_detail(
        &mut self,
        space: &str,
        pane: impl Into<Option<u32>>,
        id: u32,
        revision: u64,
        change: Change,
        worker: WorkerView,
        now: u64,
    ) -> Result<ListTask, TaskError> {
        let s = self.space_mut(space);
        if !s.rates.entry(pane.into()).or_default().allow(now) {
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

    pub(in super::super) fn ask_owner(
        &mut self,
        space: &str,
        args: &serde_json::Value,
        worker: WorkerView,
        now: u64,
    ) -> Result<ListTask, String> {
        let s = self.space_mut(space);
        if !s.rates.entry(None).or_default().allow(now) {
            return Err("rate_limited".into());
        }
        let task = task_list::ask_owner(&mut s.list, args, worker, now)?;
        s.dirty = true;
        Ok(task)
    }

    pub(in super::super) fn set_parent(
        &mut self,
        space: &str,
        id: u32,
        parent: u32,
    ) -> Result<(), String> {
        let s = self.space_mut(space);
        let t = s
            .list
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .ok_or("not_found")?;
        if parent >= id || t.revision > 2 || !t.runs.is_empty() {
            return Err("invalid_parent".into());
        }
        t.parent_task = Some(parent);
        if task_list::encode_list(&s.list).is_err() {
            s.list.tasks.retain(|t| t.id != id);
            return Err("queue_full".into());
        }
        s.dirty = true;
        Ok(())
    }

    /// Links the task of a new worker below the task of the worker that asked for it.
    pub(in super::super) fn make_part(
        &mut self,
        space: &str,
        id: u32,
        parent: u32,
    ) -> Result<(), String> {
        if self.task(space, id).and_then(ListTask::split_from) == Some(parent) {
            return Ok(());
        }
        self.set_parent(space, id, parent)?;
        let s = self.space_mut(space);
        let task = s.list.tasks.iter_mut().find(|t| t.id == id);
        task.ok_or("not_found")?.by_worker = true;
        Ok(())
    }

    /// Cancels a part nobody works on any more. Returns whether it was open.
    pub(in super::super) fn drop_part(
        &mut self,
        space: &str,
        id: u32,
        note: &str,
        now: u64,
    ) -> bool {
        let s = self.space_mut(space);
        let Some(revision) = s.list.task(id).map(|t| t.revision) else {
            return false;
        };
        let change = Change {
            status: Some(Status::Canceled),
            note: Some(note.to_owned()),
            ..Default::default()
        };
        let worker = WorkerView::default();
        let dropped = task_list::agent_update(&mut s.list, id, revision, change, worker, now);
        let changed = dropped.is_ok_and(|update| update.changed);
        s.dirty |= changed;
        changed
    }

    /// When the next snooze of a Space ends.
    pub(in super::super) fn snooze_end(&self, space: &str, now: u64) -> Option<u64> {
        let tasks = self.tasks(space).iter();
        tasks.filter_map(|task| task.snoozed(now)).min()
    }

    pub(in super::super) fn snooze(
        &mut self,
        space: &str,
        (id, revision): (u32, u64),
        until: Option<u64>,
        now: u64,
    ) -> Result<(), String> {
        let s = self.space_mut(space);
        task_list::snooze(&mut s.list, id, revision, until, now)?;
        s.dirty = true;
        crate::modules::workspace_state::coordinator_bot::wake_signal(space);
        Ok(())
    }

    pub(in super::super) fn update_person(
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
            crate::modules::workspace_state::coordinator_bot::wake_signal(space);
        }
        Ok(update)
    }

    pub(in super::super) fn coordinator_ended(
        &mut self,
        space: &str,
        live_runs: &[String],
        now: u64,
    ) -> usize {
        let Some(s) = self.spaces.get_mut(space) else {
            return 0;
        };
        let changed = task_list::coordinator_ended(&mut s.list, live_runs, now);
        if changed > 0 {
            s.dirty = true;
        }
        changed
    }

    pub(in super::super) fn follow_proposals(&mut self, space: &str, open: &[u32], now: u64) {
        if let Some(s) = self.spaces.get_mut(space) {
            s.dirty |= task_list::follow_proposals(&mut s.list, open, now);
        }
    }
}
