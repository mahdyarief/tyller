use super::*;
use engine::{EngineEvent as Event, Outcome};

const PERIOD: Duration = Duration::from_millis(150);
const POLL: Duration = Duration::from_millis(40);
const GRACE: Duration = Duration::from_millis(400);

pub(super) fn activity_time() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn with_writer<T>(
    slot: &Slot,
    f: impl FnOnce(&mut Writer) -> Result<T, String>,
) -> Result<T, String> {
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    f(guard.as_mut().ok_or(BLOCKED)?)
}

fn take(w: &mut Writer, host: &dyn Host) -> Result<Option<Job>, String> {
    if !w.blocked && !w.draining {
        if let Some(mut job) = w.next_job()? {
            w.park();
            let handover = w.takes_handover(&job);
            if !job.authorized(host)
                || w.prepare(host, &mut job).is_err()
                || host.begin(&job).is_err()
            {
                w.retire();
                if !job.continuing {
                    w.state(
                        &job.key.turn,
                        TurnState::Cancelled,
                        Some(
                            if handover && !w.selection.handing_over() {
                                "handover_expired"
                            } else {
                                "not_delivered"
                            }
                            .into(),
                        ),
                    )?;
                }
            } else {
                let turn = &job.key.turn;
                if job.restored {
                    w.resume_follow(&job);
                }
                w.active = Some(Active {
                    key: job.key.clone(),
                    stopped: false,
                });
                w.state(
                    turn,
                    TurnState::Running,
                    job.continuing.then(|| "continuing".into()),
                )?;
                w.append(
                    Some(turn),
                    ChatItem::EffectStarted {
                        operation: format!("{}_turn", job.engine.id()),
                    },
                    Durability::Sync,
                )?;
                w.selection.discard_review();
                w.change.context = None;
                w.change.activity = None;
                w.change.activity_at = Some(activity_time());
            }
            return Ok(Some(job));
        }
    }
    w.release();
    Ok(None)
}

pub(super) fn live(w: &mut Writer, job: &Job, host: &dyn Host) -> Result<bool, String> {
    w.focus(&job.key.turn);
    let active = w.active.as_ref().ok_or(STALE)?;
    if active.key != job.key || w.change.generation != job.key.generation {
        return Err(STALE.into());
    }
    if active.stopped {
        return Ok(false);
    }
    if w.change.activation_epoch != job.key.activation || !job.authorized(host) {
        w.stop(host)?;
        return Ok(false);
    }
    Ok(true)
}

pub(super) fn run(slot: Slot, host: Arc<dyn Host>) {
    loop {
        let next = with_writer(&slot, |w| {
            let Some(job) = take(w, &*host)? else {
                return Ok(None);
            };
            let started = w.active.as_ref().is_some_and(|a| a.key == job.key);
            let preview = if started {
                w.selection.claim_preview(&job.key.turn)
            } else {
                None
            };
            Ok(Some((job, w.refresh()?, started, preview)))
        });
        let (job, change, active, preview) = match next {
            Ok(Some(next)) => next,
            Ok(None) => return,
            Err(_) => break,
        };
        host.notify(&job.key.space, &change);
        if !active {
            continue;
        }
        let mut output = Output::default();
        let mut attempt = 0;
        let (stream, mut outcome, cause, undelivered) = loop {
            let mut stream = restart::launch(&slot, &job, &*host);
            let mut before = true;
            let mut cause = None;
            let outcome = match &mut stream {
                Ok(Some(s)) => {
                    let result = pump(&slot, &job, &*host, &mut **s, &mut output)
                        .unwrap_or(Outcome::Uncertain);
                    before = s.before_prompt();
                    if matches!(result, Outcome::Uncertain) {
                        cause = s.cause();
                    }
                    result
                }
                Ok(None) => Outcome::Interrupted,
                Err(e) => Outcome::Failed(known_reason(e).unwrap_or("engine_launch_failed").into()),
            };
            let delay = match &outcome {
                Outcome::Failed(reason) if before && job.restored && preview.is_none() => {
                    restart::retry_delay(attempt, reason)
                }
                _ => None,
            };
            if let Some(delay) = delay {
                drop(stream);
                if !restart::wait(&slot, &job, &*host, delay) {
                    break (Ok(None), Outcome::Interrupted, None, false);
                }
                attempt += 1;
                continue;
            }
            // An unknown launch error does not prove that no prompt
            // reached the process. A started stream always wins over a hint.
            let undelivered = match &stream {
                Ok(Some(_)) => before && output.thread.is_none(),
                Ok(None) => false,
                Err(e) => matches!(
                    e.as_str(),
                    "engine_spawn_failed"
                        | "effort_refused"
                        | "model_unavailable"
                        | "images_unsupported"
                        | "image_unavailable"
                        | "engine_bridge_spawn"
                        | "engine_bridge_missing"
                        | "engine_bridge_failed"
                        | "engine_grant_failed"
                        | "engine_stage_failed"
                        | "engine_unavailable"
                        | "stale_context"
                ),
            };
            break (stream, outcome, cause, undelivered);
        };
        if matches!(&outcome, Outcome::Failed(reason) if reason == delivery_policy::NO_ANSWER) {
            outcome = delivery_policy::missing(job.automatic)
                .map_or(Outcome::Completed, |reason| Outcome::Failed(reason.into()));
        }
        let stopped = with_writer(&slot, |w| {
            let was_live = live(w, &job, &*host)?;
            w.stop(&*host)?;
            Ok(!was_live)
        });
        let mut context = None;
        let mut stats = None;
        if let Ok(Some(mut s)) = stream {
            context = s.turn_context().cloned();
            stats = s.stats();
            if stopped != Ok(false) || matches!(outcome, Outcome::Uncertain) {
                let _ = s.cancel();
                if stopped == Ok(true) && !matches!(outcome, Outcome::Completed) {
                    outcome = Outcome::Interrupted;
                }
            }
            if s.end(GRACE).is_err()
                || (stopped == Ok(true) && matches!(outcome, Outcome::Completed))
            {
                outcome = Outcome::Uncertain
            }
        }
        if stopped.is_err() {
            outcome = Outcome::Uncertain
        }
        let result = with_writer(&slot, |w| {
            w.focus(&job.key.turn);
            if w.active.as_ref().map(|a| &a.key) != Some(&job.key) {
                return Err(STALE.into());
            }
            let turn = &job.key.turn;
            let (state, reason) = match outcome {
                Outcome::Completed => (TurnState::Completed, None),
                Outcome::Interrupted if stopped == Ok(false) => {
                    (TurnState::Failed, Some("interrupted".into()))
                }
                Outcome::Interrupted => (TurnState::Cancelled, None),
                Outcome::Failed(_)
                    if preview.is_some() && !undelivered && output.thread.is_none() =>
                {
                    (TurnState::Uncertain, Some("handover_uncertain".into()))
                }
                Outcome::Failed(reason) if job.restored && reason == "image_unavailable" => {
                    (TurnState::Uncertain, Some(reason))
                }
                Outcome::Failed(reason)
                    if job.continuing
                        && matches!(
                            reason.as_str(),
                            "quota_exhausted"
                                | "login_required"
                                | "network_unavailable"
                                | "engine_unavailable"
                        ) =>
                {
                    (TurnState::Uncertain, Some(reason))
                }
                Outcome::Failed(reason) => {
                    let reason = match known_reason(&reason) {
                        Some("effort_refused") => {
                            if w.selection.revision == job.choice_revision && job.effort.is_some() {
                                w.selection.next_effort = None;
                                w.selection.effort = None;
                                super::super::effort::RESET
                            } else {
                                "The agent refused the requested thinking level. Review the new choice and resend."
                            }
                        }
                        Some("images_unsupported") => "The model does not accept images.",
                        Some("image_unavailable") => "An attached image is missing or damaged.",
                        Some(
                            code @ ("quota_exhausted"
                            | "login_required"
                            | "stale_context"
                            | "engine_operation_denied"),
                        ) => code,
                        _ if !job.images.is_empty() => {
                            "The model could not process the attached images."
                        }
                        other => other.unwrap_or("engine_failed"),
                    };
                    log::warn!("Coordinator {} turn failed: {}", job.engine.id(), reason);
                    (TurnState::Failed, Some(reason.into()))
                }
                Outcome::Uncertain => (
                    TurnState::Uncertain,
                    cause.filter(|_| stopped == Ok(false)).map(Into::into),
                ),
            };
            // A failed reply is there to send again. That may not make a second task,
            // so only a request about a known one stays with it.
            let failed = state == TurnState::Failed && job.about.is_some();
            if failed || matches!(state, TurnState::Completed | TurnState::Uncertain) {
                let interrupted = state != TurnState::Completed;
                let text = output.visible_text(false);
                // Tracking must not lose the reply.
                if let Err(error) = w.track(&*host, &job, &text, &output.work, interrupted) {
                    log::warn!("Could not track a Coordinator request: {error}");
                }
            }
            let next = (state == TurnState::Completed)
                .then(|| w.next_step(&job.key, output.offer()))
                .flatten();
            output.write(w, turn, state != TurnState::Completed)?;
            if state != TurnState::Uncertain {
                w.append(
                    Some(turn),
                    ChatItem::EffectEnded {
                        receipt: next,
                        operation: format!("{}_turn", job.engine.id()),
                        success: state == TurnState::Completed,
                    },
                    Durability::Sync,
                )?;
            }
            let resume = matches!(reason.as_deref(), Some("engine_exit" | "engine_silent"));
            let reset = reason.as_deref() == Some(super::super::effort::RESET);
            if let Some(approval) = preview
                .filter(|_| undelivered && state == TurnState::Failed && stopped == Ok(false))
            {
                w.selection.return_preview(approval);
            }
            w.finish_state(turn, state, reason, stats, context)?;
            if reset {
                w.selection.revision = w.journal.choices()?.revision;
            }
            w.retire();
            w.settle_comments(&*host);
            if resume {
                let _ = w.continue_reply(&*host, None);
            }
            let change = w.refresh()?;
            if state == TurnState::Completed
                && job.images.is_empty()
                && job.review.is_none()
                && w.active.is_none()
                && w.queue.is_empty()
                && !w.memory.changed
                && job.include_memory
            {
                w.selection
                    .completed(&job, change.revision, output.thread.take());
            }
            Ok(change)
        });
        match result {
            Ok(change) => host.notify(&job.key.space, &change),
            Err(_) => break,
        }
    }
    let _ = with_writer(&slot, |w| {
        let _ = w.stop_all(&*host);
        w.release();
        w.blocked = true;
        Ok(())
    });
}

fn known_reason(reason: &str) -> Option<&str> {
    match reason {
        "network_unavailable"
        | "effort_refused"
        | "images_unsupported"
        | "image_unavailable"
        | "quota_exhausted"
        | "login_required"
        | "model_unavailable"
        | "engine_version_failed"
        | "engine_code_host_failed"
        | "engine_unavailable"
        | "engine_launch_failed"
        | "engine_bridge_missing"
        | "engine_bridge_spawn"
        | "engine_bridge_failed"
        | "engine_grant_failed"
        | "engine_tool_mismatch"
        | "engine_stage_failed"
        | "engine_spawn_failed"
        | "engine_startup_failed"
        | "stale_context"
        | "incomplete_reply"
        | "engine_operation_denied" => Some(reason),
        _ => None,
    }
}

fn pump(
    slot: &Slot,
    job: &Job,
    host: &dyn Host,
    stream: &mut dyn Stream,
    output: &mut Output,
) -> Result<Outcome, String> {
    let mut last = Instant::now();
    let mut started = false;
    let mut first = true;
    loop {
        let event = stream.next(POLL);
        let (active, changed) = with_writer(slot, |w| {
            Ok((
                live(w, job, host)?,
                w.change.context.as_ref() != stream.turn_context(),
            ))
        })?;
        if !active {
            return Ok(Outcome::Interrupted);
        }
        let mut phase = None;
        let tool;
        match event {
            Ok(Some(Event::Started { thread, turn }))
                if !started && !thread.is_empty() && !turn.is_empty() =>
            {
                with_writer(slot, |w| {
                    if !live(w, job, host)? {
                        return Err(STALE.into());
                    }
                    w.memory.delivered(&job.context)
                })?;
                output.thread = Some(thread);
                phase = Some("working");
                started = true
            }
            Ok(Some(Event::Activity(name))) if started => {
                // A tool the host has no name for.
                if name == "tool" {
                    output.work.tool(name);
                }
                phase = Some(name)
            }
            Ok(Some(Event::Tool(name))) if started => {
                output.work.tool(name);
                tool = format!("tool:{name}");
                phase = Some(&tool);
            }
            Ok(Some(Event::Delta { item, text })) if started => {
                output.update(item, text, false)?;
            }
            Ok(Some(Event::FinalText { item, text })) if started => {
                output.update(item, text, true)?
            }
            Ok(Some(Event::Step { id, label })) if started => output.step(id, label),
            Ok(Some(Event::Phase { item, answer })) if started => output.phase(&item, answer),
            Ok(Some(Event::Ended(outcome))) => return Ok(outcome),
            Ok(None) => (),
            Err(e)
                if job.policy.full
                    && matches!(e.as_str(), "invalid_engine_response" | "invalid_frame") =>
            {
                return Ok(Outcome::Failed("engine_startup_failed".into()))
            }
            Err(e) if known_reason(&e).is_some() => return Ok(Outcome::Failed(e)),
            Err(_) if !started => return Ok(Outcome::Failed("engine_startup_failed".into())),
            _ => return Ok(Outcome::Uncertain),
        }
        if changed || phase.is_some() {
            if let Some(change) = activity(slot, job, host, phase, stream.turn_context())? {
                host.notify(&job.key.space, &change);
            }
        }
        if (first || last.elapsed() >= PERIOD) && output.dirty {
            first = false;
            let change = with_writer(slot, |w| {
                if !live(w, job, host)? {
                    return Err(STALE.into());
                }
                w.change.activity_at = Some(activity_time());
                w.change.activity = Some("writing".into());
                output.write(w, &job.key.turn, true)?;
                w.refresh()
            })?;
            host.notify(&job.key.space, &change);
            last = Instant::now();
        }
    }
}

mod activity;
use activity::activity;
mod output;
#[cfg(all(test, unix))]
pub(in super::super) use output::settle;
#[cfg(test)]
mod steps_tests;
use output::Output;
