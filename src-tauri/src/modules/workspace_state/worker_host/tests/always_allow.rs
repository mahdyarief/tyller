//! With Always allow no path to a worker shows a card. A card says why it asks.

use super::*;
use crate::modules::workspace_state::coordinator_bot::SpaceKey;
use crate::modules::workspace_state::worker_roles::CoordinatorAccess;

/// The line on each open card.
fn cards(rig: &AutoRig) -> Vec<Option<&'static str>> {
    let host = rig.workers.lock().unwrap();
    let board = &host.coordinators[&rig.space].board;
    let open = board.proposals.values().filter(|p| p.member.is_some());
    open.map(|p| p.why.map(delegation::Asks::line)).collect()
}

/// What starts now, after the open cards were taken.
fn started(rig: &AutoRig) -> Vec<delegation::PendingStart> {
    let root = rig.meta.root.as_deref().unwrap();
    let at = (&rig.meta, root, "boot", rig.epoch);
    let mut host = rig.workers.lock().unwrap();
    host.hold_waiting(&rig.team(), &rig.settings, at);
    std::iter::from_fn(|| host.next_held()).collect()
}

#[test]
fn every_path_starts_without_a_card() {
    // The narrower rule of the app settings never takes away from Always allow.
    for auto_approve in [false, true] {
        for op in ["agent_spawn", "agent_assign", "task_create"] {
            for placement in [None, Some("shared"), Some("worktree")] {
                // A next task, also for a worker that the owner once started.
                for (origin, ends_live) in
                    [(None, false), (Some("old"), false), (Some("old"), true)]
                {
                    let mut rig = AutoRig::new(Approval::Always);
                    rig.settings.auto_approve_worker_requests = auto_approve;
                    let mut args = spawn_args("w", "r");
                    args["placement"] = json!(placement);
                    args["origin"] = json!(origin);
                    let start = rig.admit_op(op, &args, ends_live);
                    let start = start.unwrap_or_else(|| panic!("{op} {placement:?} {origin:?}"));
                    assert!(!start.clean_only && start.allow_id.is_none());
                    assert!(cards(&rig).is_empty());
                }
            }
        }
    }
}

#[test]
fn a_card_says_why_it_asks() {
    let rig = AutoRig::new(Approval::Ask);
    assert!(rig.admit(&spawn_args("a", "a"), false).is_none());
    assert_eq!(cards(&rig), [Some("Worker approval is set to Ask first.")]);

    let rig = AutoRig::new(Approval::Ask);
    rig.install_allowance("codex", None);
    assert!(rig.admit(&spawn_args("a", "a"), false).is_none());
    assert_eq!(cards(&rig), [Some(delegation::Asks::OutsideSession.line())]);

    let rig = AutoRig::new(Approval::Ask);
    rig.install_allowance("claude", None);
    rig.write_team(|_| ());
    assert!(rig.admit(&spawn_args("a", "a"), false).is_none());
    assert_eq!(cards(&rig), [Some(delegation::Asks::SessionEnded.line())]);

    let mut rig = AutoRig::new(Approval::Ask);
    rig.settings.auto_approve_worker_requests = true;
    assert!(rig.admit(&spawn_args("a", "a"), true).is_none());
    assert_eq!(cards(&rig), [Some(delegation::Asks::NotClean.line())]);
}

#[test]
fn open_cards_start_once_everything_is_allowed() {
    let rig = AutoRig::new(Approval::Ask);
    for name in ["a", "b"] {
        assert!(rig.admit(&spawn_args(name, name), false).is_none());
    }
    assert!(started(&rig).is_empty(), "Ask first keeps them");
    assert_eq!(cards(&rig).len(), 2);
    let team = rig.write_team(|team| team.approval = Some(Approval::Always));
    {
        let mut host = rig.workers.lock().unwrap();
        for i in 0..4 {
            let id = format!("r{i}");
            start_run(&mut host, &rig.space, &id, 10 + i);
            host.live.get_mut(&id).unwrap().epoch = rig.epoch;
        }
    }
    // Four are open: no card stays, and both start once there is a place.
    assert!(started(&rig).is_empty());
    assert!(cards(&rig).is_empty());
    let mut host = rig.workers.lock().unwrap();
    assert!(!host.has_held());
    host.live.remove("r0");
    assert!(host.has_held());
    let first = host.next_held().unwrap();
    assert!(first.waited && first.team_revision == team.revision);
    assert!(host.next_held().is_some() && host.next_held().is_none());
}

#[test]
fn a_waiting_start_is_never_lost() {
    let rig = AutoRig::new(Approval::Ask);
    let mut args = spawn_args("a", "a");
    args["task"] = json!(7);
    assert!(rig.admit(&args, false).is_none());
    let allow = |mode| rig.write_team(|team| team.approval = Some(mode));
    allow(Approval::Always);
    let start = started(&rig).remove(0);

    // Another worker took the place between the look and the start.
    let refused = |_: &_| Err("limit_reached".to_owned());
    let result = auto_start::auto_start_with(&rig.workers, &start, None, refused, |_, _| {
        panic!("nothing was reserved")
    });
    assert!(matches!(result, AutoResult::LimitReached(_)));
    let mut host = rig.workers.lock().unwrap();
    let first = start.request_id.clone();
    host.hold_again(start);
    assert!(host.has_held());
    assert_ne!(host.held[0].request_id, first);
    drop(host);

    // Ask first brings its card back.
    allow(Approval::Ask);
    assert!(started(&rig).is_empty());
    assert_eq!(cards(&rig), [Some(delegation::Asks::AskFirst.line())]);

    // A closed task starts nothing.
    allow(Approval::Always);
    let root = rig.meta.root.as_deref().unwrap();
    let at = (&rig.meta, root, "boot", rig.epoch);
    host = rig.workers.lock().unwrap();
    host.hold_waiting(&rig.team(), &rig.settings, at);
    assert!(host.has_held());
    let task = host.held[0].member.task.unwrap();
    host.close_task_side_effects(&rig.space, task, 1);
    assert!(!host.has_held());
}

#[test]
fn full_access_starts_the_waiting_workers_of_the_chat_only() {
    let rig = AutoRig::new(Approval::Ask);
    rig.write_team(|team| team.access = Some(CoordinatorAccess::Limited));
    let root = rig.meta.root.clone().unwrap();
    let key = SpaceKey {
        id: rig.space.clone(),
        root,
    };
    let owner = Owner::Bot(key, rig.epoch);
    let mut board = delegation::Board::new(owner.clone(), rig.epoch as u32);
    let args = spawn_args("chat", "chat");
    board.propose(&args, &rig.team(), &rig.settings).unwrap();
    let mut host = rig.workers.lock().unwrap();
    host.bots.insert(rig.space.clone(), board);
    drop(host);
    assert!(rig.admit(&spawn_args("own", "own"), false).is_none());
    assert!(started(&rig).is_empty());
    rig.write_team(|team| team.access = Some(CoordinatorAccess::Full));
    let starts = started(&rig);
    assert_eq!(starts.len(), 1);
    assert!(starts[0].owner == owner);
    assert_eq!(cards(&rig).len(), 1, "the terminal keeps its own choice");
}
