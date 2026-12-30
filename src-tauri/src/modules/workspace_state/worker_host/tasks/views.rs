//! Task lists as the panel and the agents read them.

use super::*;

pub(in super::super) fn worker_view(
    list: &TaskList,
    id: u32,
    live: &HashMap<String, Live>,
    space: &str,
) -> WorkerView {
    let Some(task) = list.task(id) else {
        return WorkerView::default();
    };
    let mut running = false;
    let mut reported_all = true;
    let mut any_live = false;
    for run_id in &task.runs {
        let Some(run) = live.get(run_id) else {
            continue;
        };
        if run.space != space || run.hidden {
            continue;
        }
        any_live = true;
        if !run.complete {
            running = true;
        }
        // A live worker may have asked another question since a saved result.
        // Failed still permits an explicit cancellation or takeover.
        if !run.has_reported() || run.inbox.pending.is_some() {
            reported_all = false;
        }
    }
    WorkerView {
        running,
        reported_done: any_live && reported_all,
    }
}

pub(in super::super) fn reasons(
    task: &ListTask,
    space: &str,
    live: &HashMap<String, Live>,
    viewer_session: Option<&str>,
    coordinator: Option<&Coordinator>,
    bot: Option<&super::delegation::Board>,
    now: u64,
) -> Vec<Reason> {
    let mut found = Vec::new();
    if task.status.is_closed() {
        return found;
    }
    let c = coordinator.filter(|c| c.live);
    let runs: Vec<(&String, &Live)> = task
        .runs
        .iter()
        .filter_map(|id| {
            let run = live.get(id)?;
            (run.space == space && !run.hidden).then_some((id, run))
        })
        .collect();
    let boards = c.map(|c| &c.board).into_iter().chain(bot);
    if boards
        .flat_map(|b| b.proposals.values())
        .any(|p| p.until > now && p.member.as_ref().and_then(|m| m.task) == Some(task.id))
    {
        found.push(Reason::Approval);
    }
    if runs.iter().any(|(_, run)| {
        run_status(run) == "question"
            && !run
                .to_coordinator(c.is_some_and(|c| Some(Owner::Terminal(c.pty)) == run.coordinator))
    }) {
        found.push(Reason::Question);
    }
    if let Some(c) = c {
        if c.stops.values().any(|stop| {
            stop.until > now
                && runs.iter().any(|(id, run)| {
                    let session = viewer_session.unwrap_or(&run.owner_session);
                    **id == stop.run && stop.matches(run, session, c.pty)
                })
        }) {
            found.push(Reason::Stop);
        }
    }
    if runs
        .iter()
        // While Tyller types the brief, there is nothing for the person to do.
        .any(|(_, run)| run_status(run) == "waiting_paste" && run.paste_state != Some("typing"))
    {
        found.push(Reason::Brief);
    }
    found
}

pub(in super::super) fn task_json(
    task: &ListTask,
    reason: Option<Reason>,
    person_revision: bool,
) -> Value {
    let shown: Shown = task_list::shown_status(task, reason);
    let set_by = serde_json::to_value(task.set_by).unwrap_or(Value::Null);
    let mut value = json!({
        "id": task.id,
        "title": task.title,
        "status": shown.status.as_str(),
        "stored": task.status.as_str(),
        "note": task.note,
        "setBy": set_by,
        "revision": task.revision,
        "runs": task.runs,
        "createdAt": task.created_at,
        "updatedAt": task.updated_at,
    });
    if !person_revision {
        value["activity"] = json!(task.activity());
    }
    if let Some(d) = task.decision.as_ref().filter(|_| !person_revision) {
        value["decision"] = json!(d);
        if let Some(flow) = task.flow.as_ref().filter(|f| f.needs_approval(false)) {
            value["decision"]["planApproval"] = json!(flow.asks_approval(d));
        }
    }
    if task.checked && !person_revision {
        value["checked"] = json!(true);
    }
    if let Some(parent) = task.parent_task {
        value["parentTask"] = json!(parent);
    }
    if task.by_worker {
        value["byWorker"] = json!(true);
    }
    if let Some(criteria) = &task.done_means {
        value["doneMeans"] = json!(criteria);
    }
    if let Some(flow) = &task.flow {
        add_flow(&mut value, task, flow, person_revision);
    }
    if !task.links.is_empty() && !person_revision {
        value["links"] = json!(task.links);
    }
    if let Some(branch) = task.branch.as_ref().filter(|_| !person_revision) {
        value["branch"] = json!(branch);
    }
    if person_revision {
        value["personRevision"] = json!(task.person_revision);
    }
    if let Some(reason) = shown.reason {
        value["reason"] = json!(reason.as_str());
    } else if let Some(until) = task.snoozed(clock()).filter(|_| !person_revision) {
        // Only an open request still asks; `stored` keeps the real status.
        value["snoozedUntil"] = json!(until);
        if task.status == Status::NeedsYou {
            value["status"] = json!(Status::Waiting.as_str());
        }
    }
    value
}

/// The panel gets every phase. An agent gets the one it is in, and the plan while it is open.
pub(in super::super) fn add_flow(
    value: &mut Value,
    task: &ListTask,
    flow: &task_list::flow::Flow,
    agent: bool,
) {
    let (steps, now) = flow.progress();
    value["kind"] = json!(flow.kind);
    if let Some(policy) = flow.test_policy {
        value["testPolicy"] = json!(policy);
    }
    if let Some(outcome) = flow.summary.as_ref().and_then(|s| s.test_outcome) {
        value["testOutcome"] = json!(outcome);
    }
    if let Some(data) = &flow.combined {
        value["combined"] = json!(true);
        if agent {
            value["combinedParts"] = data.sources();
        }
    }
    if let Some(result) = flow.review_result() {
        value["reviewResult"] = json!(result);
    }
    if let Some((passed, total)) = flow.counts() {
        value["testOutcome"] = json!(match total {
            0 if value["testOutcome"] == "not_applicable" => "not_applicable",
            0 => "untested",
            n if n == passed => "passed",
            _ => "failed",
        });
        value["testCounts"] = json!({"passed":passed,"total":total});
    }
    if agent {
        if let Some(evidence::Delivery::Exempt(reason)) = evidence::Delivery::separate(flow) {
            value["integrationExemption"] = json!(match reason {
                evidence::Exemption::NonCode => "non_code",
                evidence::Exemption::IndependentOutputs => "independent_result",
            });
        }
        value["phase"] = json!(now);
    } else {
        let step = |(phase, done): &_| json!({"name": phase, "done": done, "now": now == Some(*phase) && !task.status.is_closed()});
        value["phases"] = steps.iter().map(step).collect();
        value["summary"] = json!(flow.summary);
    }
    if !agent || !task.status.is_closed() {
        value["plan"] = json!(flow.plan);
    }
}

pub(in super::super) fn agent_list_json(
    space: &str,
    lists: &TaskLists,
    live: &HashMap<String, Live>,
    coordinator: Option<&Coordinator>,
    now: u64,
) -> Value {
    let mut open: Vec<&ListTask> = lists
        .tasks(space)
        .iter()
        .filter(|task| !task.status.is_closed())
        .collect();
    open.sort_by_key(|task| task.id);
    let mut closed: Vec<&ListTask> = lists
        .tasks(space)
        .iter()
        .filter(|task| task.status.is_closed())
        .collect();
    closed.sort_by_key(|task| {
        (
            std::cmp::Reverse(task.updated_at),
            std::cmp::Reverse(task.id),
        )
    });
    closed.truncate(10);
    let tasks: Vec<Value> = open
        .into_iter()
        .chain(closed)
        .map(|task| {
            let reason = reasons(task, space, live, None, coordinator, None, now)
                .into_iter()
                .next();
            let mut value = task_json(task, reason, true);
            if !task.status.is_closed() && coordinator.is_some_and(|c| c.proposes(task.id, now)) {
                value["proposed"] = json!(true);
            }
            let leader = super::delegation::parts::leads(live, lists.tasks(space), task);
            if let Some(leader) = leader.and_then(|id| live.get(&id)) {
                value["reportsTo"] = json!(leader.name);
            }
            value
        })
        .collect();
    json!({"tasks": tasks})
}
