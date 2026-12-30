//! What reviews, tasks and settings change in the registry.

use super::*;

impl Workers {
    /// Frees the slots of undecided reviews in `space` that match `which`.
    pub(super) fn void_reviews(&mut self, space: &str, which: impl Fn(&Ticket) -> bool) {
        let Self {
            tickets, registry, ..
        } = self;
        tickets.retain(|_, t| {
            let void = t.space == space && t.is_pending() && which(t);
            if void {
                registry.abandon_batch(&t.batch.batch_id);
            }
            !void
        });
    }

    pub(super) fn missing_review(&self, approval_id: &str) -> String {
        if self.registry.approval_expired(approval_id) {
            "This review expired after 10 minutes. Choose Edit draft and review it again.".into()
        } else {
            "stale_context".into()
        }
    }

    /// Reservations made under the older settings are void; free their slots.
    /// An approval that is already starting fails on the digest instead.
    pub(super) fn settings_saved(&mut self, space: &str, mcp: bool) {
        self.void_reviews(space, |_| true);
        if let Some(b) = self.bots.get_mut(space) {
            b.cancel_proposals();
        }
        if !mcp {
            self.coordinators.remove(space);
            self.coordinator_ended(space, clock());
        } else if let Some(c) = self.coordinators.get_mut(space) {
            if let Some(allow) = c.allow.take() {
                allow::log_allow_end(space, allow.id, "settings_changed");
            }
            c.settings_changed();
        }
    }

    /// Drops an allowance that no longer fits this Space, settings or caller.
    pub(super) fn prune_allow(
        &mut self,
        app: &AppHandle,
        meta: &SpaceMeta,
        team: &Team,
        settings: &tyller_state::settings::Settings,
        root: &str,
        space: &str,
    ) {
        let Some(c) = self.coordinators.get_mut(space) else {
            return;
        };
        let ended = match c.allow.as_ref() {
            Some(allow) => allow
                .validate(app, meta, team, settings, root)
                .err()
                .map(|reason| (allow.id, reason)),
            None => None,
        };
        if let Some((id, reason)) = ended {
            c.allow = None;
            allow::log_allow_end(space, id, &reason);
        }
    }

    pub(super) fn prune_finished_reach(&mut self) {
        let Workers {
            tasks,
            finished_reach,
            ..
        } = self;
        finished_reach.retain(|id, _| tasks.contains_finished(id));
    }

    fn live_task_runs(&self, space: &str, task: u32) -> Vec<String> {
        let Some(task) = self.tasklists.task(space, task) else {
            return Vec::new();
        };
        task.runs
            .iter()
            .filter(|id| {
                self.live
                    .get(*id)
                    .is_some_and(|run| run.space == space && !run.hidden)
            })
            .cloned()
            .collect()
    }

    pub(super) fn coordinator_ended(&mut self, space: &str, now: u64) -> usize {
        let live_runs: Vec<String> = self
            .live
            .iter()
            .filter(|(_, run)| run.space == space && !run.hidden)
            .map(|(id, _)| id.clone())
            .collect();
        self.tasklists.coordinator_ended(space, &live_runs, now)
    }

    /// A proposal a person is reviewing or that is starting still counts.
    pub(super) fn follow_proposals(&mut self, space: &str, now: u64) {
        let open: Vec<u32> = self
            .coordinators
            .get(space)
            .filter(|c| c.live)
            .into_iter()
            .flat_map(|c| c.proposals.values())
            .chain(
                self.bots
                    .get(space)
                    .into_iter()
                    .flat_map(|b| b.proposals.values()),
            )
            .filter(|p| p.until > now)
            .filter_map(|p| p.member.as_ref().or(p.claimed_member.as_ref())?.task)
            .collect();
        self.tasklists.follow_proposals(space, &open, now);
    }

    pub(super) fn close_task_side_effects(&mut self, space: &str, task: u32, now: u64) {
        self.held
            .retain(|s| s.space_id != space || s.member.task != Some(task));
        if let Some(c) = self.coordinators.get_mut(space) {
            c.proposals
                .retain(|_, p| p.member.as_ref().and_then(|m| m.task) != Some(task));
        }
        if let Some(b) = self.bots.get_mut(space) {
            b.proposals
                .retain(|_, p| p.member.as_ref().and_then(|m| m.task) != Some(task));
        }
        let runs: Vec<String> = self
            .tasklists
            .task(space, task)
            .map(|t| t.runs.clone())
            .unwrap_or_default();
        for id in runs {
            if let Some(run) = self.live.get_mut(&id) {
                if run.space == space && run.report_state.as_deref() == Some("question") {
                    run.inbox.pending = None;
                    run.report_state = None;
                    run.updated_at = now;
                }
            }
        }
    }

    /// Quiets a task for its owner. Nothing about its worker changes.
    pub(super) fn snooze_task(
        &mut self,
        view: &HostView,
        task: (u32, u64),
        until: Option<u64>,
        now: u64,
    ) -> Result<(), String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        let space = view.scope.space_id.as_str();
        self.tasklists.snooze(space, task, until, now)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn set_task_status(
        &mut self,
        view: &HostView,
        task: u32,
        revision: u64,
        status: task_list::Status,
        stop_worker: bool,
        now: u64,
        mut stop: impl FnMut(&Live) -> Result<(), String>,
    ) -> Result<(), String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        let space = view.scope.space_id.as_str();
        self.tasklists.recall(space, task)?;
        let current = self
            .tasklists
            .task(space, task)
            .cloned()
            .ok_or("not_found")?;
        if current.revision != revision {
            return Err("stale_context".into());
        }
        let live_runs = if status == task_list::Status::Canceled {
            self.live_task_runs(space, task)
        } else {
            Vec::new()
        };
        let to_stop: Vec<String> = live_runs
            .into_iter()
            .filter(|id| {
                // A free worker stays for the next task.
                self.live
                    .get(id)
                    .is_some_and(|run| !(run.taken_over || run.manual || run.is_free()))
            })
            .collect();
        if !to_stop.is_empty() {
            if !stop_worker {
                return Err("worker_running".into());
            }
            if !view.permissions.allows(Permission::Stop) {
                return Err("permission denied".into());
            }
        }
        let before = self.tasklists.list_and_dirty(space);
        let update = self
            .tasklists
            .update_person(
                space,
                task,
                revision,
                task_list::Change {
                    status: Some(status),
                    ..Default::default()
                },
                now,
            )
            .map_err(tasks::error_code)?;
        if status == task_list::Status::Canceled && stop_worker {
            for id in to_stop {
                let stopped = match self.live.get(&id) {
                    Some(run) => stop(run),
                    None => Ok(()),
                };
                if let Err(error) = stopped {
                    if let Some((list, dirty)) = before.clone() {
                        self.tasklists.restore(space, list, dirty);
                    }
                    return Err(error);
                }
                let pty = self.live.get(&id).map(|run| run.pty).unwrap_or(0);
                let _ = self.registry.record_exit(view, &id, &pty.to_string());
                self.leave(&id, Some(tasks::STOPPED_BY_PERSON));
            }
            self.stop_parts(view, task, tasks::STOPPED_BY_PERSON, &mut stop);
        }
        if update.changed && status.is_closed() {
            self.close_task_side_effects(space, task, now);
        }
        Ok(())
    }

    pub(in super::super) fn end_allow(
        &mut self,
        space: &str,
        permissions: Permissions,
    ) -> Result<(), String> {
        if !allow::may_end_allow(permissions) {
            return Err("permission denied".into());
        }
        if let Some(c) = self.coordinators.get_mut(space) {
            if let Some(allow) = c.allow.take() {
                allow::log_allow_end(space, allow.id, "ended");
            }
        }
        Ok(())
    }

    pub(in super::super) fn unbind(
        &mut self,
        space: &str,
        manage: bool,
        mcp: bool,
    ) -> Result<(), String> {
        if !manage {
            return Err("permission denied".into());
        }
        if let Some(b) = self.bots.get_mut(space) {
            b.cancel_proposals();
        }
        if !mcp {
            return Err("MCP disabled".into());
        }
        self.coordinators.remove(space);
        self.coordinator_ended(space, clock());
        Ok(())
    }

    pub(in super::super) fn run_for_pty(&self, space_id: &str, pty: u32) -> Option<String> {
        self.live
            .iter()
            .find(|(_, run)| run.space == space_id && run.pty == pty)
            .map(|(id, _)| id.clone())
            // Its last tokens may be read only after it has exited.
            .or_else(|| {
                let past = self
                    .exited
                    .iter()
                    .find(|p| p.space == space_id && p.pty == pty)?;
                Some(past.run.clone())
            })
    }

    pub(in super::super) fn run_name(&self, run: &str) -> Option<String> {
        let past = || self.exited.iter().find(|p| p.run == run).map(|p| &p.name);
        self.live
            .get(run)
            .map(|r| &r.name)
            .or_else(past)
            .filter(|name| !name.is_empty())
            .cloned()
    }

    /// The added account the run was started with.
    pub(in super::super) fn run_account(&self, run: &str) -> Option<String> {
        let past = || self.exited.iter().find(|p| p.run == run).map(|p| &p.talk);
        let talk = self.live.get(run).map(|r| &r.talk).or_else(past)?;
        talk.account().map(|account| account.reference.clone())
    }

    /// What still runs with an added account: its Space and its name.
    pub(in super::super) fn account_users(&self, account: &str) -> Vec<(String, String)> {
        let uses = |talk: &continuation::Talk| {
            talk.account().is_some_and(|a| a.reference == account) && !talk.ended()
        };
        let runs = self.live.values().filter(|run| uses(&run.talk));
        let runs = runs.map(|run| (run.space.clone(), run.name.clone()));
        let coordinators = self.coordinators.iter().filter(|(_, c)| uses(&c.talk));
        runs.chain(coordinators.map(|(space, c)| (space.clone(), c.name.clone())))
            .collect()
    }

    /// The folder the run works in, which can be its own worktree.
    pub(in super::super) fn run_folder(&self, run: &str) -> Option<String> {
        let past = || self.exited.iter().find(|p| p.run == run).map(|p| &p.talk);
        let talk = self.live.get(run).map(|r| &r.talk).or_else(past)?;
        let folder = talk.folder();
        (!folder.is_empty()).then(|| folder.to_owned())
    }

    pub(super) fn take_over(
        &mut self,
        view: &HostView,
        run_id: &str,
        revision: u64,
    ) -> Result<(), String> {
        let run = self
            .live
            .get_mut(run_id)
            .filter(|r| r.space == view.scope.space_id && !r.manual && r.revision == revision)
            .ok_or("stale_context")?;
        let changed = self
            .registry
            .takeover(view, run_id, revision)
            .map_err(failure)?;
        run.manual = true;
        run.wait = None;
        run.taken_over = true;
        run.reach_tools = false;
        run.reach_since = clock();
        run.paste_state = None;
        run.talk.lose();
        run.revision = changed.worker_revision;
        run.answered();
        run.inbox.withdraw_all();
        Ok(())
    }

    pub(super) fn return_run(
        &mut self,
        view: &HostView,
        run_id: &str,
        revision: u64,
    ) -> Result<(), String> {
        self.live
            .get(run_id)
            .filter(|r| r.space == view.scope.space_id && r.revision == revision)
            .filter(|r| self.returnable(run_id, r, view.activation_epoch))
            .ok_or("stale_context")?;
        // A completion the coordinator prepared before the takeover is stale too.
        let seq = self.report_seq.checked_add(1).ok_or("revision_overflow")?;
        let revision = self
            .registry
            .give_back(view, run_id, revision)
            .map_err(failure)?;
        self.report_seq = seq;
        let run = self.live.get_mut(run_id).ok_or("stale_context")?;
        run.manual = false;
        run.revision = revision;
        run.task_revision = seq;
        Ok(())
    }
}
