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
        if !due(&w.change, phase, context, now) || !live(w, job, host)? {
            return Ok(None);
        }
        if w.change.context.as_ref() != context {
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
        if !self.memory.forgotten.is_empty() && !matches!(state, TurnState::AwaitingApproval) {
            self.forget_reply();
        }
        self.forget_answer(turn)
    }
}

fn due(change: &ChatChanged, phase: Option<&str>, context: Option<&TurnContext>, now: u64) -> bool {
    change.context.as_ref() != context
        || (phase.is_some()
            && (change.activity.as_deref() != phase
                || now.saturating_sub(change.activity_at.unwrap_or(0)) >= 1000))
}

#[test]
fn only_new_context_or_normal_activity_is_published() {
    let mut change = ChatChanged {
        activity: Some("working".into()),
        activity_at: Some(100),
        activation_epoch: 1,
        generation: 1,
        revision: 1,
        ..Default::default()
    };
    let facts = TurnContext {
        window: Some(ContextWindow {
            used: 3,
            size: 10,
            categories: vec![],
        }),
        compactions: vec![],
    };
    assert!(due(&change, None, Some(&facts), 101));
    change.context = Some(facts.clone());
    assert!(!due(&change, Some("working"), Some(&facts), 102));
    assert!(!due(&change, None, Some(&facts), 2000));
    assert!(due(&change, Some("working"), Some(&facts), 1100));
    assert!(due(&change, None, None, 102));
}
