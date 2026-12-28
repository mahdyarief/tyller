use super::*;

#[test]
fn third_adapter_executes_frozen_choices_and_replays_model() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = switch_fixture(path);
    let engine = registry::fixture::ENTRY.id;
    queue(&mut w, path, "one").unwrap();
    let slot = Arc::new(Mutex::new(Some(w)));
    drive::run(slot.clone(), Arc::new(Registered));
    let mut writer = slot.lock().unwrap().take().unwrap();
    choose(&mut writer, path, engine, Some("large")).unwrap();
    drop(writer);
    let mut writer = reopen(path);
    assert_eq!(writer.selection.model.as_deref(), Some("large"));
    queue(&mut writer, path, "two").unwrap();
    *slot.lock().unwrap() = Some(writer);
    drive::run(slot.clone(), Arc::new(Registered));
    let writer = slot.lock().unwrap().take().unwrap();
    let page = writer.journal.page(None).unwrap();
    let answers: Vec<_> = page
        .records
        .iter()
        .filter_map(|r| match &r.item {
            ChatItem::Assistant { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(answers, ["small one", "large two"]);
    assert_eq!(writer.change.generation, 3);
}

#[test]
fn pending_during_running_turn_survives_restart_and_preserves_old_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = switch_fixture(path);
    queue(&mut w, path, "one").unwrap();
    let first = w.queue.pop_front().unwrap();
    w.state(&first.key.turn, TurnState::Running, None).unwrap();
    w.active = Some(Active {
        key: first.key.clone(),
        stopped: false,
    });
    w.refresh().unwrap();
    let engine = registry::fixture::ENTRY.id;
    choose(&mut w, path, engine, Some("large")).unwrap();
    assert_eq!(first.policy.model.as_deref(), Some("small"));
    assert_eq!(w.selection.model.as_deref(), Some("small"));
    assert!(w.active.is_some());
    w.state(&first.key.turn, TurnState::Completed, None)
        .unwrap();
    drop(w);
    let mut w = reopen(path);
    assert_eq!(
        w.selection.pending.as_ref().unwrap().model_id.as_deref(),
        Some("large")
    );
    queue(&mut w, path, "one").unwrap();
    assert!(w.queue.is_empty());
    queue(&mut w, path, "two").unwrap();
    assert_eq!(w.queue[0].policy.model.as_deref(), Some("large"));
    let original = w.journal.read(first.seq).unwrap().unwrap();
    assert_eq!(original.model.as_deref(), Some("small"));
}

#[test]
fn stale_model_revision_and_pending_destination_block_sends() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = switch_fixture(path);
    let engine = registry::fixture::ENTRY.id;
    assert!(matches!(choose(&mut w,path,engine,Some("removed")),Err(s) if s=="model_unavailable"));
    let old = ChatAction::SetChoice {
        choice_revision: None,
        effort: None,
        engine,
        model: None,
        generation: w.change.generation,
        revision: w.change.revision,
    };
    queue(&mut w, path, "one").unwrap();
    assert!(w.apply(&Registered, fresh(path), old).is_err());
    choose(&mut w, path, ChatEngine::Claude, None).unwrap();
    assert_eq!(queue(&mut w, path, "two").unwrap_err(), "review_required");
    assert_eq!(w.queue.len(), 1);
    assert_eq!(w.queue[0].engine, engine);
}

#[test]
fn two_clients_cannot_confirm_each_others_review_or_reuse_a_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = reopen(path);
    let engine = registry::fixture::ENTRY.id;
    let ChatReply::Preview { review, .. } = choose(&mut w, path, engine, None).unwrap() else {
        panic!()
    };
    let confirm = || ChatAction::ConfirmEngine {
        engine,
        generation: 1,
        review: review.clone(),
        sharing: Sharing::Empty,
    };
    let mut other = fresh(path);
    other.caller = Caller::Desktop("another".into());
    assert!(w.apply(&Registered, other, confirm()).is_err());
    w.apply(&Registered, fresh(path), confirm()).unwrap();
    assert!(w.apply(&Registered, fresh(path), confirm()).is_err());
}

#[test]
fn cached_catalog_refilters_team_and_always_allows_cli_default() {
    use crate::modules::workspace_state::{
        team_store,
        worker_roles::{AllowedModel, Team},
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let c = fresh(path);
    let mut w = switch_fixture(path);
    let engine = registry::fixture::ENTRY.id;
    let file = team_store::path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let team = Team {
        models: vec![AllowedModel {
            provider: engine.id().into(),
            model: "large".into(),
        }],
        ..Default::default()
    };
    std::fs::write(&file, serde_json::to_vec(&team).unwrap()).unwrap();
    let action = ChatAction::ListModels {
        model: None,
        engine,
        generation: w.change.generation,
    };
    let (
        ChatReply::Models {
            remembered, models, ..
        },
        _,
    ) = w.apply(&Registered, c, action).unwrap()
    else {
        panic!()
    };
    assert_eq!(remembered.as_deref(), Some("small"));
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "large");
    assert_eq!(
        queue(&mut w, path, "stale").unwrap_err(),
        "model_unavailable"
    );
    choose(&mut w, path, engine, None).unwrap();
    queue(&mut w, path, "default").unwrap();
    assert!(w.queue[0].policy.model.is_none());
}

#[test]
fn retired_agent_remains_in_history_but_cannot_be_run() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut w = reopen(path);
    let record: ChatRecord = serde_json::from_value(serde_json::json!({
        "version":1,"seq":0,"timestampMs":0,"revision":0,
        "turn":null,"request":null,"source":"host","engine":"retired","model":null,
        "item":{"kind":"engineChanged","generation":2}
    }))
    .unwrap();
    w.journal.append(record, Durability::Sync).unwrap();
    drop(w);
    let mut w = reopen(path);
    assert!(!w.blocked);
    assert_eq!(w.selection.engine.id(), "retired");
    assert_eq!(
        queue(&mut w, path, "denied").unwrap_err(),
        "engine_unavailable"
    );
    assert!(w.queue.is_empty());
}
