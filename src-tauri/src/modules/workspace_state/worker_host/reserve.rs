//! Opening a review: the batch is reserved until a person decides.

use super::*;

pub(super) struct ReserveCall<'a> {
    pub registry: Option<&'a workspace::WorkspaceRegistry>,
    pub(super) host: &'a mut Workers,
    pub(super) view: &'a HostView<'a>,
    pub space_id: &'a str,
    pub activation_epoch: u64,
    pub request_id: &'a str,
    pub members: &'a [Member],
    pub caller: &'a Caller,
    pub session: &'a str,
    pub root: &'a str,
    pub team_path: &'a Path,
    pub settings: &'a tyller_state::settings::Settings,
    pub model: &'a Workspace,
    pub valid_coordinator: &'a dyn Fn(&delegation::Coordinator, &Team) -> bool,
    pub live_process: &'a dyn Fn(&Live) -> bool,
    pub auto_start: Option<&'a delegation::PendingStart>,
    pub cli: Option<&'a str>,
}

pub(super) struct ReservedReply {
    pub members: Vec<Value>,
    pub approval_id: String,
    pub briefs: Vec<String>,
}

pub(super) fn reserve_action(call: ReserveCall<'_>) -> Result<ReservedReply, String> {
    let team = super::super::team_store::load(call.team_path)?;
    let valid = call
        .host
        .coordinators
        .get(call.space_id)
        .filter(|c| (call.valid_coordinator)(c, &team));
    let terminal = valid.map(|c| Owner::Terminal(c.pty));
    let coordinator = call.host.review_owner(
        call.space_id,
        call.root,
        call.activation_epoch,
        call.session,
        call.members,
        call.request_id,
        &team,
        call.auto_start,
        terminal,
    )?;
    let mut new_tasks = 0usize;
    for member in call.members {
        match member.task {
            Some(id) => {
                call.host.tasklists.recall(call.space_id, id)?;
                let task = call
                    .host
                    .tasklists
                    .task(call.space_id, id)
                    .ok_or("not_found")?;
                if task.status.is_closed()
                    && task.set_by == super::super::task_list::SetBy::Person
                    && call.auto_start.is_some()
                {
                    return Err("task_closed".into());
                }
            }
            None => new_tasks += 1,
        }
    }
    call.host
        .tasklists
        .check_queue_room(call.space_id, new_tasks)?;

    let scope = ReviewScope {
        root: call.root,
        session: call.session,
        epoch: call.activation_epoch,
        coordinator: coordinator.clone(),
        cli: call.cli,
    };
    let place = continuation::Place {
        model: call.model,
        space: call.space_id,
        root: call.root,
        epoch: call.activation_epoch,
        coordinator: coordinator.clone(),
    };
    let resumes = call.host.resumes(&place, call.members);
    let Review {
        members: effective,
        continues,
        tools,
        digest,
        launches,
    } = review(&scope, &team, call.settings, call.members, &resumes)?;
    let seats = call.host.seats(&place, call.members);
    call.host.check_retry(
        call.view,
        call.members,
        seats.first().and_then(Option::as_ref),
        call.auto_start.is_some(),
        false,
    )?;
    if call
        .auto_start
        .is_some_and(|s| s.allow_id.is_some() || s.clean_only)
    {
        for (i, member) in call.members.iter().enumerate() {
            if !call.host.ends_live(member, continues[i], seats[i].as_ref()) {
                continue;
            }
            let Some(origin) = member.origin.as_deref() else {
                continue;
            };
            if call
                .host
                .live
                .get(origin)
                .is_some_and(|run| (call.live_process)(run))
            {
                return Err("stale_context".into());
            }
        }
    }
    let placements = placement::review(
        call.registry,
        call.root,
        call.space_id,
        call.session,
        &effective,
        &call.host.tasklists,
    )?;
    if call.auto_start.is_some_and(|s| s.clean_only) {
        let [placement] = placements.as_slice() else {
            return Err("stale_context".into());
        };
        if !placement.clean_worktree()
            || seats.iter().flatten().any(|seat| seat.freebuff)
            || tyller_state::settings::starts_freebuff(&effective[0].provider, &launches[0].command)
        {
            return Err("stale_context".into());
        }
    }
    let mut members_view: Vec<Value> = call
        .members
        .iter()
        .enumerate()
        .map(|(i, m)| {
            delegation::member_view(
                call.host,
                call.settings,
                m,
                resumes.get(i).and_then(Option::as_deref),
                effective.get(i).and_then(|e| e.title.as_deref()),
                tools.get(i).copied().unwrap_or(false),
                seats[i].as_ref(),
            )
        })
        .collect();
    for (member, placement) in members_view.iter_mut().zip(&placements) {
        member["checkout"] = json!(placement.summary("review"));
    }
    let key = fingerprint((
        &call.session,
        &call.space_id,
        call.activation_epoch,
        call.request_id,
    ))?;
    let deadline = call.view.now_ms + delegation::REVIEW_TTL_MS;
    let owner = ticket_owner(call.caller, call.auto_start.map(|s| s.owner_key.as_str()));
    call.host
        .void_reviews(call.space_id, |t| t.owner == owner && t.key != key);
    if call.host.tickets.len() >= 128 && !call.host.tickets.values().any(|t| t.key == key) {
        return Err("busy".into());
    }
    let specs = effective
        .iter()
        .zip(&seats)
        .map(|(m, seat)| {
            let used = |name: &str| {
                call.host
                    .live
                    .values()
                    .any(|r| r.space == call.space_id && r.name == name)
            };
            Ok(MemberSpec {
                // The old worker may have been taken over since the proposal.
                tab_name: if m.origin.is_some() && seat.is_none() {
                    continuation::free_name(&m.tab_name, used)
                } else {
                    m.tab_name.clone()
                },
                provider: m.provider.clone(),
                fingerprint: fingerprint(m)?,
                replaces: seat.as_ref().map(|p| p.run.clone()),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let batch = call
        .host
        .registry
        .reserve_batch(
            call.view,
            ReserveRequest {
                idempotency_key: key.clone(),
                fingerprint: fingerprint((&digest, &placements))?,
                deadline_ms: deadline,
                members: specs,
            },
        )
        .map_err(failure)?;
    let approval_id = batch.approval_id.clone();
    let briefs = effective.iter().map(|m| m.brief.clone()).collect();
    let task_closed: Vec<u32> = call
        .members
        .iter()
        .filter_map(|member| member.task)
        .filter(|id| {
            call.host
                .tasklists
                .task(call.space_id, *id)
                .is_some_and(|task| {
                    task.status.is_closed() && task.set_by == super::super::task_list::SetBy::Person
                })
        })
        .collect();
    call.host
        .tickets
        .entry(approval_id.clone())
        .or_insert(Ticket {
            space: call.space_id.to_owned(),
            owner,
            key,
            digest,
            batch,
            deadline,
            state: TicketState::Pending,
            resumes,
            seats: seats
                .iter()
                .map(|s| s.as_ref().map(|p| p.run.clone()))
                .collect(),
            task_closed,
            placements,
        });
    Ok(ReservedReply {
        members: members_view,
        approval_id,
        briefs,
    })
}
