use super::*;
use std::time::Duration;

fn grant() -> Grant {
    Grant {
        #[cfg(unix)]
        review: None,
        #[cfg(unix)]
        about: None,
        key: TurnKey {
            space: SpaceKey {
                id: "s".into(),
                root: "/root".into(),
            },
            activation: 5,
            generation: 6,
            turn: "t".into(),
        },
        tools: vec![ReadTool::AgentStatus],
        expires: Instant::now() + Duration::from_secs(60),
    }
}
fn revision() -> Revision {
    Revision {
        authorization: 4,
        team: 9,
        policy: 2,
    }
}

fn connect(entries: Arc<Mutex<Entries>>, g: Grant, connection: u64) -> VerifiedConnection {
    let key = {
        let mut state = entries.lock().unwrap();
        let proof = state.issue(g, revision()).unwrap();
        assert!(state.consume(&[0; 32], connection).is_err());
        let key = state.consume(&proof.0, connection).unwrap();
        assert!(state.consume(&proof.0, connection + 1).is_err());
        key
    };
    VerifiedConnection {
        key,
        connection,
        entries,
    }
}

fn owner(id: &VerifiedConnection) -> Result<Owner, String> {
    id.entries
        .lock()
        .unwrap()
        .validate(id, &id.key, &revision(), Some(ReadTool::AgentStatus))
}

#[test]
fn fabricated_replayed_restarted_and_disconnected() {
    let entries = Arc::new(Mutex::new(Entries::default()));
    let proof = entries.lock().unwrap().issue(grant(), revision()).unwrap();
    assert!(Entries::default().consume(&proof.0, 2).is_err());
    let id = connect(entries.clone(), grant(), 7);
    let wrong = VerifiedConnection {
        connection: 8,
        key: id.key.clone(),
        entries: entries.clone(),
    };
    assert!(owner(&wrong).is_err());
    drop(wrong);
    assert!(owner(&id).is_ok());
    assert_eq!(operations(&id), ["agent_status"]);
    drop(id);
    assert!(entries.lock().unwrap().0.is_empty());
    let fresh = connect(entries, grant(), 9);
    assert!(owner(&fresh).is_ok());
}

#[test]
fn stale_identity_revision_expiry_and_tool() {
    let id = connect(Default::default(), grant(), 1);
    let mut state = id.entries.lock().unwrap();
    let key = id.key.clone();
    for stale in [
        TurnKey {
            space: SpaceKey {
                root: "/other".into(),
                ..key.space.clone()
            },
            ..key.clone()
        },
        TurnKey {
            space: SpaceKey {
                id: "x".into(),
                ..key.space.clone()
            },
            ..key.clone()
        },
        TurnKey {
            activation: 6,
            ..key.clone()
        },
        TurnKey {
            generation: 7,
            ..key.clone()
        },
        TurnKey {
            turn: "other".into(),
            ..key.clone()
        },
    ] {
        assert!(state.validate(&id, &stale, &revision(), None).is_err());
    }
    for stale in [
        Revision {
            policy: 3,
            ..revision()
        },
        Revision {
            authorization: 5,
            ..revision()
        },
        Revision {
            team: 10,
            ..revision()
        },
    ] {
        assert!(state.validate(&id, &key, &stale, None).is_err());
    }
    assert!(state
        .validate(&id, &key, &revision(), Some(ReadTool::TaskList))
        .is_err());
    state.0.get_mut(&key).unwrap().grant.expires = Instant::now();
    assert!(state.validate(&id, &key, &revision(), None).is_err());
    assert!(state
        .issue(
            Grant {
                expires: Instant::now(),
                ..grant()
            },
            revision()
        )
        .is_err());
}

#[test]
fn reconnect_and_engine_change_preserve_owner_only() {
    let entries = Arc::new(Mutex::new(Entries::default()));
    let old = connect(entries.clone(), grant(), 1);
    let stable = owner(&old).unwrap();
    let fresh = connect(entries.clone(), grant(), 2);
    drop(old);
    assert_eq!(owner(&fresh).unwrap(), stable);
    let mut next = grant();
    next.key.generation += 1;
    next.key.turn = "next".into();
    let new = connect(entries.clone(), next, 3);
    assert!(owner(&fresh).is_err());
    entries.lock().unwrap().revoke(&fresh.key);
    assert_eq!(owner(&new).unwrap(), stable);
    assert_ne!(stable, Owner::Terminal(5));
}

#[test]
fn queued_call_denied_after_revoke() {
    let id = connect(Default::default(), grant(), 1);
    std::thread::scope(|scope| {
        let mut entries = id.entries.lock().unwrap();
        let waiting = scope.spawn(|| owner(&id));
        entries.revoke(&id.key);
        drop(entries);
        assert!(waiting.join().unwrap().is_err());
    });
}

#[test]
fn unlisted_tools_and_identity_arguments_denied() {
    for name in tyller_control_protocol::public::agents::AGENT_OPS
        .iter()
        .chain(["takeover", "switch", "settings", "approve", "agent_wait"].iter())
    {
        assert_eq!(ReadTool::parse(name).is_ok(), bot::TOOLS.contains(name));
    }
    for name in bot::TOOLS {
        assert!(tyller_control_protocol::public::agents::validate(
            name,
            serde_json::json!({"name":"x","owner":"desktop"})
        )
        .is_err());
    }
}

#[test]
fn every_bridge_operation_requires_current_space_and_generation() {
    for name in bot::TOOLS {
        let tool = ReadTool::parse(name).unwrap();
        let mut g = grant();
        g.tools = vec![tool];
        let id = connect(Default::default(), g, 4);
        let entries = id.entries.lock().unwrap();
        let valid = |key: &TurnKey| entries.validate(&id, key, &revision(), Some(tool)).is_ok();
        assert!(valid(&id.key));
        let permit = AutoPermit {
            request: "request".into(),
            key: id.key.clone(),
            connection: id.connection,
            tool,
        };
        assert!(permit.validate(&entries, &id.key, &revision()).is_ok());
        let mut other = id.key.clone();
        other.space.id.push('x');
        assert!(!valid(&other));
        let mut stale = id.key.clone();
        stale.generation += 1;
        assert!(!valid(&stale));
        assert!(permit.validate(&entries, &stale, &revision()).is_err());
        assert!(permit.validate(&entries, &other, &revision()).is_err());
        drop(entries);
        drop_binding(&id);
        assert!(permit
            .validate(&id.entries.lock().unwrap(), &id.key, &revision())
            .is_err());
    }
}

#[cfg(unix)]
#[test]
fn review_actions_are_bound_to_the_approved_task_and_worker() {
    use serde_json::json;
    use ReadTool::*;
    let mut g = grant();
    g.review = Some((7, "r".into()));
    g.tools = vec![TaskList, TaskUpdate, TaskSend, AgentSpawn, AgentAssign];
    let id = connect(Arc::new(Mutex::new(Entries::default())), g, 7);
    assert!(operations(&id).contains(&"ask_owner"));
    let ask = ReadTool::parse("ask_owner").unwrap();
    for (tool, args, allowed) in [
        (
            ask,
            json!({"task":7,"status":"needs_you","question":"Which?"}),
            true,
        ),
        (
            ask,
            json!({"task":8,"status":"needs_you","question":"Which?"}),
            false,
        ),
        (
            ask,
            json!({"status":"needs_you","question":"Which?"}),
            false,
        ),
        (TaskUpdate, json!({"task":7,"status":"done"}), true),
        (TaskUpdate, json!({"task":8,"status":"done"}), false),
        (TaskUpdate, json!({"task":7,"status":"canceled"}), false),
        (TaskUpdate, json!({"task":7,"doneMeans":"Pushed"}), true),
        (
            TaskUpdate,
            json!({"task":7,"doneMeans":"Pushed","status":"done"}),
            true,
        ),
        (TaskUpdate, json!({"task":8,"doneMeans":"Pushed"}), false),
        (
            TaskUpdate,
            json!({"task":7,"doneMeans":"Pushed","status":"canceled"}),
            false,
        ),
        (
            TaskUpdate,
            json!({"task":7,"doneMeans":"Pushed","title":"New"}),
            false,
        ),
        (TaskUpdate, json!({"task":7,"note":"Only a note"}), false),
        (
            AgentAssign,
            json!({"task":7,"name":"Oak","brief":"Push"}),
            true,
        ),
        (
            AgentAssign,
            json!({"task":7,"name":"Elm","brief":"Push","doneMeans":"Pushed"}),
            true,
        ),
        (
            AgentAssign,
            json!({"task":8,"name":"Oak","brief":"Push"}),
            false,
        ),
        (AgentAssign, json!({"name":"Oak","brief":"Push"}), false),
        (
            AgentAssign,
            json!({"task":7,"name":"Oak","brief":"Push","title":"New"}),
            false,
        ),
        (TaskUpdate, json!({"task":7,"kind":"fix"}), true),
        (TaskUpdate, json!({"task":7,"plan":{}}), true),
        (TaskUpdate, json!({"task":8,"kind":"fix"}), false),
        (AgentSpawn, json!({"task":7,"newWorker":true}), true),
        (AgentSpawn, json!({"task":8,"newWorker":true}), false),
        (TaskSend, json!({"id":"r"}), true),
        (TaskSend, json!({"id":"other"}), false),
        (AgentStatus, json!({"name":"Oak"}), true),
        (
            RequestStatus,
            json!({"operation":"task_create","requestId":"id"}),
            true,
        ),
        (Direct, json!({}), false),
        (Memory, json!({}), false),
    ] {
        let mut args = args.clone();
        let answer = review::restrict(&id, tool, &mut args, |_| None);
        assert_eq!(answer.is_ok(), allowed);
        assert!(answer.is_ok() || answer.is_err_and(|e| e.contains("only task #7")));
        // Only the host names the worker of the review.
        let host = matches!(tool, AgentAssign) && allowed;
        assert_eq!(args["reviewedRun"] == "r", host);
    }
}

/// The review of the last part starts the next phase of the task above it.
#[cfg(unix)]
#[test]
fn a_review_goes_on_with_the_task_whose_last_part_it_closed() {
    use serde_json::json;
    let mut g = grant();
    g.review = Some((7, "r".into()));
    let id = connect(Default::default(), g, 1);
    let bound = |tool, mut args: Value, after: Option<u32>| {
        review::restrict(&id, tool, &mut args, |_| after).map(|(review, _)| review.unwrap().0)
    };
    let start = |task: u32| json!({"task":task,"newWorker":true});
    assert!(bound(ReadTool::AgentSpawn, start(3), None).is_err());
    assert_eq!(bound(ReadTool::AgentSpawn, start(3), Some(3)), Ok(3));
    assert!(bound(ReadTool::AgentSpawn, start(4), Some(3)).is_err());
    assert_eq!(bound(ReadTool::TaskList, json!({}), Some(3)), Ok(3));
    assert_eq!(bound(ReadTool::TaskSend, json!({"id":"r"}), Some(3)), Ok(7));
}

#[test]
fn a_model_cannot_name_the_reviewed_run() {
    let args = serde_json::json!({"task":7,"name":"Oak","brief":"x","requestId":"1","reviewedRun":"other"});
    assert!(bot::validate_task("agent_assign", args).is_err());
}

#[test]
fn mindmap_is_not_a_memory_only_tool() {
    let mut g = grant();
    g.tools = vec![ReadTool::Memory];
    let id = connect(Default::default(), g, 1);
    assert!(!operations(&id).contains(&bot::MINDMAP));
    assert!(!operations(&id).contains(&"ask_owner"));
    assert!(!operations(&id).contains(&"history_read"));
    assert!(!ReadTool::History.enabled(false));
    let tool = ReadTool::parse(bot::MINDMAP).unwrap();
    assert!(!tool.enabled(false));
    assert!(tool.enabled(true));
    assert!(id
        .entries
        .lock()
        .unwrap()
        .validate(&id, &id.key, &revision(), Some(tool))
        .is_err());
}

#[test]
fn a_long_turn_keeps_its_tools_until_it_ends() {
    let mut g = grant();
    // As issued just over the former 620 s limit ago.
    g.expires = Instant::now() + super::super::registry::GRANT_LIFE - Duration::from_secs(621);
    let id = connect(Default::default(), g, 1);
    assert!(owner(&id).is_ok());
    assert_eq!(operations(&id), ["agent_status"]);
    let key = id.key.clone();
    id.entries.lock().unwrap().revoke(&key);
    assert!(owner(&id).is_err());
    assert!(operations(&id).is_empty());
}

#[test]
fn a_read_that_fails_leaves_the_turn_its_tools() {
    let id = connect(Default::default(), grant(), 7);
    let failed: Result<(), String> = settle(&id, Ok(Err("not_found".into())));
    assert_eq!(failed, Err("not_found".into()));
    assert!(owner(&id).is_ok(), "the next call of this turn still works");
    let refused: Result<(), String> = settle(&id, Err(DENIED.into()));
    assert!(refused.is_err() && owner(&id).is_err());
}

#[cfg(unix)]
#[test]
fn a_review_reads_only_workers_of_its_task() {
    use serde_json::json;
    let review = (7, "r".to_string());
    let read = |mut value: Value| review::keep(Some(&review), &mut value).map(|()| value);
    assert!(read(json!({"name":"Oak","task":7})).is_ok());
    assert!(read(json!({"name":"Oak","task":8})).is_err());
    assert!(read(json!({"name":"Oak","task":null})).is_err());
    let rows = read(json!({"tasks":[{"id":7},{"id":8}]})).unwrap();
    assert_eq!(rows, json!({"tasks":[{"id":7}]}));
}

#[test]
fn request_tracking_offers_a_private_read() {
    assert!(bot::TOOLS.contains(&"request_status"));
    assert!(ReadTool::parse("request_status").is_ok());
    assert!(tyller_control_protocol::public::agents::validate(
        "request_status",
        serde_json::json!({"operation":"agent_spawn","requestId":"id"})
    )
    .is_err());
}

#[test]
fn parallel_turn_proofs_keep_their_scope_and_revoke_independently() {
    let entries = Arc::new(Mutex::new(Entries::default()));
    let left = connect(entries.clone(), grant(), 1);
    let mut other = grant();
    other.key.turn = "independent".into();
    let right = connect(entries.clone(), other, 2);
    assert_eq!(owner(&left).unwrap(), owner(&right).unwrap());
    assert!(entries
        .lock()
        .unwrap()
        .validate(&left, &right.key, &revision(), None)
        .is_err());
    entries.lock().unwrap().revoke(&left.key);
    assert!(owner(&left).is_err());
    drop(left);
    assert!(owner(&right).is_ok());
}
