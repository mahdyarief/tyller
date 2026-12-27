use super::super::worker_request::{shown, Member, WORKER_SCOPE};
use super::super::{
    team_store,
    worker_roles::{Approval, Team},
};
use super::*;
use crate::modules::agent_command::{self, ResolveError};
use crate::modules::pty::worker::TypeBrief;
use crate::modules::pty::PaneTarget;
use crate::modules::{agent_adapters::check_model, agent_resume};
use tyller_state::settings::Settings;

mod auto;
mod calls;
mod dispatch;
mod proposals;
#[cfg(test)]
mod question_tests;
mod replies;

pub(super) use auto::*;
pub(crate) use calls::*;
use dispatch::*;
pub(super) use proposals::*;
pub(super) use replies::*;

/// How long a proposal waits, and then again its review.
/// A person who was away still finds the question. It ends with its coordinator.
pub(super) const PROPOSAL_TTL_MS: u64 = 24 * 60 * 60 * 1000;
/// How long a review that somebody opened holds its proposals and places.
pub(super) const REVIEW_TTL_MS: u64 = 10 * 60 * 1000;

pub(super) struct Proposal {
    digest: String,
    /// Settings revision it was made under; any later save cancels it.
    pub(super) revision: u32,
    pub(super) until: u64,
    pub(super) member: Option<Member>,
    /// The member taken by claim, while the proposal still answers claimed.
    pub(super) claimed_member: Option<Member>,
    // Display only. Reserve and Approve each resolve again.
    pub(super) preview: std::sync::OnceLock<placement::Summary>,
}
impl Proposal {
    /// Only a role is read from the team settings, so only a proposal with one
    /// is void once they change.
    pub(super) fn current(&self, team: &Team, now: u64) -> bool {
        self.until > now && (self.revision == team.revision || !self.has_role())
    }
    fn has_role(&self) -> bool {
        self.member
            .as_ref()
            .or(self.claimed_member.as_ref())
            .is_some_and(|m| m.role.is_some())
    }
}
pub(super) struct Stop {
    pub(super) run: String,
    name: String,
    revision: u64,
    pub(super) until: u64,
}
impl Stop {
    pub(super) fn matches(&self, r: &Live, session: &str, pty: u32) -> bool {
        r.owner_session == session
            && r.coordinator == Some(Owner::Terminal(pty))
            && !r.hidden
            && !r.manual
            && r.name == self.name
            && r.revision == self.revision
    }
}
pub(super) struct Coordinator {
    pub(super) stops: HashMap<String, Stop>,
    pub(super) pane: u32,
    pub(super) pty: u32,
    pub(super) tab: u32,
    pub(super) epoch: u32,
    pub(super) proposals: HashMap<String, Proposal>,
    /// requestId id -> fingerprint of a request a person declined or that was
    /// started (started entries carry a small order marker, bounded to 64 and
    /// dropping the oldest).
    pub(super) declined: HashMap<String, String>,
    /// The bound terminal still runs, visible, in its Space and activation.
    pub(super) live: bool,
    /// The coordinator's tab name; only shown while `live`.
    pub(super) name: String,
    pub(super) provider: Option<String>,
    pub(super) model: Option<String>,
    pub(super) started_at: u64,
    /// Bound by hand rather than started by Tyller.
    pub(super) by_hand: bool,
    /// What the launch decided: it really got the MCP server arguments.
    pub(super) reach_tools: bool,
    /// When the binding was first seen ended.
    pub(super) ended_at: Option<u64>,
    pub(super) talk: continuation::Talk,
    /// Start text for an agent that takes none, until someone pastes it.
    pub(super) paste: Option<String>,
    /// What became of typing the start text, while `paste` is still present.
    pub(super) paste_state: Option<&'static str>,
    /// "Allow for this session": in memory only, never from an agent call.
    pub(super) allow: Option<allow::Allowance>,
    /// When the terminal of a coordinator Tyller started was found gone while
    /// its process group was still there; cleared once it comes back or ends.
    pub(super) ending_since: Option<u64>,
}
impl Coordinator {
    /// Orchestration is still the activation this binding was made under. Saving
    /// team settings keeps the binding; proposals carry their own revision.
    fn settings_current(&self, meta: &SpaceMeta, team: &Team) -> bool {
        let pref = meta.orchestration.unwrap_or_default();
        pref.enabled && team.mcp && pref.activation_epoch == self.epoch
    }
    /// All checks that do not need the app state.
    pub(super) fn eligible(&self, meta: &SpaceMeta, team: &Team, attached: bool) -> bool {
        self.live && !self.talk.ended() && self.settings_current(meta, team) && attached
    }
    pub(super) fn valid(
        &self,
        app: &AppHandle,
        model: &Workspace,
        meta: &SpaceMeta,
        team: &Team,
    ) -> bool {
        self.eligible(meta, team, self.attached(app, model, meta))
    }
    pub(super) fn attached_to(
        &self,
        model: &Workspace,
        meta: &SpaceMeta,
        owner: Option<&str>,
    ) -> bool {
        terminal_leaf(model, self.tab, self.pane)
            .is_some_and(|(t, m)| !t.private && m.id == meta.id && m.env.is_local())
            && owner == Some(meta.terminal_window())
    }
    fn attached(&self, app: &AppHandle, model: &Workspace, meta: &SpaceMeta) -> bool {
        let target = app
            .state::<PtyState>()
            .pane_target(self.pane, Some(self.pty));
        let owner = target.as_ref().map(|t| t.owner.as_ref());
        self.attached_to(model, meta, owner)
    }
    /// Follow the bound tab and drop what has expired.
    pub(super) fn refresh(&mut self, app: &AppHandle, model: &Workspace, view: &HostView) {
        let space = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == view.scope.space_id);
        let present = app
            .state::<PtyState>()
            .pane_target(self.pane, Some(self.pty))
            .is_some();
        let live = u64::from(self.epoch) == view.activation_epoch
            && !self.talk.ended()
            && present
            && space.is_some_and(|s| self.attached(app, model, &s.meta));
        self.set_live(live, &view.scope.space_id, "coordinator_ended");
        self.observe_terminal(present, view.now_ms);
        if self.ended(present) {
            self.ended_at.get_or_insert(view.now_ms);
        } else {
            self.ended_at = None;
        }
        if let Some(tab) = space.and_then(|s| s.tabs.iter().find(|t| t.id == self.tab)) {
            self.name.clone_from(&tab.title);
        }
        self.expire(view.now_ms);
    }
    /// Marks the binding gone and ends its allowance; returns the ended one.
    pub(super) fn deactivate(&mut self) -> Option<allow::Allowance> {
        self.live = false;
        self.allow.take()
    }
    pub(super) fn set_live(&mut self, live: bool, space: &str, reason: &str) -> bool {
        if live {
            self.live = true;
            false
        } else if let Some(allow) = self.deactivate() {
            allow::log_allow_end(space, allow.id, reason);
            true
        } else {
            false
        }
    }
    /// Applies the result of typing the start text; `Stopped` leaves the text
    /// to the person and only removes the typing mark.
    pub(super) fn type_result(&mut self, result: TypeBrief) {
        match result {
            TypeBrief::Sent => {
                self.paste = None;
                self.paste_state = None;
            }
            TypeBrief::Stopped => self.paste_state = None,
            other => self.paste_state = other.paste_state(),
        }
    }

    /// Whether this binding has ended; a hand-bound one ends with its terminal.
    pub(super) fn ended(&self, present: bool) -> bool {
        if self.by_hand {
            !present
        } else {
            self.talk.ended()
        }
    }
    /// The panel's reach value for this binding.
    pub(super) fn reach(
        &self,
        contacts: &HashMap<u32, u64>,
        now: u64,
        present: bool,
    ) -> Option<&'static str> {
        let ended_at = self.ended(present).then_some(self.ended_at.unwrap_or(now));
        super::reach_label(
            self.reach_tools,
            self.started_at,
            contacts.get(&self.pty).copied(),
            ended_at,
            now,
        )
    }
    /// When the first 45 s stop being `waiting`.
    pub(super) fn reach_wake(&self, contacts: &HashMap<u32, u64>, now: u64) -> Option<u64> {
        if !self.reach_tools || self.by_hand || self.talk.ended() {
            return None;
        }
        if contacts
            .get(&self.pty)
            .is_some_and(|at| *at >= self.started_at)
        {
            return None;
        }
        let at = self.started_at.saturating_add(super::REACH_WAIT_MS);
        (at > now).then_some(at)
    }
    /// Records whether the terminal is gone while a coordinator Tyller started
    /// still has a live process group. The panel timer polls only in this state.
    pub(super) fn observe_terminal(&mut self, present: bool, now: u64) {
        if !self.by_hand && !self.talk.ended() && !present {
            self.ending_since.get_or_insert(now);
        } else {
            self.ending_since = None;
        }
    }

    /// The next poll while the terminal is gone but the process group remains:
    /// every 5 seconds, at most 10 minutes.
    pub(super) fn wake_at(&self, now: u64) -> Option<u64> {
        const STEP_MS: u64 = 5_000;
        const MAX_MS: u64 = 600_000;
        let since = self.ending_since?;
        let elapsed = now.saturating_sub(since);
        if elapsed >= MAX_MS {
            return None;
        }
        let step = elapsed / STEP_MS + 1;
        Some(since.saturating_add((step * STEP_MS).min(MAX_MS)))
    }
    pub(super) fn expire(&mut self, now: u64) {
        self.proposals.retain(|_, p| p.until > now);
        self.stops.retain(|_, s| s.until > now);
    }
    /// When the next waiting decision expires.
    pub(super) fn next_expiry(&self) -> Option<u64> {
        let open = self
            .proposals
            .values()
            .filter(|p| p.member.is_some())
            .map(|p| p.until);
        open.chain(self.stops.values().map(|s| s.until)).min()
    }
    /// What the panel lists from this binding.
    pub(super) fn listed(&self) -> impl serde::Serialize + '_ {
        let mut proposals: Vec<_> = self
            .proposals
            .iter()
            .filter(|(_, p)| p.member.is_some())
            .map(|(id, _)| id)
            .collect();
        proposals.sort();
        let mut stops: Vec<_> = self.stops.keys().collect();
        stops.sort();
        (
            self.pane,
            self.pty,
            self.tab,
            &self.name,
            proposals,
            stops,
            self.live,
            self.by_hand,
            &self.provider,
            &self.model,
            self.started_at,
            self.paste.is_some(),
            self.paste_state,
            self.talk.has_session(),
            self.talk.ended(),
            self.allow.as_ref().map(|a| a.listed()),
        )
    }
    /// An authenticated hook event in the coordinator's terminal identifies
    /// its provider when it was bound by hand and keeps its session.
    pub(super) fn session_seen(&mut self, pane: u32, pty: u32, agent: &str, id: &str) {
        if self.pane != pane || self.pty != pty {
            return;
        }
        if self.provider.is_none() {
            self.provider = Some(agent.to_owned());
        }
        if self
            .provider
            .as_deref()
            .is_some_and(|provider| self.talk.is_from(provider, agent))
        {
            self.talk.seen(id);
        }
    }
}

/// Without a command the agent is gone or unsupported; the review says which.
pub(super) fn with_command(member: &Member, settings: &Settings) -> Value {
    let command = super::super::worker_request::display_command(settings, &member.provider);
    shown(member, command.as_deref())
}

/// One proposal member as the list and the reserve reply show it, field for field.
pub(super) fn member_view(
    host: &Workers,
    settings: &Settings,
    member: &Member,
    resume: Option<&str>,
    title: Option<&str>,
    tools: bool,
    seat: Option<&continuation::Past>,
) -> Value {
    let command = super::super::worker_request::display_command(settings, &member.provider);
    let continues = member.origin.is_some()
        && super::super::worker_request::continues(settings, &member.provider, resume);
    let mut value = shown(member, command.as_deref());
    value["tools"] = json!(tools);
    if let Some(title) = title {
        value["title"] = json!(title);
    }
    if let Some(origin) = &member.origin {
        value["conversation"] = json!(conversation(continues));
        if continues || seat.is_some() {
            value["previous"] = json!(host.past(origin).map(|p| p.name));
        }
        if seat.is_some() {
            value["sameTab"] = json!(true);
        }
    }
    value
}

impl Coordinator {
    /// Whether a next task already waits for this run.
    fn follows(&self, run: &str, now: u64) -> bool {
        self.waiting(now, "")
            .any(|m| m.origin.as_deref() == Some(run))
    }

    /// Whether a proposal for this task still waits for the person, also while
    /// it is open in a review.
    pub(super) fn proposes(&self, task: u32, now: u64) -> bool {
        self.live
            && self.proposals.values().any(|p| {
                p.until > now
                    && p.member
                        .as_ref()
                        .or(p.claimed_member.as_ref())
                        .and_then(|m| m.task)
                        == Some(task)
            })
    }
}

impl Workers {
    /// Open proposals as the panel lists them, with the same follow-up fields
    /// the reserve reply will answer.
    pub(super) fn pending_view(
        &self,
        at: &continuation::Place,
        coordinator: &Coordinator,
        team: &Team,
        settings: &Settings,
        now: u64,
        cli: Option<&str>,
    ) -> Vec<Value> {
        let mut open: Vec<_> = coordinator
            .proposals
            .iter()
            .filter(|(_, p)| p.current(team, now) && p.member.is_some())
            .map(|(id, p)| {
                (
                    id.clone(),
                    p.until,
                    p.member.clone().expect("checked above"),
                )
            })
            .collect();
        open.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let members: Vec<Member> = open.iter().map(|(_, _, m)| m.clone()).collect();
        let resumes = self.resumes(at, &members);
        let seats = self.seats(at, &members);
        open.iter()
            .enumerate()
            .map(|(i, (id, _, member))| {
                let tools = team.mcp
                    && super::super::worker_request::launch_tools(
                        settings,
                        &member.provider,
                        resumes[i].as_deref(),
                        cli,
                    );
                let member = member_view(
                    self,
                    settings,
                    member,
                    resumes[i].as_deref(),
                    member.title.as_deref(),
                    tools,
                    seats[i].as_ref(),
                );
                json!({"id": id, "member": member})
            })
            .collect()
    }
}

pub(super) fn bind(
    model: &Workspace,
    meta: &SpaceMeta,
    pane: u32,
    target: &PaneTarget,
    host: &Workers,
) -> Result<Coordinator, String> {
    let tab = resolve_control_context(model, Some(pane))
        .filter(|c| c.source == "caller" && c.space_id == meta.id)
        .and_then(|c| c.tab_id)
        .ok_or("no_context")?;
    if !meta.env.is_local()
        || model.is_remote_preserved(&meta.id)
        || host.live.values().any(|r| r.pty == target.pty_id)
        || target.owner.as_ref() != meta.terminal_window()
        || terminal_leaf(model, tab, pane).is_none_or(|(t, _)| t.private)
    {
        return Err("ineligible terminal".into());
    }
    let name = model
        .spaces()
        .iter()
        .find(|s| s.meta.id == meta.id)
        .and_then(|s| s.tabs.iter().find(|t| t.id == tab))
        .map(|t| t.title.clone())
        .unwrap_or_default();
    let root = meta.root.clone().unwrap_or_default();
    let mut talk = continuation::Talk::new(&root, Default::default());
    let mut provider = None;
    if let Some(reference) = super::super::leaf_ref_in(model, target.pty_id) {
        provider = Some(reference.agent.clone());
        if agent_resume::valid_session_id(&reference.session_id) {
            talk.seen(&reference.session_id);
        }
    }
    Ok(Coordinator {
        pane,
        pty: target.pty_id,
        tab,
        epoch: meta.orchestration.unwrap_or_default().activation_epoch,
        proposals: HashMap::new(),
        declined: HashMap::new(),
        stops: HashMap::new(),
        live: true,
        name,
        provider,
        model: None,
        started_at: clock(),
        by_hand: true,
        reach_tools: false,
        ended_at: None,
        talk,
        paste: None,
        paste_state: None,
        allow: None,
        ending_since: None,
    })
}

#[cfg(test)]
pub(super) mod tests;
