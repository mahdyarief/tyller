//! Durable, explicit worker switch.
//!
//! An owner asks the Coordinator to replace the active worker of a task with
//! another engine. The request is explicit and persisted: a preference change
//! or a timer never creates one. The switch then waits for a safe checkpoint,
//! stops the old worker through the same official stop boundary, confirms it
//! exited, and starts exactly one replacement with the stored brief. Every
//! phase is saved, so a restart or a retried tool call resumes instead of
//! stopping twice or spawning two writers.

// The decision engine below is complete and covered by synthetic integration
// tests. Its OS stop/spawn effects are injected, the same boundary the
// auto-start reserve/approve closures use. The live PTY/terminal composition is
// supplied by the app layer; this change intentionally never runs it against a
// live session, so the not-yet-composed effect entry points are allowed here.
#![allow(dead_code)]

use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// A worker quiet for this long is an idle checkpoint even without a report.
const IDLE_MS: u64 = 120_000;
/// A refused stop or spawn is retried, but never forever in one intent.
const MAX_ATTEMPTS: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SwitchPhase {
    /// The old worker is still busy; wait for a checkpoint.
    Waiting,
    /// The official stop was requested; confirm the run exits.
    Stopping,
    /// The old run is gone; start the replacement once.
    Starting,
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SwitchIntent {
    pub id: String,
    pub space: String,
    pub task: u32,
    pub request_id: String,
    pub from_run: Option<String>,
    pub old_run: Option<String>,
    pub new_run: Option<String>,
    pub provider: String,
    pub model: Option<String>,
    pub name: Option<String>,
    pub brief: String,
    pub phase: SwitchPhase,
    pub stop_attempts: u32,
    pub spawn_attempts: u32,
    pub last_error: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
    pub finished_at: Option<u64>,
}

impl SwitchIntent {
    fn active(&self) -> bool {
        !matches!(self.phase, SwitchPhase::Done | SwitchPhase::Failed)
    }
}

/// What one drive did, so callers and tests can assert the sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SwitchEvent {
    Waiting { id: String, run: String },
    Stopped { id: String, run: String },
    StopFailed { id: String, error: String },
    Busy { id: String },
    Spawned { id: String, run: String },
    SpawnFailed { id: String, error: String },
}

#[derive(Default)]
pub(crate) struct SwitchStore {
    pub(crate) by_space: HashMap<String, Vec<SwitchIntent>>,
    paths: HashMap<String, PathBuf>,
    loaded: HashSet<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct SwitchFile {
    #[serde(default)]
    switches: Vec<SwitchIntent>,
}

/// `tasks-<key>.json` beside `switches-<key>.json`.
fn sidecar(tasks_path: &Path) -> PathBuf {
    let file = tasks_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tasks.json");
    let swapped = file.replacen("tasks-", "switches-", 1);
    let name = if swapped == file {
        format!("switches-{file}")
    } else {
        swapped
    };
    tasks_path.with_file_name(name)
}

/// The live worker bound to this task: the busy one first, else any bound run.
fn bound_live<'a>(
    live: &'a HashMap<String, Live>,
    space: &str,
    task: u32,
) -> Option<(String, &'a Live)> {
    let bound = |run: &&Live| {
        run.space == space
            && run
                .talk
                .checkout
                .as_ref()
                .is_some_and(|checkout| checkout.task == Some(task))
    };
    let busy = live
        .iter()
        .filter(|(_, run)| bound(run))
        .find(|(_, run)| !run.is_free());
    let any = live.iter().find(|(_, run)| bound(run));
    busy.or(any).map(|(id, run)| (id.clone(), run))
}

/// A checkpoint at which stopping loses no active command: reported/done/free,
/// waiting at a prompt or question, failed, or a running worker long quiet.
fn safe_checkpoint(run: &Live, now: u64) -> bool {
    if run.complete || run.has_reported() || run.is_free() {
        return true;
    }
    match run_status(run) {
        "waiting_paste" | "question" | "reported" | "failed" | "complete" | "manual" => true,
        "running" => {
            let last = run
                .quiet_since()
                .unwrap_or_else(|| run.updated_at.max(run.started_at));
            now.saturating_sub(last) >= IDLE_MS
        }
        _ => true,
    }
}

impl SwitchStore {
    pub(crate) fn ensure(&mut self, space: &str, tasks_path: &Path) {
        self.paths
            .insert(space.to_owned(), tasks_path.to_path_buf());
        if self.loaded.insert(space.to_owned()) {
            let path = sidecar(tasks_path);
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(file) = serde_json::from_slice::<SwitchFile>(&bytes) {
                    self.by_space.insert(space.to_owned(), file.switches);
                }
            }
        }
    }

    fn persist(&self, space: &str) -> Result<(), String> {
        let Some(path) = self.paths.get(space) else {
            return Ok(());
        };
        let path = sidecar(path);
        let empty = Vec::new();
        let switches = self.by_space.get(space).unwrap_or(&empty);
        let bytes = serde_json::to_vec(&SwitchFile {
            switches: switches.clone(),
        })
        .map_err(|error| error.to_string())?;
        crate::modules::fs::file::write_atomic(&path, &bytes).map_err(|error| error.to_string())?;
        Ok(())
    }

    /// Creates the durable intent of an explicit switch. A retried tool call
    /// returns the same intent: one active switch per task and request id.
    pub(crate) fn request(
        &mut self,
        space: &str,
        tasklists: &TaskLists,
        live: &HashMap<String, Live>,
        args: &Value,
        now: u64,
    ) -> Result<SwitchIntent, String> {
        let task = args["task"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("invalid_params")?;
        let provider = args["provider"]
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or("invalid_params")?;
        let request_id = args["requestId"].as_str().unwrap_or("switch").to_owned();
        let brief = args["brief"].as_str().unwrap_or("").to_owned();
        let model = args["model"].as_str().map(str::to_owned);
        let name = args["name"].as_str().map(|value| value.to_owned());

        if let Some(path) = self.paths.get(space).cloned() {
            self.ensure(space, &path);
        }
        let intent = {
            let list = self.by_space.entry(space.to_owned()).or_default();
            if let Some(existing) = list.iter().find(|i| i.task == task && i.active()) {
                return Ok(existing.clone());
            }
            if let Some(existing) = list.iter().find(|i| i.request_id == request_id) {
                return Ok(existing.clone());
            }
            let old_run = bound_live(live, space, task).map(|(id, _)| id).or_else(|| {
                tasklists
                    .task(space, task)
                    .and_then(|task| task.current_run().cloned())
            });
            let intent = SwitchIntent {
                id: format!("switch:{request_id}"),
                space: space.to_owned(),
                task,
                request_id,
                from_run: old_run.clone(),
                old_run,
                new_run: None,
                provider: provider.to_owned(),
                model,
                name,
                brief,
                phase: SwitchPhase::Waiting,
                stop_attempts: 0,
                spawn_attempts: 0,
                last_error: None,
                created_at: now,
                updated_at: now,
                finished_at: None,
            };
            list.push(intent.clone());
            intent
        };
        self.persist(space)?;
        Ok(intent)
    }

    /// Advances every active switch once. `stop` is the official stop boundary
    /// (PTY/control); `spawn` starts the replacement and returns its live run.
    /// The host map is the source of truth for whether a run still exists.
    pub(crate) fn drive<Stop, Spawn>(
        &mut self,
        tasklists: &mut TaskLists,
        live: &mut HashMap<String, Live>,
        space: &str,
        now: u64,
        stop: &mut Stop,
        spawn: &mut Spawn,
    ) -> Vec<SwitchEvent>
    where
        Stop: FnMut(&str) -> Result<(), String>,
        Spawn: FnMut(&SwitchIntent) -> Result<(String, Live), String>,
    {
        let mut events = Vec::new();
        let Some(list) = self.by_space.get_mut(space) else {
            return events;
        };
        for intent in list.iter_mut() {
            if !intent.active() {
                continue;
            }
            let task = intent.task;
            if intent.old_run.is_none() {
                let resolved = bound_live(live, space, task).map(|(id, _)| id).or_else(|| {
                    tasklists
                        .task(space, task)
                        .and_then(|task| task.current_run().cloned())
                });
                intent.old_run = resolved;
            }
            let old_id = intent.old_run.clone();
            let old_present = old_id.as_ref().is_some_and(|id| live.contains_key(id));

            if old_present {
                let safe = old_id
                    .as_ref()
                    .and_then(|id| live.get(id))
                    .map(|run| safe_checkpoint(run, now))
                    .unwrap_or(true);
                if intent.phase == SwitchPhase::Waiting && !safe {
                    events.push(SwitchEvent::Waiting {
                        id: intent.id.clone(),
                        run: old_id.unwrap_or_default(),
                    });
                    continue;
                }
                let run_id = old_id.unwrap_or_default();
                match stop(&run_id) {
                    Ok(()) => {
                        // The official stop ended the run; the host map confirms exit.
                        live.remove(&run_id);
                        intent.stop_attempts = intent.stop_attempts.saturating_add(1);
                        intent.phase = SwitchPhase::Stopping;
                        intent.updated_at = now;
                        intent.last_error = None;
                        events.push(SwitchEvent::Stopped {
                            id: intent.id.clone(),
                            run: run_id,
                        });
                    }
                    Err(error) => {
                        intent.stop_attempts = intent.stop_attempts.saturating_add(1);
                        intent.last_error = Some(error.clone());
                        intent.updated_at = now;
                        if intent.stop_attempts >= MAX_ATTEMPTS {
                            intent.phase = SwitchPhase::Failed;
                            intent.finished_at = Some(now);
                        }
                        events.push(SwitchEvent::StopFailed {
                            id: intent.id.clone(),
                            error,
                        });
                        continue;
                    }
                }
            }

            // The old worker is gone: the replacement may start.
            if !matches!(intent.phase, SwitchPhase::Starting | SwitchPhase::Done) {
                intent.phase = SwitchPhase::Starting;
                intent.updated_at = now;
            }
            let new_id = intent.new_run.clone();
            let another_writer = live.iter().any(|(id, run)| {
                Some(id.as_str()) != new_id.as_deref()
                    && run.space == space
                    && run
                        .talk
                        .checkout
                        .as_ref()
                        .is_some_and(|checkout| checkout.task == Some(task))
                    && !run.is_free()
            });
            if another_writer {
                events.push(SwitchEvent::Busy {
                    id: intent.id.clone(),
                });
                continue;
            }
            if intent.new_run.is_some() {
                intent.phase = SwitchPhase::Done;
                intent.finished_at = Some(now);
                continue;
            }

            let snapshot = intent.clone();
            match spawn(&snapshot) {
                Ok((new_run, worker)) => {
                    live.insert(new_run.clone(), worker);
                    let title = snapshot
                        .name
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or_else(|| snapshot.brief.chars().take(48).collect::<String>());
                    let _ = tasklists.start_run(space, Some(task), &new_run, &title, false, now);
                    intent.new_run = Some(new_run.clone());
                    intent.spawn_attempts = intent.spawn_attempts.saturating_add(1);
                    intent.phase = SwitchPhase::Done;
                    intent.finished_at = Some(now);
                    intent.updated_at = now;
                    intent.last_error = None;
                    events.push(SwitchEvent::Spawned {
                        id: snapshot.id,
                        run: new_run,
                    });
                }
                Err(error) => {
                    intent.spawn_attempts = intent.spawn_attempts.saturating_add(1);
                    intent.last_error = Some(error.clone());
                    intent.updated_at = now;
                    if intent.spawn_attempts >= MAX_ATTEMPTS {
                        intent.phase = SwitchPhase::Failed;
                        intent.finished_at = Some(now);
                    }
                    events.push(SwitchEvent::SpawnFailed {
                        id: snapshot.id,
                        error,
                    });
                }
            }
        }
        events
    }
}

/// Host-facing wrappers: keep the sidecar path in sync with the task file and
/// persist after every request or drive.
impl Tasks {
    pub(crate) fn switch_request(
        &mut self,
        space: &str,
        tasklists: &TaskLists,
        live: &HashMap<String, Live>,
        args: &Value,
        now: u64,
    ) -> Result<SwitchIntent, String> {
        if let Some(path) = self.paths.get(space).cloned() {
            self.switches.ensure(space, &path);
        }
        let intent = self.switches.request(space, tasklists, live, args, now)?;
        let _ = self.switches.persist(space);
        Ok(intent)
    }

    /// The coordinator tool receipt for an explicit switch request.
    pub(crate) fn switch_receipt(
        &mut self,
        space: &str,
        tasklists: &TaskLists,
        live: &HashMap<String, Live>,
        args: &Value,
        now: u64,
    ) -> Result<Value, String> {
        let intent = self.switch_request(space, tasklists, live, args, now)?;
        Ok(json!({
            "status": "switching",
            "switchId": intent.id,
            "task": intent.task,
            "phase": intent.phase,
        }))
    }

    pub(crate) fn drive_switches<Stop, Spawn>(
        &mut self,
        tasklists: &mut TaskLists,
        live: &mut HashMap<String, Live>,
        space: &str,
        now: u64,
        stop: &mut Stop,
        spawn: &mut Spawn,
    ) -> Vec<SwitchEvent>
    where
        Stop: FnMut(&str) -> Result<(), String>,
        Spawn: FnMut(&SwitchIntent) -> Result<(String, Live), String>,
    {
        let events = self
            .switches
            .drive(tasklists, live, space, now, stop, spawn);
        let _ = self.switches.persist(space);
        events
    }
}
