// A private bridge call must release the grant, policy and session locks before
// entering the Space writer. The scheduler and human decisions use this same lock.
use super::*;

#[cfg(target_os = "linux")]
fn with_turn(
    key: &TurnKey,
    update: impl FnOnce(&mut Writer) -> Result<(), String>,
) -> Result<(), String> {
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .get(&key.space.id)
        .cloned()
        .ok_or(STALE)?;
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let w = guard.as_mut().ok_or(STALE)?;
    if !w.focus(&key.turn)
        || !w
            .active
            .as_ref()
            .is_some_and(|a| a.key == *key && !a.stopped)
    {
        return Err(STALE.into());
    }
    update(w)?;
    let change = w.refresh()?;
    let host = w.host.as_ref().and_then(|h| h.upgrade());
    drop(guard);
    if let Some(host) = host {
        host.notify(&key.space, &change);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(in super::super::super) fn request_review(
    key: &TurnKey,
    id: &str,
    insert: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    with_turn(key, |w| {
        insert()?;
        w.pause_for_review(id)?;
        if w.reviews.is_empty() {
            w.append(
                Some(&key.turn),
                ChatItem::Turn {
                    context: None,
                    stats: None,
                    state: TurnState::AwaitingApproval,
                    reason: None,
                },
                Durability::Sync,
            )?;
            w.change.activity = None;
        }
        w.reviews.push(id.to_owned());
        Ok(())
    })
}

#[cfg(target_os = "linux")]
pub(in super::super::super) fn finish_review(key: &TurnKey, id: &str) -> Result<(), String> {
    with_turn(key, |w| {
        w.reviews.retain(|v| v != id);
        if w.reviews.is_empty() {
            // This is the same launch. Do not charge another automatic turn.
            w.append(
                Some(&key.turn),
                ChatItem::Turn {
                    context: None,
                    stats: None,
                    state: TurnState::Running,
                    reason: Some("review_finished".into()),
                },
                Durability::Sync,
            )?;
            w.change.activity = None;
            w.change.activity_at = Some(drive::activity_time());
        }
        Ok(())
    })
}

impl Writer {
    #[cfg(target_os = "linux")]
    pub(super) fn pause_for_review(&mut self, id: &str) -> Result<(), String> {
        if self.wake.watching() {
            let turn = &self.active.as_ref().ok_or(STALE)?.key.turn;
            self.wake.reviews.insert(id.to_owned(), turn.clone());
            self.pause("Waiting for a person to decide a direct action")?;
        }
        Ok(())
    }

    pub(in super::super) fn review_decided(&mut self, edit: &PolicyEdit) -> Result<bool, String> {
        let (PolicyEdit::Decide { id, .. } | PolicyEdit::Remove { id }) = edit else {
            return Ok(false);
        };
        if self.wake.reviews.remove(id).is_none() || !self.wake.reviews.is_empty() {
            return Ok(false);
        }
        self.wake.paused = self.wake.limit(now()).map(String::from);
        self.wake.save(self)?;
        self.notice(match &self.wake.paused {
            Some(reason) => format!("Automatic turns paused · {reason}"),
            None => "Review complete · automatic turns resumed".into(),
        })?;
        self.refresh()?;
        Ok(true)
    }
}
