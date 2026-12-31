//! What the runs of workers change in a task list.

use super::*;

impl TaskLists {
    pub(in super::super) fn run_task(&self, space: &str, run_id: &str) -> Option<u32> {
        self.spaces.get(space)?.list.run_task(run_id)
    }

    pub(in super::super) fn worker(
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

    pub(in super::super) fn reported(
        &mut self,
        space: &str,
        run: &str,
        worker: &str,
        message: Option<(&str, &str)>,
        now: u64,
    ) {
        if let Some(s) = self.spaces.get_mut(space) {
            task_list::report(&mut s.list, run, worker, message, now);
            s.dirty = true;
        }
    }

    /// Keeps the newest message of this run with its task, which it returns.
    pub(in super::super) fn told(&mut self, run_id: &str, run: &Live, now: u64) -> Option<u32> {
        let s = self.spaces.get_mut(&run.space)?;
        let id = s.list.run_task(run_id)?;
        let sent = run.inbox.list(run_id).ok()?.pop()?;
        let by = match sent.sender.as_str() {
            "user" => SetBy::Person,
            _ => SetBy::Agent,
        };
        let file = sent.result.and_then(|r| r.path);
        let text = file.map_or(sent.text.clone(), |path| format!("{}\n{path}", sent.text));
        let task = s.list.tasks.iter_mut().find(|t| t.id == id)?;
        let entry = task_list::Entry {
            run: Some(run_id.to_owned()),
            worker: Some(run.name.clone()),
            key: Some(sent.request_id),
            ..task_list::Entry::new(task_list::EntryKind::Note, by, now, &text)
        };
        task_list::message(task, entry);
        s.dirty = true;
        Some(id)
    }

    pub(in super::super) fn emit(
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
        let ended = match &event {
            WorkerEvent::ReportedDone { run }
            | WorkerEvent::Failed { run, .. }
            | WorkerEvent::Stopped { run, .. }
            | WorkerEvent::Ended { run, .. } => Some(run.clone()),
            _ => None,
        };
        self.reported
            .extend(ended.map(|run| (space.to_owned(), id, run)));
        let s = self.space_mut(space);
        s.dirty |= task_list::flow::settle(&mut s.list, &event);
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

    pub(in super::super) fn link_run(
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
            WorkerEvent::Started {
                run: run_id.to_owned(),
            },
            true,
            now,
        );
        Some(id)
    }

    pub(in super::super) fn run_event(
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
    pub(in super::super) fn run_exit(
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

    pub(in super::super) fn check_start_task(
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
        if task.status.is_closed() {
            self.check_queue_room(space, 1)?;
        }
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

    pub(in super::super) fn start_run(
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
        let update = self
            .emit(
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

    /// The host lock covers both the card and the live run. A report already
    /// settled its own phase, so accepting it never emits another worker event.
    pub(in super::super) fn complete_run(
        &mut self,
        space: &str,
        run_id: &str,
        live: &mut HashMap<String, Live>,
        now: u64,
    ) -> Result<(), String> {
        let s = self.spaces.get_mut(space).ok_or("not_found")?;
        let id = s.list.run_task(run_id).ok_or("not_found")?;
        let task = s.list.task(id).ok_or("not_found")?;
        let worker = worker_view(&s.list, id, live, space);
        let run = live.get_mut(run_id).ok_or("not_found")?;
        if run.space != space
            || run.hidden
            || run.manual
            || run.complete
            || run.inbox.pending.is_some()
            || run.report_state.as_deref() != Some("done")
            || run
                .report
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
            || !task.reported()
            || task.reported_run.as_deref() != Some(run_id)
        {
            return Err("stale_context".into());
        }
        if task.status.is_closed() {
            return Err("task_closed".into());
        }
        // A late report cannot turn a failed or lost phase into a success.
        let jobs = s
            .list
            .tasks
            .iter()
            .filter_map(|t| t.flow.as_ref())
            .flat_map(|f| &f.jobs);
        if jobs
            .filter(|job| job.run == run_id)
            .any(|job| job.state != task_list::flow::JobState::Done)
        {
            return Err("phase_open: This attempt did not finish its phase. Retry the part or settle it explicitly with task_update.".into());
        }
        let revision = task.revision;
        let change = Change {
            status: Some(Status::Done),
            note: (task.set_by == SetBy::Tyller).then(String::new),
            ..Default::default()
        };
        task_list::check_success(&s.list, task, &change).map_err(error_code)?;
        let update = task_list::agent_update(&mut s.list, id, revision, change, worker, now)
            .map_err(error_code)?;
        if !update.changed {
            return Err("stale_context".into());
        }
        s.dirty = true;
        run.complete = true;
        run.updated_at = now;
        Ok(())
    }

    pub(in super::super) fn link_failed(
        &mut self,
        space: &str,
        id: u32,
        run: &str,
        (reason, name_taken): (&str, bool),
        coordinator_live: bool,
        now: u64,
    ) -> Result<Update, TaskError> {
        let s = self.space_mut(space);
        let list = &mut s.list;
        let update =
            task_list::link_failed(list, id, run, reason, name_taken, coordinator_live, now)?;
        if update.changed {
            s.dirty = true;
        }
        Ok(update)
    }

    pub(in super::super) fn remember_spawn(&mut self, space: &str, key: String, task: u32) {
        let s = self.space_mut(space);
        remember(&mut s.spawn_tasks, &mut s.spawn_order, key, task);
    }

    pub(in super::super) fn spawned_task(&self, space: &str, key: &str) -> Option<u32> {
        self.spaces.get(space)?.spawn_tasks.get(key).copied()
    }
}

impl Workers {
    /// A finished report can still have a live CLI. Require the host's current
    /// run-to-task mapping and the actual pane incarnation, even for idle runs.
    pub(crate) fn assignment_pty(
        &self,
        ptys: &crate::modules::pty::PtyState,
        a: &crate::modules::git::task_worktree::WorktreeAssignment,
        path: &str,
    ) -> Option<u32> {
        let live = self.live.get(&a.run_id)?;
        if live.space != a.space_id
            || live.owner_session != a.owner
            || !live.talk.ran_in(path)
            || live.talk.ended()
            || self.tasklists.run_task(&a.space_id, &a.run_id) != Some(a.task_id)
        {
            return None;
        }
        ptys.pane_target(live.pane, Some(live.pty))
            .map(|target| target.pty_id)
    }
}

impl Workers {
    // A person can discard stale metadata after a restart without claiming
    // process exit. This token never authorizes a filesystem operation.
    pub(crate) fn missing_record_revision(
        &self,
        a: &crate::modules::git::task_worktree::WorktreeAssignment,
        path: &str,
    ) -> Option<String> {
        let task = self.tasklists.task(&a.space_id, a.task_id);
        if self.live.contains_key(&a.run_id)
            || self.live.values().any(|run| run.talk.ran_in(path))
            || task.is_some_and(|t| {
                t.proposed
                    || !t.status.is_closed()
                    || t.runs.iter().any(|id| self.live.contains_key(id))
            })
        {
            return None;
        }
        Some(format!(
            "missing:{}:{:?}",
            a.run_id,
            task.map(|t| t.revision)
        ))
    }

    // Only a matching exited conversation is evidence of process exit.
    // A closed task, a disconnected PTY or a cached report alone is not.
    pub(crate) fn released_revision(
        &self,
        a: &crate::modules::git::task_worktree::WorktreeAssignment,
        path: &str,
    ) -> Option<String> {
        let task = self.tasklists.task(&a.space_id, a.task_id)?;
        let past = self.exited.iter().find(|p| p.run == a.run_id)?;
        (past.space == a.space_id
            && past.owner_session == a.owner
            && past.talk.ran_in(path)
            && past.talk.ended()
            && !past.taken_over
            && task.status.is_closed()
            && !task.proposed
            && !self.tasks.finished(&a.space_id).iter().any(|t| {
                task.runs.contains(&t.task_id)
                    && t.artifact.as_ref().is_some_and(|file| {
                        let file = std::path::Path::new(file);
                        !file.is_absolute() || file.starts_with(path)
                    })
            })
            && task.current_run() == Some(&a.run_id)
            && self.tasklists.run_task(&a.space_id, &a.run_id) == Some(a.task_id)
            && !task.runs.iter().any(|id| self.live.contains_key(id))
            && !self.live.values().any(|run| run.talk.ran_in(path)))
        .then(|| format!("{}:{}", a.run_id, task.revision))
    }
}
