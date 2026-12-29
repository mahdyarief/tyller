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
    if !w.blocked && !w.draining && !w.awaiting_continue() {
        if let Some(mut job) = w.queue.pop_front() {
            if !job.authorized(host) || w.prepare(host, &mut job).is_err() {
                if !job.continuing {
                    w.state(
                        &job.key.turn,
                        TurnState::Cancelled,
                        Some("not_delivered".into()),
                    )?;
                }
            } else {
                let turn = &job.key.turn;
                if job.restored {
                    w.resume_follow(&job);
                }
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
                host.begin(&job)?;
                w.selection.clear();
                w.change.context = None;
                w.change.activity = None;
                w.change.activity_at = Some(activity_time());
                w.active = Some(Active {
                    key: job.key.clone(),
                    stopped: false,
                });
            }
            return Ok(Some(job));
        }
    }
    w.scheduled = false;
    Ok(None)
}

pub(super) fn live(w: &mut Writer, job: &Job, host: &dyn Host) -> Result<bool, String> {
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
            Ok(Some((job, w.refresh()?, w.active.is_some())))
        });
        let (job, change, active) = match next {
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
        let (stream, mut outcome, cause) = loop {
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
                Outcome::Failed(reason) if before && job.restored => {
                    restart::retry_delay(attempt, reason)
                }
                _ => None,
            };
            if let Some(delay) = delay {
                drop(stream);
                if !restart::wait(&slot, &job, &*host, delay) {
                    break (Ok(None), Outcome::Interrupted, None);
                }
                attempt += 1;
                continue;
            }
            break (stream, outcome, cause);
        };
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
            if matches!(state, TurnState::Completed | TurnState::Uncertain) {
                let interrupted = state == TurnState::Uncertain;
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
            w.finish_state(turn, state, reason, stats, context)?;
            if reset {
                w.selection.revision = w.journal.choices()?.revision;
            }
            w.active = None;
            if resume {
                let _ = w.continue_reply(&*host, None);
            }
            let change = w.refresh()?;
            if state == TurnState::Completed
                && job.images.is_empty()
                && job.review.is_none()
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
        let _ = w.stop(&*host);
        w.active = None;
        w.scheduled = false;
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
                with_writer(slot, |w| w.memory.delivered(&job.context))?;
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

#[derive(Default)]
struct Output {
    thread: Option<String>,
    items: Vec<(String, String, bool)>,
    dirty: bool,
    work: tracking::Work,
    bytes: usize,
}

impl Output {
    fn update(&mut self, id: String, text: String, done: bool) -> Result<(), String> {
        let index = match self.items.iter().position(|entry| entry.0 == id) {
            Some(i) => i,
            None if self.items.len() < 1024 => {
                self.items.push((id, String::new(), false));
                self.items.len() - 1
            }
            None => return Err(BLOCKED.into()),
        };
        let (_, body, finalized) = &mut self.items[index];
        if !*finalized {
            if done {
                self.bytes -= body.len();
                body.clear();
            }
            self.bytes += text.len();
            if self.bytes > SEGMENT_BYTES {
                return Err(BLOCKED.into());
            }
            body.push_str(&text);
            *finalized = done;
            self.dirty = true;
        }
        Ok(())
    }

    fn offer(&self) -> Option<&str> {
        next_step::split(&self.items.last()?.1, false).1
    }

    fn visible_text(&self, partial: bool) -> String {
        let text = self
            .items
            .iter()
            .map(|(_, body, done)| {
                // A following delta can turn the last word into a credential.
                if partial && !done {
                    ChatItem::streaming_text(body)
                } else {
                    body.as_str()
                }
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let (text, _) = next_step::split(&text, partial);
        if text.trim().is_empty() && partial {
            "…".to_owned()
        } else {
            ChatItem::redact_answer(text)
        }
    }

    fn write(&mut self, w: &mut Writer, turn: &str, partial: bool) -> Result<(), String> {
        if self.items.is_empty() || partial && !self.dirty {
            return Ok(());
        }
        w.append(
            Some(turn),
            ChatItem::Assistant {
                batch: Some(w.change.revision + 1),
                text: self.visible_text(partial),
                partial,
                truncated: false,
            },
            if partial {
                Durability::Checkpoint
            } else {
                Durability::Sync
            },
        )?;
        self.dirty = false;
        Ok(())
    }
}

#[test]
fn checkpoints_never_publish_unfinished_credentials() {
    assert_eq!(ChatItem::streaming_text("visible"), "visible");
    assert_eq!(ChatItem::streaming_text("Bearer xyz"), "Bearer ");
    let mut output = Output::default();
    for chunk in ["before sk-", "abc", "defghij", " after "] {
        output.update("a".into(), chunk.into(), false).unwrap();
        let checkpoint = output.visible_text(true);
        assert!(checkpoint.starts_with("before "));
        assert!(!checkpoint.contains("sk-"));
    }
    output.update("b".into(), "second".into(), false).unwrap();
    assert_eq!(
        output.visible_text(false),
        "before [Sensitive output withheld] after \n\nsecond"
    );
}

mod activity;
use activity::activity;
