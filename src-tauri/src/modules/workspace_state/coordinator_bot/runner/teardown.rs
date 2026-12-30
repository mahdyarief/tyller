use super::*;
use std::path::Path;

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
        if writer.scheduled == 0 {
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
    chat_state::forget(&space);
    journal::remove(workspace, &space)
}

fn slots() -> Vec<Slot> {
    SPACES
        .lock()
        .map(|map| map.values().cloned().collect())
        .unwrap_or_default()
}

pub(crate) fn shutdown(app: &AppHandle) {
    drain(&slots(), Duration::from_secs(5));
    app.state::<grant::Registry>().clear();
}

pub(crate) fn permissions_changed(app: &AppHandle) {
    for slot in slots() {
        let Ok(mut guard) = slot.lock() else { continue };
        let Some(w) = guard.as_mut() else { continue };
        for key in w.turns() {
            if !app
                .state::<WorkspaceService>()
                .with_session(|s| Ok(lifecycle::current_turn(app, s, &key).is_some()))
                .unwrap_or(false)
            {
                w.focus(&key.turn);
                let _ = w.stop(app);
            }
        }
        let mut cancelled = Vec::new();
        w.queue.retain(|job| {
            if job.authorized(app) {
                return true;
            }
            cancelled.push((job.key.turn.clone(), job.continuing));
            false
        });
        if cancelled.is_empty() {
            continue;
        }
        for (turn, continuing) in cancelled {
            if !continuing {
                let _ = w.state(&turn, TurnState::Cancelled, Some(STALE.into()));
            }
        }
        let space = w.space.clone();
        let change = w.refresh();
        drop(guard);
        if let Ok(change) = change {
            app.notify(&space, &change);
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn on_terminate(exit: impl FnOnce() + Send + 'static) {
    gtk::glib::unix_signal_add_once(libc::SIGTERM, exit);
}

pub(super) fn drain(all: &[Slot], grace: Duration) {
    let deadline = Instant::now() + grace;
    for slot in all {
        if let Ok(mut lock) = slot.lock() {
            if let Some(w) = lock.as_mut() {
                w.draining = true;
            }
        }
    }
    while Instant::now() < deadline
        && all.iter().any(|slot| {
            slot.lock()
                .is_ok_and(|g| g.as_ref().is_some_and(|w| w.active.is_some()))
        })
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    for slot in all {
        let Ok(mut guard) = slot.lock() else { continue };
        let Some(w) = guard.as_mut() else { continue };
        while let Some(active) = w.active.take() {
            if let Some(host) = w.host.as_ref().and_then(|h| h.upgrade()) {
                let _ = host.revoke(&active.key);
            }
            let result = if active.stopped {
                w.state(&active.key.turn, TurnState::Cancelled, None)
            } else {
                w.state(
                    &active.key.turn,
                    TurnState::Uncertain,
                    Some("restart".into()),
                )
            };
            if result.is_err() {
                log::warn!("Could not record Coordinator restart");
            }
            w.retire();
        }
    }
}
