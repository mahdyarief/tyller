//! What a coordinator proposed and what became of it.

use super::*;

impl Board {
    pub(in super::super) fn cancel_proposals(&mut self) {
        self.proposals.clear();
        self.claims.clear();
    }

    /// Saved settings void open reviews and what was asked for with a role.
    pub(in super::super) fn settings_changed(&mut self) {
        self.proposals
            .retain(|_, p| p.member.is_some() && !p.has_role());
    }

    /// Oldest first, so "the first four" is the same set on every list.
    #[cfg(test)]
    pub(in super::super) fn pending(
        &self,
        team: &Team,
        settings: &Settings,
        now: u64,
    ) -> Vec<Value> {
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
    pub(in super::super) fn claim(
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
                Ok((
                    id.clone(),
                    proposal.member.clone().ok_or("already claimed")?,
                ))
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

    pub(in super::super) fn decline(
        &mut self,
        ids: &[String],
        team: &Team,
        now: u64,
        permissions: Permissions,
    ) -> Result<Vec<u32>, String> {
        if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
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
            self.declined
                .retain(|_, value| Self::started_marker(value).is_some());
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

    pub(in super::super) fn proposal_id(&self, request: &Value) -> Result<String, String> {
        fingerprint((&request["requestId"], &self.owner, self.epoch))
    }

    /// This request was already proposed, declined or started.
    pub(super) fn known(&self, request: &Value) -> Result<bool, String> {
        let id = self.proposal_id(request)?;
        let open = |p: &Proposal| p.until > clock();
        Ok(self.declined.contains_key(&id) || self.proposals.get(&id).is_some_and(open))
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
    pub(in super::super) fn remember_started(&mut self, id: &str, digest: &str) {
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
        self.declined
            .insert(id.to_owned(), format!("\u{1}s\u{1}{seq}\u{1}{digest}"));
    }

    /// Remember a request once a worker of its claimed proposal has started.
    /// A closed, refused, expired or edited review matches nothing.
    pub(in super::super) fn claimed_started(&mut self, member: &Member) -> bool {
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
    pub(in super::super) fn known_request(
        &self,
        request: &Value,
        team: &Team,
        now: u64,
    ) -> Option<String> {
        let id = self.proposal_id(request).ok()?;
        let known = self.declined.contains_key(&id)
            || self
                .proposals
                .get(&id)
                .is_some_and(|p| p.current(team, now));
        known.then_some(id)
    }

    /// Creates a proposal only for a new request. A known request answers from
    /// its decision before the capacity check, so a repeated third request
    /// still answers "claimed" while the Space is full.
    pub(in super::super) fn submit_agent(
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

    pub(in super::super) fn propose(
        &mut self,
        request: &Value,
        team: &Team,
        settings: &Settings,
    ) -> Result<Value, String> {
        // Only a follow-up of a run from an older version still names a role.
        let role = match request["role"].as_str() {
            Some(id) => Some(
                team.roles
                    .iter()
                    .find(|r| r.id == id)
                    .ok_or("unknown_role")?,
            ),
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
        let provider = settings
            .agent_id(provider)
            .unwrap_or_else(|| provider.to_owned());
        let id = self.proposal_id(request)?;
        let mut member = Member {
            placement: request["placement"].as_str().map(str::to_owned),
            target: request["target"].as_str().map(str::to_owned),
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
            phase: flow::phase(request),
            ..Default::default()
        };
        member.title = Some(super::super::super::worker_request::resolve_title(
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
        let agent = agent_command::resolve(settings, &member.provider, WORKER_SCOPE).map_err(
            |e| match e {
                ResolveError::UnknownAgent => {
                    format!(
                        "{}:Agents turned on: {}.",
                        e.code(),
                        coordinator::agents_line(settings)
                    )
                }
                ResolveError::UnsupportedCommand => e.code().to_owned(),
            },
        )?;
        team_store::compose(team, std::slice::from_ref(&member))?;
        check_model(&agent, member.model.as_deref()).map_err(|e| e.to_string())?;
        self.proposals.insert(
            id.clone(),
            Proposal {
                digest,
                revision: team.revision,
                until: now + PROPOSAL_TTL_MS,
                member: Some(member),
                why: None,
                claimed_member: None,
                preview: Default::default(),
            },
        );
        Ok(json!({"proposalId":id,"status":"pending_review"}))
    }

    pub(in super::super) fn waiting<'a>(
        &'a self,
        now: u64,
        except: &'a str,
    ) -> impl Iterator<Item = &'a Member> {
        self.proposals
            .iter()
            .filter(move |(id, p)| p.until > now && *id != except)
            .filter_map(|(_, p)| p.member.as_ref().or(p.claimed_member.as_ref()))
    }
}

/// What to check the finished work against: the caller's words, else the
/// request itself, so a client that sends none still gets a task with criteria.
pub(super) fn done_means(args: &Value, request: &str) -> String {
    use tyller_control_protocol::public::agents::forbidden;
    if let Some(text) = args["doneMeans"].as_str().filter(|t| !t.trim().is_empty()) {
        return text.to_owned();
    }
    let line = request.replace(forbidden, " ");
    let words = line.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("Delivered and checked: {words}")
        .chars()
        .take(240)
        .collect()
}

/// The task a proposal belongs to, looked up only in this Space. A spawn
/// without a task gets one with the run's title; a follow-up joins its
/// predecessor's task until that is done, as the next work of a free worker is
/// a task of its own. The same request keeps the same task.
pub(in super::super) fn resolve_proposal_task(
    lists: &mut tasks::TaskLists,
    coordinator: &Board,
    space: &str,
    op: &str,
    args: &Value,
    origin_run: Option<&str>,
    now: u64,
) -> Result<Option<(u32, bool)>, String> {
    let closed_by_person = |id: u32| -> Result<(), String> {
        let task = lists.task(space, id).ok_or("not_found")?;
        if task.status.is_closed() && task.set_by == super::super::super::task_list::SetBy::Person {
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
    if op != "agent_spawn" && args["newTask"] != true {
        if let Some(id) = origin_run.and_then(|run| lists.run_task(space, run)) {
            use super::super::super::task_list::Status;
            if lists
                .task(space, id)
                .is_none_or(|task| task.status != Status::Done)
            {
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
    let title = super::super::super::worker_request::resolve_title(args["title"].as_str(), brief)?;
    let task = lists.create_with_criteria(space, &title, "", &done_means(args, brief), now)?;
    let task = flow::created(lists, space, task, args, &Team::default())?;
    lists.remember_spawn(space, key, task.id);
    Ok(Some((task.id, true)))
}

/// Formats one `task_update` error; a stale revision carries the current task.
pub(in super::super) fn task_update_error(
    error: super::super::super::task_list::TaskError,
) -> String {
    if error.code == "stale_context" {
        if let Some(task) = &error.task {
            return format!(
                "stale_context:{}",
                json!({
                    "task": task.id,
                    "revision": task.revision,
                    "status": task.status.as_str(),
                    "doneMeans": task.done_means,
                })
            );
        }
    }
    tasks::error_code(error)
}

/// Submits a request after `resolve_proposal_task`; a task created for a
/// request that was refused or never proposed is removed again.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn submit_agent_task(
    c: &mut Board,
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
            let kept = matches!(
                result["status"].as_str(),
                Some("pending_review" | "claimed")
            );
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
