//! The board across Spaces: the tasks of one Space with why they need the
//! person, and the tasks the person adds. Reading it never opens the Space.

use super::super::task_list::{SetBy, Status, Task as ListTask, REVIEW_NOTE};
use super::*;

/// What the board gets for a Space with orchestration off.
pub(super) fn off(meta: &SpaceMeta) -> Value {
    json!({
        "enabled": false,
        "activationEpoch": meta.orchestration.unwrap_or_default().activation_epoch,
        "canAdd": false,
        "canSetStatus": false,
        "tasks": [],
    })
}

/// Who works, or last worked, on a run of this Space's snapshot.
fn agent(id: &str, list: &Value) -> Option<Value> {
    let find = |rows: &str, key: &str| {
        let rows = list[rows].as_array()?;
        rows.iter().find(|row| row[key] == *id)
    };
    let run = find("runs", "runId").or_else(|| find("finished", "taskId"))?;
    let mut agent = json!({"name": run["tabName"], "provider": run["provider"]});
    for key in ["model", "role"] {
        if !run[key].is_null() {
            agent[key] = run[key].clone();
        }
    }
    if run["child"] == true {
        agent["coordinator"] = json!(true);
    }
    Some(agent)
}

impl Workers {
    pub(super) fn board(&self, view: &HostView, local_root: bool) -> Result<Value, String> {
        let space = view.scope.space_id.as_str();
        if self.tasklists.is_blocked(space) {
            return Err("unavailable".into());
        }
        let mut list = self.snapshot(view);
        let mut rows = list["tasks"].take();
        // The snapshot has one row per task, in the order of the list.
        for (row, task) in rows
            .as_array_mut()
            .into_iter()
            .flatten()
            .zip(self.tasklists.tasks(space))
        {
            let attention = match row["reason"].as_str() {
                Some(reason) => Some(reason.to_owned()),
                None => self.attention(task, space).map(str::to_owned),
            };
            if let Some(attention) = attention {
                row["attention"] = json!(attention);
            }
            if let Some(agent) = task.runs.last().and_then(|id| agent(id, &list)) {
                row["agent"] = agent;
            }
        }
        Ok(json!({
            "enabled": true,
            "activationEpoch": view.activation_epoch,
            "canAdd": local_root && view.permissions.allows(Permission::Assign),
            "canSetStatus": list["canSetStatus"],
            "tasks": rows,
        }))
    }

    /// Why a task without an open request still needs the person. Keep in step
    /// with `waitingLabel` and `quietWorker` of the Tasks page.
    fn attention(&self, task: &ListTask, space: &str) -> Option<&'static str> {
        let newest = task.runs.last();
        let run = newest
            .and_then(|id| self.live.get(id))
            .filter(|run| run.space == space && !run.hidden);
        match task.status {
            Status::Done | Status::Canceled => return None,
            Status::NeedsYou => return Some("asked"),
            Status::Waiting => {
                let by_host = task.set_by == SetBy::Tyller;
                if by_host && task.note == REVIEW_NOTE {
                    return Some("review");
                }
                let state = match run {
                    Some(run) => Some(run_status(run)),
                    None => self
                        .tasks
                        .finished(space)
                        .iter()
                        .find(|ended| Some(&ended.task_id) == newest)
                        .map(|ended| ended.state.as_str()),
                };
                match state {
                    Some("failed") => return Some("failed"),
                    Some("stopped") => return Some("stopped"),
                    Some("done" | "complete") => return Some("review"),
                    _ if run.is_some() => {}
                    _ if by_host => return Some("review"),
                    _ => return Some("waiting"),
                }
            }
            Status::Planned | Status::InProgress => {}
        }
        run?.quiet_since().map(|_| "quiet")
    }

    pub(super) fn add_task(
        &mut self,
        view: &HostView,
        request_id: &str,
        title: &str,
        note: &str,
    ) -> Result<Value, String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        if !crate::modules::control::valid_request_id(request_id) {
            return Err("invalid_params".into());
        }
        let added = self.tasklists.person_create(
            &view.scope.space_id,
            view.activation_epoch,
            request_id,
            title.trim(),
            note.trim(),
            clock(),
        )?;
        // Only a Space with a local folder gets here.
        let mut reply = self.board(view, true)?;
        reply["added"] = json!(added);
        Ok(reply)
    }
}

#[cfg(test)]
mod tests;
