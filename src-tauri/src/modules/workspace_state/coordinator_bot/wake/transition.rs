use super::*;

/// Why a turn failed, in words for the person.
pub(super) fn failure(reason: Option<&str>) -> &'static str {
    match reason {
        Some("quota_exhausted") => "Quota exhausted",
        Some("login_required") => "Login required",
        Some("model_unavailable") => "Model not available for this CLI",
        Some("engine_unavailable") => "Engine unavailable",
        _ => "Engine failed",
    }
}

impl Writer {
    /// A turn of the owner was refused a step for a task. Its next check goes on there.
    fn hear_refusals(
        &mut self,
        turn: &str,
        refusals: &next_move::stops::Refusals,
    ) -> Result<(), String> {
        if refusals.is_empty() || self.wake.moves.owns(turn) || self.wake.follow.runs(turn) {
            return Ok(());
        }
        for (task, refusal) in refusals {
            if let Some(id) = *task {
                let seq = self.wake.follow.seq(id);
                self.wake.moves.hint((id, seq), refusal);
            }
        }
        self.wake.save(self)
    }

    pub(in super::super) fn wake_transition(
        &mut self,
        turn: &str,
        state: TurnState,
        reason: Option<&str>,
    ) -> Result<(), String> {
        let over = !matches!(
            state,
            TurnState::Queued | TurnState::Running | TurnState::AwaitingApproval
        );
        let refusals = if over {
            next_move::stops::take(turn)
        } else {
            HashMap::new()
        };
        let why = next_move::stops::ended(state, reason).filter(|_| over);
        self.hear_refusals(turn, &refusals)?;
        self.move_transition(turn, state, why.as_ref(), &refusals)?;
        if self.wake.reviews.values().any(|t| t == turn)
            && matches!(
                state,
                TurnState::Cancelled
                    | TurnState::Failed
                    | TurnState::Uncertain
                    | TurnState::Completed
            )
            && self
                .active
                .as_ref()
                .is_some_and(|active| active.key.turn == turn)
        {
            self.wake.reviews.retain(|_, t| t != turn);
            return self.pause("Review expired or interrupted. Check the request before resuming");
        }
        self.follow_transition(turn, state, reason, (why.as_ref(), &refusals))?;
        if !self.wake.watching() {
            return Ok(());
        }
        let automatic = self.wake.pending.as_deref() == Some(turn);
        match state {
            TurnState::Running if automatic => {
                let time = now();
                self.wake.spend(time);
                self.wake.save(self)?;
            }
            TurnState::Failed
                if automatic
                    || reason.is_some_and(|r| {
                        matches!(
                            r,
                            "quota_exhausted"
                                | "login_required"
                                | "model_unavailable"
                                | "engine_unavailable"
                        ) || (r.starts_with("engine_")
                            && (r.ends_with("_failed") || r == "engine_bridge_missing"))
                    }) =>
            {
                self.pause(failure(reason))?;
            }
            // A restart is no fault of the turn. The next look goes on with its tasks.
            TurnState::Uncertain if automatic && reason != Some("restart") => {
                self.pause(match reason {
                    Some("engine_silent") => "The agent was silent for 30 minutes",
                    _ => "Turn outcome unknown",
                })?
            }
            TurnState::Cancelled if automatic && self.active.is_none() => {
                if !crate::modules::workspace_state::session_ending() {
                    let revoked = self
                        .host
                        .as_ref()
                        .and_then(|h| h.upgrade())
                        .is_some_and(|h| {
                            self.wake
                                .owner
                                .as_ref()
                                .is_some_and(|o| !h.current(&o.context(self), &manage(true)))
                        });
                    self.pause(if revoked {
                        "Device permission revoked"
                    } else {
                        "Queued turn cancelled"
                    })?;
                }
            }
            TurnState::Completed | TurnState::Cancelled if automatic => {
                if let Some(reason) = self.wake.limit(now()) {
                    self.pause(reason)?
                }
            }
            _ => (),
        }
        Ok(())
    }
}
