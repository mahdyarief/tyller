use super::*;
use tyller_control_protocol::hook::{HookFacts, HookKind};

fn event(kind: HookKind, session_id: Option<&str>) -> AgentEvent {
    AgentEvent {
        pane_id: 1,
        pty_id: 7,
        agent: AgentName::Claude,
        facts: {
            let mut facts = HookFacts::new(kind);
            facts.session_id = session_id.map(str::to_string);
            facts
        },
        at: 0,
    }
}

#[test]
fn a_tab_shown_in_a_browser_keeps_its_agent_and_says_when_it_is_silent() {
    use crate::modules::web_remote::tabs::RemoteTabEntry;
    let service = AgentService::default();
    let mut agents = WindowAgents::default();
    let _ = agents.open(7, Some(3), Some(5));
    let _ = agents.apply(
        7,
        ModelEvent::Signal {
            id: 7,
            kind: SignalKind::Started,
            agent: Some("codex"),
            at: 1,
        },
        1,
    );
    service.lock().windows.insert(
        "main".into(),
        Owner {
            agents,
            ..Default::default()
        },
    );
    let tab = serde_json::from_value(serde_json::json!({
        "id": 5, "title": "t", "kind": "terminal",
        "panes": [{ "leafId": 3, "ptyId": 7, "active": true }],
    }))
    .unwrap();
    let mut entries = [RemoteTabEntry {
        window: "remote-1".into(),
        tab,
    }];
    service.project_tabs(entries.iter_mut());
    let agent = entries[0].tab.agent.as_ref().unwrap();
    assert_eq!(
        (agent.kind.as_deref(), agent.state.as_str()),
        (Some("codex"), "idle")
    );
    assert!(agent.silent);
}

#[test]
fn a_listed_terminal_names_its_agent_its_state_and_its_last_output() {
    use crate::modules::web_remote::tabs::RemoteTabEntry;
    let service = AgentService::default();
    let mut agents = WindowAgents::default();
    let _ = agents.open(7, Some(3), Some(5));
    let _ = agents.open(8, Some(4), Some(6));
    let mut signal = |kind, agent, at| {
        let _ = agents.apply(
            7,
            ModelEvent::Signal {
                id: 7,
                kind,
                agent,
                at,
            },
            at,
        );
    };
    signal(SignalKind::Started, Some("freebuff"), 1);
    signal(SignalKind::Quiet(9), None, 70);
    service.lock().windows.insert(
        "main".into(),
        Owner {
            agents,
            ..Default::default()
        },
    );

    let mut rows = serde_json::json!([
        { "tabId": 5, "paneId": 3 }, { "tabId": 6, "paneId": 4 }, { "tabId": 5, "paneId": 4 },
    ]);
    service.describe_terminals(&mut rows, |pty| Some(u64::from(pty) * 100));
    assert_eq!(
        rows,
        serde_json::json!([
            { "tabId": 5, "paneId": 3, "agent": { "name": "freebuff", "state": "quiet" },
              "lastOutputAt": 700 },
            { "tabId": 6, "paneId": 4, "lastOutputAt": 800 },
            { "tabId": 5, "paneId": 4 },
        ])
    );

    let tab = serde_json::from_value(serde_json::json!({
        "id": 5, "title": "t", "kind": "terminal",
        "panes": [{ "leafId": 3, "ptyId": 7, "active": true }],
    }))
    .unwrap();
    let mut entries = [RemoteTabEntry {
        window: "main".into(),
        tab,
    }];
    service.project_tabs(entries.iter_mut());
    let agent = entries[0].tab.agent.as_ref().unwrap();
    assert_eq!(
        (agent.kind.as_deref(), agent.state.as_str()),
        (Some("freebuff"), "quiet")
    );
    assert_eq!(agent.quiet_since, Some(9));
    assert!(agent.silent);
}

#[test]
fn a_split_tab_lists_the_leaf_the_agent_runs_in() {
    use crate::modules::web_remote::tabs::RemoteTabEntry;
    let service = AgentService::default();
    let mut agents = WindowAgents::default();
    let _ = agents.open(7, Some(3), Some(5));
    let _ = agents.open(8, Some(4), Some(5));
    let _ = agents.apply(
        7,
        ModelEvent::Signal {
            id: 7,
            kind: SignalKind::Started,
            agent: Some("codex"),
            at: 1,
        },
        1,
    );
    service.lock().windows.insert(
        "main".into(),
        Owner {
            agents,
            ..Default::default()
        },
    );
    let tab = serde_json::from_value(serde_json::json!({
        "id": 5, "title": "t", "kind": "terminal",
        "panes": [
            { "leafId": 4, "ptyId": 8, "active": true },
            { "leafId": 3, "ptyId": 7, "active": false },
        ],
    }))
    .unwrap();
    let mut entries = [RemoteTabEntry {
        window: "remote-1".into(),
        tab,
    }];
    service.project_tabs(entries.iter_mut());
    let agent = entries[0].tab.agent.as_ref().unwrap();
    assert_eq!(agent.pane, Some(3));
}

#[test]
fn a_space_window_keeps_its_agent_in_the_tab_list() {
    use crate::modules::web_remote::tabs::RemoteTabEntry;
    let service = AgentService::default();
    let mut agents = WindowAgents::default();
    let _ = agents.open(7, Some(3), Some(5));
    let _ = agents.apply(
        7,
        ModelEvent::Signal {
            id: 7,
            kind: SignalKind::Started,
            agent: Some("codex"),
            at: 1,
        },
        1,
    );
    service.lock().windows.insert(
        "space-s".into(),
        Owner {
            agents,
            ..Default::default()
        },
    );
    service
        .lock()
        .windows
        .insert("main".into(), Owner::default());
    let tab = serde_json::from_value(serde_json::json!({
        "id": 5, "title": "t", "kind": "terminal",
        "panes": [{ "leafId": 3, "ptyId": 7, "active": true }],
    }))
    .unwrap();
    let mut entries = [RemoteTabEntry {
        window: "space-s".into(),
        tab,
    }];
    service.project_tabs(entries.iter_mut());
    let agent = entries[0].tab.agent.as_ref().unwrap();
    assert_eq!(
        (agent.kind.as_deref(), agent.state.as_str()),
        (Some("codex"), "idle")
    );
}

#[test]
fn away_is_shown_only_after_five_minutes_and_resets_on_the_next_departure() {
    let mut away = Away::default();
    assert!(!away.focus(false, 10));
    assert!(!away.focus(true, 10 + AWAY_MS - 1));
    assert!(!away.focus(false, 20 + AWAY_MS));
    assert!(!away.focus(false, 30 + AWAY_MS));
    assert!(away.focus(true, 20 + AWAY_MS * 2));
    assert_eq!(away.returned_from, Some(20 + AWAY_MS));
    assert!(!away.focus(true, 30 + AWAY_MS * 2));
    assert!(away.focus(false, 40 + AWAY_MS * 2));
    assert_eq!(away.returned_from, None);
}

#[test]
fn scoped_bell_projects_and_changes_only_the_allowed_panes() {
    use tyller_state::agents::policy::{NotificationIntent, NotificationKind};

    let mut bell = NotificationState::default();
    let mut add = |tab, leaf| {
        bell.route(
            NotificationIntent::terminal(
                "codex",
                NotificationKind::Finished,
                Some(tab),
                leaf,
                None,
            ),
            NotificationFocus::default(),
            NotificationSettings::default(),
            100,
        )
        .unwrap()
        .notification
        .id
    };
    let visible = add(10, 1);
    let hidden = add(20, 2);
    let allowed = [(10, 1)].into_iter().collect();
    let allows = |line: &AgentNotification| allows_pane(&allowed, line);
    let summary = WindowAgents::default().summary(&bell, None, allows);
    assert_eq!(
        summary
            .history
            .iter()
            .map(|line| line.id.as_str())
            .collect::<Vec<_>>(),
        [visible.as_str()]
    );
    assert_eq!(summary.unread_count, 1);
    assert_eq!(summary.badge, 1);
    let act =
        |bell: &mut NotificationState, action| apply_bell_action(bell, "a", action, 110, allows);
    assert!(act(&mut bell, AgentAcknowledgement::ReadHistory).unwrap().0);
    assert!(!bell.history()[0].read);
    assert!(
        !act(
            &mut bell,
            AgentAcknowledgement::Dismiss { id: hidden.clone() }
        )
        .unwrap()
        .0
    );
    assert!(
        !act(
            &mut bell,
            AgentAcknowledgement::Mute {
                tab_id: 20,
                leaf_id: 2,
                muted: true
            }
        )
        .unwrap()
        .0
    );
    assert!(
        !act(
            &mut bell,
            AgentAcknowledgement::Mute {
                tab_id: 10,
                leaf_id: 2,
                muted: true
            }
        )
        .unwrap()
        .0
    );
    let token = act(&mut bell, AgentAcknowledgement::Skip)
        .unwrap()
        .1
        .unwrap();
    assert_eq!(bell.history().len(), 1);
    assert_eq!(bell.history()[0].id, hidden);
    let undo = || AgentAcknowledgement::Undo {
        token: token.clone(),
    };
    assert!(apply_bell_action(&mut bell, "b", undo(), 120, allows).is_err());
    assert!(apply_bell_action(&mut bell, "a", undo(), 120, |_| false).is_err());
    assert!(act(&mut bell, undo()).unwrap().0);
    assert_eq!(bell.history().len(), 2);
    assert!(
        act(&mut bell, AgentAcknowledgement::ClearHistory)
            .unwrap()
            .0
    );
    assert_eq!(bell.history()[0].id, hidden);
}

#[test]
fn muting_an_agent_holds_for_every_space_and_names_only_known_agents() {
    let mut bell = NotificationState::default();
    let act = |bell: &mut NotificationState, agent: &str, muted| {
        let action = AgentAcknowledgement::MuteAgent {
            agent: agent.into(),
            muted,
        };
        apply_bell_action(bell, "a", action, 1, |_| false)
    };
    assert!(act(&mut bell, "claude", true).unwrap().0);
    assert!(!act(&mut bell, "claude", true).unwrap().0);
    assert!(act(&mut bell, "not-an-agent", true).is_err());
    assert_eq!(bell.muted_agents().iter().collect::<Vec<_>>(), ["claude"]);
    assert!(act(&mut bell, "claude", false).unwrap().0);
    assert!(bell.muted_agents().is_empty());
}

#[test]
fn a_browser_decision_names_the_agent_that_asks() {
    let service = AgentService::default();
    let mut agents = WindowAgents::default();
    let _ = agents.open(7, Some(3), Some(5));
    let _ = agents.apply(
        7,
        ModelEvent::Signal {
            id: 7,
            kind: SignalKind::Started,
            agent: Some("codex"),
            at: 1,
        },
        1,
    );
    service.lock().windows.insert(
        "main".into(),
        Owner {
            agents,
            ..Default::default()
        },
    );
    let rows = serde_json::json!([{ "tabId": 5, "leafId": 3 }, { "tabId": 5, "leafId": 4 }]);
    assert_eq!(
        service.name_deciders(rows),
        serde_json::json!([
            { "tabId": 5, "leafId": 3, "agent": "codex" },
            { "tabId": 5, "leafId": 4 },
        ])
    );
}

#[test]
fn duplicate_hooks_never_rewrite_and_stale_ids_are_ignored() {
    let e = event(HookKind::Prompt, Some("sess-1"));
    assert_eq!(
        leaf_session_action(&e, Some("sess-1"), false),
        LeafSessionAction::Noop
    );
    assert_eq!(
        leaf_session_action(&e, None, false),
        LeafSessionAction::Set {
            agent: "claude".into(),
            session_id: "sess-1".into()
        }
    );
    let bad = event(HookKind::Prompt, Some("-x"));
    assert_eq!(
        leaf_session_action(&bad, None, false),
        LeafSessionAction::Noop
    );
    let none = event(HookKind::Prompt, None);
    assert_eq!(
        leaf_session_action(&none, Some("sess-1"), false),
        LeafSessionAction::Noop
    );
}

#[test]
fn confirmed_end_clears_only_a_match_and_quit_keeps_identity() {
    let end = event(HookKind::SessionEnd, Some("sess-1"));
    assert_eq!(
        leaf_session_action(&end, Some("sess-1"), false),
        LeafSessionAction::Clear
    );
    assert_eq!(
        leaf_session_action(&end, Some("sess-1"), true),
        LeafSessionAction::Noop
    );
    assert_eq!(
        leaf_session_action(&end, Some("other"), false),
        LeafSessionAction::Noop
    );
}
