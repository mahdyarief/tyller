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
    let allowed = BellScope {
        panes: [(10, 1)].into_iter().collect(),
        spaces: Default::default(),
    };
    let allows = |line: &AgentNotification| allows_pane(&allowed, line);
    let summary = WindowAgents::default().summary(&bell, None, allows, |_| true);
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

fn work_read(space: &str, label: &str) -> tyller_state::agents::policy::work::WorkRead {
    use tyller_state::agents::policy::{work::*, NotificationGroup, NotificationKind};
    let row = WorkNotice {
        chat_id: None,
        id: WorkNotice::key(space, Some(1)),
        space_id: space.into(),
        space_name: space.into(),
        activation_epoch: 1,
        task: Some(1),
        revision: 1,
        title: "Task".into(),
        note: String::new(),
        label: label.into(),
        kind: NotificationKind::Attention,
        group: NotificationGroup::Needs,
        agent: None,
        provider: None,
        restored_question_revision: None,
        question: None,
        leaf_id: None,
        at: 10,
        read: false,
    };
    WorkRead {
        space: space.into(),
        part: WorkPart::Tasks,
        items: vec![WorkItem {
            sign: label.into(),
            weak: false,
            notice: row,
        }],
        panes: Default::default(),
    }
}

const WORK_CLOCK: tyller_state::agents::policy::work::WorkClock =
    tyller_state::agents::policy::work::WorkClock { now: 20, since: 1 };

#[test]
fn work_is_told_in_the_window_in_use_unless_it_shows_it_already() {
    use tyller_state::agents::policy::NotificationDelivery;
    let focus = |space: &str, focused: bool| Owner {
        focus: Some(
            serde_json::from_value(serde_json::json!({
                "windowFocused":focused,"visibleLeaves":[],"focusedLeaf":null,
                "work":{"spaceId":space,"chat":false,"tasks":true,
                "decisions":[{"spaceId":space,"activationEpoch":1,"task":1,"revision":1}]}
            }))
            .unwrap(),
        ),
        ..Default::default()
    };
    let mut registry = Registry::default();
    let settings = NotificationSettings::default();
    // A device cannot hold back what the others hear about.
    registry.windows.insert("remote-1".into(), focus("a", true));
    let (_, news) = work::take(&mut registry, vec![work_read("a", "1")], true, &WORK_CLOCK);
    assert_eq!(news.len(), 1);
    assert!(registry.announce(&news, settings).is_none(), "no window");

    registry.windows.insert("main".into(), focus("a", true));
    let (_, seen) = work::take(&mut registry, vec![work_read("a", "2")], true, &WORK_CLOCK);
    assert!(seen.is_empty());
    let (_, other) = work::take(&mut registry, vec![work_read("b", "1")], true, &WORK_CLOCK);
    let (label, effect) = registry.announce(&other, settings).unwrap();
    assert_eq!(
        (label.as_str(), effect.delivery),
        ("main", NotificationDelivery::Toast)
    );
    registry.windows.insert("main".into(), focus("b", false));
    let (_, away) = work::take(&mut registry, vec![work_read("b", "2")], true, &WORK_CLOCK);
    let (_, effect) = registry.announce(&away, settings).unwrap();
    assert_eq!(effect.delivery, NotificationDelivery::Native);
}

fn work_done(space: &str, sign: &str) -> tyller_state::agents::policy::work::WorkRead {
    use tyller_state::agents::policy::NotificationKind;
    let mut read = work_read(space, sign);
    read.items[0].notice.set(NotificationKind::Finished, "Done");
    read
}

#[test]
fn only_a_decision_or_a_blocker_interrupts_and_only_once_in_its_own_space() {
    let mut registry = Registry::default();
    registry.windows.insert(
        "main".into(),
        Owner {
            focus: Some(AgentFocus {
                window_focused: false,
                visible_leaves: BTreeSet::new(),
                focused_leaf: None,
                work: None,
            }),
            ..Default::default()
        },
    );
    let settings = NotificationSettings::default();
    let mut tell = |read| {
        let (_, news) = work::take(&mut registry, vec![read], true, &WORK_CLOCK);
        let alert = registry.announce(&news, settings);
        alert.map(|(_, effect)| effect.notification.id)
    };
    // Task 1 of one Space is not task 1 of another one.
    assert_eq!(tell(work_read("a", "asks")).as_deref(), Some("task:a:1"));
    assert_eq!(tell(work_read("b", "asks")).as_deref(), Some("task:b:1"));
    assert_eq!(tell(work_read("a", "asks")), None, "a replay is no news");
    assert_eq!(tell(work_done("a", "done")), None, "a result is quiet");
    let bell = registry.notifications.as_ref().unwrap();
    let row = |id: &str| bell.work().iter().find(|row| row.id == id).unwrap();
    assert!(row("task:a:1").label == "Done" && !row("task:a:1").read);
    assert_eq!(row("task:b:1").label, "asks");
}

#[test]
fn a_device_sees_and_dismisses_only_the_work_of_its_spaces() {
    let mut registry = Registry::default();
    for space in ["a", "b"] {
        work::take(
            &mut registry,
            vec![work_done(space, "1")],
            true,
            &WORK_CLOCK,
        );
    }
    let mut bell = registry.notifications.take().unwrap();
    let sees = |row: &WorkNotice| row.space_id == "a";
    let shown = |bell: &NotificationState| {
        WindowAgents::default()
            .summary(bell, None, |_| false, sees)
            .work
            .len()
    };
    assert_eq!((shown(&bell), bell.work().len()), (1, 2));
    let act = |bell: &mut NotificationState, action| {
        bell::apply_action(bell, "phone", action, 30, |_| false, sees).unwrap()
    };
    let dismiss = |space: &str| {
        serde_json::from_value(serde_json::json!({
            "kind":"dismiss-work","id":WorkNotice::key(space, Some(1)),
            "version":work_done(space,"1").items[0].notice
        }))
        .unwrap()
    };
    assert!(!act(&mut bell, dismiss("b")).0);
    let (_, token) = act(&mut bell, AgentAcknowledgement::Skip);
    assert_eq!(bell.work().len(), 1);
    let token = token.unwrap();
    assert!(act(&mut bell, AgentAcknowledgement::Undo { token }).0);
    assert!(act(&mut bell, dismiss("a")).0);
    assert_eq!(bell.work()[0].space_id, "b");
}
