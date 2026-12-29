//! A start that is refused says why, and leaves its task ready for another one.

use super::super::super::coordinator_bot::SpaceKey;
use super::*;

/// A chat Coordinator in a Space without a repository and without workers.
fn rig() -> AutoRig {
    let mut rig = AutoRig::new(Approval::Always);
    rig.placed = true;
    let owner = Owner::Bot(
        SpaceKey {
            id: rig.space.clone(),
            root: rig.meta.root.clone().unwrap(),
        },
        rig.epoch,
    );
    let mut host = rig.workers.lock().unwrap();
    host.coordinators.clear();
    host.bots.insert(
        rig.space.clone(),
        delegation::Board::new(owner, rig.epoch as u32),
    );
    drop(host);
    rig
}

fn create(rig: &AutoRig) -> u32 {
    let mut host = rig.workers.lock().unwrap();
    let lists = &mut host.tasklists;
    lists.create(&rig.space, "Fix P2", "", 1).unwrap().id
}

fn admit(rig: &AutoRig, args: &Value) -> delegation::PendingStart {
    let team = rig.team();
    let mut host = rig.workers.lock().unwrap();
    let Workers { bots, auto_seq, .. } = &mut *host;
    let board = bots.get_mut(&rig.space).unwrap();
    let reply = board.propose(args, &team, &rig.settings).unwrap();
    let ctx = delegation::AdmitCtx {
        op: "agent_spawn",
        meta: &rig.meta,
        team: &team,
        settings: &rig.settings,
        root: rig.meta.root.as_deref().unwrap(),
        space_id: &rig.space,
        boot_id: "boot",
        epoch: rig.epoch,
        followup_ends_live: false,
        followup_own: false,
        verify: &|_, _| panic!("no terminal allowance"),
        seq: auto_seq,
    };
    delegation::admit_auto(board, reply["proposalId"].as_str().unwrap(), ctx, clock()).unwrap()
}

#[test]
fn a_git_folder_of_another_tool_above_the_space_does_not_stop_a_worker() {
    let rig = rig();
    // As on the owner's computer: the parent folder has a `.git` with only `info`.
    std::fs::create_dir_all(rig._dir.path().join(".git/info")).unwrap();
    let task = create(&rig);
    let start = admit(
        &rig,
        &json!({"name":"esthink-p2","provider":"codex","brief":"Fix P2","requestId":"p2","task":task}),
    );
    let reserved = rig.reserve_real(&start);
    assert!(reserved.is_ok(), "{reserved:?}");
}

#[test]
fn a_space_inside_a_repository_says_so_and_starts_when_shared() {
    let rig = rig();
    std::fs::create_dir_all(rig._dir.path().join(".git/objects")).unwrap();
    let task = create(&rig);
    let mut args =
        json!({"name":"one","provider":"codex","brief":"Fix P2","requestId":"p2","task":task});
    let start = admit(&rig, &args);
    let result = auto_start_with(
        &rig.workers,
        &start,
        None,
        |start| rig.reserve_real(start),
        |_, _| panic!("Reserve must refuse"),
    );
    let AutoResult::Failed(reason) = result else {
        panic!("expected failed");
    };
    assert!(reason.contains("placement shared"), "{reason}");
    let reply = AutoResult::failed_reply(&reason, start.member.task);
    assert_eq!(reply["task"], task, "the turn stays bound to it");

    // The corrected request keeps its id, and the task takes the new start.
    args["placement"] = json!("shared");
    let start = admit(&rig, &args);
    let result = auto_start_with(
        &rig.workers,
        &start,
        None,
        |start| rig.reserve_real(start),
        |_, _| Ok(json!({})),
    );
    assert!(matches!(result, AutoResult::Started));
}

#[test]
fn a_worker_that_never_started_can_be_assigned_by_name() {
    let rig = rig();
    let task = create(&rig);
    let start = admit(
        &rig,
        &json!({"name":"p2","provider":"codex","model":"gpt","brief":"Fix P2","requestId":"p2","task":task}),
    );
    auto_start_with(
        &rig.workers,
        &start,
        None,
        |_| Err("stale_context".into()),
        |_, _| panic!("nothing was reserved"),
    );
    let mut host = rig.workers.lock().unwrap();
    let args = json!({"name":"p2","brief":"Fix P2 now","requestId":"again"});
    let again = |host: &Workers, args: &Value| {
        delegation::start_again(
            args,
            &rig.space,
            &host.live,
            &host.exited,
            &host.tasks,
            &host.tasklists,
        )
    };
    let request = again(&host, &args).unwrap();
    assert_eq!(
        request,
        json!({"name":"p2","brief":"Fix P2 now","requestId":"again","provider":"codex",
            "model":"gpt","newWorker":true,"task":task})
    );
    assert_eq!(again(&host, &json!({"name":"other"})), None);
    // A worker that ran keeps its own conversation.
    let mut run = live(&rig.space);
    run.name = "p2".into();
    host.live.insert("ran".into(), run);
    assert_eq!(again(&host, &args), None);
}

#[test]
fn the_log_gets_a_code_and_never_a_path_or_a_command() {
    for (error, code) in [
        ("stale_context", "stale_context"),
        ("conflict", "conflict"),
        ("unknown_agent: codex is off", "unknown_agent"),
        ("not granted", "not_granted"),
        ("CLI unavailable", "cli_unavailable"),
        ("codex: not found", "other"),
        ("io error: No such file (os error 2)", "os_error_2"),
        ("Unable to spawn /home/me/bin/codex", "spawn_failed"),
        (
            "path is outside the authorized workspace: /home/me",
            "root_not_authorized",
        ),
        ("/home/me/secret", "other"),
    ] {
        assert_eq!(failed_code(error), code, "{error}");
    }
}
