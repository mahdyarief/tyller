//! `agent wait`: waits until a worker has something new.

use std::time::Duration;

use serde_json::{json, Value};

use super::{next, print_result, CliError, EXIT_REQUEST, EXIT_USAGE};

pub(super) fn wait_error(error: tyller_sdk::Error) -> CliError {
    CliError::new(error.code, error.message, EXIT_REQUEST)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum WaitStop {
    Cancelled,
    Closed,
}

#[derive(Debug)]
pub(super) enum WaitOutcome {
    /// The answer, and all current runs and tasks it was made from.
    Done(Value, WaitState),
    Stopped(WaitStop),
}

#[derive(Clone, Debug)]
pub(crate) struct WaitState {
    pub(crate) agents: Value,
    pub(crate) tasks: Value,
}

/// Reads the task array from a task_list answer when the host offers it.
pub(crate) fn task_items(response: &Value) -> Value {
    if let Some(tasks) = response.get("tasks") {
        tasks.clone()
    } else if response.is_array() {
        response.clone()
    } else {
        json!([])
    }
}

pub(crate) const TOO_LARGE: &str = "list_too_large";

/// The whole task list. A host refuses one that does not fit a single answer,
/// and then gives it in pages by task number.
pub(crate) fn all_tasks(
    mut call: impl FnMut(Value) -> Result<Value, tyller_sdk::Error>,
) -> Result<Value, tyller_sdk::Error> {
    match call(json!({})) {
        Err(error) if error.code == TOO_LARGE => {}
        whole => return whole,
    }
    let mut tasks = Vec::new();
    let mut after = 0;
    loop {
        let page = call(json!({ "after": after }))?;
        tasks.extend(page["tasks"].as_array().into_iter().flatten().cloned());
        match page["nextAfter"].as_u64().filter(|next| *next > after) {
            Some(next) => after = next,
            None => return Ok(json!({ "tasks": tasks })),
        }
    }
}

/// One look at the runs and, when offered, the tasks.
pub(crate) fn wait_state(
    tasks_offered: &mut bool,
    mut call: impl FnMut(&str, Value) -> Result<Value, tyller_sdk::Error>,
) -> Result<WaitState, CliError> {
    let mut agents = call("agent_list", json!({})).map_err(wait_error)?;
    // Without workers the list is an answer with a hint.
    if let Some(workers) = agents.get_mut("workers") {
        agents = workers.take();
    }
    let tasks = if *tasks_offered {
        match all_tasks(|args| call("task_list", args)) {
            Ok(response) => task_items(&response),
            Err(error) if error.code == "unsupported" => {
                *tasks_offered = false;
                json!([])
            }
            Err(error) => return Err(wait_error(error)),
        }
    } else {
        json!([])
    };
    Ok(WaitState { agents, tasks })
}

pub(super) fn wait_command(params: Value) -> Result<(), CliError> {
    let client = tyller_sdk::Client::connect().map_err(wait_error)?;
    let mut tasks_offered = client.operations().iter().any(|op| op == "task_list");
    let outcome = wait_loop(
        &params,
        || wait_state(&mut tasks_offered, |op, args| client.call(op, args)),
        |millis| {
            std::thread::sleep(Duration::from_millis(millis));
            None
        },
    )?;
    match outcome {
        WaitOutcome::Done(mut result, state) => {
            next::add(next::Way::Cli, &mut result, next::after_wait(&state));
            print_result("agent_wait", result, true);
            Ok(())
        }
        WaitOutcome::Stopped(WaitStop::Cancelled) => Err(CliError::new(
            "cancelled",
            "agent wait was cancelled",
            EXIT_REQUEST,
        )),
        WaitOutcome::Stopped(WaitStop::Closed) => Err(CliError::new(
            "closed",
            "agent wait lost its connection",
            EXIT_REQUEST,
        )),
    }
}

pub(super) fn wait_loop(
    params: &Value,
    mut fetch: impl FnMut() -> Result<WaitState, CliError>,
    mut sleep_ms: impl FnMut(u64) -> Option<WaitStop>,
) -> Result<WaitOutcome, CliError> {
    let seconds = params.get("seconds").and_then(Value::as_u64).unwrap_or(50);
    if !(1..=600).contains(&seconds) {
        return Err(CliError::new(
            "invalid_params",
            "seconds must be from 1 to 600",
            EXIT_USAGE,
        ));
    }
    let mut baseline = match params.get("since") {
        None => None,
        Some(Value::String(since)) => Some(Snapshot::parse(since)),
        Some(_) => return Err(CliError::new("usage", "since must be a string", EXIT_USAGE)),
    };
    let fresh = baseline.is_none();
    let total = seconds * 1000;
    let started = std::time::Instant::now();
    let mut elapsed = 0;
    loop {
        let state = fetch()?;
        // Slow answers count too, so a wait keeps inside the caller's limit.
        elapsed = elapsed.max(started.elapsed().as_millis() as u64);
        let current = Snapshot::of(&state.agents, &state.tasks);
        let cursor = current.encode();
        if fresh {
            if baseline.is_none() && settled_agent(&state) {
                return Ok(WaitOutcome::Done(
                    json!({
                        "changed":true,
                        "cursor":cursor,
                        "agents":state.agents,
                        "tasks":state.tasks,
                    }),
                    state,
                ));
            }
            match &baseline {
                Some(base) if *base != current => {
                    return Ok(WaitOutcome::Done(
                        json!({
                            "changed":true,
                            "cursor":cursor,
                            "agents":state.agents,
                            "tasks":state.tasks,
                        }),
                        state,
                    ));
                }
                Some(_) => {}
                None => baseline = Some(current),
            }
        } else if let Some(base) = &baseline {
            if *base != current {
                let agents = base.changed_agents(&state.agents);
                let run_ids: Vec<String> = agents
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|run| run["runId"].as_str().map(str::to_owned))
                    .collect();
                let tasks = base.changed_tasks(&state.tasks, &run_ids);
                return Ok(WaitOutcome::Done(
                    json!({
                        "changed":true,
                        "cursor":cursor,
                        "agents":agents,
                        "tasks":tasks,
                    }),
                    state,
                ));
            }
        }
        if elapsed >= total {
            let answer = if fresh {
                json!({
                    "changed":false,
                    "cursor":cursor,
                    "agents":state.agents,
                    "tasks":state.tasks,
                })
            } else {
                json!({"changed":false,"cursor":cursor})
            };
            return Ok(WaitOutcome::Done(answer, state));
        }
        let step = (total - elapsed).min(2000);
        if let Some(stop) = sleep_ms(step) {
            return Ok(WaitOutcome::Stopped(stop));
        }
        elapsed += step;
    }
}

/// A completed worker counts only when nothing else runs or waits for
/// approval: it has nothing new to tell.
fn settled_agent(state: &WaitState) -> bool {
    let busy = next::busy(state);
    state.agents.as_array().into_iter().flatten().any(|run| {
        if run["complete"] == true {
            return !busy;
        }
        run.get("report").is_some_and(|report| !report.is_null())
            || matches!(
                run["status"].as_str(),
                Some(
                    "reported"
                        | "question"
                        | "failed"
                        | "idle"
                        | "complete"
                        | "done"
                        | "ended"
                        | "stopped"
                )
            )
    })
}

/// What a wait compares: the six fields of every listed run and
/// `[id, personRevision]` for the tasks a person has touched. A task's
/// coordinator changes stay out of the cursor, so they never wake the waiter.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Snapshot {
    agents: Vec<Value>,
    tasks: Vec<Value>,
}

impl Snapshot {
    pub(super) fn of(agents: &Value, tasks: &Value) -> Self {
        let mut snapshot = Self {
            agents: agent_items(agents),
            tasks: tasks
                .as_array()
                .into_iter()
                .flatten()
                .filter(|task| task["personRevision"].as_u64().unwrap_or(0) > 0)
                .map(|task| json!([task["id"], task["personRevision"]]))
                .collect(),
        };
        snapshot.sort();
        snapshot
    }

    /// Reads a cursor from this or an earlier version. Task tuples with
    /// `personRevision` 0 are dropped because they no longer enter a cursor.
    pub(super) fn parse(cursor: &str) -> Self {
        let mut snapshot = Self::default();
        for item in serde_json::from_str::<Value>(cursor)
            .ok()
            .and_then(|value| value.as_array().cloned())
            .unwrap_or_default()
        {
            let Some(tuple) = item.as_array() else {
                continue;
            };
            if tuple.len() == 6 {
                snapshot.agents.push(item);
            } else if tuple.len() == 2 && tuple[1].as_u64().unwrap_or(0) > 0 {
                snapshot.tasks.push(item);
            }
        }
        snapshot.sort();
        snapshot
    }

    fn sort(&mut self) {
        self.agents.sort_by_key(|item| item[0].to_string());
        self.tasks.sort_by_key(|item| item[0].to_string());
    }

    fn encode(&self) -> String {
        let mut items = self.agents.clone();
        items.extend(self.tasks.iter().cloned());
        items.sort_by_key(|item| item[0].to_string());
        Value::Array(items).to_string()
    }

    fn changed_agents(&self, agents: &Value) -> Value {
        let current: Vec<&Value> = agents.as_array().into_iter().flatten().collect();
        let mut result: Vec<Value> = current
            .iter()
            .filter(|run| !self.agents.contains(&run_tuple(run)))
            .map(|run| (*run).clone())
            .collect();
        for tuple in &self.agents {
            let Some(run_id) = tuple[0].as_str() else {
                continue;
            };
            if !current
                .iter()
                .any(|run| run["runId"].as_str() == Some(run_id))
            {
                result.push(json!({
                    "runId":tuple[0],
                    "name":tuple[1],
                    "status":"gone",
                }));
            }
        }
        Value::Array(result)
    }

    fn changed_tasks(&self, tasks: &Value, run_ids: &[String]) -> Value {
        Value::Array(
            tasks
                .as_array()
                .into_iter()
                .flatten()
                .filter(|task| {
                    let person_changed = task["personRevision"].as_u64().unwrap_or(0) > 0
                        && !self
                            .tasks
                            .contains(&json!([task["id"], task["personRevision"]]));
                    let shares_run = task["runs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .any(|run| run_ids.iter().any(|id| id == run));
                    person_changed || shares_run
                })
                .cloned()
                .collect(),
        )
    }
}

fn run_tuple(run: &Value) -> Value {
    json!([
        run["runId"],
        run["name"],
        run["revision"],
        run["report"],
        run["complete"],
        run["status"]
    ])
}

fn agent_items(agents: &Value) -> Vec<Value> {
    agents
        .as_array()
        .into_iter()
        .flatten()
        .map(run_tuple)
        .collect()
}

#[cfg(test)]
pub(super) fn cursor_of(agents: &Value, tasks: &Value) -> String {
    Snapshot::of(agents, tasks).encode()
}
