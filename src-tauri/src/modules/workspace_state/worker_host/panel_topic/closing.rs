//! Closes the tabs of workers. Every tab the host closes by itself goes through
//! here: the one of a worker that was stopped after its report, and the ones of
//! the workers whose task is closed.

use super::*;
use delegation::parts::wake::QUIET_MS;
use std::collections::HashSet;

/// A tab the host closes, and why.
#[derive(Debug, PartialEq)]
pub(in super::super) struct Closing {
    pub tab: u32,
    pub run: String,
    pub why: &'static str,
}

/// This tab shows only that worker's terminal, still in its Space.
pub(in super::super) fn only_worker(
    model: &Workspace,
    space: &str,
    (tab, pane, pty): (u32, u32, u32),
) -> bool {
    terminal_leaf(model, tab, pane).is_some_and(|(terminal, meta)| {
        let alone = matches!(
            terminal.tree,
            tyller_state::workspace::PaneNode::Leaf { .. }
        );
        alone
            && !terminal.private
            && meta.id == space
            && continuation::shows(&terminal.tree, pane, pty)
    })
}

/// The last tab of a Space cannot close.
fn may_close(model: &Workspace, space: &str, place: (u32, u32, u32)) -> bool {
    only_worker(model, space, place)
        && model
            .space_for_tab(place.0)
            .is_some_and(|s| s.tabs.len() > 1)
}

fn earliest(a: Option<u64>, b: u64) -> Option<u64> {
    Some(a.map_or(b, |a| a.min(b)))
}

impl Live {
    /// Its tab may close with its task: the Coordinator started it, it has said
    /// what it found, and no person has a hand in it.
    fn goes_with_task(&self) -> bool {
        self.goes_alone()
            && !self.hidden
            && (self.complete || self.has_reported())
            && self.inbox.pending.is_none()
            && !self.hands.asks
    }

    /// Nobody but the Coordinator used this worker since its last report.
    pub(in super::super) fn goes_alone(&self) -> bool {
        self.coordinator.is_some()
            && !self.manual
            && !self.taken_over
            && self.hands.typed_at <= self.hands.reported_at
    }
}

impl Workers {
    /// Why the work of this run is over and since when. `None` while a task of
    /// it, a part of one or a task that one is a part of is open, and while more
    /// work for this worker waits.
    fn work_over(&self, space: &str, run: &str, now: u64) -> Option<(&'static str, u64)> {
        let tasks = self.tasklists.tasks(space);
        let mut over = None;
        for own in tasks.iter().filter(|t| t.runs.iter().any(|r| r == run)) {
            if task_list::open_parts(tasks, own.id).next().is_some()
                || self.more_work(space, run, own.id, now)
            {
                return None;
            }
            let mut since = over.map_or(0, |(_, since)| since);
            let mut next = Some(own);
            while let Some(task) = next {
                if !task.status.is_closed() || task.proposed {
                    return None;
                }
                since = since.max(task.updated_at);
                let parent = task.split_from().filter(|parent| *parent < task.id);
                next = parent.and_then(|id| tasks.iter().find(|t| t.id == id));
            }
            let why = match own.status {
                task_list::Status::Canceled => "its task was canceled",
                _ => "its task is done",
            };
            over = Some((why, since));
        }
        over
    }

    /// Somebody already asked for this worker or this task again.
    fn more_work(&self, space: &str, run: &str, task: u32, now: u64) -> bool {
        let terminal = self.coordinators.get(space).map(|c| &c.board);
        let boards = self.bots.get(space).into_iter().chain(terminal);
        let mut members = boards.flat_map(|b| b.waiting(now, ""));
        members.any(|m| m.origin.as_deref() == Some(run) || m.task == Some(task))
            || self.tickets.values().any(|t| {
                t.space == space
                    && matches!(t.state, TicketState::Pending | TicketState::InFlight)
                    && (t.seats.iter().any(|s| s.as_deref() == Some(run))
                        || t.placements
                            .iter()
                            .any(|p| p.summary("review").task == Some(task)))
            })
    }

    /// Ends the workers whose work is over and marks their tabs. Two quiet
    /// minutes come first: the Coordinator can give an idle worker its next task,
    /// and a task can be opened again. `rests` tells when a worker last did
    /// something, `saving` whether a file is being written, which can still fail.
    /// Returns when to look again.
    pub(in super::super) fn end_finished(
        &mut self,
        model: &Workspace,
        boot: &str,
        now: u64,
        saving: bool,
        rests: impl Fn(&mut Live) -> u64,
        mut stop: impl FnMut(&Live) -> Result<(), String>,
    ) -> Option<u64> {
        let mut again = None;
        // Without its report on disk a tab stays. Asked once: each worker that
        // ends here has something new to save, but its report is there already.
        let saved = |space: &&String| {
            !saving
                && self.tasks.is_saved(space.as_str())
                && self.tasklists.is_saved(space.as_str())
        };
        let on: HashSet<String> = self.panels.keys().cloned().collect();
        let saved: HashSet<String> = on.iter().filter(saved).cloned().collect();
        let mut due = |space: &str, since: u64| {
            let at = since.saturating_add(QUIET_MS);
            let next = match saved.contains(space) {
                true => at,
                false => at.max(now + SAVE_RETRY_MS),
            };
            if next > now {
                again = earliest(again, next);
            }
            next <= now
        };

        let ended: Vec<_> = self
            .tasks
            .ended_tabs()
            .iter()
            .map(|e| e.run.clone())
            .collect();
        for id in ended {
            let ended = self.tasks.ended_tabs().iter().find(|e| e.run == id);
            let Some(e) = ended.filter(|e| {
                e.with_task && on.contains(&e.space) && may_close(model, &e.space, e.place())
            }) else {
                continue;
            };
            if let Some((why, since)) = self.work_over(&e.space, &id, now) {
                if due(&e.space, since.max(e.at)) {
                    self.tasks.close_tab(&id, why);
                }
            }
        }

        let live: Vec<String> = self.live.keys().cloned().collect();
        for id in live {
            let run = &self.live[&id];
            let space = run.space.clone();
            let place = (run.tab, run.pane, run.pty);
            if !on.contains(&space) || !run.goes_with_task() || !may_close(model, &space, place) {
                continue;
            }
            let Some((why, since)) = self.work_over(&space, &id, now) else {
                continue;
            };
            let Some(run) = self.live.get_mut(&id) else {
                continue;
            };
            let since = since.max(run.updated_at).max(rests(run));
            // `rests` has read the keyboard again.
            if !run.goes_with_task() || !due(&space, since) {
                continue;
            }
            let Ok(scope) = SpaceScope::new(boot, &space, "host") else {
                continue;
            };
            if stop(&self.live[&id]).is_err() {
                continue;
            }
            let view = HostView {
                scope: &scope,
                enabled: true,
                activation_epoch: self.live[&id].epoch,
                permissions: Permissions::none(),
                now_ms: now,
            };
            let _ = self.registry.record_exit(&view, &id, &place.2.to_string());
            self.retire(&id);
            self.tasks.close_tab(&id, why);
        }
        again
    }
}

/// Looks after every change, before the marked tabs are closed.
pub(super) fn end_finished(app: &AppHandle, host: &mut Workers, s: &Session) -> Option<u64> {
    let ptys = app.state::<PtyState>();
    let rests = |run: &mut Live| {
        run.look(&ptys);
        if run.hands.turn_over() {
            return run.hands.over_since();
        }
        let target = ptys.pane_target(run.pane, Some(run.pty));
        target.and_then(|t| t.link.last_output()).unwrap_or(0)
    };
    let stop = |run: &Live| crate::modules::pty::worker::stop(app, &ptys, run.pty);
    let boot = s.stamp.boot_id.as_str();
    host.end_finished(&s.model, boot, clock(), tasks::is_saving(), rests, stop)
}

pub(super) fn close_ended(
    app: &AppHandle,
    s: &mut Session,
    tabs: Vec<Closing>,
) -> Result<(), String> {
    if tabs.is_empty() {
        return Ok(());
    }
    let before = view_bytes(&s.model);
    let spaces = close_tabs(&mut s.model, tabs);
    if s.commit_publish(&app.state::<StateStream>(), &spaces, &before)? {
        app.state::<WorkspaceService>().changed(s);
    }
    Ok(())
}

/// A tab that is the last of its Space stays.
pub(super) fn close_tabs(model: &mut Workspace, tabs: Vec<Closing>) -> Vec<String> {
    // The processes are gone already: nothing is left to confirm.
    let policy = ClosePolicy {
        confirm_running_terminal: false,
    };
    let mut spaces = Vec::new();
    for Closing { tab, run, why } in tabs {
        let closed = model
            .close_plan(CloseTarget::Tab { tab_id: tab }, policy, |_| false)
            .and_then(|plan| model.apply_close(plan, policy, |_| false));
        if let Ok(closed) = closed {
            log::info!("workers: closed tab={tab} run={run}: {why}");
            spaces.extend(closed.affected_space_ids);
        }
    }
    spaces
}

#[cfg(test)]
mod tests;
