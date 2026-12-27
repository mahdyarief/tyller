// A private bridge call must release the grant, policy and session locks before
// entering the Space writer. The scheduler and human decisions use this same lock.
use super::*;

#[cfg(target_os = "linux")]
pub(in super::super::super) fn request_review(key: &TurnKey, id: &str) -> Result<(), String> {
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .get(&key.space.id)
        .cloned()
        .ok_or(STALE)?;
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let w = guard.as_mut().ok_or(STALE)?;
    if !w
        .active
        .as_ref()
        .is_some_and(|a| a.key == *key && !a.stopped)
    {
        return Err(STALE.into());
    }
    w.pause_for_review(id)
}

impl Writer {
    #[cfg(target_os = "linux")]
    pub(super) fn pause_for_review(&mut self, id: &str) -> Result<(), String> {
        if self.wake.watching() {
            self.wake.review = Some(id.to_owned());
            self.pause("Waiting for a person to decide a direct action")?;
        }
        Ok(())
    }

    pub(in super::super) fn review_decided(&mut self, edit: &PolicyEdit) -> Result<bool, String> {
        let (PolicyEdit::Decide { id, .. } | PolicyEdit::Remove { id }) = edit else {
            return Ok(false);
        };
        if self.wake.review.as_ref() != Some(id) {
            return Ok(false);
        }
        self.wake.review = None;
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
