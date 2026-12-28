use super::*;
use std::path::Path;

pub(in super::super) fn recover(app: &AppHandle, context: Context) -> Result<(), String> {
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .entry(context.space.id.clone())
        .or_default()
        .clone();
    let guard = slot.lock().map_err(|_| BLOCKED)?;
    if guard.is_none() && app.current(&context, &ChatAction::Snapshot {}) {
        let writer = Writer::open(&context, journal::open(&context.workspace, &context.space)?)?;
        let change = writer.change.clone();
        drop(writer);
        drop(guard);
        app.notify(&context.space, &change);
    }
    Ok(())
}

pub(super) fn quiesce(slot: &Slot, target: Option<(&Path, &SpaceKey)>) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut guard = slot.lock().map_err(|_| BLOCKED)?;
        let Some(writer) = guard.as_mut() else {
            return Ok(());
        };
        if target.is_some_and(|(workspace, space)| {
            workspace != writer.workspace || *space != writer.space
        }) {
            return Ok(());
        }
        if !writer.scheduled {
            *guard = None;
            return Ok(());
        }
        let host = writer
            .host
            .as_ref()
            .and_then(|h| h.upgrade())
            .ok_or(BLOCKED)?;
        if target.is_none() {
            writer
                .queue
                .retain(|job| !writer.wake.is_answer(&job.key.turn));
        }
        writer.invalidate(&*host)?;
        drop(guard);
        if Instant::now() >= deadline {
            return Err("turn_busy".into());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(in super::super::super) fn remove(workspace: &Path, space: SpaceKey) -> Result<(), String> {
    let slot = SPACES.lock().map_err(|_| BLOCKED)?.get(&space.id).cloned();
    if let Some(slot) = slot {
        quiesce(&slot, Some((workspace, &space)))?;
    }
    journal::remove(workspace, &space)
}

fn slots() -> Vec<Slot> {
    SPACES
        .lock()
        .map(|map| map.values().cloned().collect())
        .unwrap_or_default()
}

pub(crate) fn shutdown(app: &AppHandle) {
    for slot in slots() {
        if quiesce(&slot, None).is_err() {
            log::warn!("Coordinator shutdown incomplete");
        }
    }
    app.state::<grant::Registry>().clear();
}

pub(crate) fn permissions_changed(app: &AppHandle) {
    for slot in slots() {
        let Ok(mut guard) = slot.lock() else { continue };
        let Some(w) = guard.as_mut() else { continue };
        if w.active.is_some()
            && !app
                .state::<WorkspaceService>()
                .with_session(|s| Ok(lifecycle::current_turn(app, s, &w.space).is_some()))
                .unwrap_or(false)
        {
            let _ = w.stop(app);
        }
        let mut cancelled = Vec::new();
        w.queue.retain(|job| {
            if job.authorized(app) {
                return true;
            }
            cancelled.push(job.key.turn.clone());
            false
        });
        if cancelled.is_empty() {
            continue;
        }
        for turn in cancelled {
            let _ = w.state(&turn, TurnState::Cancelled, Some(STALE.into()));
        }
        let space = w.space.clone();
        let change = w.refresh();
        drop(guard);
        if let Ok(change) = change {
            app.notify(&space, &change);
        }
    }
}
