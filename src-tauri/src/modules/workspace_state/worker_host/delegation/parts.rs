//! A worker that splits its own task. It starts its parts through the write path
//! of the Coordinator it works for, so the worker limit, the approval mode and
//! the reuse of idle workers are the same. Only the host says which task and
//! which worker a part belongs to.

use super::super::super::task_list::{level, open_parts, Status, Task as ListTask};
use super::*;
use std::collections::HashSet;

mod reports;
pub(super) use reports::pass_on;
pub(in super::super) use reports::tell;
mod stop;
#[cfg(test)]
mod tests;
pub(in super::super) mod wake;

pub(super) const OPS: [&str; 8] = [
    "agent_list",
    "agent_status",
    "agent_spawn",
    "agent_assign",
    "agent_stop",
    "task_send",
    "task_update",
    "task_complete",
];

const ASK: &str = "Ask the Coordinator with task_report, state question, and name the parts";

/// Works on its task, so it can still use what a part reports.
fn works(run: &Live) -> bool {
    !run.manual && !run.hidden && !run.complete && !run.has_reported()
}

/// An agent asked to stop a worker that is not its own.
pub(super) const OWNER_KEEPS: &str =
    "not_your_part:The owner started or took over this worker, so only the owner can stop it.";

/// The run that leads this task as a part of its own. Without one the
/// Coordinator looks after it, as after any other task.
pub(in super::super) fn leads(
    live: &HashMap<String, Live>,
    tasks: &[ListTask],
    part: &ListTask,
) -> Option<String> {
    let parent = part.split_from().filter(|_| !part.status.is_closed())?;
    let parent = tasks
        .iter()
        .find(|t| t.id == parent && !t.status.is_closed())?;
    let run = parent.current_run()?;
    live.get(run).filter(|r| works(r)).map(|_| run.clone())
}

pub(in super::super) fn leader(
    live: &HashMap<String, Live>,
    tasks: &[ListTask],
    run: &str,
) -> Option<String> {
    let of = |t: &&ListTask| t.runs.iter().any(|r| r == run);
    leads(live, tasks, tasks.iter().find(of)?)
}

/// The terminals of workers that somebody else than `by` leads. Nobody gives
/// them other work before their leader has settled them.
pub(super) fn taken(
    live: &HashMap<String, Live>,
    tasks: &[ListTask],
    by: Option<&str>,
) -> HashSet<u32> {
    live.iter()
        .filter(|(id, _)| leader(live, tasks, id).is_some_and(|l| Some(l.as_str()) != by))
        .map(|(_, run)| run.pty)
        .collect()
}

/// Whether the tools for parts are of any use to the worker of this task.
pub(super) fn offered(team: &Team, tasks: &[ListTask], task: Option<u32>) -> bool {
    task.is_some_and(|id| {
        level(tasks, id) <= team.sub_levels() || open_parts(tasks, id).next().is_some()
    })
}

/// Nothing may be left open below a result.
pub(super) fn check_done(tasks: &[ListTask], task: Option<u32>) -> Result<(), String> {
    let parts: Vec<String> = task
        .into_iter()
        .flat_map(|id| open_parts(tasks, id))
        .map(|t| format!("#{} {}", t.id, t.title))
        .collect();
    if parts.is_empty() {
        return Ok(());
    }
    Err(format!(
        "parts_open:Nothing was reported. These parts of your task are still open: {}. Wait for \
         each with agent_wait and check its result, then close it with task_complete. For a part \
         that failed or never started, give it to a worker again with agent_assign or agent_spawn \
         and its task number, or do it yourself and close it with task_update, status done or \
         canceled and a note. If you cannot finish, report failed: the Coordinator then goes on \
         with the parts.",
        parts.join("; ")
    ))
}

/// The worker that calls, and what it calls with.
pub(super) struct Lead<'a> {
    pub s: &'a Session,
    pub app: &'a AppHandle,
    pub meta: &'a SpaceMeta,
    pub team: &'a Team,
    pub pane: u32,
    pub run: &'a str,
}

/// The part of it that decides what the worker may do.
#[derive(Clone, Copy)]
struct Who<'a> {
    space: &'a str,
    team: &'a Team,
    run: &'a str,
}

impl Lead<'_> {
    fn who(&self) -> Who<'_> {
        Who {
            space: &self.meta.id,
            team: self.team,
            run: self.run,
        }
    }
}

/// The parts of the host that a start changes.
pub(super) struct Hold<'a> {
    pub live: &'a mut HashMap<String, Live>,
    pub tasks: &'a mut tasks::Tasks,
    pub tasklists: &'a mut tasks::TaskLists,
    pub exited: &'a [continuation::Past],
    pub auto_seq: &'a mut u64,
}

impl Hold<'_> {
    fn list(&self, space: &str) -> &[ListTask] {
        self.tasklists.tasks(space)
    }
}

/// Whether this worker may start another one now, and for which task.
fn may_start(lead: Who<'_>, hold: &Hold<'_>) -> Result<u32, String> {
    let space = lead.space;
    let run = hold.live.get(lead.run).ok_or("stale_context")?;
    let levels = lead.team.sub_levels();
    let task = hold.tasklists.run_task(space, lead.run);
    let Some(task) = task.filter(|_| levels > 0 && run.coordinator.is_some()) else {
        return Err(format!(
            "worker_only:Workers cannot start or assign workers in this Space. {ASK}: it starts \
             the workers."
        ));
    };
    if run.has_reported() {
        return Err(
            "already_reported:You have reported this task, so nobody would read what a part \
             finds. Send a progress report first if you go on with it."
                .into(),
        );
    }
    let at = level(hold.list(space), task);
    if at > levels {
        return Err(format!(
            "level_limit:Workers can be {} levels deep in this Space and you are on level {at}, \
             so you cannot start another one. Do this part yourself. Only if \
             you cannot, ask the Coordinator with task_report, state question.",
            levels + 1
        ));
    }
    Ok(task)
}

/// Two workers, or a worker and its Coordinator, may choose the same id.
fn own_id(lead: Who<'_>, args: &Value) -> Result<String, String> {
    let id = args["requestId"].as_str().ok_or("invalid_params")?;
    fingerprint((lead.run, id))
}

/// The request as the Coordinator would send it, held to the worker's own parts.
fn own_request(
    lead: Who<'_>,
    hold: &Hold<'_>,
    owner: &Owner,
    task: u32,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
    let space = lead.space;
    let list = hold.list(space);
    let mine = |id: u32| {
        list.iter()
            .any(|t| t.id == id && t.split_from() == Some(task))
    };
    let mut request = args.clone();
    request["requestId"] = json!(own_id(lead, args)?);
    if let Some(number) = args.get("task") {
        let number = number.as_u64().and_then(|n| u32::try_from(n).ok());
        if !number.is_some_and(mine) {
            return Err(
                "not_your_part:task has to be a part that you started. Leave it out for a new \
                 part: Tyller makes its task."
                    .into(),
            );
        }
    }
    if op != "agent_assign" {
        return Ok(request);
    }
    let name = args["name"].as_str().ok_or("invalid_params")?;
    let running = hold
        .live
        .iter()
        .find(|(_, r)| r.space == space && r.name == name && !r.hidden)
        .map(|(id, r)| {
            (
                id.as_str(),
                r.is_free() && r.coordinator.as_ref() == Some(owner),
            )
        });
    let left = || {
        let past = hold.exited.iter().rev();
        let own = past.filter(|p| p.space == space && p.name == name);
        own.map(|p| (p.run.as_str(), false)).next()
    };
    let known = running.or_else(left);
    let own = |run: &str| hold.tasklists.run_task(space, run).is_some_and(mine);
    match known {
        Some((run, _)) if own(run) => (),
        // Its last task is somebody else's, so this is a new one.
        Some((run, true)) if leader(hold.live, list, run).is_none() => {
            if args.get("task").is_none() {
                request["newTask"] = json!(true);
            }
        }
        _ => {
            return Err(format!(
                "not_your_part:{name} is no worker of yours and is not free. Start one for this \
                 part with agent_spawn."
            ))
        }
    }
    Ok(request)
}

/// Starts or assigns a worker for a part of the caller's task.
pub(super) fn start(
    lead: &Lead<'_>,
    hold: &mut Hold<'_>,
    board: Option<&mut Board>,
    op: &str,
    args: &Value,
    pending: &mut Option<PendingStart>,
) -> Result<Value, String> {
    let task = may_start(lead.who(), hold)?;
    let space = lead.meta.id.as_str();
    let c = board.ok_or(
        "no_coordinator:Your Coordinator is not running, so nothing can start now. Do this part \
         yourself, or report a question.",
    )?;
    let owner = c.owner.clone();
    let request = own_request(lead.who(), hold, &owner, task, op, args)?;
    let bot = matches!(owner, Owner::Bot(..));
    let team = starts_all(&owner, lead.team.clone());
    let mut made = write::apply(
        lead.s,
        lead.app,
        lead.meta,
        &team,
        (!bot).then_some(lead.pane),
        op,
        &request,
        pending,
        c,
        hold.live,
        hold.tasks,
        hold.tasklists,
        hold.exited,
        None,
        hold.auto_seq,
        Some(lead.run),
        None,
    )?;
    made["part"] = json!(true);
    if made["status"] == "limit_reached" {
        made["advice"] = json!(LIMIT);
        return Ok(made);
    }
    let proposed = made["proposalId"].as_str().map(str::to_owned);
    let member = |id: &String| {
        let p = c.proposals.get(id)?;
        p.member.as_ref().or(p.claimed_member.as_ref())?.task
    };
    let part = pending.as_ref().and_then(|p| p.member.task);
    if let Some(part) = part.or_else(|| proposed.as_ref().and_then(member)) {
        if let Err(error) = hold.tasklists.make_part(space, part, task) {
            if let Some(id) = &proposed {
                c.forget_start(id);
            }
            *pending = None;
            return Err(error);
        }
        made["task"] = json!(part);
    }
    if let Some(start) = pending {
        start.by = Some(lead.run.to_owned());
    }
    Ok(made)
}

/// A worker waits for its own parts only, never for a place that others hold.
pub(in super::super) const LIMIT: &str =
    "Four workers are open in this Space, and you are one of them, so no more can start. Do this \
     part yourself. If a part of yours has reported, close it with task_complete and give its \
     worker this one with agent_assign.";

/// A part goes on with a message, or closes with what its leader found.
pub(super) fn change(
    lead: &Lead<'_>,
    gate: &mut evidence::pulls::Gate,
    hold: &mut Hold<'_>,
    board: Option<&mut Board>,
    op: &str,
    args: &Value,
) -> Result<Value, String> {
    let space = lead.meta.id.as_str();
    let task = hold.tasklists.run_task(space, lead.run);
    let part = match op {
        "task_send" => args["id"]
            .as_str()
            .and_then(|run| hold.tasklists.run_task(space, run)),
        _ => args["task"].as_u64().and_then(|n| u32::try_from(n).ok()),
    };
    let part = part.and_then(|id| hold.tasklists.task(space, id));
    if task.is_none() || part.and_then(ListTask::split_from) != task {
        return Err("not_your_part:You can change only a part that you started.".into());
    }
    if op == "task_update"
        && !args["status"]
            .as_str()
            .and_then(Status::parse)
            .is_some_and(Status::is_closed)
    {
        return Err(
            "close_only:Close a part with status done or canceled and a note. Ask what only \
             the owner can decide with task_report, state question and recipient person."
                .into(),
        );
    }
    let c = board.ok_or("no_coordinator:Your Coordinator is not running. Try again later.")?;
    if op == "task_update" {
        evidence::pulls::At::new(lead.s, lead.meta, lead.team).update(
            gate,
            hold.tasklists,
            args,
        )?;
    }
    let bot = matches!(c.owner, Owner::Bot(..));
    let mut args = args.clone();
    if op == "task_send" {
        args["requestId"] = json!(own_id(lead.who(), &args)?);
    }
    write::apply(
        lead.s,
        lead.app,
        lead.meta,
        lead.team,
        (!bot).then_some(lead.pane),
        op,
        &args,
        &mut None,
        c,
        hold.live,
        hold.tasks,
        hold.tasklists,
        hold.exited,
        None,
        hold.auto_seq,
        Some(lead.run),
        None,
    )
}

/// The parts of a worker as `agent_wait` reads tasks.
pub(super) fn rows(
    live: &HashMap<String, Live>,
    tasks: &[ListTask],
    task: Option<u32>,
) -> Vec<Value> {
    let own = |t: &&ListTask| task.is_some() && t.split_from() == task;
    tasks
        .iter()
        .filter(own)
        .map(|t| {
            let mut row = tasks::task_json(t, None, true);
            row["part"] = json!(true);
            if t.proposed {
                row["proposed"] = json!(true);
            }
            let run = t.current_run().and_then(|id| live.get(id));
            row["worker"] = json!(run.map(|r| &r.name));
            row
        })
        .collect()
}

impl Workers {
    /// The same rechecks as the grant of a Coordinator turn: the worker that
    /// asked still works for this owner, and nothing asks first by now.
    pub(in super::super) fn may_start_part(
        &self,
        start: &PendingStart,
        run: &str,
        workspace: &std::path::Path,
        meta: &SpaceMeta,
    ) -> Result<(), String> {
        let root = meta.root.as_deref().unwrap_or_default();
        let team = team_store::load(&team_store::path(workspace, &meta.id, root)?)?;
        self.may_begin(start, run, &team)
    }

    fn may_begin(&self, start: &PendingStart, run: &str, team: &Team) -> Result<(), String> {
        let lead = self.live.get(run).filter(|r| works(r));
        let same = lead.is_some_and(|r| {
            r.space == start.space_id
                && r.epoch == start.activation_epoch
                && r.coordinator.as_ref() == Some(&start.owner)
        });
        let alone = start.allow_id.is_some()
            || start.clean_only
            || starts_all(&start.owner, team.clone()).approval_mode() == Approval::Always;
        if same && alone && team.mcp {
            Ok(())
        } else {
            Err("stale_context".into())
        }
    }
}
