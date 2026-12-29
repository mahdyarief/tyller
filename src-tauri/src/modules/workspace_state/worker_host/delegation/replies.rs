//! What a coordinator reads about its workers.

use super::*;

pub(in super::super) fn worker_op_supported(op: &str) -> bool {
    matches!(op, "" | "task_inbox" | "task_report")
}

/// The worker run a terminal call belongs to, if any.
pub(in super::super) fn matching_worker(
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
pub(in super::super) fn coordinator_for_caller<'a>(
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

/// A worker that never started has no tab or conversation to go on with, so its
/// next task is a new start of the same agent.
pub(in super::super) fn start_again(
    args: &Value,
    space: &str,
    live: &HashMap<String, Live>,
    exited: &[continuation::Past],
    tasks: &tasks::Tasks,
    lists: &tasks::TaskLists,
) -> Option<Value> {
    let name = args["name"].as_str()?;
    if live.values().any(|r| r.space == space && r.name == name)
        || exited.iter().any(|p| p.space == space && p.name == name)
    {
        return None;
    }
    let last = tasks.finished(space).iter().find(|t| t.tab_name == name)?;
    // Only a failed start ends in the moment it began.
    if last.state != "failed" || last.checkout.is_some() || last.started_at != last.ended_at {
        return None;
    }
    let mut request = args.clone();
    request["provider"] = json!(last.provider);
    request["newWorker"] = json!(true);
    for (key, value) in [("model", &last.model), ("role", &last.role)] {
        if let Some(value) = value {
            request[key] = json!(value);
        }
    }
    if args.get("task").is_none() {
        if let Some(task) = lists.run_task(space, &last.task_id) {
            request["task"] = json!(task);
        }
    }
    Some(request)
}

/// A spawn that names an open worker: a free one of the same agent gets the work
/// in its own tab, and any other keeps its name.
pub(in super::super) fn named_worker(
    args: &Value,
    (space, owner): (&str, &Owner),
    settings: &Settings,
    live: &HashMap<String, Live>,
    lists: &tasks::TaskLists,
    current: impl Fn(&Live) -> bool,
    open: impl Fn(&Live) -> bool,
) -> Result<bool, String> {
    let (Some(name), Some(agent)) = (args["name"].as_str(), args["provider"].as_str()) else {
        return Ok(false);
    };
    let Some((id, run)) = live
        .iter()
        .find(|(_, r)| r.space == space && r.name == name && !r.hidden && open(r))
    else {
        return Ok(false);
    };
    let agent = settings.agent_id(agent).unwrap_or_else(|| agent.to_owned());
    let model = args["model"].as_str();
    let same = run.provider == agent && (model.is_none() || run.model.as_deref() == model);
    if same && run.is_free() && run.coordinator.as_ref() == Some(owner) && current(run) {
        return Ok(true);
    }
    let on = lists
        .run_task(space, id)
        .map_or(String::new(), |task| format!(" on task #{task}"));
    let why = if run.is_free() {
        "is an open worker with another agent or model, or not yours".to_owned()
    } else {
        format!("is still open{on} with status {}", run_status(run))
    };
    Err(format!(
        "name_in_use:Nothing was started and no task failed: {name} {why}. Wait for it, or call \
         agent_spawn with another name and a new requestId."
    ))
}

/// The next task reuses what the owner approved for this run, role or not.
pub(super) fn follow_up(run: &continuation::Past, op: &str, args: &Value, name: &str) -> Value {
    let mut request = args.clone();
    if args.get("placement").is_none()
        && args.get("target").is_none()
        && run.talk.checkout.as_ref().is_some_and(|c| {
            c.branch.is_none() && c.task.is_some() && c.task.map(u64::from) == args["task"].as_u64()
        })
    {
        request["placement"] = json!("shared");
    }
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
pub(in super::super) fn free_worker<'a>(
    live: &'a HashMap<String, Live>,
    c: &Board,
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
                && r.coordinator.as_ref() == Some(&c.owner)
                && (!matches!(c.owner, Owner::Bot(..)) || !r.taken_over && !r.manual && !r.hidden)
                && (r.provider.as_str(), r.model.as_deref()) == agent
                && (r.talk.ran_in(root) || r.talk.checkout.as_ref().is_some_and(|p| p.root == root))
                && host_session.is_none_or(|host| r.owner_session == host)
                && !c.follows(id, now)
        })
        .map(|(_, r)| r)
        .max_by_key(|r| (r.updated_at, r.started_at))
}

/// The answer to a spawn while such a worker is free. It says all that is
/// needed, also to a caller that does not know this status.
pub(super) fn worker_free(run: &Live, cli: Option<&str>) -> Value {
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
pub(super) fn no_worker(
    args: &Value,
    c: &Board,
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
    if c.waiting(clock(), "")
        .any(|m| name.is_none_or(|name| m.tab_name == name))
    {
        let name = name.unwrap_or("A worker");
        if matches!(c.owner, Owner::Bot(..)) {
            return format!("{name} is proposed and awaiting approval. Do not repeat it or poll.");
        }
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
    let task = args["task"]
        .as_u64()
        .map_or(String::new(), |n| format!(" --task {n}"));
    if matches!(c.owner, Owner::Bot(..)) {
        return format!("No matching worker. Propose one with agent_spawn.{agents}");
    }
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

pub(super) fn public_run(id: &str, run: &Live, settings: &Settings) -> Value {
    let mut value = json!({"runId":id,"name":run.name,"title":run.title,
        "provider":settings.agent_name(&run.provider),"revision":run.task_revision,"report":run.report,
        "complete":run.complete,"status":run_status(run),"child":true,
        "startedAt":run.started_at,"updatedAt":run.updated_at,
        "conversation":conversation(run.continued)});
    placement::add(&mut value, run);
    run.show_question(&mut value, true);
    run.add_wait(&mut value);
    if run.is_free() {
        value["free"] = json!(true);
    }
    if let Some(state) = &run.report_state {
        value["reportState"] = json!(state);
    }
    if let Some(state) = run.paste_state {
        value["pasteState"] = json!(state);
    }
    if run.paste.is_some() && run.paste_state != Some("typing") && run.is_freebuff() {
        value["note"] =
            json!("The person pastes the task into this Freebuff tab. No setting changes that.");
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
pub(super) fn add_output(row: &mut Value, last: Option<u64>, quiet: bool) {
    if let Some(at) = last {
        row["lastOutputAt"] = json!(at);
    }
    if quiet {
        row["quiet"] = json!(true);
    }
}

#[cfg(test)]
mod wait_tests {
    use super::*;

    #[test]
    fn coordinator_sees_only_current_wait_evidence() {
        let mut run = super::super::super::tests::live("space");
        let read = |run: &Live| public_run("r", run, &Settings::default());
        assert!(read(&run).get("wait").is_none());
        for (result, reason) in [
            (TypeBrief::Trust, "trust"),
            (TypeBrief::AfterPrompt("sign_in"), "sign_in"),
            (TypeBrief::Question, "input"),
            (TypeBrief::Timeout, "timeout"),
            (TypeBrief::NotReady, "unknown"),
            (TypeBrief::Sent, "clear"),
        ] {
            run.type_result(result);
            let seen = read(&run);
            assert_eq!(seen["wait"]["reason"], reason);
            assert_eq!(seen["wait"]["observedAt"], run.updated_at);
            assert_eq!(seen["wait"].as_object().unwrap().len(), 3);
        }
        run.set_report_state("help", None, Some("question"));
        assert_eq!(read(&run)["wait"]["source"], "report");
        assert_eq!(read(&run)["wait"]["reason"], "input");
        assert!(run.answered());
        assert!(read(&run).get("wait").is_none());
        run.type_result(TypeBrief::Trust);
        run.manual = true;
        assert!(read(&run).get("wait").is_none());
    }
}
