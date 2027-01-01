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

/// The tab, leaf and terminal of a pane in this Space, when it is a whole tab.
fn find_pane(model: &Workspace, space: &str, pane: &str) -> Option<(u32, u32, Option<u32>)> {
    use tyller_state::workspace::PaneNode;
    let space = model.spaces().iter().find(|s| s.meta.id == space)?;
    space.tabs.iter().find_map(|tab| match &tab.kind {
        TabKind::Terminal(terminal) if !terminal.private => match &terminal.tree {
            PaneNode::Leaf {
                id,
                pane_id,
                pty_id,
                ..
            } => (pane_id.as_ref()?.as_str() == pane).then_some((tab.id, *id, *pty_id)),
            PaneNode::Split { .. } => None,
        },
        _ => None,
    })
}

/// The durable id of the pane of a worker that has its tab to itself.
fn durable(model: &Workspace, space: &str, place: (u32, u32, u32)) -> Option<String> {
    if !only_worker(model, space, place) {
        return None;
    }
    let (terminal, _) = terminal_leaf(model, place.0, place.1)?;
    terminal.tree.pane_id().map(|id| id.as_str().to_owned())
}

/// What is asked of the terminals of workers.
pub(in super::super) trait Terminals {
    /// Reads the keyboard of a worker again.
    fn look(&self, run: &mut Live);
    /// When a worker last did something.
    fn rests(&self, run: &Live) -> u64;
    /// Whether a person typed since this start.
    fn typed(&self, pty: u32) -> bool;
    fn output(&self, pane: u32, pty: u32) -> u64;
    fn stop(&mut self, pty: u32) -> Result<(), String>;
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
    /// and a task can be opened again. `saving`: a file is being written, which can
    /// still fail. Returns when to look again.
    pub(in super::super) fn end_finished(
        &mut self,
        model: &Workspace,
        boot: &str,
        now: u64,
        saving: bool,
        terminals: &mut impl Terminals,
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

        let restored = self.mark_tabs(model, &on, terminals);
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
            let since = since.max(run.updated_at).max(terminals.rests(run));
            if !due(&space, since) {
                continue;
            }
            let Ok(scope) = SpaceScope::new(boot, &space, "host") else {
                continue;
            };
            if terminals.stop(place.2).is_err() {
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

        for (id, space, pane, at) in restored {
            let Some((tab, leaf, pty)) = find_pane(model, &space, &pane) else {
                continue;
            };
            let Some((why, since)) = self.work_over(&space, &id, now) else {
                continue;
            };
            let last = model.space_for_tab(tab).is_none_or(|s| s.tabs.len() < 2);
            let output = pty.map_or(0, |pty| terminals.output(leaf, pty));
            if last || !due(&space, since.max(at).max(output)) {
                continue;
            }
            // A shell that did not open again since the start has nothing to end.
            if pty.is_some_and(|pty| terminals.stop(pty).is_err()) {
                continue;
            }
            self.tasks.mark_tab(&space, &id, None);
            let closing = Closing { tab, run: id, why };
            self.tasks.tabs.due.push(closing);
        }
        again
    }

    /// Keeps on disk which tabs may close with their task, so that this is known
    /// after a restart. Returns the ones an earlier start left, with when they
    /// were read.
    fn mark_tabs(
        &mut self,
        model: &Workspace,
        on: &HashSet<String>,
        terminals: &impl Terminals,
    ) -> Vec<(String, String, String, u64)> {
        let mut marks = Vec::new();
        for (id, run) in self.live.iter_mut().filter(|(_, r)| on.contains(&r.space)) {
            terminals.look(run);
            let place = (run.tab, run.pane, run.pty);
            let own = run.goes_with_task();
            let pane = own.then(|| durable(model, &run.space, place)).flatten();
            marks.push((run.space.clone(), id.clone(), pane));
        }
        for e in self
            .tasks
            .ended_tabs()
            .iter()
            .filter(|e| on.contains(&e.space))
        {
            let pane = e.with_task.then(|| durable(model, &e.space, e.place()));
            marks.push((e.space.clone(), e.run.clone(), pane.flatten()));
        }
        let known: HashSet<String> = marks.iter().map(|(_, id, _)| id.clone()).collect();
        let mut restored = Vec::new();
        for (id, tab) in &self.tasks.tabs.by_run {
            if known.contains(id) || !on.contains(&tab.space) {
                continue;
            }
            let found = find_pane(model, &tab.space, &tab.pane);
            let free = found.is_some_and(|(tab, _, pty)| {
                !self.live.values().any(|r| r.tab == tab)
                    && !pty.is_some_and(|pty| terminals.typed(pty))
            });
            match tab.restored.filter(|_| free) {
                Some(at) => restored.push((id.clone(), tab.space.clone(), tab.pane.clone(), at)),
                None => marks.push((tab.space.clone(), id.clone(), None)),
            }
        }
        for (space, id, pane) in marks {
            self.tasks.mark_tab(&space, &id, pane);
        }
        restored
    }
}

struct Ptys<'a>(&'a AppHandle, tauri::State<'a, PtyState>);

impl Terminals for Ptys<'_> {
    fn look(&self, run: &mut Live) {
        run.look(&self.1);
    }
    fn rests(&self, run: &Live) -> u64 {
        match run.hands.turn_over() {
            true => run.hands.over_since(),
            false => self.output(run.pane, run.pty),
        }
    }
    fn typed(&self, pty: u32) -> bool {
        let session = self.1.session_handle(pty);
        session.is_some_and(|s| s.typed_at() > 0)
    }
    fn output(&self, pane: u32, pty: u32) -> u64 {
        let target = self.1.pane_target(pane, Some(pty));
        target.and_then(|t| t.link.last_output()).unwrap_or(0)
    }
    fn stop(&mut self, pty: u32) -> Result<(), String> {
        crate::modules::pty::worker::stop(self.0, &self.1, pty)
    }
}

/// Looks after every change, before the marked tabs are closed.
pub(super) fn end_finished(app: &AppHandle, host: &mut Workers, s: &Session) -> Option<u64> {
    let mut ptys = Ptys(app, app.state::<PtyState>());
    let boot = s.stamp.boot_id.as_str();
    let again = host.end_finished(&s.model, boot, clock(), tasks::is_saving(), &mut ptys);
    watch_typing(app, host, &s.model);
    again
}

/// Typing changes nothing else that would wake the host, and a restart forgets
/// it: a tab that a person types in loses its mark at once.
fn watch_typing(app: &AppHandle, host: &mut Workers, model: &Workspace) {
    let ptys = app.state::<PtyState>();
    let tabs = &mut host.tasks.tabs;
    for (id, tab) in &tabs.by_run {
        let pty = find_pane(model, &tab.space, &tab.pane).and_then(|(_, _, pty)| pty);
        let Some((pty, session)) = pty.and_then(|pty| Some((pty, ptys.session_handle(pty)?)))
        else {
            continue;
        };
        if !tabs.watched.insert(id.clone()) {
            continue;
        }
        let (app, id) = (app.clone(), id.clone());
        let (mut touched, before) = (session.touched(), session.typed_at());
        drop(session);
        tauri::async_runtime::spawn(async move {
            while touched.changed().await.is_ok() {
                // The time is noted just after the touch.
                tokio::time::sleep(Duration::from_millis(100)).await;
                let session = app.state::<PtyState>().session_handle(pty);
                if session.is_none_or(|s| s.typed_at() > before) {
                    break;
                }
            }
            let _ = fs::blocking(move || {
                if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
                    host.tasks.tabs.watched.remove(&id);
                }
                sync(&app, None);
                Ok(())
            })
            .await;
        });
    }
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
