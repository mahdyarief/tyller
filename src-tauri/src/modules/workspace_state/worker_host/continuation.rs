//! A follow-up that continues the agent conversation of an earlier worker.
//!
//! Approving one claims the conversation, ends the old process, waits until it
//! is gone and only then starts the new run. A claim is never given back, so a
//! conversation has at most one live process; after any failure the next
//! follow-up is a new conversation.
use super::super::worker_request::{Member, WORKER_SCOPE};
use super::delegation::Coordinator;
use super::*;
use crate::modules::agent_adapters::Launch;
use crate::modules::agent_tasks::MAX_TAB_NAME_BYTES;
use crate::modules::pty::worker::Ended;
use crate::modules::{agent_command, agent_resume};
use tyller_control_protocol::hook::{AgentEvent, HookKind};
use tyller_state::settings::Settings;
use tyller_state::workspace::PaneNode;

#[cfg(test)]
mod idle_tests;
mod retry;
mod reviewed;
mod talk;

pub(super) use reviewed::*;
pub(super) use talk::*;

/// Exited workers a coordinator can still name, over all Spaces.
const MAX_EXITED: usize = 8;
/// An agent may need a moment to save its session after the hangup.
pub(super) const END_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
pub(super) const STILL_RUNNING: &str =
    "The old worker's process did not end, so its follow-up was not \
    started. Review the task again to start it as a new conversation.";

const CANNOT: &str = "this agent, or its command in Settings, cannot continue a conversation";
const NOT_KNOWN: &str = "the old worker's session is not known: its hooks are off, it changed \
    session, or it was already continued or taken over";
const BUSY: &str = "the old worker is still busy";
const OTHER_FOLDER: &str = "the old worker ran in another folder";
const OPEN_ELSEWHERE: &str = "the session is open in another tab";
const IN_USE: &str =
    "a person typed in the old worker's tab after its report, so it was left alone";

/// The first free name for the next worker: the wanted one, then "-next".
pub(super) fn free_name(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let cut = |suffix: &str| {
        let mut end = wanted.len().min(MAX_TAB_NAME_BYTES - suffix.len());
        while !wanted.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}{suffix}", &wanted[..end])
    };
    let numbered = (2..).map(|n| cut(&format!("-next-{n}")));
    [cut(""), cut("-next")]
        .into_iter()
        .chain(numbered)
        .find(|name| !taken(name))
        .unwrap_or_default()
}

/// What a follow-up needs from a worker, also after its process has exited.
#[derive(Clone)]
pub(super) struct Past {
    pub(super) run: String,
    pub(super) space: String,
    pub(super) epoch: u64,
    pub(super) coordinator: Option<Owner>,
    pub(super) tab: u32,
    pub(super) pane: u32,
    pub(super) pty: u32,
    pub(super) name: String,
    pub(super) provider: String,
    pub(super) model: Option<String>,
    pub(super) role: Option<String>,
    /// Who approved the worker: host authority or a person.
    pub(super) owner_session: String,
    /// A person took this worker over; it never counts as the coordinator's
    /// own again, also after it was returned.
    pub(super) taken_over: bool,
    /// Still running without a report: its process must not be ended.
    pub(super) busy: bool,
    /// It said that its task is over; a progress report alone does not.
    settled: bool,
    pub(super) in_use: bool,
    /// Found again for one review. Its name can belong to another worker now.
    pub(super) recalled: bool,
    pub(super) talk: Talk,
}

impl Past {
    /// None for a worker that a person controls or that left its Space.
    pub(super) fn of(run_id: &str, run: &Live) -> Option<Self> {
        (!run.manual && !run.hidden).then(|| Self::any(run_id, run))
    }

    fn any(run_id: &str, run: &Live) -> Self {
        // Its turn ended without a result, so the next one may go on there.
        let stopped = run.talk.news.passed();
        Self {
            run: run_id.to_owned(),
            space: run.space.clone(),
            epoch: run.epoch,
            coordinator: run.coordinator.clone(),
            tab: run.tab,
            pane: run.pane,
            pty: run.pty,
            name: run.name.clone(),
            provider: run.provider.clone(),
            model: run.model.clone(),
            role: run.role.clone(),
            owner_session: run.owner_session.clone(),
            taken_over: run.taken_over,
            busy: run.report.is_none() && !run.complete && !stopped,
            settled: run.complete || run.report_state.is_some() || stopped,
            in_use: run.hands.in_use(),
            recalled: false,
            talk: run.talk.clone(),
        }
    }

    /// The session a follow-up may continue, or why it may not, in words.
    fn session(&self, model: &Workspace, root: &str) -> Result<&str, &'static str> {
        let id = self.talk.proven().ok_or(NOT_KNOWN)?;
        if self.busy {
            Err(BUSY)
        } else if self.in_use {
            Err(IN_USE)
        } else if self.talk.root != root {
            Err(OTHER_FOLDER)
        } else if open_elsewhere(model, id, self.pty) {
            Err(OPEN_ELSEWHERE)
        } else {
            Ok(id)
        }
    }

    /// Why a follow-up reviewed now would start a new conversation; `None` when
    /// it would continue this one.
    pub(super) fn why_new(
        &self,
        settings: &Settings,
        model: &Workspace,
        root: &str,
    ) -> Option<&'static str> {
        let able = agent_command::resolve(settings, &self.provider, WORKER_SCOPE)
            .is_ok_and(|agent| agent_resume::can_continue(&self.provider, &agent));
        if self.in_use {
            return Some(IN_USE);
        }
        if !able {
            return Some(CANNOT);
        }
        self.session(model, root).err()
    }

    /// Whether the next task may go on in this worker's tab: it still shows
    /// that terminal, the worker is done, and no person has a hand in it.
    pub(super) fn gives_tab(&self, model: &Workspace) -> bool {
        self.settled
            && !self.in_use
            && !self.taken_over
            && terminal_leaf(model, self.tab, self.pane).is_some_and(|(terminal, meta)| {
                !terminal.private
                    && meta.id == self.space
                    && shows(&terminal.tree, self.pane, self.pty)
            })
    }
}

/// This pane still holds that terminal, alive or not.
pub(super) fn shows(node: &PaneNode, pane: u32, pty: u32) -> bool {
    match node {
        PaneNode::Leaf { id, pty_id, .. } => *id == pane && *pty_id == Some(pty),
        PaneNode::Split { children, .. } => children.iter().any(|c| shows(c, pane, pty)),
    }
}

/// Another pane holds the session, or will resume it when it is opened again.
pub(super) fn open_elsewhere(model: &Workspace, id: &str, own_pty: u32) -> bool {
    fn holds(node: &PaneNode, id: &str, own_pty: u32) -> bool {
        match node {
            PaneNode::Leaf {
                session, pty_id, ..
            } => *pty_id != Some(own_pty) && session.as_ref().is_some_and(|s| s.session_id == id),
            PaneNode::Split { children, .. } => children.iter().any(|c| holds(c, id, own_pty)),
        }
    }
    model
        .spaces()
        .iter()
        .flat_map(|s| &s.tabs)
        .any(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => holds(&terminal.tree, id, own_pty),
            _ => false,
        })
}

/// Where a follow-up is reviewed; every part must match the old worker.
pub(super) struct Place<'a> {
    pub(super) model: &'a Workspace,
    pub(super) space: &'a str,
    pub(super) root: &'a str,
    pub(super) epoch: u64,
    pub(super) coordinator: Option<Owner>,
}

/// An old worker that was asked to end, and the tab its next task goes on in.
pub(super) struct Claimed {
    pub(super) pty: u32,
    pub(super) ended: crate::modules::pty::worker::Ended,
    pub(super) seat: Option<Past>,
}

mod leave;
pub(super) use leave::{leave_run, leave_run_bare};
impl Workers {
    pub(super) fn leave(&mut self, run_id: &str, state: Option<&'static str>) {
        let now = clock();
        let coordinator_live = self
            .live
            .get(run_id)
            .and_then(|run| self.coordinators.get(&run.space))
            .is_some_and(|c| c.live);
        let led = self.live.get(run_id).is_some_and(|run| {
            let list = self.tasklists.tasks(&run.space);
            delegation::parts::leader(&self.live, list, run_id).is_some()
        });
        let mut bound = coordinator_live;
        if let Some(run) = self
            .live
            .get(run_id)
            .filter(|r| !r.manual && !r.taken_over && !r.hidden)
        {
            // The chat goes on with its work, also when it comes back later.
            bound |= matches!(run.coordinator, Some(Owner::Bot(..)));
            let task = self.tasklists.run_task(&run.space, run_id);
            // Nothing is left to review once its task is closed.
            let closed = task
                .and_then(|id| self.tasklists.task(&run.space, id))
                .is_some_and(|t| t.status.is_closed());
            if let Some(b) = self
                .bots
                .get_mut(&run.space)
                .filter(|b| !closed && Some(&b.owner) == run.coordinator.as_ref())
            {
                b.events.push(
                    run_id,
                    task,
                    format!("{} · {}exited", run.name, delegation::of_part(led)),
                );
            }
        }
        let early = self.live.get(run_id).is_some_and(|run| {
            run.reach_tools
                && !self
                    .contacts
                    .get(&run.pty)
                    .is_some_and(|at| *at >= run.reach_since)
                && now.saturating_sub(run.reach_since) <= super::REACH_EARLY_MS
        });
        leave_run(
            &mut self.live,
            &mut self.tasks,
            &mut self.exited,
            &mut self.tasklists,
            &mut self.coordinators,
            run_id,
            state,
            bound,
        );
        if let Some(past) = self.exited.last().filter(|p| p.run == run_id) {
            if matches!(past.coordinator, Some(Owner::Bot(..))) {
                self.left.push(past.clone());
            }
        }
        if early {
            self.finished_reach
                .insert(run_id.to_owned(), "stopped_early");
        }
        self.prune_finished_reach();
    }

    /// Keep a bounded record of a worker whose process is gone or stopped.
    pub(super) fn retire(&mut self, run_id: &str) {
        self.leave(run_id, None);
    }

    /// Records end with their activation, their coordinator or their name.
    pub(super) fn forget_exited(&mut self, space: &str, epoch: u64) {
        let bound = self
            .coordinators
            .get(space)
            .filter(|c| c.live)
            .map(|c| Owner::Terminal(c.pty));
        let live = &self.live;
        self.exited.retain(|p| {
            p.space != space
                || p.epoch == epoch
                    && (p.coordinator == bound || matches!(&p.coordinator, Some(Owner::Bot(key, activation)) if key.id == space && *activation == epoch))
                    && (p.recalled
                        || !live.values().any(|r| r.space == space && r.name == p.name))
        });
    }

    pub(super) fn past(&self, run_id: &str) -> Option<Past> {
        match self.live.get(run_id) {
            Some(run) => Past::of(run_id, run),
            None => self.exited.iter().find(|p| p.run == run_id).cloned(),
        }
    }

    /// Whether another worker may take the folder of this run.
    pub(super) fn made_room(&self, space: &str, run: &str) -> bool {
        if self.live.get(run).is_some_and(Live::is_free) {
            return true;
        }
        match self.past(run) {
            Some(past) => past.talk.ended(),
            // A worker that goes on with another task leaves no past here, only its record.
            // One lost in a restart is "unknown": nobody saw it end.
            None => {
                let mut records = self.tasks.finished(space).iter();
                records.any(|t| t.task_id == run && t.state != "unknown")
            }
        }
    }

    /// The worker a member follows, when it is the same agent of the same
    /// coordinator, Space and activation.
    fn follows(&self, at: &Place, member: &Member) -> Option<Past> {
        self.past(member.origin.as_deref()?).filter(|past| {
            past.space == at.space
                && past.epoch == at.epoch
                && past.coordinator.is_some()
                && past.coordinator == at.coordinator
                && !(past.taken_over && matches!(past.coordinator, Some(Owner::Bot(..))))
                && !matches!(&at.coordinator,Some(Owner::Bot(key,activation)) if key.id!=at.space || key.root!=at.root || *activation!=at.epoch)
                && past.provider == member.provider
        })
    }

    fn resume(&self, at: &Place, member: &Member) -> Option<String> {
        let past = self.follows(at, member)?;
        let root = match &past.talk.checkout {
            Some(previous) if previous.task != member.task || previous.root != at.root => {
                return None
            }
            Some(previous)
                if previous.branch.is_some() && member.placement.as_deref() != Some("shared") =>
            {
                &previous.path
            }
            _ => at.root,
        };
        past.session(at.model, root).ok().map(str::to_owned)
    }

    /// The worker whose tab each member goes on in. As with sessions, only the
    /// first of two follow-ups to one worker gets it.
    pub(super) fn seats(&self, at: &Place, members: &[Member]) -> Vec<Option<Past>> {
        let mut taken = std::collections::HashSet::new();
        let seat = |m: &Member| self.follows(at, m).filter(|p| p.gives_tab(at.model));
        members
            .iter()
            .map(|m| {
                taken
                    .insert(m.origin.as_deref()?)
                    .then(|| seat(m))
                    .flatten()
            })
            .collect()
    }

    /// Starting this member ends a live process first.
    pub(super) fn ends_live(&self, member: &Member, continues: bool, seat: Option<&Past>) -> bool {
        (continues || seat.is_some())
            && member
                .origin
                .as_ref()
                .is_some_and(|run| self.live.contains_key(run))
    }

    /// The session each member may continue. The first of two follow-ups to one
    /// worker gets it, the other starts a new conversation.
    pub(super) fn resumes(&self, at: &Place, members: &[Member]) -> Vec<Option<String>> {
        let mut taken = std::collections::HashSet::new();
        members
            .iter()
            .map(|m| {
                taken
                    .insert(m.origin.as_deref()?)
                    .then(|| self.resume(at, m))
                    .flatten()
            })
            .collect()
    }

    /// The sessions an approval is checked with: looked up again until it is
    /// taken, then the reviewed ones, so a repeated approval still answers.
    pub(super) fn approval_resumes(
        &self,
        approval_id: &str,
        at: &Place,
        members: &[Member],
    ) -> Vec<Option<String>> {
        match self.tickets.get(approval_id) {
            Some(t) if !t.is_pending() => t.resumes.clone(),
            _ => self.resumes(at, members),
        }
    }

    /// Take the conversation for one approved member and ask the old process to
    /// end. The caller waits for `Ended` before it starts anything.
    pub(super) fn claim(
        &mut self,
        view: &HostView,
        at: &Place,
        member: &Member,
        session: Option<&str>,
        stop: impl FnOnce(u32) -> Result<(), String>,
    ) -> Result<(u32, Ended), String> {
        let run_id = member.origin.as_deref().ok_or("stale_context")?;
        if session.is_none() || self.resume(at, member).as_deref() != session {
            return Err("stale_context".into());
        }
        self.vacate(view, run_id, stop)
    }

    /// End the old worker so that its next task can start.
    pub(super) fn vacate(
        &mut self,
        view: &HostView,
        run_id: &str,
        stop: impl FnOnce(u32) -> Result<(), String>,
    ) -> Result<(u32, Ended), String> {
        if let Some(pty) = self.live.get(run_id).map(|r| r.pty) {
            stop(pty)?;
            let _ = self.registry.record_exit(view, run_id, &pty.to_string());
            self.leave(run_id, Some("done"));
        }
        let past = self
            .exited
            .iter_mut()
            .find(|p| p.run == run_id)
            .ok_or("stale_context")?;
        past.talk.lose();
        Ok((past.pty, past.talk.ended.clone()))
    }

    /// Another agent started by the worker does not change its conversation.
    /// True when the turn of a worker is over that has parts or is to be replaced.
    fn session_seen(&mut self, pane: u32, pty: u32, agent: &str, id: &str, kind: HookKind) -> bool {
        let own = |r: &Live| r.pty == pty && r.pane == pane && r.talk.is_from(&r.provider, agent);
        let mut over = None;
        if let Some((run_id, run)) = self.live.iter_mut().find(|(_, r)| own(r)) {
            run.talk.seen(id);
            run.hands.event(kind, clock());
            if !run.hands.turn_over() {
                run.talk.news.works();
            } else {
                over = Some((run.space.clone(), run_id.clone()));
            }
        }
        for coordinator in self.coordinators.values_mut() {
            coordinator.session_seen(pane, pty, agent, id);
        }
        over.is_some_and(|(space, run)| {
            self.has_parts(&run) || self.tasks.switches.waits_for(&space, &run)
        })
    }
}

/// An authenticated hook event of the current agent run in its pane.
pub(crate) fn session_seen(app: &AppHandle, event: &AgentEvent) {
    let (Some(id), Some(state)) = (
        event.facts.session_id.as_deref(),
        app.try_state::<Mutex<Workers>>(),
    ) else {
        return;
    };
    let over = state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .session_seen(
            event.pane_id,
            event.pty_id,
            event.agent.as_str(),
            id,
            event.facts.kind,
        );
    if over {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || panel_topic::sync(&app, None));
    }
}

#[cfg(test)]
mod tests;
