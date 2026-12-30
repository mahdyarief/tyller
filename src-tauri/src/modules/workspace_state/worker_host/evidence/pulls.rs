//! Run the usual admission twice only for a closing operation with PRs.
//! The first pass stops before mutation. No session, grant, worker or chat
//! lock survives across the read. Neither a receipt nor a cached PR is a permit.
use super::super::*;
use crate::modules::github::checks::{number, Batch, Request, Scope};
use crate::modules::workspace_state::task_list::{Status, Task};

const STALE: &str = "stale_context";

#[derive(Default)]
pub(in super::super::super) struct Gate {
    pending: Option<Request>,
    settings: Option<(u32, bool)>,
    run: Option<String>,
    answer: Option<Batch>,
    admitted: bool,
}

pub(in super::super::super) fn guard<T, P>(
    app: &AppHandle,
    prepared: P,
    recheck: impl FnOnce(&mut P, &workspace::WorkspaceRegistry) -> Result<(), String>,
    attempt: impl FnMut(&mut Gate, &mut P) -> Result<T, String>,
) -> Result<T, String> {
    let registry = app.state::<workspace::WorkspaceRegistry>();
    checked(
        prepared,
        attempt,
        |request| request.check(&registry, None),
        |proof| recheck(proof, &registry),
        |answer| answer.publish(app),
    )
}

pub(in super::super) fn checked<T, P>(
    mut prepared: P,
    mut attempt: impl FnMut(&mut Gate, &mut P) -> Result<T, String>,
    read: impl FnOnce(Request) -> Result<Batch, String>,
    recheck: impl FnOnce(&mut P) -> Result<(), String>,
    publish: impl FnOnce(Batch),
) -> Result<T, String> {
    let mut gate = Gate::default();
    let first = attempt(&mut gate, &mut prepared);
    let Some(request) = gate.pending.take() else {
        return first;
    };
    let answer = read(request)?;
    // PR I/O can outlive the original working tree. Run Git outside all
    // host locks. The second admission still checks freshness and authority.
    if !answer.current() {
        return Err(STALE.into());
    }
    if answer.permit().is_ok() {
        recheck(&mut prepared)?;
    }
    gate.answer = Some(answer);
    let result = attempt(&mut gate, &mut prepared);
    let accepted = result.is_ok() || result.as_ref().is_err_and(|e| e.starts_with("task_held:"));
    if let Some(answer) = gate.answer.filter(|_| gate.admitted && accepted) {
        publish(answer);
    }
    result
}

pub(in super::super) struct At<'a> {
    workspace: &'a Path,
    meta: &'a SpaceMeta,
    team: &'a Team,
}

#[cfg(unix)]
pub(in super::super::super) type Admission<'a> =
    (Option<u32>, &'a mut Option<super::Close>, &'a mut Gate);
impl<'a> At<'a> {
    pub(in super::super) fn new(session: &'a Session, meta: &'a SpaceMeta, team: &'a Team) -> Self {
        Self {
            workspace: &session.path,
            meta,
            team,
        }
    }

    pub(in super::super) fn space(&self) -> &str {
        &self.meta.id
    }

    #[cfg(test)]
    pub(in super::super) fn fixture(
        workspace: &'a Path,
        meta: &'a SpaceMeta,
        team: &'a Team,
    ) -> Self {
        Self {
            workspace,
            meta,
            team,
        }
    }

    pub(in super::super) fn update(
        &self,
        gate: &mut Gate,
        lists: &mut tasks::TaskLists,
        args: &Value,
    ) -> Result<(), String> {
        let id = u32::try_from(args["task"].as_u64().ok_or("invalid_params")?)
            .map_err(|_| "invalid_params")?;
        if !args["status"].is_null() && args["status"] != "done" {
            return Ok(());
        }
        lists.recall(&self.meta.id, id)?;
        let Some(task) = lists.task(&self.meta.id, id) else {
            return Err("not_found".into());
        };
        if args["status"].is_null() && task.status != Status::Done {
            return Ok(());
        }
        if let Some(added) = args["links"].as_array() {
            if added
                .iter()
                .filter_map(Value::as_str)
                .any(|link| number(link).is_some() && !task.links.iter().any(|l| l == link))
            {
                return Err("task_held: save new pull request links on the task first, then retry Done with its new revision.".into());
            }
        }
        if task.links.iter().any(|link| number(link).is_some())
            && args["revision"].as_u64() != Some(task.revision)
        {
            return Err(STALE.into());
        }
        self.task(gate, task)
    }

    pub(in super::super) fn complete(
        &self,
        gate: &mut Gate,
        lists: &tasks::TaskLists,
        run: &str,
    ) -> Result<(), String> {
        if gate.run.as_deref().is_some_and(|saved| saved != run) {
            return Err(STALE.into());
        }
        gate.run = Some(run.into());
        let space = &self.meta.id;
        let task = lists
            .run_task(space, run)
            .and_then(|id| lists.task(space, id))
            .ok_or("not_found")?;
        self.task(gate, task)
    }

    fn task(&self, gate: &mut Gate, task: &Task) -> Result<(), String> {
        let meta = self.meta;
        let scope = Scope {
            workspace: self.workspace.to_path_buf(),
            space: meta.id.clone(),
            root: meta.root.clone().ok_or("no_context")?,
            activation: meta
                .orchestration
                .unwrap_or_default()
                .activation_epoch
                .into(),
        };
        gate.require(scope, task, (self.team.revision, self.team.full_access()))
    }
}

impl Gate {
    fn require(&mut self, scope: Scope, task: &Task, settings: (u32, bool)) -> Result<(), String> {
        let request = Request {
            scope,
            task: task.id,
            revision: task.revision,
            links: task.links.clone(),
        };
        if let Some(batch) = &self.answer {
            if self.settings != Some(settings) || request != batch.request || !batch.current() {
                return Err(STALE.into());
            }
            self.admitted = true;
            return batch.permit();
        }
        if request.links.iter().all(|l| number(l).is_none()) {
            return Ok(());
        }
        self.pending = Some(request);
        self.settings = Some(settings);
        Err(STALE.into())
    }
}

impl Workers {
    /// An owner can refresh a linked PR after manual close for cleanup.
    /// The wait scheduler separately requires an open task at that revision.
    /// A scheduled read may precede opening the board after restart. Never
    /// load disk state over live changes, or read another root with this ID.
    pub(in super::super::super) fn pull_task(
        workers: &Mutex<Self>,
        scope: &Scope,
        id: u32,
    ) -> Result<(u64, Vec<String>), String> {
        let path = task_list::tasklist_path(&scope.workspace, &scope.space, &scope.root)?;
        let find = |list: &task_list::TaskList| {
            list.task(id)
                .map(|t| (t.revision, t.links.clone()))
                .ok_or_else(|| STALE.to_owned())
        };
        let loaded = || -> Result<_, String> {
            let host = workers.lock().map_err(|_| STALE)?;
            Ok(host.tasklists.loaded(&scope.space, &path).map(find))
        };
        if let Some(current) = loaded()? {
            return current;
        }
        let saved = task_list::peek(&path).map_err(|_| "unavailable")?;
        loaded()?.unwrap_or_else(|| find(&saved))
    }
}

pub(in super::super) fn promises(meta: &SpaceMeta, task: u32, args: &Value) -> Result<(), String> {
    let epoch = meta
        .orchestration
        .unwrap_or_default()
        .activation_epoch
        .into();
    // The freshly checked set replaces any historical pull holds.
    match crate::modules::workspace_state::coordinator_bot::held(
        &meta.id,
        epoch,
        task,
        args["remindIn"] == 0,
        false,
    ) {
        Some(reason) => Err(reason),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests;
