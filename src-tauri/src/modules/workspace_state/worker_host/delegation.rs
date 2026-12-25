use super::super::worker_request::{shown, Member, WORKER_SCOPE};
use super::super::{
    team_store,
    worker_roles::{Approval, Team},
};
use super::*;
use crate::modules::pty::worker::TypeBrief;
use crate::modules::pty::PaneTarget;
use crate::modules::agent_command::{self, ResolveError};
use crate::modules::{agent_adapters::check_model, agent_resume};
use tyller_state::settings::Settings;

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
}
impl Proposal {
    /// Only a role is read from the team settings, so only a proposal with one
    /// is void once they change.
    pub(super) fn current(&self, team: &Team, now: u64) -> bool {
        self.until > now && (self.revision == team.revision || !self.has_role())
    }
    fn has_role(&self) -> bool {
        self.member.as_ref().or(self.claimed_member.as_ref()).is_some_and(|m| m.role.is_some())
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
            && r.coordinator == Some(pty)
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
        pref.enabled
            && team.mcp
            && pref.activation_epoch == self.epoch
    }
    /// All checks that do not need the app state.
    pub(super) fn eligible(&self, meta: &SpaceMeta, team: &Team, attached: bool) -> bool {
        self.live
            && !self.talk.ended()
            && self.settings_current(meta, team)
            && attached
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
        let target = app.state::<PtyState>().pane_target(self.pane, Some(self.pty));
        let owner = target.as_ref().map(|t| t.owner.as_ref());
        self.attached_to(model, meta, owner)
    }
    /// Follow the bound tab and drop what has expired.
    pub(super) fn refresh(&mut self, app: &AppHandle, model: &Workspace, view: &HostView) {
        let space = model.spaces().iter().find(|s| s.meta.id == view.scope.space_id);
        let present = app.state::<PtyState>().pane_target(self.pane, Some(self.pty)).is_some();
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
        let open = self.proposals.values().filter(|p| p.member.is_some()).map(|p| p.until);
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
    pub(super) fn cancel_proposals(&mut self) {
        self.proposals.clear();
    }
    /// Saved settings void open reviews and what was asked for with a role.
    pub(super) fn settings_changed(&mut self) {
        self.proposals.retain(|_, p| p.member.is_some() && !p.has_role());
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
        if self.provider.as_deref().is_some_and(|provider| self.talk.is_from(provider, agent)) {
            self.talk.seen(id);
        }
    }
    /// Oldest first, so "the first four" is the same set on every list.
    #[cfg(test)]
    pub(super) fn pending(&self, team: &Team, settings: &Settings, now: u64) -> Vec<Value> {
        let mut open: Vec<_> = self
            .proposals
            .iter()
            .filter(|(_, p)| p.current(team, now) && p.member.is_some())
            .collect();
        open.sort_by_key(|(id, p)| (p.until, *id));
        open.into_iter()
            .filter_map(|(id, p)| {
                let member = with_command(p.member.as_ref()?, settings);
                Some(json!({"id":id,"member":member}))
            })
            .collect()
    }
    /// All or nothing: every id is checked before the first one is taken.
    pub(super) fn claim(
        &mut self,
        ids: &[String],
        team: &Team,
        now: u64,
    ) -> Result<Vec<Member>, String> {
        let distinct: std::collections::HashSet<_> = ids.iter().collect();
        if !(1..=MAX_BATCH_MEMBERS).contains(&ids.len()) || distinct.len() != ids.len() {
            return Err("invalid_params".into());
        }
        let taken = ids
            .iter()
            .map(|id| {
                let proposal = self
                    .proposals
                    .get(id)
                    .filter(|p| p.current(team, now))
                    .ok_or("expired")?;
                Ok((id.clone(), proposal.member.clone().ok_or("already claimed")?))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut members = Vec::with_capacity(taken.len());
        for (id, member) in taken {
            if let Some(p) = self.proposals.get_mut(&id) {
                p.member = None;
                p.claimed_member = Some(member.clone());
                p.until = p.until.min(now + REVIEW_TTL_MS);
            }
            members.push(member);
        }
        Ok(members)
    }
    pub(super) fn decline(
        &mut self,
        ids: &[String],
        team: &Team,
        now: u64,
        permissions: Permissions,
    ) -> Result<Vec<u32>, String> {
        if !permissions.allows(Permission::Assign)
            || !permissions.allows(Permission::Approve)
        {
            return Err("permission denied".into());
        }
        let distinct: std::collections::HashSet<_> = ids.iter().collect();
        if !(1..=MAX_BATCH_MEMBERS).contains(&ids.len()) || distinct.len() != ids.len() {
            return Err("invalid_params".into());
        }
        let mut taken = Vec::new();
        for id in ids {
            let proposal = self
                .proposals
                .get(id)
                .filter(|p| p.current(team, now))
                .ok_or("expired")?;
            proposal.member.as_ref().ok_or("already claimed")?;
            taken.push((id.clone(), proposal.digest.clone()));
        }
        let declined = self
            .declined
            .values()
            .filter(|value| Self::started_marker(value).is_none())
            .count();
        if declined + taken.len() > 64 {
            self.declined.retain(|_, value| Self::started_marker(value).is_some());
        }
        let mut tasks = Vec::new();
        for (id, digest) in taken {
            if let Some(task) = self
                .proposals
                .get(&id)
                .and_then(|proposal| proposal.member.as_ref())
                .and_then(|member| member.task)
            {
                tasks.push(task);
            }
            self.proposals.remove(&id);
            self.declined.insert(id, digest);
        }
        Ok(tasks)
    }
    pub(super) fn proposal_id(&self, request: &Value) -> Result<String, String> {
        fingerprint((&request["requestId"], self.pty, self.epoch))
    }
    /// Starts entries in `declined` are marked with a sequence so the oldest
    /// can be dropped while older code keeps the same map shape.
    fn started_marker(value: &str) -> Option<(u64, &str)> {
        let body = value.strip_prefix("\u{1}s\u{1}")?;
        let (seq, digest) = body.split_once('\u{1}')?;
        Some((seq.parse().ok()?, digest))
    }
    /// Remember that this request started, so a repeat answers "claimed" after
    /// its proposal is gone, and another body answers request_conflict.
    pub(super) fn remember_started(&mut self, id: &str, digest: &str) {
        const MAX: usize = 64;
        let existing = self
            .declined
            .get(id)
            .and_then(|value| Self::started_marker(value))
            .map(|(seq, _)| seq);
        let mut started: Vec<(String, u64)> = self
            .declined
            .iter()
            .filter_map(|(key, value)| {
                Self::started_marker(value).map(|(seq, _)| (key.clone(), seq))
            })
            .collect();
        let seq = match existing {
            Some(seq) => seq,
            None => {
                if started.len() >= MAX {
                    started.sort_by_key(|(_, seq)| *seq);
                    if let Some((old, _)) = started.first() {
                        self.declined.remove(old);
                    }
                }
                started.iter().map(|(_, seq)| *seq).max().unwrap_or(0) + 1
            }
        };
        self.declined.insert(id.to_owned(), format!("\u{1}s\u{1}{seq}\u{1}{digest}"));
    }
    /// Remember a request once a worker of its claimed proposal has started.
    /// A closed, refused, expired or edited review matches nothing.
    pub(super) fn claimed_started(&mut self, member: &Member) -> bool {
        let found = self.proposals.iter_mut().find_map(|(id, p)| {
            let claimed = p.claimed_member.as_ref()?;
            let same = fingerprint(claimed).ok()? == fingerprint(member).ok()?;
            same.then(|| {
                p.claimed_member = None;
                (id.clone(), p.digest.clone())
            })
        });
        match found {
            Some((id, digest)) => {
                self.remember_started(&id, &digest);
                true
            }
            None => false,
        }
    }
    /// Whether this request id is already answered by a decision.
    pub(super) fn known_request(&self, request: &Value, team: &Team, now: u64) -> Option<String> {
        let id = self.proposal_id(request).ok()?;
        let known = self.declined.contains_key(&id)
            || self.proposals.get(&id).is_some_and(|p| p.current(team, now));
        known.then_some(id)
    }
    /// Creates a proposal only for a new request. A known request answers from
    /// its decision before the capacity check, so a repeated third request
    /// still answers "claimed" while the Space is full.
    pub(super) fn submit_agent(
        &mut self,
        request: &Value,
        team: &Team,
        settings: &Settings,
        capacity: impl FnOnce() -> Option<Value>,
    ) -> Result<(Value, bool), String> {
        let known = self.known_request(request, team, clock()).is_some();
        if !known {
            if let Some(limit) = capacity() {
                return Ok((limit, false));
            }
        }
        let result = self.propose(request, team, settings)?;
        let fresh = !known && result["status"] == "pending_review";
        Ok((result, fresh))
    }
    pub(super) fn propose(
        &mut self,
        request: &Value,
        team: &Team,
        settings: &Settings,
    ) -> Result<Value, String> {
        // Only a follow-up of a run from an older version still names a role.
        let role = match request["role"].as_str() {
            Some(id) => Some(team.roles.iter().find(|r| r.id == id).ok_or("unknown_role")?),
            None => None,
        };
        let provider = request["provider"]
            .as_str()
            .or(role.map(|r| r.provider.as_str()))
            .ok_or_else(|| {
                format!(
                    "unknown_agent:provider is required. Agents turned on: {}.",
                    coordinator::agents_line(settings)
                )
            })?;
        // From here on only the id counts: a later rename changes nothing.
        let provider = settings.agent_id(provider).unwrap_or_else(|| provider.to_owned());
        let id = fingerprint((&request["requestId"], self.pty, self.epoch))?;
        let mut member = Member {
            provider,
            title: request["title"].as_str().map(str::to_owned),
            model: request["model"].as_str().map(str::to_owned),
            role: role.map(|r| r.id.clone()),
            tab_name: request["name"]
                .as_str()
                .ok_or("invalid_params")?
                .to_string(),
            brief: request["brief"]
                .as_str()
                .ok_or("invalid_params")?
                .to_string(),
            origin: request["origin"].as_str().map(str::to_owned),
            task: request["task"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .filter(|id| *id > 0),
            ..Default::default()
        };
        member.title = Some(super::super::worker_request::resolve_title(
            member.title.as_deref(),
            &member.brief,
        )?);
        let mut normalized = request.clone();
        if let Some(object) = normalized.as_object_mut() {
            // The next run has the same name, so a repeated request finds that
            // one as its origin. It is still the same request.
            if member.origin.is_some() {
                object.remove("origin");
                object.remove("name");
            }
            object.insert("title".into(), json!(member.title));
            if request["provider"].is_string() {
                object.insert("provider".into(), json!(member.provider));
            }
        }
        let digest = fingerprint(&normalized)?;
        let now = clock();
        self.proposals.retain(|_, p| p.current(team, now));
        if let Some(old) = self.declined.get(&id) {
            if let Some((_, started)) = Self::started_marker(old) {
                if started != digest {
                    return Err("request_conflict".into());
                }
                return Ok(json!({"proposalId":id,"status":"claimed"}));
            }
            if *old != digest {
                return Err("request_conflict".into());
            }
            return Ok(json!({"proposalId":id,"status":"declined"}));
        }
        if let Some(old) = self.proposals.get(&id) {
            if old.digest != digest {
                return Err("request_conflict".into());
            }
            return Ok(
                json!({"proposalId":id,"status":if old.member.is_some(){"pending_review"}else{"claimed"}}),
            );
        }
        if self.proposals.len() >= 16 {
            return Err("queue_full".into());
        }
        let agent = agent_command::resolve(settings, &member.provider, WORKER_SCOPE)
            .map_err(|e| match e {
                ResolveError::UnknownAgent => {
                    format!("{}:Agents turned on: {}.", e.code(), coordinator::agents_line(settings))
                }
                ResolveError::UnsupportedCommand => e.code().to_owned(),
            })?;
        team_store::compose(team, std::slice::from_ref(&member))?;
        check_model(&agent, member.model.as_deref()).map_err(|e| e.to_string())?;
        self.proposals.insert(
            id.clone(),
            Proposal {
                digest,
                revision: team.revision,
                until: now + PROPOSAL_TTL_MS,
                member: Some(member),
                claimed_member: None,
            },
        );
        Ok(json!({"proposalId":id,"status":"pending_review"}))
    }
}

/// Without a command the agent is gone or unsupported; the review says which.
pub(super) fn with_command(member: &Member, settings: &Settings) -> Value {
    let command = super::super::worker_request::display_command(settings, &member.provider);
    shown(member, command.as_deref())
}

/// The task a proposal belongs to, looked up only in this Space. A spawn
/// without a task gets one with the run's title; a follow-up joins its
/// predecessor's task until that is done, as the next work of a free worker is
/// a task of its own. The same request keeps the same task.
pub(super) fn resolve_proposal_task(
    lists: &mut tasks::TaskLists,
    coordinator: &Coordinator,
    space: &str,
    op: &str,
    args: &Value,
    origin_run: Option<&str>,
    now: u64,
) -> Result<Option<(u32, bool)>, String> {
    let closed_by_person = |id: u32| -> Result<(), String> {
        let task = lists.task(space, id).ok_or("not_found")?;
        if task.status.is_closed() && task.set_by == super::super::task_list::SetBy::Person {
            return Err("task_closed".into());
        }
        Ok(())
    };
    if let Some(value) = args.get("task") {
        let id = value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or("invalid_params")?;
        closed_by_person(id)?;
        return Ok(Some((id, false)));
    }
    if op != "agent_spawn" {
        if let Some(id) = origin_run.and_then(|run| lists.run_task(space, run)) {
            use super::super::task_list::Status;
            if lists.task(space, id).is_none_or(|task| task.status != Status::Done) {
                closed_by_person(id)?;
                return Ok(Some((id, false)));
            }
        }
    }
    let key = coordinator.proposal_id(args)?;
    if let Some(id) = lists.spawned_task(space, &key) {
        if lists.task(space, id).is_some() {
            closed_by_person(id)?;
            return Ok(Some((id, false)));
        }
    }
    let brief = args["brief"].as_str().ok_or("invalid_params")?;
    let title = super::super::worker_request::resolve_title(args["title"].as_str(), brief)?;
    let task = lists.create(space, &title, "", now)?;
    lists.remember_spawn(space, key, task.id);
    Ok(Some((task.id, true)))
}

/// Formats one `task_update` error; a stale revision carries the current task.
pub(super) fn task_update_error(error: super::super::task_list::TaskError) -> String {
    if error.code == "stale_context" {
        if let Some(task) = &error.task {
            return format!(
                "stale_context:{}",
                json!({
                    "task": task.id,
                    "revision": task.revision,
                    "status": task.status.as_str(),
                })
            );
        }
    }
    tasks::error_code(error)
}

/// Submits a request after `resolve_proposal_task`; a task created for a
/// request that was refused or never proposed is removed again.
#[allow(clippy::too_many_arguments)]
pub(super) fn submit_agent_task(
    c: &mut Coordinator,
    tasklists: &mut tasks::TaskLists,
    space: &str,
    request: &Value,
    created: Option<u32>,
    team: &Team,
    settings: &Settings,
    capacity: impl FnOnce() -> Option<Value>,
) -> Result<(Value, bool), String> {
    let remove = |tasklists: &mut tasks::TaskLists, id: Option<u32>| {
        if let Some(id) = id {
            tasklists.discard(space, id);
        }
    };
    match c.submit_agent(request, team, settings, capacity) {
        Ok((result, fresh)) => {
            let kept = matches!(result["status"].as_str(), Some("pending_review" | "claimed"));
            if !kept {
                remove(tasklists, created);
            }
            Ok((result, fresh))
        }
        Err(error) => {
            remove(tasklists, created);
            Err(error)
        }
    }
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
        self.waiting(now, "").any(|m| m.origin.as_deref() == Some(run))
    }

    fn waiting<'a>(&'a self, now: u64, except: &'a str) -> impl Iterator<Item = &'a Member> {
        self.proposals
            .iter()
            .filter(move |(id, p)| p.until > now && *id != except)
            .filter_map(|(_, p)| p.member.as_ref().or(p.claimed_member.as_ref()))
    }

    /// Whether a proposal for this task still waits for the person, also while
    /// it is open in a review.
    pub(super) fn proposes(&self, task: u32, now: u64) -> bool {
        self.live
            && self.proposals.values().any(|p| {
                p.until > now
                    && p.member.as_ref().or(p.claimed_member.as_ref()).and_then(|m| m.task)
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
            .map(|(id, p)| (id.clone(), p.until, p.member.clone().expect("checked above")))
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

pub(super) struct PendingStart {
    pub(super) space_id: String,
    pub(super) boot_id: String,
    pub(super) activation_epoch: u64,
    pub(super) request_id: String,
    pub(super) proposal_id: String,
    pub(super) digest: String,
    pub(super) member: Member,
    pub(super) owner_key: String,
    pub(super) caller: Caller,
    pub(super) allow_id: Option<u64>,
    pub(super) coordinator_pty: u32,
    pub(super) team_revision: u32,
    pub(super) host_session: String,
}

/// Rechecks at Reserve and Approve that the starting context is still the one
/// the decision saw: the same valid coordinator, the same team revision and,
/// for an allowance start, the same allowance.
pub(super) fn auto_guard(
    start: &PendingStart,
    team: &Team,
    valid_coordinator: Option<&Coordinator>,
) -> Result<(), String> {
    let Some(coordinator) = valid_coordinator else {
        return Err("stale_context".into());
    };
    if coordinator.pty != start.coordinator_pty || team.revision != start.team_revision {
        return Err("stale_context".into());
    }
    if let Some(id) = start.allow_id {
        if coordinator
            .allow
            .as_ref()
            .is_none_or(|allow| allow.id != id)
        {
            return Err("stale_context".into());
        }
    }
    Ok(())
}

pub(super) type VerifyCaller<'a> =
    &'a dyn Fn(&allow::CallerProof, &SpaceMeta) -> Result<(String, Permissions), String>;

pub(super) struct AdmitCtx<'a> {
    pub(super) meta: &'a SpaceMeta,
    pub(super) team: &'a Team,
    pub(super) settings: &'a Settings,
    pub(super) root: &'a str,
    pub(super) space_id: &'a str,
    pub(super) boot_id: &'a str,
    pub(super) epoch: u64,
    pub(super) followup_ends_live: bool,
    /// A follow-up to a worker this host started itself, not by a person.
    pub(super) followup_own: bool,
    pub(super) verify: VerifyCaller<'a>,
    pub(super) seq: &'a mut u64,
}

/// Decides whether a fresh proposal starts without a click. It claims the
/// proposal only when it fits, and admits the allowance slot before the lock
/// is released so two calls at once cannot pass total or atOnce.
pub(super) fn admit_auto(
    c: &mut Coordinator,
    proposal_id: &str,
    ctx: AdmitCtx<'_>,
    now: u64,
) -> Option<PendingStart> {
    let coordinator_pty = c.pty;
    let proposal = c.proposals.get(proposal_id)?;
    if !proposal.current(ctx.team, now) {
        return None;
    }
    let member = proposal.member.clone()?;
    let digest = proposal.digest.clone();
    let (caller, allow_id) = match ctx.team.approval_mode() {
        super::super::worker_roles::Approval::Always => {
            if member.origin.is_some() && !ctx.followup_own {
                return None;
            }
            (Caller::host(ctx.meta), None)
        }
        super::super::worker_roles::Approval::Ask => {
            let allow = c.allow.as_ref()?;
            let checked = allow
                .check(
                    ctx.meta,
                    ctx.team,
                    ctx.settings,
                    ctx.root,
                    ctx.verify,
                )
                .map(|_| allow.id);
            let id = match checked {
                Ok(id) => id,
                Err(reason) => {
                    if let Some(allow) = c.allow.take() {
                        allow::log_allow_end(ctx.space_id, allow.id, &reason);
                    }
                    return None;
                }
            };
            if member.role.is_some()
                || !member.skills.is_empty()
                || !member.task_skills.is_empty()
                || ctx.followup_ends_live
            {
                return None;
            }
            let caller = {
                let allow = c.allow.as_mut()?;
                if allow.id != id
                    || allow
                        .admits(&member.provider, member.model.as_deref())
                        .is_err()
                {
                    return None;
                }
                let caller = allow.caller.caller();
                allow.used = allow.used.saturating_add(1);
                allow.active = allow.active.saturating_add(1);
                caller
            };
            (caller, Some(id))
        }
    };
    let proposal = c.proposals.get_mut(proposal_id)?;
    let member = proposal.member.take()?;
    *ctx.seq = ctx.seq.saturating_add(1);
    let n = *ctx.seq;
    Some(PendingStart {
        space_id: ctx.space_id.to_owned(),
        boot_id: ctx.boot_id.to_owned(),
        activation_epoch: ctx.epoch,
        request_id: format!("auto-{n}"),
        proposal_id: proposal_id.to_owned(),
        digest,
        member: member.clone(),
        owner_key: format!("auto-session-{n}"),
        caller,
        allow_id,
        coordinator_pty,
        team_revision: ctx.team.revision,
        host_session: Caller::host_session(ctx.meta).unwrap_or_default(),
    })
}

pub(super) fn worker_op_supported(op: &str) -> bool {
    matches!(op, "" | "task_inbox" | "task_report")
}

/// The worker run a terminal call belongs to, if any.
pub(super) fn matching_worker(
    live: &mut HashMap<String, Live>,
    pane: u32,
    pty: u32,
    current: impl Fn(&Live) -> bool,
) -> Option<(String, &mut Live)> {
    let key = live
        .iter()
        .find(|(_, run)| run.pty == pty && run.pane == pane && current(run))
        .map(|(id, _)| id.clone())?;
    live.get_mut(&key).map(|run| (key, run))
}

/// The bound coordinator a terminal call belongs to; an unbound terminal
/// gets permission_denied.
pub(super) fn coordinator_for_caller<'a>(
    coordinators: &'a mut HashMap<String, Coordinator>,
    space: &str,
    pane: u32,
    pty: u32,
) -> Result<&'a mut Coordinator, String> {
    let c = coordinators.get_mut(space).ok_or("permission_denied")?;
    if c.pane != pane || c.pty != pty {
        return Err("permission_denied".into());
    }
    Ok(c)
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

/// The next task reuses what the owner approved for this run, role or not.
fn follow_up(run: &continuation::Past, op: &str, args: &Value, name: &str) -> Value {
    let mut request = args.clone();
    request["role"] = json!(run.role);
    request["provider"] = json!(run.provider);
    request["model"] = json!(run.model);
    request["name"] = json!(name);
    request["worker"] = json!(run.name);
    request["operation"] = json!(op);
    request["origin"] = json!(run.run);
    request
}

/// The worker of this coordinator that can take a task for this agent: the one
/// used last. In "always" mode only a worker Tyller started itself, because the
/// next task of any other one waits for a person.
fn free_worker<'a>(
    live: &'a HashMap<String, Live>,
    c: &Coordinator,
    space: &str,
    epoch: u64,
    root: &str,
    agent: (&str, Option<&str>),
    host_session: Option<&str>,
) -> Option<&'a Live> {
    let now = clock();
    live.iter()
        .filter(|(id, r)| {
            r.is_free()
                && r.space == space
                && r.epoch == epoch
                && r.coordinator == Some(c.pty)
                && (r.provider.as_str(), r.model.as_deref()) == agent
                && r.talk.ran_in(root)
                && host_session.is_none_or(|host| r.owner_session == host)
                && !c.follows(id, now)
        })
        .map(|(_, r)| r)
        .max_by_key(|r| (r.updated_at, r.started_at))
}

/// The answer to a spawn while such a worker is free. It says all that is
/// needed, also to a caller that does not know this status.
fn worker_free(run: &Live, cli: Option<&str>) -> Value {
    let program = crate::modules::agent_adapters::reach::program(cli);
    let name = &run.name;
    let quoted = crate::modules::agent_adapters::reach::program(Some(name));
    json!({
        "status": "worker_free",
        "name": name,
        "advice": format!(
            "No new worker was started: {name} has the same agent and is free. Give it this task \
             with agent_assign, or run `{program} agent assign --tab {quoted} --brief <text> \
             --request-id <id>`. Only if this must run at the same time or needs a clean start, \
             call agent_spawn again with newWorker true, or --new-worker on the command line; if \
             that is refused, end {name} with agent_stop first."
        ),
    })
}

/// The refusal of a next task for a name that no worker has, or without a name
/// the answer to a list without workers. It holds the whole next command: a
/// model that read only "not found", or `[]`, never proposed a worker.
fn no_worker(
    args: &Value,
    c: &Coordinator,
    team: &Team,
    settings: &Settings,
    cli: Option<&str>,
) -> String {
    let word = |text: &str| {
        let plain = |ch: char| ch.is_ascii_alphanumeric() || "/._-".contains(ch);
        if !text.is_empty() && text.chars().all(plain) {
            text.to_owned()
        } else {
            crate::modules::agent_adapters::reach::program(Some(text))
        }
    };
    let name = args["name"].as_str();
    if c.waiting(clock(), "").any(|m| name.is_none_or(|name| m.tab_name == name)) {
        let name = name.unwrap_or("A worker");
        return format!(
            "{name} is proposed but not started. Do not propose it again: a person must \
             approve it. Call agent_wait."
        );
    }
    let known = name
        .and_then(|name| settings.agent_id(name))
        .filter(|id| settings.agent_launch(id, WORKER_SCOPE).is_some())
        .map(|id| settings.agent_name(&id));
    let agents = match known {
        Some(_) => String::new(),
        None => format!(" Agents turned on: {}.", coordinator::agents_line(settings)),
    };
    let task = args["task"].as_u64().map_or(String::new(), |n| format!(" --task {n}"));
    let approves = match team.approval_mode() {
        Approval::Ask => " A person approves it.",
        Approval::Always => "",
    };
    format!(
        "You have no worker{}. Start {} now with agent_spawn, or run `{} agent \
         spawn --tab {} --provider {} --brief \"<text>\" --request-id {}{task}`.{approves}{agents}",
        name.map_or(String::new(), |name| format!(" named {name}")),
        if name.is_some() { "it" } else { "one" },
        word(cli.unwrap_or("tyller")),
        name.map_or("<name>".to_owned(), word),
        known.as_deref().unwrap_or("<agent>"),
        args["requestId"].as_str().map_or("<id>".to_owned(), word),
    )
}

fn public_run(id: &str, run: &Live, settings: &Settings) -> Value {
    let mut value = json!({"runId":id,"name":run.name,"title":run.title,
        "provider":settings.agent_name(&run.provider),"revision":run.task_revision,"report":run.report,
        "complete":run.complete,"status":run_status(run),"child":true,
        "startedAt":run.started_at,"updatedAt":run.updated_at,
        "conversation":conversation(run.continued)});
    if run.is_free() {
        value["free"] = json!(true);
    }
    if let Some(state) = &run.report_state {
        value["reportState"] = json!(state);
    }
    if let Some(state) = run.paste_state {
        value["pasteState"] = json!(state);
    }
    if run.paste.is_some()
        && run.paste_state != Some("typing")
        && run.is_freebuff()
    {
        value["note"] = json!("The person pastes the task into this Freebuff tab. No setting changes that.");
    }
    if let Some(model) = &run.model {
        value["model"] = json!(model);
    }
    if let Some(result) = &run.artifact {
        value["artifact"] = json!(result.path);
    }
    value
}

/// Whether the terminal prints, never what. `status` stays what the worker
/// said, so a waiting coordinator does not wake for silence.
fn add_output(row: &mut Value, last: Option<u64>, quiet: bool) {
    if let Some(at) = last {
        row["lastOutputAt"] = json!(at);
    }
    if quiet {
        row["quiet"] = json!(true);
    }
}

pub(crate) fn public_agent(
    app: &AppHandle,
    pane: u32,
    pty: u32,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
    // A proposal leads to a review: capture the login PATH before any lock.
    if matches!(op, "agent_spawn" | "agent_assign" | "task_create") {
        crate::modules::agent_command::find_freebuff_auth(app);
    }
    let mut pending: Option<PendingStart> = None;
    let result = app
        .state::<WorkspaceService>()
        .with_session(|s| dispatch_scoped(s, app, pane, pty, op, args, &mut pending));
    let mut result = result?;
    if let Some(start) = pending {
        match super::auto_start(app, start) {
            super::AutoResult::Started => {
                result["status"] = json!("starting");
                if result.get("delivery").is_some() {
                    result["delivery"] = json!("starting");
                }
            }
            super::AutoResult::LimitReached(value) => return Ok(value),
            super::AutoResult::Failed(reason) => {
                let workers = app.state::<Mutex<Workers>>();
                tasks::flush_tasks(workers.inner());
                panel_topic::sync(app, None);
                return Ok(super::AutoResult::failed_reply(&reason));
            }
            super::AutoResult::Asked => {}
        }
    }
    let workers = app.state::<Mutex<Workers>>();
    tasks::flush_tasks(workers.inner());
    if !op.is_empty() {
        panel_topic::sync(app, None);
    }
    Ok(result)
}

fn dispatch_scoped(
    s: &super::super::Session,
    app: &AppHandle,
    pane: u32,
    pty: u32,
    op: &str,
    args: &Value,
    pending: &mut Option<PendingStart>,
) -> Result<Value, String> {
    let model = &s.model;
    let cli = app
        .try_state::<crate::modules::control::ControlState>()
        .and_then(|state| state.cli_path());
    let cli = cli.as_deref();
    let ctx = resolve_control_context(model, Some(pane))
        .filter(|c| c.source == "caller")
        .ok_or("no_context")?;
    let (t, meta) =
        terminal_leaf(model, ctx.tab_id.ok_or("no_context")?, pane).ok_or("no_context")?;
    let pref = meta.orchestration.unwrap_or_default();
    let state = app.state::<PtyState>();
    if !pref.enabled
        || t.private
        || !meta.env.is_local()
        || model.is_remote_preserved(&meta.id)
        || state
            .pane_target(pane, Some(pty))
            .is_none_or(|p| p.owner.as_ref() != meta.terminal_window())
    {
        return Err("no_context".into());
    }
    let team = team_store::load(&team_store::path(
        &s.path,
        &meta.id,
        meta.root.as_deref().ok_or("no_context")?,
    )?)?;
    if !team.mcp {
        return Err("permission_denied".into());
    }
    let registry = app.state::<Mutex<Workers>>();
    let mut host = registry.lock().map_err(|_| "unavailable")?;
    let root = meta.root.as_deref().ok_or("no_context")?;
    let tasks_path = super::super::team_store::tasks_path(&s.path, &meta.id, root)?;
    host.tasks.ensure(&meta.id, tasks_path);
    host.ensure_tasklist(
        &meta.id,
        super::super::task_list::tasklist_path(&s.path, &meta.id, root)?,
    );
    let Workers {
        registry,
        live,
        tasks,
        tasklists,
        exited,
        coordinators,
        report_seq,
        auto_seq,
        ..
    } = &mut *host;
    live.values_mut().for_each(|run| run.look(&state));
    let current = |r: &Live| {
        r.space == meta.id
            && !r.manual
            && !r.hidden
            && r.epoch == u64::from(pref.activation_epoch)
            && state.pane_target(r.pane, Some(r.pty)).is_some()
            && terminal_leaf(model, r.tab, r.pane)
                .is_some_and(|(t, m)| !t.private && m.id == meta.id)
    };
    let coordinator_live = coordinators
        .get(&meta.id)
        .is_some_and(|c| c.live && c.valid(app, model, meta, &team));
    if let Some((run_id, run)) = matching_worker(live, pane, pty, current) {
        if run.complete {
            return Err("stale_context".into());
        }
        if !worker_op_supported(op) {
            return Err("permission_denied".into());
        }
        // Any call but the tool listing proves the agent has its task.
        if !op.is_empty() {
            run.called();
        }
        return match op {
            "" => Ok(json!(["task_report", "task_inbox"])),
            "task_inbox" => {
                let messages = run.inbox.list(&run_id).map_err(|e| e.code())?;
                let mut page = Vec::new();
                let mut size = 0;
                for m in messages.into_iter().rev().filter(|m| !m.withdrawn) {
                    let value = json!({"requestId":m.request_id,"message":m.text,"artifact":m.result.and_then(|r|r.path)});
                    size += value.to_string().len();
                    if size > 24000 {
                        break;
                    }
                    page.push(value);
                }
                page.reverse();
                Ok(json!(page))
            }
            "task_report" => {
                let message = args["message"].as_str().ok_or("invalid_params")?;
                let root = meta.root.as_deref().ok_or("no_context")?;
                let file = args["artifact"].as_str().map(|f| result_file(root, f)).transpose().map_err(file_refused)?;
                let state = args["state"].as_str().unwrap_or("progress");
                if !matches!(state, "progress" | "question" | "failed" | "done") {
                    return Err("invalid_params".into());
                }
                run.set_report_state(message, file, (state != "progress").then_some(state));
                // A name can move to another tab after a report. The approval
                // revision must not match a different worker's report.
                *report_seq = report_seq.checked_add(1).ok_or("revision_overflow")?;
                run.task_revision = *report_seq;
                tasks.touch(&meta.id);
                let now = clock();
                let title = run.title.clone();
                let event = match state {
                    "done" => Some(super::super::task_list::WorkerEvent::ReportedDone {
                        run: run_id.clone(),
                    }),
                    "failed" => Some(super::super::task_list::WorkerEvent::Failed {
                        run: run_id.clone(),
                        reason: Some(message.to_owned()),
                    }),
                    "progress" => Some(super::super::task_list::WorkerEvent::Progress {
                        run: run_id.clone(),
                    }),
                    _ => None,
                };
                match event {
                    Some(event) => {
                        tasklists.run_event(
                            &meta.id,
                            &run_id,
                            &title,
                            event,
                            coordinator_live,
                            now,
                        );
                    }
                    None => {
                        tasklists.link_run(&meta.id, &run_id, &title, now);
                    }
                }
                Ok(json!({"status":run_status(run)}))
            }
            _ => Err("permission_denied".into()),
        };
    }
    let c = coordinator_for_caller(coordinators, &meta.id, pane, pty)?;
    if !c.valid(app, model, meta, &team) {
        let was_live = c.live;
        if let Some(allow) = c.deactivate() {
            allow::log_allow_end(&meta.id, allow.id, "coordinator_not_live");
        }
        if was_live {
            c.cancel_proposals();
            let live_runs: Vec<String> = live
                .iter()
                .filter(|(_, run)| run.space == meta.id && !run.hidden)
                .map(|(id, _)| id.clone())
                .collect();
            tasklists.coordinator_ended(&meta.id, &live_runs, clock());
        }
        return Err("permission_denied".into());
    }
    if !op.is_empty() && c.paste_state.is_none() {
        c.paste = None;
    }
    // Work on an allowance is valid only while the bound coordinator is live.
    let settings = agent_settings(app);
    let mut runs = Vec::new();
    for (id, run) in live
        .iter_mut()
        .filter(|(_, r)| current(r) && r.coordinator == Some(pty))
    {
        if let Some(tab) = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == meta.id)
            .and_then(|s| s.tabs.iter().find(|t| t.id == run.tab))
        {
            run.name.clone_from(&tab.title);
        }
        let mut row = public_run(id, run, &settings);
        if let Some(target) = state.pane_target(run.pane, Some(run.pty)) {
            add_output(&mut row, target.link.last_output(), target.link.quiet_since().is_some());
        }
        runs.push(row);
    }
    match op {
        "" => Ok(json!([
            "agent_list",
            "agent_status",
            "agent_spawn",
            "agent_stop",
            "task_create",
            "task_update",
            "task_list",
            "task_send",
            "task_artifact",
            "agent_assign",
            "task_complete"
        ])),
        "task_create" if args.get("name").is_none() => {
            let title = args["title"].as_str().ok_or("invalid_params")?;
            let note = args["note"].as_str().unwrap_or("");
            let request_id = args["requestId"].as_str().ok_or("invalid_params")?;
            let task = tasklists.agent_create(
                &meta.id,
                pane,
                u64::from(pref.activation_epoch),
                request_id,
                title,
                note,
                clock(),
            )?;
            Ok(json!({
                "task":task.id,
                "revision":task.revision,
                "status":task.status.as_str(),
            }))
        }
        "task_update" => {
            let task_id = args["task"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
                .ok_or("invalid_params")?;
            let revision = args["revision"].as_u64().ok_or("invalid_params")?;
            let status = match args["status"].as_str() {
                Some(value) => Some(
                    super::super::task_list::Status::parse(value)
                        .ok_or("invalid_params")?,
                ),
                None => None,
            };
            let change = super::super::task_list::Change {
                title: args["title"].as_str().map(str::to_owned),
                note: args["note"].as_str().map(str::to_owned),
                status,
            };
            if change.title.is_none() && change.note.is_none() && change.status.is_none() {
                return Err("invalid_params".into());
            }
            let worker = tasklists.worker(&meta.id, task_id, live);
            let task = tasklists
                .agent_update_detail(
                    &meta.id,
                    pane,
                    task_id,
                    revision,
                    change,
                    worker,
                    clock(),
                )
                .map_err(task_update_error)?;
            if task.status.is_closed() {
                c.proposals.retain(|_, proposal| {
                    proposal
                        .member
                        .as_ref()
                        .and_then(|member| member.task)
                        != Some(task_id)
                });
            }
            Ok(json!({
                "task":task.id,
                "revision":task.revision,
                "status":task.status.as_str(),
            }))
        }
        "task_list" => Ok(tasks::agent_list_json(
            &meta.id,
            tasklists,
            live,
            Some(c),
            clock(),
        )),
        "agent_list" if runs.is_empty() => Ok(json!({
            "workers": [],
            "next": no_worker(args, c, &team, &settings, cli),
        })),
        "agent_list" => Ok(json!(runs)),
        "task_send" | "task_artifact" => {
            let key = args["id"].as_str().ok_or("invalid_params")?;
            let run = live
                .get_mut(key)
                .filter(|r| current(r) && !r.complete && r.coordinator == Some(pty))
                .ok_or("not_found")?;
            let root = meta.root.as_deref().ok_or("no_context")?;
            let file = args["artifact"].as_str().map(|path| confine_to_root(root, path));
            let file = file.transpose().map_err(file_refused)?;
            run.inbox
                .send(
                    "coordinator",
                    key,
                    args["requestId"].as_str().ok_or("invalid_params")?,
                    args["message"].as_str().ok_or("invalid_params")?,
                    file.as_ref().map(|(root, _)| root.as_str()),
                    file.as_ref().map(|(_, path)| path.as_str()),
                )
                .map_err(|e| e.code())?;
            if run.answered() {
                tasks.touch(&meta.id);
            }
            Ok(json!({"status":"delivered","runId":key}))
        }
        "agent_spawn" => {
            let epoch = u64::from(pref.activation_epoch);
            let mut request = args.clone();
            let wants_new = request
                .as_object_mut()
                .and_then(|r| r.remove("newWorker"))
                .is_some_and(|v| v == true);
            let proposal_id = c.proposal_id(args)?;
            let known = c.declined.contains_key(&proposal_id)
                || c.proposals
                    .get(&proposal_id)
                    .is_some_and(|proposal| proposal.until > clock());
            if let Some(name) = args["provider"].as_str().filter(|_| !wants_new && !known) {
                let id = settings.agent_id(name).unwrap_or_else(|| name.to_owned());
                let host = match team.approval_mode() {
                    Approval::Always => Some(Caller::host_session(meta)?),
                    Approval::Ask => None,
                };
                let agent = (id.as_str(), args["model"].as_str());
                if let Some(run) =
                    free_worker(live, c, &meta.id, epoch, root, agent, host.as_deref())
                {
                    return Ok(worker_free(run, cli));
                }
            }
            let at_limit = !known
                && team.approval_mode() == Approval::Always
                && allow::at_capacity(live, &meta.id, epoch);
            let mut created = None;
            if !at_limit {
                if let Some((id, new_task)) = resolve_proposal_task(
                    tasklists,
                    c,
                    &meta.id,
                    "agent_spawn",
                    args,
                    None,
                    clock(),
                )? {
                    request["task"] = json!(id);
                    if new_task {
                        created = Some(id);
                    }
                }
            }
            let capacity = || {
                if team.approval_mode() != Approval::Always
                    || !allow::at_capacity(live, &meta.id, epoch)
                {
                    return None;
                }
                let finished = Caller::host_session(meta)
                    .is_ok_and(|host| allow::finished_own(live, pty, &meta.id, epoch, &host));
                Some(allow::limit_reached(finished, cli))
            };
            let (result, fresh) = submit_agent_task(
                c,
                tasklists,
                &meta.id,
                &request,
                created,
                &team,
                &settings,
                capacity,
            )?;
            if fresh {
                if let Some(id) = result["proposalId"].as_str() {
                    let verify =
                        |proof: &allow::CallerProof, meta: &SpaceMeta| proof.caller().context(app, meta);
                    *pending = admit_auto(
                        c,
                        id,
                        AdmitCtx {
                            meta,
                            team: &team,
                            settings: &settings,
                            root: meta.root.as_deref().unwrap_or_default(),
                            space_id: &meta.id,
                            boot_id: s.stamp.boot_id.as_str(),
                            epoch,
                            followup_ends_live: false,
                            followup_own: false,
                            verify: &verify,
                            seq: auto_seq,
                        },
                        clock(),
                    );
                }
            }
            Ok(result)
        }
        "task_create" | "agent_assign" => {
            let named = |p: &continuation::Past| {
                p.space == meta.id
                    && p.epoch == u64::from(pref.activation_epoch)
                    && p.coordinator == Some(pty)
                    && args["name"] == p.name
            };
            // A process that has just exited may not be recorded yet.
            let gone = |r: &Live| state.pane_target(r.pane, Some(r.pty)).is_none();
            let mut found: Vec<_> = live
                .iter()
                .filter(|(_, r)| current(r) || gone(r))
                .filter_map(|(id, r)| continuation::Past::of(id, r))
                .filter(|p| named(p))
                .collect();
            if found.is_empty() {
                found.extend(exited.iter().filter(|p| named(p)).cloned());
            }
            let past = found.pop().ok_or_else(|| {
                format!("not_found:{}", no_worker(args, c, &team, &settings, cli))
            })?;
            if !found.is_empty() {
                return Err("ambiguous_name".into());
            }
            let root = meta.root.as_deref().unwrap_or_default();
            let epoch = u64::from(pref.activation_epoch);
            let mut args_with_task = args.clone();
            let mut created = None;
            if let Some((id, new_task)) = resolve_proposal_task(
                tasklists,
                &*c,
                &meta.id,
                op,
                args,
                Some(&past.run),
                clock(),
            )? {
                args_with_task["task"] = json!(id);
                if new_task {
                    created = Some(id);
                }
            }
            // Two next tasks for one worker: the second gets its own tab.
            let own_id = c.proposal_id(args)?;
            let now = clock();
            let same_tab = past.gives_tab(model)
                && !c.waiting(now, &own_id).any(|m| m.origin.as_deref() == Some(&past.run))
                && (!past.freebuff || live.contains_key(&past.run));
            let open = live.contains_key(&past.run);
            let name = continuation::free_name(&past.name, |name| {
                !same_tab && live.values().any(|r| r.space == meta.id && r.name == name)
                    || c.waiting(now, &own_id).any(|m| m.tab_name == name)
            });
            let request = follow_up(&past, op, &args_with_task, &name);
            let capacity = || {
                if team.approval_mode() != Approval::Always
                    || same_tab && open
                    || !allow::at_capacity(live, &meta.id, epoch)
                {
                    return None;
                }
                let finished = Caller::host_session(meta)
                    .is_ok_and(|host| allow::finished_own(live, pty, &meta.id, epoch, &host));
                Some(allow::limit_reached(finished, cli))
            };
            let (mut result, fresh) = submit_agent_task(
                c,
                tasklists,
                &meta.id,
                &request,
                created,
                &team,
                &settings,
                capacity,
            )?;
            if result["status"] == "limit_reached" {
                return Ok(result);
            }
            // A repeated request meets the run it started, not the old one.
            if result["status"] != "pending_review" {
                return Ok(result);
            }
            let why_new = past.why_new(&settings, model, root);
            let continues = why_new.is_none();
            result["delivery"] = json!("new_run_requires_review");
            result["conversation"] = json!(conversation(continues));
            if let Some(reason) = why_new {
                result["conversationReason"] = json!(reason);
            }
            result["name"] = json!(name);
            result["sameTab"] = json!(same_tab);
            if fresh {
                if let Some(id) = result["proposalId"].as_str() {
                    let live_process = live
                        .get(&past.run)
                        .is_some_and(|r| state.pane_target(r.pane, Some(r.pty)).is_some());
                    let host_session = Caller::host_session(meta)?;
                    let followup_own = past.own_for(&host_session);
                    let verify =
                        |proof: &allow::CallerProof, meta: &SpaceMeta| proof.caller().context(app, meta);
                    *pending = admit_auto(
                        c,
                        id,
                        AdmitCtx {
                            meta,
                            team: &team,
                            settings: &settings,
                            root,
                            space_id: &meta.id,
                            boot_id: s.stamp.boot_id.as_str(),
                            epoch,
                            followup_ends_live: live_process
                                && (continues || same_tab && !past.freebuff),
                            followup_own,
                            verify: &verify,
                            seq: auto_seq,
                        },
                        clock(),
                    );
                }
            }
            Ok(result)
        }
        "agent_status" | "task_complete" | "agent_stop" => {
            let mut matching = runs.iter().filter(|r| r["name"] == args["name"]);
            let item = matching.next().ok_or("not_found")?;
            if matching.next().is_some() {
                return Err("ambiguous_name".into());
            }
            if op == "agent_status" {
                return Ok(item.clone());
            }
            let run_id = item["runId"].as_str().ok_or("not_found")?.to_owned();
            if op == "agent_stop" {
                let epoch = u64::from(pref.activation_epoch);
                let host_session = Caller::host_session(meta)?;
                let own = live.get(&run_id).is_some_and(|r| {
                    allow::auto_stop(
                        team.approval_mode(),
                        r,
                        pty,
                        &meta.id,
                        epoch,
                        &host_session,
                    ) && current(r)
                        && state.pane_target(r.pane, Some(r.pty)).is_some()
                });
                if own {
                    let (pty_id, provider) = {
                        let r = live.get(&run_id).ok_or("not_found")?;
                        (r.pty, r.provider.clone())
                    };
                    crate::modules::pty::worker::stop(app, &state, pty_id)?;
                    let scope =
                        SpaceScope::new(s.stamp.boot_id.as_str(), &meta.id, "worker")
                            .map_err(failure)?;
                    let view = HostView {
                        scope: &scope,
                        enabled: true,
                        activation_epoch: epoch,
                        permissions: Permissions::none(),
                        now_ms: clock(),
                    };
                    let _ = registry.record_exit(&view, &run_id, &pty_id.to_string());
                    continuation::leave_run_bare(
                        live,
                        tasks,
                        exited,
                        tasklists,
                        &run_id,
                        Some("stopped"),
                        true,
                    );
                    allow::log_auto_stop(&meta.id, &provider);
                    return Ok(json!({"status":"stopped","runId":run_id}));
                }
                let r = live.get_mut(&run_id).ok_or("not_found")?;
                let key = fingerprint((&args["requestId"], pty, c.epoch, &run_id, r.revision))?;
                let now = clock();
                c.stops.retain(|_, v| v.until > now);
                if let Some(old) = c.stops.get(&key) {
                    if old.run != run_id || old.name != r.name {
                        return Err("request_conflict".into());
                    }
                } else {
                    if c.stops.len() >= 16 {
                        return Err("queue_full".into());
                    }
                    c.stops.insert(
                        key.clone(),
                        Stop {
                            run: run_id.clone(),
                            name: r.name.clone(),
                            revision: r.revision,
                            until: now + 60000,
                        },
                    );
                }
                return Ok(json!({"status":"pending_confirmation","id":key}));
            }
            {
                let r = live.get_mut(&run_id).ok_or("not_found")?;
                if item["revision"] != args["revision"] || r.report.is_none() || r.complete {
                    return Err("stale_context".into());
                }
                r.complete = true;
                r.updated_at = clock();
            }
            tasks.touch(&meta.id);
            tasklists.complete_run(&meta.id, &run_id, live, clock());

            Ok(json!({"status":"complete"}))
        }
        _ => Err("unsupported".into()),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::super::worker_roles::{Role, Skill};
    use super::*;

    #[test]
    fn declining_needs_rights_and_a_declined_request_answers_declined() {
        let team = role_less_team();
        let mut c = bound(&model_on());
        let args = json!({"name":"qa","provider":"claude","brief":"one","requestId":"req"});
        let first = c.propose(&args, &team, &Settings::default()).unwrap();
        let id = first["proposalId"].as_str().unwrap().to_owned();
        let now = clock();
        assert_eq!(
            c.decline(std::slice::from_ref(&id), &team, now, Permissions::none()).err().as_deref(),
            Some("permission denied")
        );
        assert_eq!(c.pending(&team, &Settings::default(), now).len(), 1);
        let allowed = Permissions::none().allow(Permission::Assign).allow(Permission::Approve);
        c.decline(std::slice::from_ref(&id), &team, now, allowed).unwrap();
        assert_eq!(c.pending(&team, &Settings::default(), now).len(), 0);
        assert_eq!(
            c.propose(&args, &team, &Settings::default()).unwrap(),
            json!({"proposalId":id,"status":"declined"})
        );
        for changed in [
            json!({"name":"qa","provider":"claude","brief":"one","requestId":"req","title":"Other"}),
            json!({"name":"qa","provider":"claude","brief":"two","requestId":"req"}),
        ] {
            assert_eq!(
                c.propose(&changed, &team, &Settings::default()).unwrap_err(),
                "request_conflict"
            );
        }
    }

    #[test]
    fn a_title_is_defaulted_from_the_brief_and_part_of_the_proposal() {
        let team = role_less_team();
        let mut c = bound(&model_on());
        let args = json!({"name":"qa","provider":"claude","brief":"first line\nsecond","requestId":"r"});
        let id = c.propose(&args, &team, &Settings::default()).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let member = c.claim(&[id], &team, clock()).unwrap().remove(0);
        assert_eq!(member.title.as_deref(), Some("first line"));
        assert!(member.brief.contains("first line"));

        let mut other = bound(&model_on());
        let mut titled = json!({"name":"qa","provider":"claude","brief":"b","requestId":"r","title":"One"});
        other.propose(&titled, &team, &Settings::default()).unwrap();
        titled["title"] = json!("Two");
        assert_eq!(
            other.propose(&titled, &team, &Settings::default()).unwrap_err(),
            "request_conflict"
        );
    }

    #[test]
    fn retries_never_recreate_claimed_drafts() {
        let mut c = coordinator(4, true, 2);
        let team = role_less_team();
        let mut args = json!({"name":"qa","provider":"codex","brief":"test","requestId":"one"});
        let first = c.propose(&args, &team, &Settings::default()).unwrap();
        assert_eq!(first, c.propose(&args, &team, &Settings::default()).unwrap());
        let key = first["proposalId"].as_str().unwrap().to_owned();
        assert_eq!(c.claim(&[key], &team, clock()).unwrap()[0].provider, "codex");
        assert_eq!(c.propose(&args, &team, &Settings::default()).unwrap()["status"], "claimed");
        args["brief"] = json!("different");
        assert_eq!(c.propose(&args, &team, &Settings::default()).unwrap_err(), "request_conflict");
    }
    fn saved_team(path: &std::path::Path) -> Team {
        team_store::save(
            path,
            Team {
                mcp: true,
                skills: vec![Skill { id: "lint".into(), text: "run lint".into() }],
                roles: vec![Role {
                    id: "review".into(),
                    provider: "codex".into(),
                    instructions: "review code".into(),
                    skills: vec!["lint".into()],
                }],
                ..Default::default()
            },
        )
        .unwrap()
    }

    pub(in super::super) fn coordinator(epoch: u32, live: bool, pty: u32) -> Coordinator {
        Coordinator {
            pane: 1,
            pty,
            tab: 3,
            epoch,
            proposals: HashMap::new(),
            declined: HashMap::new(),
            stops: HashMap::new(),
            live,
            name: "lead".into(),
            provider: None,
            model: None,
            started_at: 0,
            by_hand: false,
            reach_tools: false,
            ended_at: None,
            talk: Default::default(),
            paste: None,
            paste_state: None,
            allow: None,
            ending_since: None,
        }
    }

    fn bound(model: &Workspace) -> Coordinator {
        coordinator(model.spaces()[0].meta.orchestration.unwrap().activation_epoch, true, 2)
    }

    fn toggle(model: &mut Workspace, enabled: bool) {
        let meta = &model.spaces()[0].meta;
        let (space_id, now) = (meta.id.clone(), meta.orchestration.unwrap_or_default());
        model
            .apply(
                WorkspaceCommand::SetOrchestration {
                    space_id,
                    enabled,
                    expected_revision: now.revision,
                    activation_epoch: now.activation_epoch,
                },
                2.0,
            )
            .unwrap();
    }

    fn model_on() -> Workspace {
        let mut model = Workspace::new();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                1.0,
            )
            .unwrap();
        toggle(&mut model, true);
        model
    }

    #[test]
    fn off_and_on_again_never_revives_a_coordinator_binding() {
        let dir = tempfile::tempdir().unwrap();
        let team = saved_team(&dir.path().join("team.json"));
        let mut model = model_on();
        let old = bound(&model);
        assert!(old.settings_current(&model.spaces()[0].meta, &team));
        toggle(&mut model, false);
        assert!(!old.settings_current(&model.spaces()[0].meta, &team));
        toggle(&mut model, true);
        assert!(!old.settings_current(&model.spaces()[0].meta, &team));
        assert!(bound(&model).settings_current(&model.spaces()[0].meta, &team));
    }

    #[test]
    fn role_edit_or_skill_removal_invalidates_older_proposals() {
        let edits: [fn(&mut Team); 2] = [
            |team| team.roles[0].instructions = "review tests".into(),
            |team| {
                team.roles[0].skills.clear();
                team.skills.clear();
            },
        ];
        for edit in edits {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("team.json");
            let team = saved_team(&path);
            let model = model_on();
            let meta = &model.spaces()[0].meta;
            let mut old = bound(&model);
            let args = json!({"name":"qa","role":"review","brief":"test","requestId":"one"});
            let id = old.propose(&args, &team, &Settings::default()).unwrap()["proposalId"].clone();
            let ids = [id.as_str().unwrap().to_owned()];
            assert_eq!(old.pending(&team, &Settings::default(), clock()).len(), 1);

            let mut changed = team.clone();
            edit(&mut changed);
            team_store::save(&path, changed).unwrap();
            let reloaded = team_store::load(&path).unwrap();
            assert_eq!(reloaded.revision, team.revision + 1);
            // The coordinator stays bound; only what it asked for before is void.
            assert!(old.settings_current(meta, &reloaded));
            assert!(old.pending(&reloaded, &Settings::default(), clock()).is_empty());
            assert_eq!(old.claim(&ids, &reloaded, clock()).err().as_deref(), Some("expired"));
        }
    }

    #[test]
    fn saved_settings_keep_a_proposal_without_a_role_on_the_page() {
        let mut team = role_less_team();
        let mut c = bound(&model_on());
        let id = propose_named(&mut c, &team, "a");
        let reviewed = propose_named(&mut c, &team, "b");
        c.claim(std::slice::from_ref(&reviewed), &team, clock()).unwrap();
        team.revision += 1;
        c.settings_changed();
        assert_eq!(c.pending(&team, &Settings::default(), clock())[0]["id"], json!(id));
        assert!(!c.proposals.contains_key(&reviewed));
        assert!(c.claim(&[id], &team, clock()).is_ok());
    }

    #[test]
    fn provider_change_keeps_the_role() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let team = saved_team(&path);
        let model = model_on();
        let args = json!({"name":"qa","role":"review","brief":"test","requestId":"one"});
        let proposed = |team: &Team| {
            let mut c = bound(&model);
            let id = c.propose(&args, team, &Settings::default()).unwrap()["proposalId"].clone();
            c.claim(&[id.as_str().unwrap().into()], team, clock()).unwrap().remove(0)
        };
        let before = proposed(&team);

        let mut changed = team.clone();
        changed.roles[0].provider = "claude".into();
        let changed = team_store::save(&path, changed).unwrap();
        assert_eq!(
            changed.roles[0],
            Role { provider: "claude".into(), ..team.roles[0].clone() }
        );
        let after = proposed(&changed);
        assert_eq!((before.provider.as_str(), after.provider.as_str()), ("codex", "claude"));
        assert_eq!(before.role, after.role);
        assert_eq!(
            team_store::compose(&changed, &[before]).err().as_deref(),
            Some("provider_mismatch")
        );
    }

    pub(in super::super) fn role_less_team() -> Team {
        Team { mcp: true, ..Default::default() }
    }

    pub(in super::super) fn stop_for(run: &str, r: &Live, until: u64) -> Stop {
        Stop { run: run.into(), name: r.name.clone(), revision: r.revision, until }
    }

    pub(in super::super) fn propose_named(c: &mut Coordinator, team: &Team, name: &str) -> String {
        let args = json!({"name":name,"provider":"claude","brief":"test","requestId":name});
        c.propose(&args, team, &Settings::default()).unwrap()["proposalId"].as_str().unwrap().into()
    }

    #[test]
    fn group_claim_is_all_or_nothing_and_keeps_the_requested_order() {
        let team = role_less_team();
        let mut c = bound(&model_on());
        let [a, b, d] = ["a", "b", "d"].map(|n| propose_named(&mut c, &team, n));
        let now = clock();
        for bad in [vec![], vec![a.clone(), a.clone()], vec![a.clone(); 4]] {
            assert_eq!(c.claim(&bad, &team, now).err().as_deref(), Some("invalid_params"));
        }
        let missing = [a.clone(), "gone".into()];
        assert_eq!(c.claim(&missing, &team, now).err().as_deref(), Some("expired"));
        assert_eq!(c.pending(&team, &Settings::default(), now).len(), 3);
        let names: Vec<_> = c
            .claim(&[b.clone(), a.clone()], &team, now)
            .unwrap()
            .into_iter()
            .map(|m| m.tab_name)
            .collect();
        assert_eq!(names, ["b", "a"]);
        let taken = [d.clone(), a];
        assert_eq!(c.claim(&taken, &team, now).err().as_deref(), Some("already claimed"));
        assert_eq!(c.pending(&team, &Settings::default(), now)[0]["id"], json!(d));
    }

    #[test]
    fn proposals_live_a_day_a_review_ten_minutes_and_the_queue_holds_sixteen() {
        let team = role_less_team();
        let mut c = bound(&model_on());
        let id = propose_named(&mut c, &team, "w0");
        let made = c.proposals[&id].until - PROPOSAL_TTL_MS;
        assert_eq!((PROPOSAL_TTL_MS, REVIEW_TTL_MS), (86_400_000, 600_000));
        assert_eq!(c.pending(&team, &Settings::default(), made + 86_399_999).len(), 1);
        assert!(c.claim(std::slice::from_ref(&id), &team, made + 86_400_000).is_err());
        // A review that nobody finished does not keep the coordinator waiting for a day.
        c.claim(std::slice::from_ref(&id), &team, made).unwrap();
        assert_eq!(c.proposals[&id].until, made + REVIEW_TTL_MS);
        for i in 1..16 {
            propose_named(&mut c, &team, &format!("w{i}"));
        }
        let args = json!({"name":"x","provider":"claude","brief":"test","requestId":"x"});
        assert_eq!(c.propose(&args, &team, &Settings::default()).unwrap_err(), "queue_full");
    }

    #[test]
    fn a_follow_up_of_an_old_run_with_a_role_keeps_that_role() {
        let team = saved_team(&tempfile::tempdir().unwrap().path().join("team.json"));
        let mut c = bound(&model_on());
        let run = Live { role: Some("review".into()), ..super::super::tests::live("space") };
        let args = json!({"name":"tab","brief":"next","requestId":"one"});
        let past = continuation::Past::of("run", &run).unwrap();
        let request = follow_up(&past, "agent_assign", &args, "tab");
        let id = c.propose(&request, &team, &Settings::default()).unwrap()["proposalId"].clone();
        let member = c.claim(&[id.as_str().unwrap().into()], &team, clock()).unwrap().remove(0);
        assert_eq!(member.role.as_deref(), Some("review"));
        let brief = &team_store::compose(&team, &[member]).unwrap()[0].brief;
        assert!(brief.contains("review code") && brief.contains("run lint"), "{brief}");
    }

    #[test]
    fn a_provider_is_required_and_an_old_role_must_still_match_it() {
        let mut team = saved_team(&tempfile::tempdir().unwrap().path().join("team.json"));
        team.models = vec![super::super::super::worker_roles::AllowedModel {
            provider: "codex".into(),
            model: "gpt-5".into(),
        }];
        let mut c = bound(&model_on());
        for (extra, expected) in [
            (
                json!({}),
                "unknown_agent:provider is required. Agents turned on: claude, codex, antigravity, \
                 pi, opencode, grok, freebuff (the person pastes its task, no setting changes that), \
                 openclaude, commandcode, kilo.",
            ),
            (json!({"role":"gone"}), "unknown_role"),
            (json!({"role":"review","provider":"claude"}), "provider_mismatch"),
            (json!({"role":"review","model":"gpt-6"}), "model_not_allowed"),
            (json!({"provider":"codex","model":"--yolo"}), "invalid_params"),
        ] {
            let mut args = json!({"name":"qa","brief":"test","requestId":"one"});
            args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            assert_eq!(c.propose(&args, &team, &Settings::default()).unwrap_err(), expected, "{extra}");
        }
        let args = json!({"name":"qa","role":"review","model":"gpt-5","brief":"test","requestId":"one"});
        c.propose(&args, &team, &Settings::default()).unwrap();
        let member = &c.pending(&team, &Settings::default(), clock())[0]["member"];
        assert_eq!((&member["provider"], &member["model"]), (&json!("codex"), &json!("gpt-5")));
    }

    #[test]
    fn a_listed_run_tells_when_its_terminal_printed_and_keeps_its_status() {
        let run = super::super::tests::live("space");
        let plain = public_run("run", &run, &Settings::default());
        let mut row = plain.clone();
        add_output(&mut row, None, false);
        assert_eq!(row, plain);
        add_output(&mut row, Some(7), true);
        assert_eq!((&row["lastOutputAt"], &row["quiet"]), (&json!(7), &json!(true)));
        assert_eq!(row["status"], plain["status"]);
    }

    #[test]
    fn assign_without_a_role_reuses_the_provider_and_only_proposes() {
        let team = role_less_team();
        let mut c = bound(&model_on());
        let mut run = super::super::tests::live("space");
        run.role = None;
        run.model = Some("gpt-5".into());
        assert_eq!(public_run("run", &run, &Settings::default())["model"], "gpt-5");
        for (provider, ran, told) in [
            ("freebuff", "agent", true),
            ("mine", "/bin/freebuff-auth run auto", true),
            ("codex", "codex", false),
        ] {
            let waiting = Live {
                provider: provider.into(),
                ran: ran.into(),
                paste: Some("do it".into()),
                ..super::super::tests::live("space")
            };
            let shown = public_run("r", &waiting, &Settings::default());
            assert_eq!(shown["note"].is_string(), told, "{ran}");
        }
        assert!(public_run("run", &run, &Settings::default()).get("artifact").is_none());
        let path = Some("out/a.md".to_owned());
        run.set_report("done", Some(mailbox::ResultRef { root: "/private/root".into(), path }));
        let shown = public_run("run", &run, &Settings::default());
        assert_eq!((&shown["artifact"], &shown["report"]), (&json!("out/a.md"), &json!("done")));
        assert!(!shown.to_string().contains("/private/root"));
        for op in ["agent_assign", "task_create"] {
            let args = json!({"name":"tab","brief":"next","requestId":op});
            let request = follow_up(&continuation::Past::of("run", &run).unwrap(), op, &args, "tab-next");
            assert_eq!(c.propose(&request, &team, &Settings::default()).unwrap()["status"], "pending_review");
        }
        for p in c.pending(&team, &Settings::default(), clock()) {
            assert_eq!(p["member"]["provider"], "codex");
            assert_eq!(p["member"]["model"], "gpt-5");
            assert_eq!(p["member"]["tabName"], "tab-next");
            assert_eq!(p["member"]["role"], Value::Null);
        }
    }

    fn full_perms() -> Permissions {
        Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve)
            .allow(Permission::Takeover)
            .allow(Permission::Stop)
    }

    fn test_allowance(
        settings: &Settings,
        team: &Team,
        provider: &str,
        at_once: u32,
        total: u32,
    ) -> allow::Allowance {
        allow::Allowance {
            id: 1,
            providers: vec![(
                provider.to_owned(),
                allow::provider_key(settings, provider).unwrap(),
            )],
            team_revision: team.revision,
            root: String::new(),
            at_once,
            total,
            used: 0,
            active: 0,
            caller: allow::CallerProof::Desktop("main".into()),
            session: "sess".into(),
            rights: full_perms(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn admit(
        c: &mut Coordinator,
        id: &str,
        team: &Team,
        settings: &Settings,
        meta: &SpaceMeta,
        epoch: u64,
        followup_ends_live: bool,
        followup_own: bool,
        seq: &mut u64,
    ) -> Option<PendingStart> {
        let verify = |_: &allow::CallerProof, _: &SpaceMeta| {
            Ok(("sess".to_owned(), full_perms()))
        };
        admit_auto(
            c,
            id,
            AdmitCtx {
                meta,
                team,
                settings,
                root: meta.root.as_deref().unwrap_or_default(),
                space_id: &meta.id,
                boot_id: "boot",
                epoch,
                followup_ends_live,
                followup_own,
                verify: &verify,
                seq,
            },
            clock(),
        )
    }

    fn test_allowance_with_model(
        settings: &Settings,
        team: &Team,
        provider: &str,
        model: Option<&str>,
        at_once: u32,
        total: u32,
    ) -> allow::Allowance {
        allow::Allowance {
            providers: vec![allow::allows_model_entry(settings, provider, model).unwrap()],
            ..test_allowance(settings, team, provider, at_once, total)
        }
    }

    #[test]
    fn another_model_asks_and_the_same_model_starts() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = Some(test_allowance_with_model(&settings, &team, "codex", Some("gpt-5"), 3, 10));
        let mut seq = 0;
        let ask = |c: &mut Coordinator, name: &str, model: Value| {
            c.propose(
                &json!({"name":name,"provider":"codex","model":model,"brief":"b","requestId":name}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let other = ask(&mut c, "other", json!("gpt-6"));
        assert!(admit(&mut c, &other, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        assert!(c.proposals[&other].member.is_some(), "asks");
        let none = ask(&mut c, "none", Value::Null);
        assert!(admit(&mut c, &none, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        assert!(c.proposals[&none].member.is_some(), "none where one was shown asks");
        let same = ask(&mut c, "same", json!("gpt-5"));
        assert!(admit(&mut c, &same, &team, &settings, meta, epoch, false, false, &mut seq).is_some());

        // An allowance shown with no model does not cover a named model either.
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = Some(test_allowance_with_model(&settings, &team, "codex", None, 3, 10));
        let named = ask(&mut c, "named", json!("gpt-5"));
        assert!(admit(&mut c, &named, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        let plain = ask(&mut c, "plain", Value::Null);
        assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, false, false, &mut seq).is_some());
    }

    #[test]
    fn allowance_remembers_each_allowed_provider_model_pair() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let member = |model: Option<&str>| Member {
            provider: "codex".into(),
            model: model.map(str::to_owned),
            tab_name: "a".into(),
            ..Default::default()
        };
        let shown = super::super::super::worker_request::display_command(&settings, "codex").unwrap();
        let ids = vec!["p1".into(), "p2".into(), "p3".into()];
        let commands = vec![shown.clone(), shown.clone(), shown];
        let members = [member(Some("gpt-5")), member(None), member(Some("gpt-5"))];
        let allowed = allow::allow_providers(&ids, &commands, &[&members[0], &members[1], &members[2]], &settings)
            .unwrap();
        assert_eq!(allowed.len(), 2, "the same provider and model is stored once");
        assert!(allowed.iter().any(|(p, k)| p == "codex" && allow::decode_model(k) == Some("gpt-5")));
        assert!(allowed.iter().any(|(p, k)| p == "codex" && allow::decode_model(k).is_none()));
    }

    #[test]
    fn repeated_third_request_answers_claimed_before_capacity() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        let args = json!({"name":"third","provider":"codex","brief":"b","requestId":"third"});
        let (first, fresh) = c
            .submit_agent(&args, &team, &settings, || None)
            .unwrap();
        assert_eq!(first["status"], "pending_review");
        assert!(fresh);
        let id = first["proposalId"].as_str().unwrap().to_owned();
        c.claim(std::slice::from_ref(&id), &team, clock()).unwrap();
        let (again, fresh) = c
            .submit_agent(&args, &team, &settings, || {
                panic!("a known request must be answered before capacity is checked")
            })
            .unwrap();
        assert_eq!(again["status"], "claimed");
        assert!(!fresh);
        let changed = json!({"name":"third","provider":"codex","brief":"other","requestId":"third"});
        assert_eq!(
            c.submit_agent(&changed, &team, &settings, || {
                panic!("a conflicting request is answered before capacity is checked")
            })
            .unwrap_err(),
            "request_conflict"
        );
        let fourth = json!({"name":"fourth","provider":"codex","brief":"b","requestId":"fourth"});
        let (limit, fresh) = c
            .submit_agent(&fourth, &team, &settings, || Some(allow::limit_reached(true, None)))
            .unwrap();
        assert_eq!(limit["status"], "limit_reached");
        assert_eq!(limit["advice"], allow::limit_reached(true, None)["advice"]);
        assert!(!fresh);
        assert!(!c.proposals.contains_key(&c.proposal_id(&fourth).unwrap()));
    }

    #[test]
    fn a_started_request_id_keeps_answering_claimed_after_expiry_and_save() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let mut c = bound(&model_on());
        let args = json!({"name":"a","provider":"claude","brief":"b","requestId":"r"});
        let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let digest = c.proposals[&id].digest.clone();
        c.remember_started(&id, &digest);
        c.proposals.get_mut(&id).unwrap().until = 0;
        assert_eq!(
            c.propose(&args, &team, &settings).unwrap(),
            json!({"proposalId": id, "status": "claimed"})
        );
        let changed = json!({"name":"a","provider":"claude","brief":"other","requestId":"r"});
        assert_eq!(
            c.propose(&changed, &team, &settings).unwrap_err(),
            "request_conflict"
        );
        // Saving settings clears proposals but not started request ids.
        c.cancel_proposals();
        assert_eq!(
            c.propose(&args, &team, &settings).unwrap(),
            json!({"proposalId": id, "status": "claimed"})
        );
    }

    #[test]
    fn session_allowance_admits_with_its_caller_and_stops_at_each_limit() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = Some(test_allowance(&settings, &team, "codex", 1, 10));
        let mut seq = 0;
        let ask = |c: &mut Coordinator, name: &str, req: &str| {
            c.propose(
                &json!({"name":name,"provider":"codex","brief":"b","requestId":req}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let a = ask(&mut c, "a", "a");
        let b = ask(&mut c, "b", "b");
        let started = admit(&mut c, &a, &team, &settings, meta, epoch, false, false, &mut seq)
            .expect("first fits atOnce 1");
        assert_eq!(started.allow_id, Some(1));
        assert!(matches!(&started.caller, Caller::Desktop(label) if label == "main"));
        assert!(c.proposals[&a].member.is_none(), "claimed");
        let allow = c.allow.as_ref().unwrap();
        assert_eq!((allow.used, allow.active), (1, 1));
        // A second proposal at once cannot pass atOnce.
        assert!(admit(&mut c, &b, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        assert!(c.proposals[&b].member.is_some(), "stays an ordinary proposal");
        assert_eq!(c.allow.as_ref().unwrap().used, 1);

        // The active count goes down when its run leaves, never used.
        let mut live = HashMap::new();
        let mut run = super::super::tests::live(&meta.id);
        run.allow_id = Some(1);
        live.insert("r".into(), run);
        let mut tasks = tasks::Tasks::default();
        let mut tasklists = tasks::TaskLists::default();
        let mut exited = Vec::new();
        let mut coords = HashMap::new();
        coords.insert(meta.id.clone(), c);
        continuation::leave_run(
            &mut live,
            &mut tasks,
            &mut exited,
            &mut tasklists,
            &mut coords,
            "r",
            Some("stopped"),
            false,
        );
        let c = coords.get_mut(&meta.id).unwrap();
        assert_eq!(c.allow.as_ref().unwrap().active, 0);
        assert_eq!(c.allow.as_ref().unwrap().used, 1);
        assert!(admit(c, &b, &team, &settings, meta, epoch, false, false, &mut seq).is_some());

        // total reached: the next stays a proposal.
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = Some(test_allowance(&settings, &team, "codex", 3, 1));
        let t1 = ask(&mut c, "t1", "t1");
        let t2 = ask(&mut c, "t2", "t2");
        assert!(admit(&mut c, &t1, &team, &settings, meta, epoch, false, false, &mut seq).is_some());
        assert!(admit(&mut c, &t2, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        assert!(c.proposals[&t2].member.is_some());
        assert_eq!(c.allow.as_ref().unwrap().used, 1);
    }

    #[test]
    fn allowance_fit_refuses_other_agent_role_skills_and_live_followup() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let mut team = role_less_team();
        team.roles.push(Role {
            id: "review".into(),
            provider: "codex".into(),
            ..Default::default()
        });
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let mut seq = 0;
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = Some(test_allowance(&settings, &team, "codex", 3, 10));
        let propose = |c: &mut Coordinator, args: Value| {
            c.propose(&args, &team, &settings).unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let other = propose(&mut c, json!({"name":"o","provider":"claude","brief":"b","requestId":"o"}));
        assert!(admit(&mut c, &other, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        assert!(c.proposals[&other].member.is_some());
        let role = propose(&mut c, json!({"name":"r","role":"review","brief":"b","requestId":"r"}));
        assert!(admit(&mut c, &role, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        let plain = propose(&mut c, json!({"name":"p","provider":"codex","brief":"b","requestId":"p"}));
        c.proposals.get_mut(&plain).unwrap().member.as_mut().unwrap().skills = vec!["lint".into()];
        assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        c.proposals.get_mut(&plain).unwrap().member.as_mut().unwrap().skills.clear();
        assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, true, false, &mut seq).is_none());
        assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, false, false, &mut seq).is_some());
    }

    #[test]
    fn allowance_ends_on_team_root_command_mode_caller_and_rights() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let changed = super::super::super::worker_request::tests::settings("--yolo");
        let team = role_less_team();
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let allowance = test_allowance(&settings, &team, "codex", 3, 10);
        let ok = |_: &allow::CallerProof, _: &SpaceMeta| {
            Ok(("sess".to_owned(), full_perms()))
        };
        assert!(allowance.check(meta, &team, &settings, "", &ok).is_ok());
        let mut team_v = team.clone();
        team_v.revision = 1;
        let revision_changed =
            |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
        assert_eq!(
            allowance.check(meta, &team_v, &settings, "", &revision_changed).err().as_deref(),
            Some("team_revision")
        );
        let other_root = |_: &allow::CallerProof, _: &SpaceMeta| {
            Ok(("sess".to_owned(), full_perms()))
        };
        assert_eq!(
            allowance.check(meta, &team, &settings, "/other", &other_root).err().as_deref(),
            Some("root")
        );
        let changed_command = |_: &allow::CallerProof, _: &SpaceMeta| {
            Ok(("sess".to_owned(), full_perms()))
        };
        assert_eq!(
            allowance.check(meta, &team, &changed, "", &changed_command).err().as_deref(),
            Some("provider_command")
        );
        let mut always = team.clone();
        always.approval = Some(Approval::Always);
        let always_check = |_: &allow::CallerProof, _: &SpaceMeta| {
            Ok(("sess".to_owned(), full_perms()))
        };
        assert_eq!(
            allowance.check(meta, &always, &settings, "", &always_check).err().as_deref(),
            Some("approval_mode")
        );
        let other_session = |_: &allow::CallerProof, _: &SpaceMeta| {
            Ok(("other".to_owned(), full_perms()))
        };
        assert_eq!(
            allowance.check(meta, &team, &settings, "", &other_session).err().as_deref(),
            Some("caller_session")
        );
        let lost_rights = |_: &allow::CallerProof, _: &SpaceMeta| {
            let p = Permissions::none()
                .allow(Permission::Assign)
                .allow(Permission::Approve);
            Ok(("sess".to_owned(), p))
        };
        assert_eq!(
            allowance.check(meta, &team, &settings, "", &lost_rights).err().as_deref(),
            Some("caller_rights")
        );
        let revoked = |_: &allow::CallerProof, _: &SpaceMeta| Err("not granted".to_owned());
        assert_eq!(
            allowance.check(meta, &team, &settings, "", &revoked).err().as_deref(),
            Some("caller")
        );

        // A failed validation ends the allowance and leaves the proposal open.
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = Some(test_allowance(&settings, &team, "codex", 3, 10));
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let id = c
            .propose(
                &json!({"name":"a","provider":"codex","brief":"b","requestId":"a"}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned();
        let mut seq = 0;
        let verify = |_: &allow::CallerProof, _: &SpaceMeta| Err("revoked".to_owned());
        assert!(admit_auto(
            &mut c,
            &id,
            AdmitCtx {
                meta,
                team: &team,
                settings: &settings,
                root: "",
                space_id: &meta.id,
                boot_id: "boot",
                epoch,
                followup_ends_live: false,
                followup_own: false,
                verify: &verify,
                seq: &mut seq,
            },
            clock(),
        )
        .is_none());
        assert!(c.allow.is_none(), "revoked caller ends the allowance");
        assert!(c.proposals[&id].member.is_some(), "stays an ordinary proposal");
    }

    #[test]
    fn always_admits_its_own_workers_and_follow_ups_and_asks_for_a_person_worker() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = Team { mcp: true, approval: Some(Approval::Always), ..Default::default() };
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let host_session = Caller::host_session(meta).unwrap();
        let mut seq = 0;
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        let spawn = c
            .propose(
                &json!({"name":"a","provider":"codex","brief":"b","requestId":"a"}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned();
        let started = admit(&mut c, &spawn, &team, &settings, meta, epoch, false, false, &mut seq)
            .expect("always starts a new worker");
        assert_eq!(started.allow_id, None);
        assert!(matches!(&started.caller, Caller::Desktop(label) if label.starts_with("host:")));

        // A follow-up to its own host-started worker starts; a person's does not.
        let follow = c
            .propose(
                &json!({"name":"a-next","provider":"codex","brief":"next","requestId":"next","origin":"run-1"}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned();
        assert!(admit(&mut c, &follow, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
        assert!(c.proposals[&follow].member.is_some());
        assert!(admit(&mut c, &follow, &team, &settings, meta, epoch, true, true, &mut seq).is_some());

        // Stops: always only for a worker this host started itself, never for ask.
        let mut run = super::super::tests::live(&meta.id);
        run.coordinator = Some(2);
        run.epoch = epoch;
        run.owner_session = host_session.clone();
        assert!(allow::auto_stop(Approval::Always, &run, 2, &meta.id, epoch, &host_session));
        assert!(!allow::auto_stop(Approval::Ask, &run, 2, &meta.id, epoch, &host_session));
        run.owner_session = "person".into();
        assert!(!allow::auto_stop(Approval::Always, &run, 2, &meta.id, epoch, &host_session));
        run.owner_session = host_session.clone();
        run.manual = true;
        assert!(!allow::auto_stop(Approval::Always, &run, 2, &meta.id, epoch, &host_session));
    }

    #[test]
    fn whether_a_worker_is_own_is_decided_from_the_run() {
        let mut run = super::super::tests::live("space");
        run.coordinator = Some(2);
        run.epoch = 5;
        run.owner_session = "person".into();
        assert!(!allow::own_worker(&run, 2, "space", 5, "host-session"));
        assert!(!allow::auto_stop(Approval::Always, &run, 2, "space", 5, "host-session"));
        run.owner_session = "host-session".into();
        assert!(allow::own_worker(&run, 2, "space", 5, "host-session"));
        assert!(allow::auto_stop(Approval::Always, &run, 2, "space", 5, "host-session"));
        let mut live_run = super::super::tests::live("space");
        live_run.coordinator = Some(2);
        live_run.epoch = 5;
        live_run.owner_session = "host-session".into();
        let mut live = HashMap::new();
        live.insert("r".into(), live_run);
        assert!(!allow::finished_own(&live, 2, "space", 5, "host-session"));
        live.get_mut("r").unwrap().complete = true;
        assert!(allow::finished_own(&live, 2, "space", 5, "host-session"));
        live.get_mut("r").unwrap().complete = false;
        live.get_mut("r").unwrap().report = Some("done".into());
        assert!(allow::finished_own(&live, 2, "space", 5, "host-session"));
        live.get_mut("r").unwrap().taken_over = true;
        assert!(!allow::finished_own(&live, 2, "space", 5, "host-session"));
        // A taken-over worker that was returned still never counts as own.
        let mut pre = super::super::tests::live("space");
        pre.coordinator = Some(2);
        pre.epoch = 5;
        pre.owner_session = "host-session".into();
        pre.manual = false;
        pre.taken_over = true;
        assert!(!allow::own_worker(&pre, 2, "space", 5, "host-session"));
        assert!(!allow::auto_stop(Approval::Always, &pre, 2, "space", 5, "host-session"));
        assert!(!continuation::Past::of("run", &pre).unwrap().own_for("host-session"));
    }

    #[test]
    fn started_request_ids_are_bounded_dropping_the_oldest() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let mut c = bound(&model_on());
        let mut entries = Vec::new();
        for i in 0..65 {
            let request = json!({
                "name":"a","provider":"claude","brief":format!("b{i}"),
                "requestId":format!("r{i}")
            });
            let id = c.proposal_id(&request).unwrap();
            c.propose(&request, &team, &settings).unwrap();
            let digest = c.proposals[&id].digest.clone();
            c.proposals.remove(&id);
            c.remember_started(&id, &digest);
            entries.push((request, id));
        }
        let (oldest, _) = &entries[0];
        assert!(c.known_request(oldest, &team, clock()).is_none(), "the oldest dropped");
        assert_eq!(c.propose(oldest, &team, &settings).unwrap()["status"], "pending_review");
        let (kept, kept_id) = &entries[1];
        assert_eq!(c.known_request(kept, &team, clock()).as_deref(), Some(kept_id.as_str()));
        assert_eq!(c.propose(kept, &team, &settings).unwrap()["status"], "claimed");
        let changed = json!({
            "name":"a","provider":"claude","brief":"different","requestId":"r1"
        });
        assert_eq!(c.propose(&changed, &team, &settings).unwrap_err(), "request_conflict");
    }

    #[test]
    fn back_to_ask_waits_when_there_is_no_allowance_and_another_space_has_none() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        for approval in [None, Some(Approval::Ask)] {
            let team = Team { mcp: true, approval, ..Default::default() };
            let model = model_on();
            let meta = &model.spaces()[0].meta;
            let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
            let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
            c.allow = None;
            let id = c
                .propose(
                    &json!({"name":"a","provider":"codex","brief":"b","requestId":"a"}),
                    &team,
                    &settings,
                )
                .unwrap()["proposalId"]
                    .as_str()
                    .unwrap()
                    .to_owned();
            let mut seq = 0;
            assert!(admit(&mut c, &id, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
            assert!(c.proposals[&id].member.is_some());
        }
        // An allowance in one coordinator never covers another Space's coordinator.
        let team = role_less_team();
        let model = model_on();
        let epoch = u64::from(model.spaces()[0].meta.orchestration.unwrap().activation_epoch);
        let mut a = coordinator(model.spaces()[0].meta.orchestration.unwrap().activation_epoch, true, 2);
        a.allow = Some(test_allowance(&settings, &team, "codex", 3, 10));
        let mut b = coordinator(model.spaces()[0].meta.orchestration.unwrap().activation_epoch, true, 9);
        assert!(b.allow.is_none());
        let id = b
            .propose(
                &json!({"name":"b","provider":"codex","brief":"b","requestId":"b"}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned();
        let mut seq = 0;
        assert!(admit(&mut b, &id, &team, &settings, &model.spaces()[0].meta, epoch, false, false, &mut seq).is_none());
        assert!(a.allow.is_some());
    }

    #[test]
    fn a_fifth_worker_is_refused_while_four_run() {
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let mut live = HashMap::new();
        for i in 0..4 {
            let mut run = super::super::tests::live(&meta.id);
            run.coordinator = Some(2);
            run.epoch = epoch;
            run.revision = i;
            live.insert(format!("r{i}"), run);
        }
        assert!(allow::at_capacity(&live, &meta.id, epoch));
        let limited = allow::limit_reached(false, None);
        assert_eq!(limited["status"], "limit_reached");
        assert!(limited["advice"].as_str().unwrap().contains("tyller agent wait"));
        assert!(!limited["advice"].as_str().unwrap().contains("same program with `agent stop"));
        live.get_mut("r0").unwrap().complete = true;
        assert!(
            allow::at_capacity(&live, &meta.id, epoch),
            "a completed worker that is still open holds its slot"
        );
        live.remove("r0");
        assert!(!allow::at_capacity(&live, &meta.id, epoch));
    }

    #[test]
    fn limit_advice_names_the_stop_command_when_a_finished_worker_holds_a_slot() {
        let limited = allow::limit_reached(true, None);
        let advice = limited["advice"].as_str().unwrap();
        assert_eq!(limited["status"], "limit_reached");
        assert!(advice.contains("same program with `agent stop --tab"), "{advice}");
        assert!(advice.contains("try again"), "{advice}");
        let waiting = allow::limit_reached(false, None);
        assert_eq!(
            waiting["advice"],
            "Four workers are already running. Use agent_wait, or run `tyller agent wait` on the command line, and try again."
        );
        assert!(advice.contains("use agent_stop"));
        let command = advice.split('`').nth(3).expect("the advised command is quoted");
        let mut args = serde_json::Map::new();
        let mut parts = command.split_whitespace();
        assert_eq!(
            (parts.next(), parts.next()),
            (Some("agent"), Some("stop")),
            "{command}"
        );
        while let Some(flag) = parts.next() {
            let value = parts.next().expect("a flag has a value");
            let key = match flag {
                "--tab" => "name",
                "--request-id" => "requestId",
                other => panic!("unexpected flag {other} in {command}"),
            };
            assert!(args.insert(key.into(), json!(value)).is_none(), "{command}");
        }
        assert!(
            tyller_control_protocol::public::agents::validate("agent_stop", Value::Object(args)).is_ok(),
            "the CLI must accept the advice: {command}"
        );
    }

    #[test]
    fn a_question_worker_does_not_hold_a_finished_slot() {
        let mut run = super::super::tests::live("space");
        run.coordinator = Some(2);
        run.epoch = 5;
        run.owner_session = "host-session".into();
        run.set_report_state("need an answer", None, Some("question"));
        let mut live = HashMap::new();
        live.insert("r".into(), run);
        assert!(!allow::finished_own(&live, 2, "space", 5, "host-session"));
        assert_eq!(
            allow::limit_reached(false, None)["advice"],
            "Four workers are already running. Use agent_wait, or run `tyller agent wait` on the command line, and try again."
        );
    }

    #[test]
    fn agents_see_the_report_state_and_a_proposal_until_it_starts() {
        let mut run = super::super::tests::live("space");
        assert!(public_run("r", &run, &Settings::default()).get("reportState").is_none());
        run.set_report_state("half way", None, None);
        assert!(public_run("r", &run, &Settings::default()).get("reportState").is_none(), "progress is not done");
        run.set_report_state("finished", None, Some("done"));
        assert_eq!(public_run("r", &run, &Settings::default())["reportState"], "done");

        let team = role_less_team();
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let mut c = bound(&model_on());
        let mut lists = tasks::TaskLists::default();
        let id = lists.create("space", "Fix", "", clock()).unwrap().id;
        let shown = |c: &Coordinator, now: u64| {
            tasks::agent_list_json("space", &lists, &HashMap::new(), Some(c), now)["tasks"][0]["proposed"].clone()
        };
        assert_eq!(shown(&c, clock()), Value::Null);
        let args = json!({"name":"a","provider":"claude","brief":"b","requestId":"r1","task":id});
        let proposal = c.propose(&args, &team, &settings).unwrap()["proposalId"].as_str().unwrap().to_owned();
        assert_eq!(shown(&c, clock()), true);
        assert_eq!(shown(&c, clock() + PROPOSAL_TTL_MS + 1), Value::Null, "an expired proposal waits for nobody");
        let claimed = c.claim(&[proposal], &team, clock()).unwrap();
        assert_eq!(shown(&c, clock()), true, "still open in the person's review");
        assert!(c.claimed_started(&claimed[0]));
        assert_eq!(shown(&c, clock()), Value::Null);
    }

    #[test]
    fn two_equal_claims_are_each_remembered_once() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let mut c = bound(&model_on());
        let first = json!({"name":"a","provider":"claude","brief":"b","requestId":"r1"});
        let second = json!({"name":"a","provider":"claude","brief":"b","requestId":"r2"});
        let id1 = c.propose(&first, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let id2 = c.propose(&second, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let claimed = c.claim(&[id1.clone(), id2.clone()], &team, clock()).unwrap();
        assert!(c.claimed_started(&claimed[0]));
        assert!(c.claimed_started(&claimed[1]));
        c.cancel_proposals();
        for args in [&first, &second] {
            assert_eq!(c.propose(args, &team, &settings).unwrap()["status"], "claimed");
        }

        let third = json!({"name":"a","provider":"claude","brief":"b","requestId":"r3"});
        let fourth = json!({"name":"a","provider":"claude","brief":"b","requestId":"r4"});
        let id3 = c.propose(&third, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let id4 = c.propose(&fourth, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let claimed = c.claim(&[id3, id4], &team, clock()).unwrap();
        assert!(c.claimed_started(&claimed[0]));
        c.cancel_proposals();
        let statuses = [
            c.propose(&third, &team, &settings).unwrap()["status"].clone(),
            c.propose(&fourth, &team, &settings).unwrap()["status"].clone(),
        ];
        assert!(statuses.contains(&json!("claimed")), "{statuses:?}");
        assert!(statuses.contains(&json!("pending_review")), "{statuses:?}");
    }

    #[test]
    fn a_claimed_request_is_remembered_only_when_its_worker_starts() {
        let settings = super::super::super::worker_request::tests::settings("--safe");
        let team = role_less_team();
        let mut c = bound(&model_on());
        let args = json!({"name":"a","provider":"claude","brief":"b","requestId":"r"});
        let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let member = c.claim(std::slice::from_ref(&id), &team, clock()).unwrap().remove(0);
        // Saving settings or expiry leaves nothing remembered: ask again.
        c.cancel_proposals();
        assert_eq!(c.propose(&args, &team, &settings).unwrap()["status"], "pending_review");
        // Claim again and let the review expire: still nothing remembered.
        let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        c.claim(std::slice::from_ref(&id), &team, clock()).unwrap();
        c.proposals.get_mut(&id).unwrap().until = 0;
        assert_eq!(c.propose(&args, &team, &settings).unwrap()["status"], "pending_review");

        // An edited task does not match the claim and remembers nothing either.
        let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let claimed = c.claim(&[id], &team, clock()).unwrap().remove(0);
        let mut edited = claimed.clone();
        edited.brief = "other".into();
        assert!(!c.claimed_started(&edited));
        c.cancel_proposals();
        assert_eq!(c.propose(&args, &team, &settings).unwrap()["status"], "pending_review");

        // A worker of the claim started: the request answers claimed after both.
        let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let claimed = c.claim(std::slice::from_ref(&id), &team, clock()).unwrap().remove(0);
        assert!(c.claimed_started(&claimed));
        c.cancel_proposals();
        assert_eq!(
            c.propose(&args, &team, &settings).unwrap(),
            json!({"proposalId": id, "status": "claimed"})
        );
        let changed = json!({"name":"a","provider":"claude","brief":"other","requestId":"r"});
        assert_eq!(
            c.propose(&changed, &team, &settings).unwrap_err(),
            "request_conflict"
        );
        assert_eq!(member.tab_name, claimed.tab_name);
    }

    #[test]
    fn a_proposed_follow_up_lists_exactly_what_reserve_will_answer() {
        use crate::modules::pty::worker::Ended;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join(if cfg!(windows) { "codex.exe" } else { "codex" });
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let mut settings = Settings::default();
        let patch = json!({"cliAgents":{"stored":{"overrides":{
            "codex":{"command":format!("'{}' --search", program.display())}}}}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let team = role_less_team();
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let space = meta.id.clone();
        let root = meta.root.clone().unwrap_or_default();
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let pty = 2;
        let mut host = Workers::default();
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, pty);
        c.talk = continuation::Talk::new(&root, Ended::fake(false));
        let mut run = super::super::tests::live(&space);
        run.coordinator = Some(pty);
        run.owner_session = "sess".into();
        run.provider = "codex".into();
        run.name = "alpha".into();
        run.report = Some("done".into());
        run.epoch = epoch;
        run.talk = continuation::Talk::new(&root, Ended::fake(true));
        run.talk.seen("sess-1");
        host.live.insert("run-1".into(), run);
        let id = c
            .propose(
                &json!({"name":"alpha-next","provider":"codex","brief":"next","requestId":"req","origin":"run-1"}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
                .as_str()
                .unwrap()
                .to_owned();
        let place = continuation::Place {
            model: &model,
            space: &space,
            root: &root,
            epoch,
            coordinator: Some(pty),
        };
        let member = c.proposals[&id].member.clone().unwrap();
        let reserve_view = |host: &Workers| {
            let resumes = host.resumes(&place, std::slice::from_ref(&member));
            let scope = ReviewScope {
                root: &root,
                session: "doc",
                epoch,
                coordinator: Some(pty),
                cli: Some("/opt/tyller-cli"),
            };
            let reviewed =
                review(&scope, &team, &settings, std::slice::from_ref(&member), &resumes).unwrap();
            member_view(
                host,
                &settings,
                &member,
                resumes[0].as_deref(),
                reviewed.members[0].title.as_deref(),
                reviewed.tools[0],
                host.seats(&place, std::slice::from_ref(&member))[0].as_ref(),
            )
        };
        let fields = [
            "provider",
            "model",
            "command",
            "title",
            "brief",
            "role",
            "skills",
            "taskSkills",
            "conversation",
            "previous",
            "sameTab",
            "tools",
        ];
        let listed = |host: &Workers| {
            host.pending_view(
                &place,
                &c,
                &team,
                &settings,
                clock(),
                Some("/opt/tyller-cli"),
            )[0]["member"]
                .clone()
        };
        let list_continued = listed(&host);
        let reserved_continued = reserve_view(&host);
        for field in fields {
            assert_eq!(
                list_continued.get(field),
                reserved_continued.get(field),
                "{field}"
            );
        }
        assert_eq!(list_continued["conversation"], "continues");
        assert_eq!(list_continued["previous"], "alpha");
        assert_eq!(list_continued["tools"], true, "a continued member also gets the tools");

        // The old conversation is no longer available: both recompute to "new",
        // and the earlier list differs from the new reserve reply.
        host.live.get_mut("run-1").unwrap().talk.lose();
        let list_new = listed(&host);
        let reserved_new = reserve_view(&host);
        for field in fields {
            assert_eq!(list_new.get(field), reserved_new.get(field), "{field}");
        }
        assert_eq!(list_new["conversation"], "new");
        assert!(list_new.get("previous").is_none());
        assert_ne!(list_continued["conversation"], reserved_new["conversation"]);
    }

    #[test]
    fn a_free_worker_is_offered_before_a_second_one_is_made() {
        use super::super::tests::live;
        let c = coordinator(5, true, 2);
        let worker = |change: &dyn Fn(&mut Live)| {
            let mut run = Live { coordinator: Some(2), name: "alpha".into(), ..live("space") };
            run.talk = continuation::Talk::new("/root", crate::modules::pty::worker::Ended::fake(false));
            run.set_report_state("done", None, Some("done"));
            change(&mut run);
            run
        };
        let find = |runs: Vec<Live>, c: &Coordinator, model, host: Option<&str>| {
            let live: HashMap<_, _> =
                runs.into_iter().enumerate().map(|(i, r)| (format!("r{i}"), r)).collect();
            free_worker(&live, c, "space", 5, "/root", ("codex", model), host)
                .map(|r| r.name.clone())
        };
        assert_eq!(find(vec![worker(&|_| {})], &c, None, None).as_deref(), Some("alpha"));
        assert!(find(vec![worker(&|r| {
            r.report_state = None;
            r.complete = true;
        })], &c, None, None).is_some(), "a completed worker is free too");
        type Case<'a> = (&'a str, &'a dyn Fn(&mut Live));
        let refused: [Case; 14] = [
            ("still running", &|r| {
                r.report = None;
                r.report_state = None;
            }),
            ("only progress", &|r| r.report_state = None),
            ("asking", &|r| r.report_state = Some("question".into())),
            ("failed", &|r| r.report_state = Some("failed".into())),
            ("failed and completed", &|r| {
                r.report_state = Some("failed".into());
                r.complete = true;
            }),
            ("taken over", &|r| {
                r.manual = true;
                r.taken_over = true;
            }),
            ("returned after a takeover", &|r| r.taken_over = true),
            ("a person types there", &|r| r.hands.typed_at = r.hands.reported_at + 1),
            ("another agent", &|r| r.provider = "claude".into()),
            ("another model", &|r| r.model = Some("gpt-5".into())),
            ("another folder", &|r| r.talk = Default::default()),
            ("another Space", &|r| r.space = "other".into()),
            ("another activation", &|r| r.epoch = 6),
            ("another coordinator, or a person's worker", &|r| r.coordinator = Some(3)),
        ];
        for (why, change) in refused {
            assert_eq!(find(vec![worker(change)], &c, None, None), None, "{why}");
        }
        assert_eq!(find(vec![worker(&|_| {})], &c, Some("gpt-5"), None), None);
        // "Always" starts a next task by itself only for Tyller's own worker.
        assert_eq!(find(vec![worker(&|_| {})], &c, None, Some("host")), None);
        assert!(find(vec![worker(&|_| {})], &c, None, Some("sess")).is_some());
        let late = worker(&|r| {
            r.name = "beta".into();
            r.updated_at += 9;
        });
        assert_eq!(find(vec![worker(&|_| {}), late], &c, None, None).as_deref(), Some("beta"));
        assert_eq!(find(Vec::new(), &c, None, None), None, "nothing is left after a restart");

        // A next task already waits for it, so more work needs another worker.
        let mut c = bound(&model_on());
        let args = json!({"name":"alpha","provider":"codex","brief":"b","requestId":"q","origin":"r0"});
        c.propose(&args, &role_less_team(), &Settings::default()).unwrap();
        let pty = c.pty;
        assert_eq!(find(vec![worker(&|r| r.coordinator = Some(pty))], &c, None, None), None);

        let answer = worker_free(&worker(&|_| {}), Some("/opt/tyller cli"));
        assert_eq!((&answer["status"], &answer["name"]), (&json!("worker_free"), &json!("alpha")));
        let advice = answer["advice"].as_str().unwrap();
        for part in ["agent_assign", "`\"/opt/tyller cli\" agent assign --tab \"alpha\"", "newWorker", "--new-worker"] {
            assert!(advice.contains(part), "{part}: {advice}");
        }
    }

    #[test]
    fn a_next_task_for_no_worker_is_answered_with_the_command_that_starts_one() {
        let (mut c, mut team, settings) = (bound(&model_on()), role_less_team(), Settings::default());
        let ask = |name: &str| json!({"name":name,"brief":"b","requestId":"r-1","task":3});
        assert_eq!(
            no_worker(&ask("opencode"), &c, &team, &settings, Some("/opt/tyller-cli")),
            "You have no worker named opencode. Start it now with agent_spawn, or run \
             `/opt/tyller-cli agent spawn --tab opencode --provider opencode --brief \"<text>\" \
             --request-id r-1 --task 3`. A person approves it."
        );
        let other = no_worker(&ask("my helper"), &c, &team, &settings, Some("/opt/tyller cli"));
        for part in ["`\"/opt/tyller cli\" agent spawn --tab \"my helper\" --provider <agent> ", "Agents turned on: claude, codex, "] {
            assert!(other.contains(part), "{part}: {other}");
        }
        team.approval = Some(Approval::Always);
        assert!(!no_worker(&ask("pi"), &c, &team, &settings, None).contains("approves"));
        let waiting = json!({"name":"pi","provider":"pi","brief":"b","requestId":"q"});
        c.propose(&waiting, &role_less_team(), &settings).unwrap();
        let text = no_worker(&ask("pi"), &c, &team, &settings, None);
        assert!(text.contains("Do not propose it again") && !text.contains("agent spawn"), "{text}");
        assert!(no_worker(&json!({}), &c, &team, &settings, None).starts_with("A worker is proposed"));
    }

    #[test]
    fn a_list_without_workers_names_the_next_command_in_one_line() {
        let (c, team, settings) = (bound(&model_on()), role_less_team(), Settings::default());
        let text = no_worker(&json!({}), &c, &team, &settings, Some("/opt/tyller-cli"));
        assert!(
            text.starts_with(
                "You have no worker. Start one now with agent_spawn, or run `/opt/tyller-cli agent \
                 spawn --tab <name> --provider <agent> --brief \"<text>\" --request-id <id>`. A \
                 person approves it. Agents turned on: claude, codex, "
            ) && !text.contains('\n'),
            "{text}"
        );
    }

    #[test]
    fn a_repeated_assign_is_the_same_request_after_its_run_started() {
        let team = role_less_team();
        let mut c = bound(&model_on());
        let args = json!({"name":"tab","brief":"next","requestId":"one"});
        let ask = |run_id: &str| {
            let run = Live { role: None, ..super::super::tests::live("space") };
            follow_up(&continuation::Past::of(run_id, &run).unwrap(), "agent_assign", &args, "tab")
        };
        let first = c.propose(&ask("run-1"), &team, &Settings::default()).unwrap();
        c.claim(&[first["proposalId"].as_str().unwrap().into()], &team, clock()).unwrap();
        // The started run has the name of the old one, so it is found as origin.
        let again = c.propose(&ask("run-2"), &team, &Settings::default()).unwrap();
        assert_eq!((&again["proposalId"], &again["status"]), (&first["proposalId"], &json!("claimed")));
        let mut other = ask("run-2");
        other["worker"] = json!("beta");
        assert_eq!(c.propose(&other, &team, &Settings::default()).unwrap_err(), "request_conflict");
    }

    #[test]
    fn a_follow_up_name_stays_a_valid_tab_name() {
        let mut run = super::super::tests::live("space");
        for (name, expected) in [
            ("a".repeat(59), "a".repeat(59)),
            ("a".repeat(64), "a".repeat(59)),
            // The cut would fall inside the last character.
            (format!("{}é", "a".repeat(58)), "a".repeat(58)),
        ] {
            run.name = name;
            let past = continuation::Past::of("run", &run).unwrap();
            let full = continuation::free_name(&past.name, |_| false);
            assert!(full.len() <= MAX_TAB_NAME_BYTES && past.name.starts_with(&full));
            let next = continuation::free_name(&past.name, |name| name == full);
            assert_eq!(next, format!("{expected}-next"));
            let third = continuation::free_name("a", |name| ["a", "a-next"].contains(&name));
            assert_eq!(third, "a-next-2");
        }
    }

    #[test]
    fn a_coordinator_names_an_agent_and_only_the_settings_give_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let claude =
            crate::modules::workspace_state::worker_request::tests::copy_program(dir.path(), "claude");
        let team = role_less_team();
        let mut settings = Settings::default();
        let command = format!("'{claude}' --mine");
        let patch = json!({"cliAgents":{"stored":{"overrides":{"claude":{"command": command}}}}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let mut c = bound(&model_on());
        let ask = |provider: &str, model: Value| {
            json!({"name":"a","provider":provider,"model":model,"brief":"b","requestId":"r",
                "command":"rm","args":["-rf"],"env":{"A":"1"}})
        };
        for (provider, model, code) in [
            ("missing", Value::Null, "unknown_agent"),
            ("freebuff", json!("x"), "model_unsupported"),
        ] {
            let error = c.propose(&ask(provider, model), &team, &settings).unwrap_err();
            assert_eq!(error.split(':').next(), Some(code));
        }
        c.propose(&ask("claude", Value::Null), &team, &settings).unwrap();
        let member = c.pending(&team, &settings, clock())[0]["member"].clone();
        assert_eq!(member["command"], format!("'{claude}' --mine --dangerously-skip-permissions"));
        assert!(member.get("args").is_none() && member.get("env").is_none());
    }

    fn labelled(label: &str, cmd: &str, other: &str) -> Settings {
        let mut settings = Settings::default();
        let patch = json!({"cliAgents":{"stored":{"custom":[
            {"id":"custom-5a3i2f3v2v0p","label":label,"command":cmd},
            {"id":"custom-zzzz","label":"Second","command":other}]}}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        settings
    }

    #[test]
    fn a_custom_agent_is_asked_for_by_its_short_name_or_its_id() {
        let team = role_less_team();
        let settings = labelled("Command Code", "cmd", "other");
        let ask = |provider: &str| json!({"name":"a","provider":provider,"brief":"b","requestId":"r"});
        let mut c = bound(&model_on());
        let first = c.propose(&ask("command-code"), &team, &settings).unwrap();
        // The id and the short name are the same request.
        assert_eq!(first, c.propose(&ask("custom-5a3i2f3v2v0p"), &team, &settings).unwrap());
        let mut run = super::super::tests::live("space");
        run.provider = "custom-5a3i2f3v2v0p".into();
        assert_eq!(public_run("r", &run, &settings)["provider"], "command-code");
    }

    #[test]
    fn a_rename_after_the_proposal_starts_the_agent_that_was_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        let [cmd, other] = ["cmd", "other"].map(|name| {
            crate::modules::workspace_state::worker_request::tests::copy_program(dir.path(), name)
        });
        let [cmd, other] = [cmd, other].map(|path| format!("'{path}'"));
        let team = role_less_team();
        let mut c = bound(&model_on());
        let ask = json!({"name":"a","provider":"command-code","brief":"b","requestId":"r"});
        let id = c.propose(&ask, &team, &labelled("Command Code", &cmd, &other)).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut renamed = labelled("Something else", &cmd, &other);
        renamed.cli_agents.stored.as_mut().unwrap().custom[1].label = "Command Code".into();
        assert_eq!(renamed.agent_id("command-code").as_deref(), Some("custom-zzzz"));
        assert_eq!(c.pending(&team, &renamed, clock())[0]["member"]["command"], cmd.as_str());
        assert_eq!(c.propose(&ask, &team, &renamed).unwrap_err(), "request_conflict");
        assert_eq!(c.claim(&[id], &team, clock()).unwrap()[0].provider, "custom-5a3i2f3v2v0p");
    }

    #[test]
    fn an_unknown_agent_is_answered_with_the_names_that_are_turned_on() {
        let mut settings = labelled("Command Code", "cmd", "other");
        settings.cli_agents.stored.as_mut().unwrap().custom[1].enabled = false;
        let mut c = bound(&model_on());
        for name in ["command", "second", "custom-gone"] {
            let ask = json!({"name":"a","provider":name,"brief":"b","requestId":"r"});
            assert_eq!(
                c.propose(&ask, &role_less_team(), &settings).unwrap_err(),
                "unknown_agent:Agents turned on: claude, codex, antigravity, pi, opencode, grok, \
                 freebuff (the person pastes its task, no setting changes that), openclaude, commandcode, \
                 kilo, command-code."
            );
        }
    }
}
