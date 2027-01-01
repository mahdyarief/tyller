//! How the Coordinator's calls meet the phases of a task.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]

use super::super::super::task_list::{flow, Change, Status, Task, TaskError};
use super::*;

pub(super) fn phase(args: &Value) -> Option<flow::Phase> {
    serde_json::from_value(args["phase"].clone()).ok()
}

/// Whether this Coordinator may start the worker now. A terminal has no kinds or plans.
pub(super) fn may_start(
    owner: &Owner,
    lists: &tasks::TaskLists,
    (space, id): (&str, u32),
    worker: &str,
    args: &Value,
    team: &Team,
) -> Result<(), String> {
    if !matches!(owner, Owner::Bot(..)) {
        return Ok(());
    }
    let list = lists.list(space).ok_or("not_found")?;
    if let Some(requested) = args.get("testPolicy") {
        let saved = list.task(id).and_then(|t| t.flow.as_ref()?.test_policy);
        if json!(saved) != *requested {
            return Err(format!("test_policy: Nothing started. Task #{id} already exists. Read its requirements and use task_update before changing checks"));
        }
    }
    flow::may_start(list, id, worker, phase(args), team.plan_first).map_err(tasks::error_code)
}

/// What the turn that closed the last part of a task does next.
pub(super) fn next_after(owner: &Owner, tasks: &[Task], id: u32) -> Option<String> {
    let parent = flow::after_part(tasks, id).filter(|_| matches!(owner, Owner::Bot(..)))?;
    Some(format!("That was the last open part of task #{parent}. Start the next phase of #{parent} now, in this turn"))
}

/// The task that a review of `id` may go on with, once that part is closed.
pub(in super::super::super) fn after_part(
    app: &AppHandle,
    space: &str,
    id: u32,
    repair: Option<u32>,
) -> Option<u32> {
    let registry = app.try_state::<Mutex<Workers>>()?;
    let host = registry.lock().ok()?;
    let tasks = host.tasklists.tasks(space);
    let parent = flow::after_part(tasks, id);
    repair
        .filter(|child| repairable(tasks, parent.unwrap_or(id), *child))
        .or(parent)
}

/// A review can send a failed result back only to a part it already depends on.
pub(in super::super) fn repairable(tasks: &[Task], root: u32, id: u32) -> bool {
    let Some(parent) = tasks.iter().find(|t| t.id == root && !t.status.is_closed()) else {
        return false;
    };
    let Some(data) = parent.flow.as_ref().and_then(|f| f.combined.as_ref()) else {
        return false;
    };
    data.parts().any(|part| part == id)
        && tasks.iter().any(|t| {
            t.id == id
                && t.status == Status::Done
                && !t.closed_by_person()
                && flow::root(tasks, id).is_some_and(|r| r.id == root)
        })
}

/// The terminals of those that made the change, when the next worker has to check it.
pub(super) fn authors(
    live: &HashMap<String, Live>,
    lists: &tasks::TaskLists,
    space: &str,
    args: &Value,
) -> Vec<u32> {
    let checks = matches!(phase(args), Some(flow::Phase::Review | flow::Phase::Test));
    let id = args["task"].as_u64().filter(|_| checks);
    let names = id.map_or(Vec::new(), |id| {
        flow::authors(lists.tasks(space), id as u32)
    });
    let own = |run: &&Live| run.space == space && names.contains(&run.name.as_str());
    live.values().filter(own).map(|run| run.pty).collect()
}

/// The exact run that an assignment of a review means.
pub(super) fn meant(lists: &tasks::TaskLists, space: &str, args: &Value) -> Option<String> {
    let (name, reviewed) = (args["name"].as_str()?, args["reviewedRun"].as_str()?);
    let id = u32::try_from(args["task"].as_u64()?).ok()?;
    flow::meant(lists.tasks(space), id, name, reviewed)
}

/// Puts kind, plan and summary of a call into the change it makes.
pub(in super::super) fn merge(
    change: &mut Change,
    old: &Task,
    args: &Value,
    team: &Team,
    late: &mut HashSet<u32>,
) -> Result<(), String> {
    if old.parent_task.is_some() && old.flow.is_none() && !args["kind"].is_null() {
        return Err("kind_fixed: A part follows its parent. Omit kind or use a separate task for independent work.".into());
    }
    let mut merged = flow::merge(old, args).map_err(tasks::error_code)?;
    let note = change.note.as_deref().map(str::trim).unwrap_or_default();
    let done = change.status == Some(Status::Done);
    if let Some(flow) = merged.as_ref().filter(|_| done) {
        flow.check_contract(old).map_err(tasks::error_code)?;
        if flow.needs_approval(team.plan_first) {
            return Err("plan_not_approved: Nothing was saved. Wait for the owner's answer or save the requested plan with task_update before done".into());
        }
    }
    if let Some(flow) = merged.as_mut().filter(|f| done && f.lacks_summary(old)) {
        // It was told once. A summary that never comes is nothing for the owner.
        if !late.insert(old.id) && !note.is_empty() {
            flow.close_with_note(note);
        }
    }
    let summary = merged.as_ref().and_then(|flow| flow.summary.as_ref());
    if let Some(summary) = summary.filter(|_| change.status == Some(Status::Done)) {
        if summary.tested_by.is_none() && !team.full_access() {
            return Err("phase_open: Nothing was saved. In Limited access you cannot run tests yourself. Start a worker that did not do the work, with phase test, and wait for its report".into());
        }
        change.note.get_or_insert_with(|| summary.done.clone());
    }
    let explicit = !args["plan"].is_null() || !args["testPolicy"].is_null();
    change.flow = merged.filter(|flow| explicit || Some(flow) != old.flow.as_ref());
    Ok(())
}

/// With "approve the plan first" a saved plan waits for the owner as one question.
pub(super) fn ask(change: &mut Change, old: &Task, args: &Value, team: &Team) {
    let closing = change.status.is_some_and(Status::is_closed);
    if !team.plan_first || closing || change.ask.is_some() || args["plan"].is_null() {
        return;
    }
    let mut flow = change.flow.clone().or_else(|| old.flow.clone());
    if flow.as_ref().is_some_and(|flow| flow.declined(old)) {
        return;
    }
    let revision = old.revision.saturating_add(1);
    if let Some(question) = flow.as_mut().and_then(|flow| flow.ask_for_plan(revision)) {
        change.flow = flow;
        change.ask = Some(question);
        change.status = Some(Status::NeedsYou);
        change.note = Some("No worker starts before you answer.".into());
    }
}

pub(super) fn verification(task: &Task, receipt: &mut Value) {
    let Some(flow) = &task.flow else { return };
    if let Some(policy) = flow.test_policy {
        receipt["testPolicy"] = json!(policy);
    }
    if let Some(outcome) = flow
        .summary
        .as_ref()
        .and_then(|summary| summary.test_outcome)
    {
        receipt["testOutcome"] = json!(outcome);
    }
}

/// Gives a new task its kind and plan. A task that cannot take them is not made.
pub(super) fn created(
    lists: &mut tasks::TaskLists,
    space: &str,
    task: Task,
    args: &Value,
    team: &Team,
) -> Result<Task, String> {
    if task.flow.is_some() || args["kind"].is_null() {
        return Ok(task);
    }
    // set_parent ran after creation, so use the attached task.
    let task = lists.task(space, task.id).cloned().ok_or("not_found")?;
    let mut change = Change::default();
    let saved = merge(&mut change, &task, args, team, &mut HashSet::new()).and_then(|()| {
        ask(&mut change, &task, args, team);
        let saved = match (&change.ask, change.flow.take()) {
            (None, flow) => lists.set_flow(space, task.id, flow),
            (Some(_), flow) => {
                change.flow = flow;
                let worker = Default::default();
                lists.agent_update_detail(
                    space,
                    None,
                    task.id,
                    task.revision,
                    change,
                    worker,
                    clock(),
                )
            }
        };
        saved.map_err(tasks::error_code)
    });
    saved.inspect_err(|_| lists.discard(space, task.id))
}

impl tasks::TaskLists {
    /// Part of making a task, so it is no change of its own.
    pub(super) fn set_flow(
        &mut self,
        space: &str,
        id: u32,
        flow: Option<flow::Flow>,
    ) -> Result<Task, TaskError> {
        self.edit(space, |list| {
            let task = list.tasks.iter_mut().find(|task| task.id == id)?;
            task.flow = flow;
            Some(task.clone())
        })
        .ok_or(TaskError {
            code: "not_found",
            message: String::new(),
            task: None,
        })
    }

    /// Links a started worker to its task and to the phase it works in.
    pub(in super::super) fn start_member(
        &mut self,
        (space, task): (&str, u32),
        run: &str,
        member: &Member,
        worker: &str,
        person: bool,
        checkout: Option<&placement::Summary>,
    ) -> Result<u32, String> {
        let id = self.start_run(space, Some(task), run, "", person, clock())?;
        self.edit(space, |list| {
            flow::begin(list, task, run, worker, member.phase)
        });
        if let Some(checkout) = checkout {
            evidence::track(self, space, task, run, checkout);
        }
        Ok(id)
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
