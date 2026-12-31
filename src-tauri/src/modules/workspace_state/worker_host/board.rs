//! The board across Spaces: the tasks of one Space with why they need the
//! person, and the tasks the person adds. Reading it never opens the Space.

use super::super::coordinator_bot::{
    self,
    delegation::{chat_state, Activity},
};
use super::super::task_list::{one_line, SetBy, Status, Task as ListTask, REVIEW_NOTE};
use super::*;

mod cleanup;
mod transfer;

const MAX_PROGRESS: usize = 160;

/// Orders the replies of one Tyller run. Each is made under the workspace lock,
/// so a higher number never shows an older state.
fn next_generation() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    GENERATION.fetch_add(1, Ordering::Relaxed) + 1
}

/// What the board gets for a Space with orchestration off.
pub(super) fn off(meta: &SpaceMeta) -> Value {
    json!({
        "enabled": false,
        "generation": next_generation(),
        "activationEpoch": meta.orchestration.unwrap_or_default().activation_epoch,
        "canAdd": false,
        "canSetStatus": false,
        "tasks": [],
    })
}

/// Detail and actions of a Space of another window are only there.
pub(super) fn add_window(reply: &mut Value, caller: &Caller, meta: &SpaceMeta) {
    if let Some(window) = caller.elsewhere(meta) {
        reply["window"] = json!(window);
    }
}

/// The actions of the board and of older closed tasks, already admitted for this Space.
pub(super) fn respond(
    admission: &Admission<'_>,
    host: &mut Workers,
    local_root: bool,
) -> Result<Value, String> {
    let view = &admission.view;
    match &admission.req.action {
        Action::Board => {
            let mut reply = host.board(view, local_root)?;
            add_window(&mut reply, admission.caller, admission.meta);
            Ok(reply)
        }
        Action::ClosedTasks { before } => host.closed_tasks(view, *before),
        Action::ExportTasks {
            before,
            closed_until,
        } => host.export_tasks(view, *before, *closed_until),
        Action::ImportTasks { rows, apply } => host.import_tasks(view, rows, *apply),
        Action::PreviewCleanup { age } => host.preview_cleanup(view, *age),
        Action::ApplyCleanup { until, digest } => host.apply_cleanup(view, *until, digest),
        Action::SetCleanup { on } => host.set_cleanup(view, *on),
        Action::AddTask {
            request_id,
            title,
            note,
        } => host.add_task(view, request_id, title, note),
        _ => Err("invalid_request".into()),
    }
}

fn put(row: &mut Value, key: &str, value: Option<impl serde::Serialize>) {
    if let Some(value) = value {
        row[key] = json!(value);
    }
}

fn progress(report: Option<&String>) -> Option<String> {
    let line = one_line(report?, MAX_PROGRESS);
    (!line.is_empty()).then_some(line)
}

impl Workers {
    /// The board makes its own rows, so the panel's are not built for it.
    pub(super) fn first_reply(&self, view: &HostView, action: &Action) -> Value {
        if action.of_board() {
            Value::Null
        } else {
            self.snapshot(view)
        }
    }

    pub(super) fn board(&self, view: &HostView, local_root: bool) -> Result<Value, String> {
        let space = view.scope.space_id.as_str();
        if self.tasklists.is_blocked(space) {
            return Err("unavailable".into());
        }
        let mut rows = self.task_rows(view, clock());
        let mut counted = std::collections::HashSet::new();
        for (row, task) in rows.iter_mut().zip(self.tasklists.tasks(space)) {
            let attention = match row["reason"].as_str() {
                Some(reason) => Some(reason.to_owned()),
                None => self.attention(task, space).map(str::to_owned),
            };
            let evidence = row["reason"]
                .as_str()
                .and_then(|reason| self.evidence(task, reason, view));
            put(row, "evidence", evidence);
            put(row, "attention", attention);
            // A card shows the phases only.
            let fields = row.as_object_mut();
            fields.map(|row| ["plan", "summary"].map(|key| row.remove(key)));
            let branch = row["checkout"]["branch"].as_str().map(str::to_owned);
            put(row, "branch", branch);
            // A refused replacement start is an attempt, not the current worker.
            let Some(latest) = task.current_run() else {
                continue;
            };
            // Like run_task, credit a shared ID to the first task only. Keep
            // the newest run as history even if an older one still works.
            let before = counted.len();
            let mut latest_active = false;
            for id in &task.runs {
                if self.live.get(id).is_some_and(|run| {
                    run.space == space
                        && run.epoch == view.activation_epoch
                        && !run.hidden
                        && !run.manual
                        && !run.taken_over
                        && !run.complete
                        && !run.has_reported()
                        && !run.talk.ended()
                }) && counted.insert(id)
                {
                    latest_active |= id == latest;
                }
            }
            row["activeRuns"] = json!(counted.len() - before);
            if let Some((agent, run)) = self.worker_of(latest, space, latest_active) {
                row["agent"] = agent;
                row["run"] = run;
            }
        }
        let assign = view.permissions.allows(Permission::Assign);
        let mut reply = json!({
            "enabled": true,
            "generation": next_generation(),
            "activationEpoch": view.activation_epoch,
            "closedMore": self.tasklists.has_older(space),
            "canAdd": local_root && assign,
            "canSetStatus": assign,
            "coordinator": self.coordinator_state(space, view.activation_epoch),
            "tasks": rows,
        });
        self.put_cleanup(&mut reply, space);
        Ok(reply)
    }

    /// Closed tasks that are no longer in the list, with the fields of a list row.
    pub(super) fn closed_tasks(
        &self,
        view: &HostView,
        before: Option<u32>,
    ) -> Result<Value, String> {
        let space = view.scope.space_id.as_str();
        if self.tasklists.is_blocked(space) {
            return Err("unavailable".into());
        }
        let (tasks, next) = self.tasklists.older(space, before)?;
        let now = clock();
        let rows: Vec<Value> = tasks.iter().map(|t| self.task_row(view, t, now)).collect();
        let mut reply = json!({ "closed": rows });
        put(&mut reply, "closedNext", next);
        Ok(reply)
    }

    /// Which question, proposals or stop requests a task waits on, written as
    /// `evidenceOf` in TaskSuggestions.tsx does, so one dismissal counts in both
    /// views. Like the panel, it names a request only to who may decide it.
    fn evidence(&self, task: &ListTask, reason: &str, view: &HostView) -> Option<String> {
        let space = view.scope.space_id.as_str();
        let now = clock();
        let terminal = self.coordinators.get(space).filter(|c| c.live);
        let mut ids: Vec<String> = match reason {
            "question" => task
                .runs
                .iter()
                .filter_map(|id| Some((id, self.live.get(id)?)))
                .filter(|(_, run)| run.space == space && !run.hidden)
                .filter(|(_, run)| {
                    run_status(run) == "question" && !run.to_coordinator(self.directed(run))
                })
                .map(|(id, run)| format!("{id}:{}", run.question_revision()))
                .collect(),
            "approval"
                if view.permissions.allows(Permission::Assign)
                    && view.permissions.allows(Permission::Approve) =>
            {
                let open = |board: &delegation::Board| -> Vec<(String, Option<u32>)> {
                    let proposals = board.proposals.iter().filter(|(_, p)| p.until > now);
                    proposals
                        .filter_map(|(id, p)| Some((id.clone(), p.member.as_ref()?.task)))
                        .collect()
                };
                // The panel lists the proposals of one owner at a time, the chat first.
                let chat = self.chat_board(space, view.activation_epoch).map(open);
                chat.filter(|found| !found.is_empty())
                    .or_else(|| terminal.map(|c| open(&c.board)))
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(_, of)| *of == Some(task.id))
                    .map(|(id, _)| id)
                    .collect()
            }
            "stop" if view.permissions.allows(Permission::Stop) => terminal
                .into_iter()
                .flat_map(|c| c.stops.iter().map(move |stop| (c.pty, stop)))
                .filter(|(pty, (_, stop))| {
                    stop.until > now
                        && task.runs.contains(&stop.run)
                        && self
                            .live
                            .get(&stop.run)
                            .is_some_and(|run| stop.matches(run, &view.scope.session_id, *pty))
                })
                .map(|(_, (id, _))| id.clone())
                .collect(),
            _ => return None,
        };
        ids.sort();
        Some(ids.join(","))
    }

    /// Who works, or last worked, on a run of this Space, and how far it is.
    fn worker_of(&self, id: &str, space: &str, active: bool) -> Option<(Value, Value)> {
        if let Some(run) = self.live.get(id) {
            if run.hidden || run.space != space {
                return None;
            }
            let mut agent = json!({"name": run.name, "provider": run.provider});
            put(&mut agent, "account", run.talk.account().map(|a| &a.label));
            put(&mut agent, "model", run.model.as_ref());
            put(&mut agent, "role", run.role.as_ref());
            put(
                &mut agent,
                "coordinator",
                self.directed(run).then_some(true),
            );
            let mut row = json!({"active": active, "startedAt": run.started_at});
            let reported = Some(run.hands.reported_at).filter(|at| *at > 0);
            put(&mut row, "reportedAt", reported);
            put(&mut row, "progress", progress(run.report.as_ref()));
            put(&mut row, "quietSince", run.quiet_since());
            return Some((agent, row));
        }
        let ended = self.ended_run(id, space)?;
        let mut agent = json!({"name": ended.tab_name, "provider": ended.provider});
        put(&mut agent, "account", ended.account.as_ref());
        put(&mut agent, "model", ended.model.as_ref());
        put(&mut agent, "role", ended.role.as_ref());
        let mut row =
            json!({"active": false, "startedAt": ended.started_at, "endedAt": ended.ended_at});
        put(&mut row, "progress", progress(ended.report.as_ref()));
        Some((agent, row))
    }

    fn ended_run(&self, id: &str, space: &str) -> Option<&tasks::Task> {
        self.tasks.finished(space).iter().find(|t| t.task_id == id)
    }

    /// What only the board shows of a Space besides its tasks.
    pub(super) fn board_state(&self, space: &str, epoch: u64) -> Value {
        json!([
            self.coordinator_state(space, epoch),
            self.tasklists.is_unsaved(space),
            self.tasklists.has_older(space),
            self.tasklists.cleanup_state(space),
        ])
    }

    /// What the Coordinator of a Space does, also when it has no task.
    fn coordinator_state(&self, space: &str, epoch: u64) -> Value {
        let chat = chat_state(space, epoch);
        let activity = chat.map_or(Activity::Idle, |chat| chat.activity);
        let now = clock();
        let asks = || {
            self.chat_board(space, epoch).is_some_and(|b| {
                let mut open = b.proposals.values();
                open.any(|p| p.until > now && p.member.is_some())
            }) || {
                let mut tasks = self.tasklists.tasks(space).iter();
                tasks.any(|t| t.pending() && t.snoozed(now).is_none())
            }
        };
        let waits = coordinator_bot::pending_actions(space, epoch) > 0
            || !matches!(activity, Activity::Working | Activity::Queued) && asks();
        let shown = if waits { Activity::Waiting } else { activity };
        let mut state = json!({ "state": shown });
        if let Some(chat) = chat {
            put(
                &mut state,
                "since",
                chat.since.filter(|_| shown == activity),
            );
            put(&mut state, "queued", Some(chat.queued).filter(|n| *n > 0));
        }
        if let Some(c) = self.coordinators.get(space).filter(|c| c.live) {
            state["terminal"] = json!({"name": c.name});
            put(&mut state["terminal"], "provider", c.provider.as_ref());
        }
        state
    }

    /// What the board says about a task without an open request. Only `asked` is
    /// for the person.
    fn attention(&self, task: &ListTask, space: &str) -> Option<&'static str> {
        let newest = task.current_run();
        let run = newest
            .and_then(|id| self.live.get(id))
            .filter(|run| run.space == space && !run.hidden);
        let by_host = task.set_by == SetBy::Tyller;
        match task.status {
            Status::Done | Status::Canceled => return None,
            _ if task.snoozed(clock()).is_some() => return None,
            // Someone asks the person on purpose; the host only says that a
            // worker needs a look, so what became of the worker says more.
            Status::NeedsYou if !by_host || task.pending() => return Some("asked"),
            // The Coordinator goes on by itself, or the owner is asked.
            Status::Waiting if by_host && task.note == task_list::LOST_NOTE => return None,
            Status::Waiting if by_host && task.note == REVIEW_NOTE => return Some("review"),
            Status::NeedsYou | Status::Waiting => {
                let state = match run {
                    Some(run) => Some(run_status(run)),
                    None => newest
                        .and_then(|id| self.ended_run(id, space))
                        .map(|ended| ended.state.as_str()),
                };
                let reported = newest.is_some() && task.reported_run.as_ref() == newest;
                return match state {
                    Some("failed") => Some("failed"),
                    Some("stopped") => Some("stopped"),
                    Some("complete") => Some("review"),
                    Some("done") if reported => Some("review"),
                    // A progress report alone is no result.
                    Some("done" | "ended" | "unknown") => Some("exited"),
                    _ if task.status == Status::NeedsYou => Some("asked"),
                    _ if run.is_some() => run?.quiet_since().map(|_| "quiet"),
                    _ => None,
                };
            }
            Status::Planned | Status::InProgress => {}
        }
        run?.quiet_since().map(|_| "quiet")
    }

    pub(super) fn add_task(
        &mut self,
        view: &HostView,
        request_id: &str,
        title: &str,
        note: &str,
    ) -> Result<Value, String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        if !crate::modules::control::valid_request_id(request_id) {
            return Err("invalid_params".into());
        }
        let added = self.tasklists.person_create(
            &view.scope.space_id,
            view.activation_epoch,
            request_id,
            title.trim(),
            note.trim(),
            clock(),
        )?;
        // Only a Space with a local folder gets here.
        let mut reply = self.board(view, true)?;
        reply["added"] = json!(added);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
