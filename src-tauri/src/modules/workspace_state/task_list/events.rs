//! What workers, coordinators and restarts change in a list.

use super::*;

/// The note Tyller writes on a reported result that still has to be checked.
pub const FAILED: &str = "The worker failed and gave no reason.";
pub const ENDED: &str = "The worker ended without a result. Open its history, then continue with a new worker or cancel the task.";
pub const ENDED_REVIEW: &str =
    "The worker ended without a result. The Coordinator decides what happens next.";
pub const REVIEW_NOTE: &str = "Reported, coordinator checks it";

/// What a person sees for a task: an open approval, question, stop request
/// or brief shows Needs you while the stored status stays as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shown {
    pub status: Status,
    pub reason: Option<Reason>,
}

pub fn shown_status(task: &Task, needs: Option<Reason>) -> Shown {
    match needs {
        Some(reason) if !task.status.is_closed() => Shown {
            status: Status::NeedsYou,
            reason: Some(reason),
        },
        _ => Shown {
            status: task.status,
            reason: None,
        },
    }
}

/// Table C: what Tyller writes when a worker reports or ends. Tyller never
/// reopens a closed task.
pub fn worker_event(
    list: &mut TaskList,
    id: u32,
    event: WorkerEvent,
    coordinator_live: bool,
    now: u64,
) -> Result<Update, TaskError> {
    let index = lookup(list, id)?;
    let old = list.tasks[index].clone();
    if old.status.is_closed() {
        return Ok(Update {
            task: old,
            changed: false,
        });
    }
    // A worker that starts or speaks up answers what the host asked about its task.
    let speaks = matches!(
        event,
        WorkerEvent::Started { .. }
            | WorkerEvent::Progress { .. }
            | WorkerEvent::ReportedDone { .. }
    );
    let settled = old.asks_host() && speaks;
    let asked = old.pending() && !settled;
    let mut task = old.clone();
    let mut explicit_note: Option<String> = None;
    let dropped: Vec<String>;
    let unchanged = |task: Task| {
        Ok(Update {
            task,
            changed: false,
        })
    };
    match event {
        WorkerEvent::Started { run } => {
            dropped = start_run(&mut task, &run);
            task.status = Status::InProgress;
            if old.set_by == SetBy::Tyller {
                explicit_note = Some(String::new());
            }
        }
        WorkerEvent::Progress { run } => {
            if !is_newest_run(&task, &run) {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            task.reported_run = None;
            task.status = Status::InProgress;
            if old.set_by == SetBy::Tyller {
                explicit_note = Some(String::new());
            }
        }
        WorkerEvent::ReportedDone { run } => {
            if !is_newest_run(&task, &run) {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            task.reported_run = Some(run);
            if coordinator_live || old.phased() || success::open_steps(list, id).next().is_some() {
                task.status = Status::Waiting;
                explicit_note = Some(REVIEW_NOTE.to_owned());
            } else {
                task.status = Status::Done;
            }
        }
        WorkerEvent::Failed { run, reason } => {
            if !is_newest_run(&task, &run) {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            let note = clean_note_or(reason.as_deref(), FAILED);
            task.status = if coordinator_live {
                Status::Waiting
            } else {
                Status::NeedsYou
            };
            explicit_note = Some(note);
        }
        WorkerEvent::Ended { run, reason } => {
            if !is_newest_run(&task, &run)
                || (task.reported_run.as_deref() == Some(run.as_str())
                    && task.status != Status::InProgress)
            {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            let note = clean_note_or(
                reason.as_deref(),
                if coordinator_live && old.reported() {
                    REVIEW_NOTE
                } else if coordinator_live {
                    ENDED_REVIEW
                } else {
                    ENDED
                },
            );
            task.status = if coordinator_live {
                Status::Waiting
            } else {
                Status::NeedsYou
            };
            explicit_note = Some(note);
        }
        WorkerEvent::Stopped {
            run,
            by_coordinator,
        } => {
            if !is_newest_run(&task, &run)
                || (task.reported_run.as_deref() == Some(run.as_str())
                    && task.status != Status::InProgress)
            {
                return unchanged(old);
            }
            dropped = record_run(&mut task, &run);
            task.status = Status::Waiting;
            let note = if by_coordinator {
                "Stopped by the coordinator"
            } else {
                "Stopped"
            };
            explicit_note = Some(note.to_owned());
        }
    }
    if settled {
        task.decision = None;
    }
    if asked {
        task.status = old.status;
        explicit_note = None;
    }
    if let Some(note) = explicit_note {
        task.note = note;
    }
    if task == old {
        return Ok(Update {
            task: old,
            changed: false,
        });
    }
    task.set_by = SetBy::Tyller;
    task.revision = old.revision.saturating_add(1);
    task.updated_at = now;
    task.offer_choices();
    if !dropped.is_empty() {
        remember_forgotten(list, &dropped);
    }
    history::record(&old, &mut task);
    list.tasks[index] = task.clone();
    Ok(Update {
        task,
        changed: true,
    })
}

/// A run that failed before it started is linked to its task and fails it. A
/// second try that only met a used name leaves the reason of the first one.
pub fn link_failed(
    list: &mut TaskList,
    id: u32,
    run: &str,
    reason: &str,
    name_taken: bool,
    coordinator_live: bool,
    now: u64,
) -> Result<Update, TaskError> {
    let index = lookup(list, id)?;
    let old = list.tasks[index].clone();
    if old.status.is_closed() {
        return Ok(Update {
            task: old,
            changed: false,
        });
    }
    let mut task = old.clone();
    let dropped = record_run(&mut task, run);
    if old.pending() {
        return Ok(Update {
            task: old,
            changed: false,
        });
    }
    if !(name_taken && old.start_failed()) {
        task.note = clean_note_or(Some(reason), "The worker could not start.");
    }
    task.status = if coordinator_live {
        Status::Waiting
    } else {
        Status::NeedsYou
    };
    if task == old {
        return Ok(Update {
            task: old,
            changed: false,
        });
    }
    task.set_by = SetBy::Tyller;
    task.revision = old.revision.saturating_add(1);
    task.updated_at = now;
    task.offer_choices();
    if !dropped.is_empty() {
        remember_forgotten(list, &dropped);
    }
    history::record(&old, &mut task);
    history::not_started(&mut task, run, reason);
    list.tasks[index] = task.clone();
    Ok(Update {
        task,
        changed: true,
    })
}

/// The coordinator ended: its own tasks without a worker, and every
/// In progress task without a live run, wait for the person.
pub fn coordinator_ended(list: &mut TaskList, live_runs: &[String], now: u64) -> usize {
    let mut changed = 0;
    for task in &mut list.tasks {
        if task.pending()
            || task.status.is_closed()
            || (task.status == Status::Waiting && task.note == "Coordinator ended")
        {
            continue;
        }
        let own = task.set_by == SetBy::Agent && task.runs.is_empty();
        let inactive = task.status == Status::InProgress
            && !task.runs.iter().any(|run| live_runs.contains(run));
        if own || inactive {
            let old = task.clone();
            task.status = Status::Waiting;
            task.note = "Coordinator ended".to_owned();
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            history::record(&old, task);
            changed += 1;
        }
    }
    changed
}

/// After a restart no worker without a live run is attached. What the chat's
/// Coordinator did not take over by then is one question. Without a bound coordinator nobody waits for
/// the answer to its Needs you either: that waits too, with its note, so the
/// question stays readable. A lost proposal is left to `follow_proposals`.
pub fn after_restart(
    list: &mut TaskList,
    live_runs: &[String],
    coordinator_live: bool,
    now: u64,
) -> usize {
    let mut changed = flow::lost(list, live_runs);
    let led = parts::with_open_parent(list);
    for task in &mut list.tasks {
        if !task.pending()
            && task.status == Status::NeedsYou
            && task.set_by == SetBy::Agent
            && !task.proposed
            && !coordinator_live
        {
            let old = task.clone();
            task.status = Status::Waiting;
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            history::record(&old, task);
            changed += 1;
        } else if task.lost(live_runs) {
            lost::clear_old_words(task);
            if led.contains(&task.id) {
                // The one question is on its parent. Whoever goes on there leads it again.
                task.hand_over(now);
            } else {
                task.ask_lost(now);
            }
            changed += 1;
        } else if task.status == Status::NeedsYou
            && task.set_by == SetBy::Tyller
            && task.decision.is_none()
        {
            // An earlier version left it here without anything to decide.
            let old = task.clone();
            if task.accepted() {
                task.status = Status::Waiting;
            }
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            task.offer_choices();
            history::record(&old, task);
            changed += 1;
        } else if lost::clear_old_words(task) {
            changed += 1;
        }
    }
    changed
}

/// Marks the tasks in `open`, which have a proposal waiting. A task whose
/// proposal is gone while the coordinator's Needs you still stands was never
/// answered, so it stops asking. Returns whether anything changed.
pub fn follow_proposals(list: &mut TaskList, open: &[u32], now: u64) -> bool {
    let mut changed = false;
    for task in &mut list.tasks {
        let proposed = open.contains(&task.id);
        if task.proposed == proposed {
            continue;
        }
        task.proposed = proposed;
        changed = true;
        if !task.pending()
            && !proposed
            && task.status == Status::NeedsYou
            && task.set_by == SetBy::Agent
        {
            let old = task.clone();
            task.status = Status::Waiting;
            task.note = "Approval request expired".to_owned();
            task.set_by = SetBy::Tyller;
            task.revision = task.revision.saturating_add(1);
            task.updated_at = now;
            history::record(&old, task);
        }
    }
    changed
}

/// Each run without a task gets one. Running twice adds nothing.
pub fn import_runs(list: &mut TaskList, records: &[RunRecord], now: u64) -> usize {
    let mut known: std::collections::HashSet<String> = list
        .tasks
        .iter()
        .flat_map(|task| task.runs.iter().cloned())
        .chain(list.forgotten.iter().cloned())
        .collect();
    let mut added = 0;
    for record in records {
        if record.run_id.is_empty() || !known.insert(record.run_id.clone()) {
            continue;
        }
        let id = next_id(list);
        let title = clean_title(&record.title).unwrap_or_else(|| "Worker run".to_owned());
        let (status, note) = match record.state.as_str() {
            "done" => (Status::Done, ""),
            "stopped" => (Status::Canceled, ""),
            "failed" => (Status::Canceled, "Failed"),
            "running" => (Status::InProgress, ""),
            _ => (Status::Canceled, "The worker ended without a result."),
        };
        let at = if record.at == 0 { now } else { record.at };
        list.tasks.push(history::born(Task {
            id,
            title,
            status,
            note: note.to_owned(),
            done_means: None,
            runs: vec![record.run_id.clone()],
            set_by: SetBy::Tyller,
            revision: 1,
            person_revision: 0,
            created_at: at,
            updated_at: at,
            reported_run: None,
            proposed: false,
            parent_task: None,
            by_worker: false,
            decision: None,
            checked: false,
            links: Vec::new(),
            branch: None,
            history: Vec::new(),
            prior_updates: Vec::new(),
            snoozed: None,
            flow: None,
        }));
        added += 1;
    }
    added
}

pub fn retry_target(task: &Task, run: &str) -> bool {
    !task.status.is_closed() && is_newest_run(task, run)
}
