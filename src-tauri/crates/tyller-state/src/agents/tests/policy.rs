use super::*;

const FOCUSED_VISIBLE: NotificationFocus = NotificationFocus {
    focused: true,
    visible: true,
};
const FOCUSED_HIDDEN: NotificationFocus = NotificationFocus {
    focused: true,
    visible: false,
};
const UNFOCUSED: NotificationFocus = NotificationFocus {
    focused: false,
    visible: true,
};

fn attention(leaf_id: u32) -> NotificationIntent {
    NotificationIntent::terminal("codex", NotificationKind::Attention, Some(7), leaf_id, None)
}

fn route(
    state: &mut NotificationState,
    intent: NotificationIntent,
    focus: NotificationFocus,
    now: u64,
) -> Option<NotificationEffect> {
    state.route(intent, focus, NotificationSettings::default(), now)
}

#[test]
fn routes_visible_hidden_and_unfocused_notifications() {
    let mut state = NotificationState::default();
    let visible = route(&mut state, attention(10), FOCUSED_VISIBLE, 1_000).unwrap();
    assert_eq!(visible.delivery, NotificationDelivery::Bell);
    assert!(visible.notification.read);
    assert!(!visible.play_sound(true));

    let toast = route(&mut state, attention(11), FOCUSED_HIDDEN, 1_000).unwrap();
    assert_eq!(toast.delivery, NotificationDelivery::Toast);
    assert_eq!(toast.notification.title, "Codex needs your input");
    assert!(toast.play_sound(false));
    let native = route(&mut state, attention(12), UNFOCUSED, 1_000).unwrap();
    assert_eq!(native.delivery, NotificationDelivery::Native);
    assert_eq!(native.native_body(), "codex");
    assert!(!native.play_sound(false));
    assert!(native.play_sound(true));
    let finished = NotificationIntent::terminal(
        "claude",
        NotificationKind::Finished,
        Some(7),
        11,
        Some("Terminal title"),
    );
    let bell = route(&mut state, finished, FOCUSED_HIDDEN, 1_000).unwrap();
    assert_eq!(bell.delivery, NotificationDelivery::Bell);
    assert_eq!(bell.notification.title, "Claude Code finished");
    assert_eq!(bell.native_body(), "Terminal title");
    assert!(!bell.play_sound(true));
    assert_eq!(state.history().len(), 4);
}

#[test]
fn respects_disabled_notifications_and_sound() {
    let mut state = NotificationState::default();
    assert!(state
        .route(
            attention(11),
            UNFOCUSED,
            NotificationSettings {
                enabled: false,
                sound: true,
            },
            1_000,
        )
        .is_none());
    assert!(state.history().is_empty());
    let silent = NotificationSettings {
        enabled: true,
        sound: false,
    };
    let native = state
        .route(attention(11), UNFOCUSED, silent, 1_000)
        .unwrap();
    assert_eq!(native.delivery, NotificationDelivery::Native);
    assert!(!native.play_sound(true));
    let toast = state
        .route(attention(12), FOCUSED_HIDDEN, silent, 1_000)
        .unwrap();
    assert_eq!(toast.delivery, NotificationDelivery::Toast);
    assert!(!toast.play_sound(true));
    assert_eq!(state.history().len(), 2);
}

#[test]
fn suppresses_duplicates_for_the_cooldown_and_admits_clock_rollback() {
    let mut state = NotificationState::default();
    assert!(route(&mut state, attention(11), UNFOCUSED, 1_000).is_some());
    assert!(route(&mut state, attention(11), UNFOCUSED, 2_999).is_none());
    assert!(route(&mut state, attention(11), UNFOCUSED, 3_000).is_some());
    assert!(route(&mut state, attention(11), UNFOCUSED, 2_500).is_some());
}

#[test]
fn keeps_targets_and_kinds_independent_and_bounds_recent_keys() {
    let mut state = NotificationState::default();
    assert!(route(&mut state, attention(11), UNFOCUSED, 1_000).is_some());
    assert!(route(&mut state, attention(12), UNFOCUSED, 1_001).is_some());
    let done = NotificationIntent::terminal("codex", NotificationKind::Finished, Some(7), 11, None);
    assert!(route(&mut state, done, UNFOCUSED, 1_002).is_some());
    for leaf in 13..(11 + MAX_RECENT as u32) {
        assert!(route(&mut state, attention(leaf), UNFOCUSED, 1_003).is_some());
    }
    assert_eq!(state.recent.len(), MAX_RECENT);
    assert!(route(&mut state, attention(11), UNFOCUSED, 1_004).is_some());
    assert!(route(&mut state, attention(11), UNFOCUSED, 1_005).is_none());
}

#[test]
fn history_keeps_the_latest_five_hundred_and_read_and_clear_operations_are_idempotent() {
    let mut state = NotificationState::default();
    for id in 0..505 {
        route(&mut state, attention(id), UNFOCUSED, 100 + u64::from(id)).unwrap();
    }
    let history = state.history();
    assert_eq!(history.len(), 500);
    assert_eq!(history[0].target.leaf_id, 504);
    assert_eq!(history[499].target.leaf_id, 5);
    assert_eq!(history[0].at, 604);
    assert_ne!(history[0].id, history[1].id);
    assert!(history.iter().all(|n| !n.read));
    assert!(state.mark_read(|_| true));
    assert!(!state.mark_read(|_| true));
    assert!(state.history().iter().all(|n| n.read));
    assert!(state.clear(|_| true));
    assert!(!state.clear(|_| true));
    assert!(state.history().is_empty());
}

#[test]
fn formats_agent_labels_case_insensitively_with_fallback() {
    for (name, label) in [
        ("claude", "Claude Code"),
        ("CLAUDE", "Claude Code"),
        ("gEmInI", "Gemini"),
        ("codex", "Codex"),
        ("pi", "Pi"),
        ("opencode", "OpenCode"),
        ("grok", "Grok"),
        ("openclaude", "OpenClaude"),
        ("commandcode", "CommandCode"),
        ("kilo", "Kilo Code"),
        ("tyller", "Tyller"),
        ("foobar", "Foobar"),
        ("", "Agent"),
    ] {
        assert_eq!(display_agent(name), label);
    }
}

#[test]
fn old_bell_line_defaults_new_fields() {
    let line: AgentNotification = serde_json::from_value(serde_json::json!({
        "source": "terminal",
        "agent": "codex",
        "kind": "attention",
        "tabId": 1,
        "leafId": 2,
        "id": "n1",
        "at": 3,
        "read": false,
        "title": "Codex needs your input",
        "body": null,
    }))
    .unwrap();

    assert_eq!(line.group, NotificationGroup::New);
    assert!(!line.muted);
}

fn places(panes: &[(&str, u32, u32)]) -> std::collections::BTreeMap<String, (u32, u32)> {
    panes
        .iter()
        .map(|(pane, tab, leaf)| (pane.to_string(), (*tab, *leaf)))
        .collect()
}

fn event(kind: NotificationKind, leaf: u32) -> NotificationIntent {
    NotificationIntent::terminal("codex", kind, Some(7), leaf, None)
}

#[test]
fn groups_events_and_skips_news_without_skipping_requests_or_rolling_back_new_events() {
    let mut state = NotificationState::default();
    for (i, (kind, group)) in [
        (NotificationKind::Attention, NotificationGroup::Needs),
        (NotificationKind::Error, NotificationGroup::Needs),
        (NotificationKind::Finished, NotificationGroup::New),
        (NotificationKind::Ended, NotificationGroup::New),
    ]
    .into_iter()
    .enumerate()
    {
        let effect = route(&mut state, event(kind, i as u32), UNFOCUSED, 30).unwrap();
        assert_eq!(effect.notification.group, group);
    }

    assert_eq!(
        state.skip("owner", "skip".into(), 40, |_| true).as_deref(),
        Some("skip")
    );
    assert_eq!(state.history().len(), 2);
    assert!(state
        .history()
        .iter()
        .all(|line| line.group == NotificationGroup::Needs));
    let newest = route(
        &mut state,
        event(NotificationKind::Finished, 11),
        UNFOCUSED,
        50,
    )
    .unwrap()
    .notification;
    assert!(state.undo("owner", "skip", 60, |_| true));
    assert_eq!(
        state
            .history()
            .iter()
            .map(|line| line.target.leaf_id)
            .collect::<Vec<_>>(),
        [11, 3, 2, 1, 0]
    );
    assert_eq!(state.history()[0], newest);
    assert!(!state.undo("owner", "skip", 60, |_| true));

    state.skip("owner", "expire".into(), 70, |_| true).unwrap();
    assert!(!state.undo("owner", "expire", 70 + UNDO_AGE_MS, |_| true));
}

#[test]
fn a_dismissal_removes_only_its_line_and_mute_survives_clear_and_reload() {
    let mut state = NotificationState::default();
    let first = route(&mut state, attention(11), UNFOCUSED, 1_000)
        .unwrap()
        .notification;
    route(&mut state, attention(12), UNFOCUSED, 1_000).unwrap();
    assert!(state.dismiss(&first.id, |_| true));
    assert!(!state.dismiss(&first.id, |_| true));

    assert!(state.mute(7, 12, true, 1_001, |_| true));
    assert!(state.history()[0].muted);
    assert!(state.history()[0].read);
    assert!(state.clear(|_| true));
    let here = places(&[("pane_1", 7, 12)]);
    state.note_panes(&here);
    let mut restored: NotificationState =
        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    restored.restore(4_000, &here);
    let muted = route(
        &mut restored,
        event(NotificationKind::Finished, 12),
        UNFOCUSED,
        4_001,
    )
    .unwrap();
    assert_eq!(muted.delivery, NotificationDelivery::Bell);
    assert!(muted.notification.muted);
    assert!(!muted.sound);
    assert_ne!(muted.notification.id, first.id);
    assert!(restored.mute(7, 12, false, 4_002, |_| true));
    assert!(!restored.history()[0].muted);
    let next = route(
        &mut restored,
        event(NotificationKind::Error, 12),
        UNFOCUSED,
        5_000,
    )
    .unwrap();
    assert_eq!(next.delivery, NotificationDelivery::Native);
    assert!(!next.notification.muted);
}

#[test]
fn restores_older_state_without_new_keys_and_drops_history_at_thirty_days() {
    let mut state: NotificationState = serde_json::from_value(serde_json::json!({
        "history": [{
            "source": "terminal",
            "agent": "codex",
            "kind": "attention",
            "tabId": 1,
            "leafId": 2,
            "id": "n99",
            "at": 3,
            "read": false,
            "title": "Codex needs your input"
        }]
    }))
    .unwrap();
    state.restore(HISTORY_AGE_MS + 2, &Default::default());
    assert_eq!(state.history()[0].group, NotificationGroup::Needs);
    assert!(!state.history()[0].muted);
    let newest = route(&mut state, attention(12), UNFOCUSED, HISTORY_AGE_MS + 3).unwrap();
    assert_eq!(newest.notification.id, "n100");
    assert_eq!(state.history().len(), 1);
    assert!(serde_json::from_str::<NotificationState>("{}")
        .unwrap()
        .history()
        .is_empty());
}

#[test]
fn an_answered_pane_leaves_needs_you_and_keeps_its_news() {
    let mut state = NotificationState::default();
    for (kind, leaf) in [
        (NotificationKind::Attention, 1),
        (NotificationKind::Error, 1),
        (NotificationKind::Finished, 1),
        (NotificationKind::Attention, 2),
    ] {
        route(&mut state, event(kind, leaf), UNFOCUSED, 10).unwrap();
    }
    assert!(state.answered(1));
    assert!(!state.answered(1));
    let left: Vec<_> = state
        .history()
        .iter()
        .map(|line| (line.target.kind, line.target.leaf_id))
        .collect();
    assert_eq!(
        left,
        [
            (NotificationKind::Attention, 2),
            (NotificationKind::Finished, 1)
        ]
    );
}

#[test]
fn a_restart_that_renumbers_panes_never_gives_a_line_or_a_mute_to_another_pane() {
    let mut state = NotificationState::default();
    for leaf in [1, 2, 3] {
        route(
            &mut state,
            event(NotificationKind::Finished, leaf),
            UNFOCUSED,
            10,
        )
        .unwrap();
    }
    assert!(state.mute(7, 1, true, 11, |_| true));
    state.note_panes(&places(&[
        ("pane_1", 7, 1),
        ("pane_2", 7, 2),
        ("pane_3", 7, 3),
    ]));
    let mut after: NotificationState =
        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    // Panes 1 and 2 swapped their numbers and pane 3 is gone; its number is in use again.
    after.restore(
        20,
        &places(&[("pane_1", 9, 2), ("pane_2", 8, 1), ("pane_4", 7, 3)]),
    );
    let lines: Vec<_> = after
        .history()
        .iter()
        .map(|line| (line.target.tab_id, line.target.leaf_id, line.muted))
        .collect();
    assert_eq!(
        lines,
        [(None, 0, false), (Some(8), 1, false), (Some(9), 2, true)]
    );
    assert!(after.is_muted(Some(9), 2));
    assert!(!after.is_muted(Some(7), 1));

    let mut early = NotificationState::default();
    route(
        &mut early,
        event(NotificationKind::Attention, 5),
        UNFOCUSED,
        21,
    )
    .unwrap();
    after.adopt(early);
    assert_eq!(after.history()[0].id, "n4");
    assert_eq!(after.history().len(), 4);
}

#[test]
fn a_muted_agent_adds_no_line_until_it_is_unmuted_and_stays_muted_after_a_reload() {
    // A file from before this key.
    let mut state: NotificationState = serde_json::from_str("{}").unwrap();
    route(&mut state, attention(11), UNFOCUSED, 1).unwrap();
    assert!(state.mute_agent("codex", true));
    assert!(!state.mute_agent("codex", true));
    assert_eq!(state.history().len(), 1, "a line already there stays");
    for kind in [
        NotificationKind::Attention,
        NotificationKind::Finished,
        NotificationKind::Error,
    ] {
        assert!(route(&mut state, event(kind, 12), UNFOCUSED, 5_000).is_none());
    }
    let request = NotificationIntent {
        permission: true,
        ..attention(14)
    };
    let asked = route(&mut state, request, UNFOCUSED, 5_000).unwrap();
    assert!(asked.sound && asked.delivery == NotificationDelivery::Native);
    assert_eq!(state.history().len(), 1, "its live request is the row");
    let other =
        NotificationIntent::terminal("claude", NotificationKind::Finished, Some(7), 13, None);
    route(&mut state, other, UNFOCUSED, 5_000).unwrap();
    assert_eq!(state.history().len(), 2);

    let mut after: NotificationState =
        serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
    after.restore(5_001, &Default::default());
    assert!(route(&mut after, attention(12), UNFOCUSED, 5_001).is_none());
    // A line that came before the saved choice was read is left out too.
    let mut early = NotificationState::default();
    route(&mut early, attention(12), UNFOCUSED, 5_002).unwrap();
    after.adopt(early);
    assert_eq!(after.history().len(), 2);

    assert!(after.mute_agent("codex", false));
    let line = route(&mut after, attention(12), UNFOCUSED, 5_003).unwrap();
    assert_eq!(line.delivery, NotificationDelivery::Native);
    assert_eq!(after.history().len(), 3);
}
