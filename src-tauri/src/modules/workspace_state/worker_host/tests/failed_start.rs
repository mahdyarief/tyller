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

/// The part of Approve between the click and the terminal: the name is claimed,
/// then the folder may still refuse the worker.
fn approve_placement(
    rig: &AutoRig,
    start: &delegation::PendingStart,
    approval_id: &str,
) -> Result<Value, String> {
    let session = desktop_session(&start.caller);
    let scope = SpaceScope::new(&start.boot_id, &start.space_id, &session).map_err(failure)?;
    let view = HostView {
        scope: &scope,
        enabled: true,
        activation_epoch: start.activation_epoch,
        permissions: auto_perms(),
        now_ms: clock(),
    };
    let registry = workspace::WorkspaceRegistry::default();
    let root = rig.meta.root.as_deref().unwrap();
    registry.authorize(Path::new(root)).unwrap();
    let mut host = rig.workers.lock().unwrap();
    let ticket = host.tickets.get_mut(approval_id).unwrap();
    ticket.begin_approval()?;
    let (batch, placement) = (ticket.batch.clone(), ticket.placements[0].clone());
    host.registry
        .decide_approval(&view, approval_id, ApprovalDecision::Allow)
        .map_err(failure)?;
    let member = &batch.members[0];
    let begun = host
        .registry
        .begin_member(&view, &batch.batch_id, &member.member_id, |_| true)
        .map_err(failure)?;
    placement.reserve(&host, &registry, &begun.run_id)?;
    Ok(json!({}))
}

fn run_start(rig: &AutoRig, start: &delegation::PendingStart) -> AutoResult {
    auto_start_with(
        &rig.workers,
        start,
        None,
        |start| rig.reserve_real(start),
        |start, approval| approve_placement(rig, start, approval),
    )
}

fn open_worker(rig: &AutoRig) {
    let mut other = live(&rig.space);
    other.name = "other".into();
    let mut host = rig.workers.lock().unwrap();
    host.live.insert("other".into(), other);
}

#[test]
fn a_start_refused_after_its_name_was_claimed_gives_the_name_back() {
    let rig = rig();
    open_worker(&rig);
    let task = create(&rig);
    let args = json!({"name":"esthink-inspect","provider":"codex","brief":"Check","requestId":"a","task":task});
    let mut start = admit(&rig, &args);
    // The owner's first start: no placement, next to another open worker.
    start.member.placement = None;
    let AutoResult::Failed(first) = run_start(&rig, &start) else {
        panic!("expected failed");
    };
    assert!(first.contains("placement shared"), "{first}");
    let mut again = args.clone();
    again["requestId"] = json!("b");
    again["placement"] = json!("shared");
    let result = run_start(&rig, &admit(&rig, &again));
    if let AutoResult::Failed(second) = &result {
        panic!("the retry failed: {second}");
    }
    assert!(matches!(result, AutoResult::Started));
}

#[test]
fn an_automatic_start_outside_git_shares_the_folder_with_an_open_worker() {
    let rig = rig();
    open_worker(&rig);
    let task = create(&rig);
    let args = json!({"name":"esthink-inspect","provider":"codex","brief":"Check","requestId":"a","task":task});
    let start = admit(&rig, &args);
    if let AutoResult::Failed(reason) = run_start(&rig, &start) {
        panic!("{reason}");
    }
}

#[test]
fn the_next_worker_of_a_task_starts_once_the_last_one_reported() {
    for (state, starts) in [(None, false), (Some("failed"), false), (Some("done"), true)] {
        let rig = rig();
        open_worker(&rig);
        let task = create(&rig);
        {
            let mut host = rig.workers.lock().unwrap();
            let author = host.live.get_mut("other").unwrap();
            author.report_state = state.map(String::from);
            author.talk.checkout = Some(
                serde_json::from_value(json!({"root":"/project","task":task,"path":"/tree",
                    "dirty":false,"state":"bound"}))
                .unwrap(),
            );
        }
        let args =
            json!({"name":"ash","provider":"codex","brief":"Review","requestId":"a","task":task});
        match run_start(&rig, &admit(&rig, &args)) {
            AutoResult::Started => assert!(starts, "{state:?}"),
            AutoResult::Failed(why) => {
                assert!(!starts && why.contains("Wait for its report"), "{why}")
            }
            _ => panic!("{state:?}"),
        }
    }
}

#[test]
fn a_worker_that_went_on_with_another_task_leaves_its_folder_free() {
    let rig = rig();
    open_worker(&rig);
    let mut host = rig.workers.lock().unwrap();
    assert!(!host.made_room(&rig.space, "other"), "it still works");
    host.leave("other", Some("done"));
    let mut next = live(&rig.space);
    next.name = "other".into();
    next.epoch = 1;
    host.live.insert("next".into(), next);
    host.forget_exited(&rig.space, 1);
    assert!(host.past("other").is_none(), "its name works elsewhere");
    assert!(host.made_room(&rig.space, "other"));
    for lost in host.tasks.finished.get_mut(&rig.space).unwrap() {
        lost.state = "unknown".into();
    }
    assert!(!host.made_room(&rig.space, "other"), "nobody saw it end");
    assert!(!host.made_room(&rig.space, "never"));
}

#[test]
fn a_used_name_never_hides_why_the_first_start_failed() {
    let rig = rig();
    let task = create(&rig);
    for (id, error) in [("a", "CLI unavailable"), ("b", "conflict")] {
        let args =
            json!({"name":"oak","provider":"codex","brief":"Check","requestId":id,"task":task});
        let start = admit(&rig, &args);
        auto_start_with(
            &rig.workers,
            &start,
            None,
            |_| Err(error.into()),
            |_, _| panic!("nothing was reserved"),
        );
    }
    let host = rig.workers.lock().unwrap();
    let task = host.tasklists.task(&rig.space, task).unwrap();
    assert!(task.note.contains("not installed"), "{}", task.note);
    let tries: Vec<_> = task.history.iter().filter(|e| e.run.is_some()).collect();
    assert_eq!(tries.len(), 2);
    assert!(tries.iter().all(|e| e.outcome.as_deref() == Some("failed")));
    assert!(tries[0].text.contains("not installed"));
    assert!(tries[1].text.contains("already has this name"));
}

#[test]
fn a_spawn_with_the_name_of_an_open_worker_reuses_it_or_says_why_not() {
    let rig = rig();
    let task = create(&rig);
    let mut host = rig.workers.lock().unwrap();
    let owner = host.bots[&rig.space].owner.clone();
    let mut run = live(&rig.space);
    run.name = "oak".into();
    run.model = Some("gpt".into());
    run.coordinator = Some(owner.clone());
    run.report_state = Some("done".into());
    host.live.insert("r".into(), run);
    host.tasklists
        .start_run(&rig.space, Some(task), "r", "Fix P2", false, 2)
        .unwrap();
    let ask = |host: &Workers, args: Value, open: bool| {
        let at = (rig.space.as_str(), &owner);
        let lists = &host.tasklists;
        delegation::named_worker(
            &args,
            at,
            &rig.settings,
            &host.live,
            lists,
            |_| true,
            |_| open,
        )
    };
    let same = json!({"name":"oak","provider":"codex","newWorker":true});
    assert_eq!(ask(&host, same.clone(), true), Ok(true));
    assert_eq!(
        ask(&host, same.clone(), false),
        Ok(false),
        "its tab is gone"
    );
    let new = json!({"name":"elm","provider":"codex"});
    assert_eq!(ask(&host, new, true), Ok(false));
    for other in [
        json!({"name":"oak","provider":"claude"}),
        json!({"name":"oak","provider":"codex","model":"mini"}),
    ] {
        let refused = ask(&host, other, true).unwrap_err();
        assert!(refused.starts_with("name_in_use:"), "{refused}");
    }
    host.live.get_mut("r").unwrap().report_state = None;
    let busy = ask(&host, same, true).unwrap_err();
    assert!(
        busy.contains(&format!("oak is still open on task #{task}")),
        "{busy}"
    );
}

#[test]
fn the_model_of_a_request_is_known_before_it_can_reach_a_command() {
    let rig = rig();
    let mut host = rig.workers.lock().unwrap();
    let mut run = live(&rig.space);
    run.name = "oak".into();
    run.model = Some("old-name".into());
    host.live.insert("r".into(), run);
    let asked = |op: &str, args: Value| host.asked_model(&rig.settings, &rig.space, op, &args);
    let row = |model: &str, old| Some(("codex".to_owned(), model.to_owned(), old));
    let mut args = json!({"name":"elm","provider":"codex","model":"gpt-astra-6.3"});
    assert_eq!(
        asked("agent_spawn", args.clone()),
        row("gpt-astra-6.3", false)
    );
    args.as_object_mut().unwrap().remove("model");
    assert_eq!(
        asked("agent_spawn", args.clone()),
        None,
        "the agent's own default"
    );
    args["name"] = json!("oak");
    assert_eq!(asked("agent_spawn", args.clone()), row("old-name", true));
    assert_eq!(asked("agent_assign", args.clone()), row("old-name", true));
    assert_eq!(asked("task_update", args), None);
}

#[test]
fn a_missing_candidate_returns_the_task_without_a_fake_run_or_an_owner_question() {
    use crate::modules::git::testutil::git_in;
    for clean_only in [false, true] {
        let rig = rig();
        let root = Path::new(rig.meta.root.as_deref().unwrap());
        git_in(root, &["init", "-q", "-b", "main"]);
        git_in(
            root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "--no-gpg-sign",
                "--allow-empty",
                "-m",
                "base",
            ],
        );
        let task = create(&rig);
        let args = json!({"name":"check","provider":"codex","brief":"Check","requestId":"review","task":task,"phase":"review"});
        let mut start = admit(&rig, &args);
        start.clean_only = clean_only;
        let why = "candidate_required: integrate first";
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |s| Ok(rig.reserve_real(s).expect("valid Git placement")),
            |_, _| Err(why.into()),
        );
        assert!(matches!(result,AutoResult::Failed(ref text) if text==why));
        {
            let host = rig.workers.lock().unwrap();
            assert!(host.tickets.is_empty());
            assert!(host
                .tasklists
                .task(&rig.space, task)
                .unwrap()
                .runs
                .is_empty());
            assert!(host.tasks.finished(&rig.space).is_empty());
        }
        let retry = admit(&rig, &args);
        assert!(rig.reserve_real(&retry).unwrap()["approvalId"].is_string());
    }
}

fn busy_worker(rig: &AutoRig, task: u32, id: &str, name: &str) {
    let mut host = rig.workers.lock().unwrap();
    let mut worker = live(&rig.space);
    worker.name = name.into();
    worker.epoch = rig.epoch;
    worker.talk.checkout = Some(
        serde_json::from_value(json!({
            "root": "/project", "task": task, "path": "/tree",
            "dirty": false, "state": "bound"
        }))
        .unwrap(),
    );
    host.live.insert(id.into(), worker);
}

#[test]
fn a_busy_worker_refuses_a_replacement_without_a_failed_run_or_a_second_writer() {
    let rig = rig();
    let task = create(&rig);
    busy_worker(&rig, task, "real", "studio-rest");
    let before = {
        let host = rig.workers.lock().unwrap();
        host.tasklists.task(&rig.space, task).unwrap().clone()
    };
    let args = json!({"name":"rest-get","provider":"commandcode","brief":"Continue REST","requestId":"switch-1","task":task});
    let start = admit(&rig, &args);
    // The worker_still_running guard runs during Approve's placement reserve.
    let result = run_start(&rig, &start);
    let AutoResult::Failed(reason) = result else {
        panic!("expected the busy refusal");
    };
    assert!(reason.contains("Wait for its report"), "{reason}");
    let host = rig.workers.lock().unwrap();
    let after = host.tasklists.task(&rig.space, task).unwrap();
    assert_eq!(after.runs, before.runs, "no phantom run is linked");
    assert_eq!(after.status, before.status);
    assert_eq!(after.note, before.note);
    assert_eq!(after.revision, before.revision);
    assert!(
        host.tasks.finished(&rig.space).is_empty(),
        "no failed-start stub is stored"
    );
    assert_eq!(
        host.live.len(),
        1,
        "the single real worker is the only writer"
    );
}

#[test]
fn a_failed_start_tail_never_shadows_the_real_worker_in_board_or_review() {
    let rig = rig();
    let task = create(&rig);
    let args = json!({"name":"rest-get","provider":"commandcode","brief":"Continue REST","requestId":"switch-2","task":task});
    let start = admit(&rig, &args);
    {
        let mut host = rig.workers.lock().unwrap();
        let now = clock();
        host.tasklists
            .start_run(&rig.space, Some(task), "real", "Continue REST", false, now)
            .unwrap();
        for (i, id) in ["fail-1", "fail-2", "fail-3"].iter().enumerate() {
            host.tasklists
                .link_failed(
                    &rig.space,
                    task,
                    id,
                    (
                        "Another worker of this task is still open and has not reported done.",
                        false,
                    ),
                    true,
                    now + i as u64,
                )
                .unwrap();
        }
    }
    busy_worker(&rig, task, "real", "studio-rest");
    let host = rig.workers.lock().unwrap();
    let listed = host.tasklists.task(&rig.space, task).unwrap();
    assert_eq!(listed.runs.last().map(String::as_str), Some("fail-3"));
    assert_eq!(listed.current_run().map(String::as_str), Some("real"));
    // The automatic check turn binds its review scope to the real run.
    let open = super::super::next_move::describe(listed, None, None, 1_800_000_000);
    assert_eq!(open.run.as_deref(), Some("real"));
    // The board projects the live worker, not the newest failed-start record.
    let session = desktop_session(&start.caller);
    let scope = SpaceScope::new(&start.boot_id, &start.space_id, &session).unwrap();
    let view = HostView {
        scope: &scope,
        enabled: true,
        activation_epoch: start.activation_epoch,
        permissions: auto_perms(),
        now_ms: clock(),
    };
    let board = host.board(&view, true).unwrap();
    let row = board["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"].as_u64() == Some(task as u64))
        .unwrap();
    assert_ne!(row["attention"].as_str(), Some("failed"));
    assert_eq!(row["agent"]["name"].as_str(), Some("studio-rest"));
    assert_eq!(row["run"]["active"].as_bool(), Some(true));
}
