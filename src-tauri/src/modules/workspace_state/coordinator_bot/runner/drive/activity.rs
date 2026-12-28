use super::*;

pub(super) fn activity(
    slot: &Slot,
    job: &Job,
    host: &dyn Host,
    phase: Option<&str>,
    context: Option<&TurnContext>,
) -> Result<Option<ChatChanged>, String> {
    with_writer(slot, |w| {
        let now = activity_time();
        let changed = w.change.context.as_ref() != context;
        let heartbeat = phase.is_some()
            && (w.change.activity.as_deref() != phase
                || now.saturating_sub(w.change.activity_at.unwrap_or(0)) >= 1000);
        if !(changed || heartbeat) || !live(w, job, host)? {
            return Ok(None);
        }
        if changed {
            w.change.context = context.cloned();
        }
        if let Some(name) = phase {
            w.change.activity = Some(name.into());
        }
        w.change.activity_at = Some(now);
        Ok(Some(w.change.clone()))
    })
}

impl Writer {
    pub(in super::super) fn finish_state(
        &mut self,
        turn: &str,
        state: TurnState,
        reason: Option<String>,
        stats: Option<ReplyStats>,
        context: Option<TurnContext>,
    ) -> Result<(), String> {
        self.wake_transition(turn, state, reason.as_deref())?;
        self.append(
            Some(turn),
            ChatItem::Turn {
                state,
                reason,
                stats,
                context,
            },
            Durability::Sync,
        )?;
        self.forget_answer(turn)
    }
}
