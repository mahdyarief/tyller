use super::super::super::task_list::{Change, WorkerView, MAX_OPEN};
use super::super::tests::{host_view, live};
use super::*;
use crate::modules::agent_usage::profiles::Profile;
use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};

mod cleanup;
mod live_view;
mod transfer;

/// An absolute folder on every system.
const ROOT: &str = if cfg!(windows) { "C:\\root" } else { "/root" };

fn bot(space: &str, activation: u64) -> Owner {
    let key = coordinator_bot::SpaceKey {
        id: space.into(),
        root: ROOT.into(),
    };
    Owner::Bot(key, activation)
}

fn scope(space: &str) -> SpaceScope {
    SpaceScope::new("boot", space, "sess").unwrap()
}

/// Two Spaces with their own files, both known to one host.
fn two_spaces() -> (Workers, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Workers::default();
    for space in ["a", "b"] {
        load(&mut host, dir.path(), space);
    }
    (host, dir)
}

fn load(host: &mut Workers, dir: &std::path::Path, space: &str) {
    let workspace = dir.join("workspace.json");
    host.tasks.ensure(
        space,
        super::super::super::team_store::tasks_path(&workspace, space, ROOT).unwrap(),
    );
    host.ensure_tasklist(
        space,
        super::super::super::task_list::tasklist_path(&workspace, space, ROOT).unwrap(),
    );
}

fn set(host: &mut Workers, id: u32, status: Status, note: &str) {
    let task = host.tasklists.task("a", id).unwrap();
    let (revision, change) = (
        task.revision,
        Change {
            status: Some(status),
            note: Some(note.into()),
            ..Default::default()
        },
    );
    host.tasklists
        .agent_update("a", 7, id, revision, change, WorkerView::default(), 9)
        .unwrap();
}

fn row(reply: &Value, id: u32) -> &Value {
    reply["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(id))
        .unwrap()
}

#[test]
fn two_spaces_with_the_same_task_id_stay_apart() {
    let (mut host, _dir) = two_spaces();
    let (a, b) = (scope("a"), scope("b"));
    let first = host.add_task(&host_view(&a), "r", "In A", "note").unwrap();
    let second = host.add_task(&host_view(&b), "r", "In B", "").unwrap();
    assert_eq!((&first["added"], &second["added"]), (&json!(1), &json!(1)));
    let (a, b) = (
        host.board(&host_view(&a), true).unwrap(),
        host.board(&host_view(&b), true).unwrap(),
    );
    assert_eq!(a["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(row(&a, 1)["title"], "In A");
    assert_eq!(row(&b, 1)["title"], "In B");
}

#[test]
fn the_board_gives_all_six_statuses_and_who_needs_the_person() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    for id in 1..=6 {
        host.tasklists
            .create("a", &format!("Task {id}"), "", id)
            .unwrap();
    }
    set(&mut host, 2, Status::InProgress, "");
    set(&mut host, 3, Status::Waiting, "For the build");
    set(&mut host, 4, Status::NeedsYou, "Which file?");
    set(&mut host, 5, Status::Done, "");
    set(&mut host, 6, Status::Canceled, "");
    let reply = host.board(&host_view(&scope), true).unwrap();
    let shown: Vec<_> = (1..=6)
        .map(|id| {
            let row = row(&reply, id);
            (row["status"].as_str().unwrap(), row["attention"].as_str())
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("planned", None),
            ("in_progress", None),
            ("waiting", None),
            ("needs_you", Some("asked")),
            ("done", None),
            ("canceled", None),
        ]
    );
    // The rows are those of the Tasks page.
    let rows = &reply["tasks"];
    for row in rows.as_array().unwrap() {
        assert!(row.get("agent").is_none(), "no run, no agent");
    }
    assert_eq!(*rows, host.snapshot(&host_view(&scope))["tasks"]);
}

#[test]
fn attention_follows_the_worker_of_the_task() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    host.tasklists.create("a", "Task", "", 1).unwrap();
    host.tasklists
        .start_run("a", Some(1), "run", "Task", false, 2)
        .unwrap();
    host.live.insert("run".into(), live("a"));
    let attention = |host: &Workers| {
        let reply = host.board(&host_view(&scope), true).unwrap();
        row(&reply, 1)["attention"].as_str().map(str::to_owned)
    };
    assert_eq!(attention(&host), None);
    host.live.get_mut("run").unwrap().output = OutputActivity::QuietSince(3);
    assert_eq!(attention(&host).as_deref(), Some("quiet"));
    host.live.get_mut("run").unwrap().output = OutputActivity::Unknown;

    set(&mut host, 1, Status::Waiting, "Worker goes on");
    assert_eq!(attention(&host), None, "a working worker needs nobody");
    let run = host.live.get_mut("run").unwrap();
    run.report_state = Some("question".into());
    run.report = Some("Which one?".into());
    assert_eq!(attention(&host).as_deref(), Some("question"));
    host.live.get_mut("run").unwrap().report_state = Some("failed".into());
    assert_eq!(attention(&host).as_deref(), Some("failed"));
    host.live.get_mut("run").unwrap().complete = true;
    assert_eq!(attention(&host).as_deref(), Some("review"));

    // The worker is gone; its record says how it ended.
    let run = host.live.remove("run").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("run", &run, "stopped", 5));
    assert_eq!(attention(&host).as_deref(), Some("stopped"));
}

#[test]
fn a_row_names_the_agent_of_its_latest_run() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    host.tasklists.create("a", "Task", "", 1).unwrap();
    let agent = |host: &Workers| {
        let reply = host.board(&host_view(&scope), true).unwrap();
        row(&reply, 1).get("agent").cloned()
    };
    for (id, name) in [("old", "worker-1"), ("new", "worker-2")] {
        host.tasklists
            .start_run("a", Some(1), id, "Task", false, 2)
            .unwrap();
        let mut run = live("a");
        run.name = name.into();
        host.live.insert(id.into(), run);
    }
    assert_eq!(
        agent(&host),
        Some(json!({"name":"worker-2","provider":"codex","role":"worker"}))
    );
    let run = host.live.get_mut("new").unwrap();
    (run.model, run.role) = (Some("gpt".into()), None);
    let known = Some(json!({"name":"worker-2","provider":"codex","model":"gpt"}));
    assert_eq!(agent(&host), known);

    // An ended run still says who it was, until the history forgets it.
    let run = host.live.remove("new").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("new", &run, "done", 5));
    assert_eq!(agent(&host), known);
    host.tasks.forget("a");
    assert_eq!(agent(&host), None);
}

#[test]
fn the_account_of_a_run_is_named_and_kept_with_its_history() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    host.tasklists.create("a", "Task", "", 1).unwrap();
    host.tasklists
        .start_run("a", Some(1), "run", "Task", false, 2)
        .unwrap();
    let mut run = live("a");
    run.name = "worker-1".into();
    run.talk.run_with(Profile {
        reference: "ref-work".into(),
        provider: "test-agent".into(),
        label: "Work".into(),
    });
    host.live.insert("run".into(), run);
    let label = |host: &Workers| {
        let reply = host.board(&host_view(&scope), true).unwrap();
        row(&reply, 1)["agent"]["account"].clone()
    };
    assert_eq!(label(&host), "Work");
    let snapshot = host.snapshot(&host_view(&scope));
    assert_eq!(snapshot["runs"][0]["account"], "Work");
    assert!(!snapshot.to_string().contains("ref-work"));
    // The usage of its log goes to this account, and it cannot be forgotten.
    assert_eq!(host.run_account("run").as_deref(), Some("ref-work"));
    let user = ("a".to_owned(), "worker-1".to_owned());
    assert_eq!(host.account_users("ref-work"), [user]);
    assert!(host.account_users("ref-home").is_empty());

    // The process ended while its tab is still there: nothing uses it now.
    host.live.get_mut("run").unwrap().talk.end();
    assert!(host.account_users("ref-work").is_empty());
    let run = host.live.remove("run").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("run", &run, "done", 5));
    assert_eq!(label(&host), "Work");
}

#[test]
fn a_run_of_the_coordinator_is_marked() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    host.tasklists.create("a", "Task", "", 1).unwrap();
    host.tasklists
        .start_run("a", Some(1), "run", "Task", false, 2)
        .unwrap();
    host.bots
        .insert("a".into(), delegation::Board::new(bot("a", 5), 5));
    for (owner, marked) in [(Some(bot("a", 5)), Some(true)), (None, None)] {
        let mut run = live("a");
        run.coordinator = owner;
        host.live.insert("run".into(), run);
        let reply = host.board(&host_view(&scope), true).unwrap();
        assert_eq!(row(&reply, 1)["agent"]["coordinator"].as_bool(), marked);
    }
}

#[test]
fn a_new_task_is_planned_by_the_person_and_reaches_the_file() {
    let (mut host, dir) = two_spaces();
    let scope = scope("a");
    let reply = host
        .add_task(&host_view(&scope), "r1", "  Fix it ", " soon ")
        .unwrap();
    let added = row(&reply, 1);
    assert_eq!(added["title"], "Fix it");
    assert_eq!(added["note"], "soon");
    assert_eq!(added["status"], "planned");
    assert_eq!(added["setBy"], "person");
    assert_eq!(added["runs"], json!([]));
    assert_eq!(host.tasklists.task("a", 1).unwrap().person_revision, 1);

    assert!(tasks::flush(host.take_task_writes()).is_empty());
    let mut again = Workers::default();
    load(&mut again, dir.path(), "a");
    let stored = again.board(&host_view(&scope), true).unwrap();
    assert_eq!(row(&stored, 1), added);
}

#[test]
fn a_request_id_makes_one_task_and_other_content_is_a_conflict() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    let first = host.add_task(&view, "r1", "Fix it", "note").unwrap();
    let again = host.add_task(&view, "r1", "Fix it ", "note").unwrap();
    assert_eq!(first["added"], again["added"]);
    assert_eq!(host.tasklists.tasks("a").len(), 1);
    for (title, note) in [("Other", "note"), ("Fix it", "other")] {
        assert_eq!(
            host.add_task(&view, "r1", title, note),
            Err("request_conflict".into())
        );
    }
    assert_eq!(
        host.add_task(&view, "r2", "Fix it", "note").unwrap()["added"],
        2
    );
}

#[test]
fn text_outside_the_limits_is_refused_and_adds_nothing() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    let (long_title, long_note) = ("界".repeat(81), "界".repeat(241));
    for (request, title, note) in [
        ("r", "", ""),
        ("r", "   ", ""),
        ("r", long_title.as_str(), ""),
        ("r", "a\nb", ""),
        ("r", "a\u{202e}b", ""),
        ("r", "ok", long_note.as_str()),
        ("r", "ok", "a\u{7}b"),
        ("", "ok", ""),
        ("a b", "ok", ""),
    ] {
        assert_eq!(
            host.add_task(&view, request, title, note),
            Err("invalid_params".into()),
            "{request:?} {title:?} {note:?}"
        );
    }
    assert!(host.tasklists.tasks("a").is_empty());
    let (title, note) = ("界".repeat(80), "界".repeat(240));
    assert!(host.add_task(&view, "r", &title, &note).is_ok());
}

#[test]
fn a_full_queue_refuses_new_tasks_but_still_answers_a_retry() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    for i in 0..MAX_OPEN {
        host.add_task(&view, &format!("r{i}"), "Task", "").unwrap();
    }
    assert_eq!(
        host.add_task(&view, "more", "Task", ""),
        Err("queue_full".into())
    );
    assert_eq!(host.add_task(&view, "r0", "Task", "").unwrap()["added"], 1);
    assert_eq!(host.tasklists.open_count("a"), MAX_OPEN);
}

#[test]
fn an_unreadable_list_is_an_error_and_not_an_empty_board() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = Workers::default();
    // A folder in place of the file cannot be read.
    host.ensure_tasklist("a", dir.path().to_path_buf());
    let scope = scope("a");
    let view = host_view(&scope);
    assert_eq!(host.board(&view, true), Err("unavailable".into()));
    assert_eq!(
        host.add_task(&view, "r", "Task", ""),
        Err("unavailable".into())
    );
}

#[test]
fn only_a_viewer_with_assign_may_add() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    host.tasklists.create("a", "Task", "", 1).unwrap();
    let view = HostView {
        permissions: Permissions::none(),
        ..host_view(&scope)
    };
    let reply = host.board(&view, true).unwrap();
    assert_eq!(reply["canAdd"], false);
    assert_eq!(reply["canSetStatus"], false);
    assert_eq!(reply["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(
        host.add_task(&view, "r", "Task", ""),
        Err("permission denied".into())
    );
    let reply = host.board(&host_view(&scope), false).unwrap();
    assert_eq!(reply["canAdd"], false, "no local folder");
}

fn model(names: [&str; 2]) -> (Workspace, [String; 2]) {
    let mut model = Workspace::new();
    let ids = names.map(|name| {
        let command = WorkspaceCommand::CreateSpace {
            name: name.into(),
            root: Some(ROOT.into()),
            env: WorkspaceEnv::default(),
        };
        model.apply(command, 1.).unwrap();
        model.active_id().unwrap().to_owned()
    });
    (model, ids)
}

fn turn(model: &mut Workspace, id: &str, enabled: bool) -> u64 {
    let find = |model: &Workspace| {
        let space = model.spaces().iter().find(|s| s.meta.id == id).unwrap();
        space.meta.orchestration.unwrap_or_default()
    };
    let now = find(model);
    let command = WorkspaceCommand::SetOrchestration {
        space_id: id.into(),
        enabled,
        expected_revision: now.revision,
        activation_epoch: now.activation_epoch,
    };
    model.apply(command, 2.).unwrap();
    find(model).activation_epoch.into()
}

#[test]
fn an_inactive_space_is_read_and_signals_without_becoming_active() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let (mut model, [inactive, active]) = model(["A", "B"]);
    let epoch = turn(&mut model, &inactive, true);
    let mut host = Workers::default();
    let publish = |host: &mut Workers, model: &Workspace| {
        let synced =
            panel_topic::sync_host(host, model, "boot", Some(&inactive), Some(&path), |_, _| {});
        synced.updates[0].1.clone()
    };
    publish(&mut host, &model);
    let scope = scope(&inactive);
    let view = HostView {
        activation_epoch: epoch,
        ..host_view(&scope)
    };
    let before = publish(&mut host, &model);
    host.add_task(&view, "r", "Task", "").unwrap();
    let after = publish(&mut host, &model).unwrap();
    assert_ne!(before, Some(after.clone()));
    assert_eq!(after["activationEpoch"], json!(epoch));
    assert_eq!(host.board(&view, true).unwrap()["added"], Value::Null);
    assert_eq!(row(&host.board(&view, true).unwrap(), 1)["title"], "Task");
    assert_eq!(model.active_id(), Some(active.as_str()));
}

#[test]
fn a_space_turned_off_or_on_again_refuses_the_old_epoch() {
    let (mut model, [id, _]) = model(["A", "B"]);
    let meta = |model: &Workspace| {
        let spaces = model.spaces().iter();
        spaces.map(|s| s.meta.clone()).find(|m| m.id == id).unwrap()
    };
    let first = turn(&mut model, &id, true);
    turn(&mut model, &id, false);
    let reply = off(&meta(&model));
    assert_eq!(reply["enabled"], false);
    assert_eq!(reply["tasks"], json!([]));
    assert_eq!(
        check_enabled(&meta(&model), first),
        Err("orchestration_disabled".into())
    );
    let second = turn(&mut model, &id, true);
    assert_eq!(
        check_enabled(&meta(&model), first),
        Err("stale_context".into())
    );
    assert_eq!(check_enabled(&meta(&model), second), Ok(()));
}

#[test]
fn a_device_sees_only_granted_spaces_and_none_after_a_revocation() {
    let (model, [granted, other]) = model(["A", "B"]);
    let meta = |id: &str| {
        let spaces = model.spaces().iter();
        spaces.map(|s| s.meta.clone()).find(|m| m.id == id).unwrap()
    };
    let web = WebRemoteState::default();
    let devices = web.devices();
    let spaces = [granted.clone()];
    let (device, _) = devices.add_with_grant_and_spaces("phone", Grant::ALL, spaces.clone().into());
    let grant = |view: bool, assign: bool| {
        let epoch = devices.inventory()[0].grant_epoch;
        let grant = OrchestrationGrant {
            view,
            assign,
            ..Default::default()
        };
        devices
            .set_orchestration_grant(&device.id, epoch, &granted, grant)
            .unwrap();
        AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: "session".into(),
            document_id: "document".into(),
            grant_epoch: devices.inventory()[0].grant_epoch,
            space_ids: spaces.clone().into(),
        }
    };
    let viewer = grant(true, false);
    let rights = browser_rights(&devices, &viewer, &meta(&granted)).unwrap();
    assert!(!rights.allows(Permission::Assign));
    assert!(browser_rights(&devices, &viewer, &meta(&other)).is_err());

    let writer = grant(true, true);
    let rights = browser_rights(&devices, &writer, &meta(&granted)).unwrap();
    assert!(rights.allows(Permission::Assign));
    assert!(
        browser_rights(&devices, &viewer, &meta(&granted)).is_err(),
        "an older grant epoch is over"
    );
    let revoked = grant(false, false);
    for scope in [&writer, &revoked] {
        assert!(browser_rights(&devices, scope, &meta(&granted)).is_err());
    }
}

#[test]
fn concurrent_adds_fill_the_last_place_once() {
    let (mut host, _dir) = two_spaces();
    let (ours, other) = (scope("a"), scope("b"));
    for i in 1..MAX_OPEN {
        host.add_task(&host_view(&ours), &format!("r{i}"), "Task", "")
            .unwrap();
    }
    let host = Mutex::new(host);
    let add = |scope: &SpaceScope, i: usize| {
        let mut host = host.lock().unwrap();
        host.add_task(&host_view(scope), &format!("x{i}"), "Task", "")
    };
    let results: Vec<_> = std::thread::scope(|threads| {
        let (add, ours) = (&add, &ours);
        let all: Vec<_> = (0..8)
            .map(|i| threads.spawn(move || add(ours, i)))
            .collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    let refused: Vec<_> = results.into_iter().filter_map(Result::err).collect();
    assert_eq!(refused, vec!["queue_full"; 7]);
    assert_eq!(host.lock().unwrap().tasklists.open_count("a"), MAX_OPEN);
    assert!(add(&other, 0).is_ok(), "another Space has its own places");
}

/// The person closes it, as an agent may not change this many in a minute.
fn finish(host: &mut Workers, id: u32) {
    let revision = host.tasklists.task("a", id).unwrap().revision;
    let change = Change {
        status: Some(Status::Done),
        ..Default::default()
    };
    host.tasklists
        .update_person("a", id, revision, change, 9)
        .unwrap();
}

/// `count` closed tasks in Space `a`, written like the app does it.
fn closed(host: Workers, count: u32) -> Mutex<Workers> {
    let host = Mutex::new(host);
    for i in 1..=count {
        let mut held = host.lock().unwrap();
        held.tasklists.create("a", &format!("T{i}"), "", 1).unwrap();
        finish(&mut held, i);
    }
    tasks::flush_tasks(&host);
    host
}

#[test]
fn older_closed_tasks_are_read_reopened_and_removed() {
    let (host, dir) = two_spaces();
    let host = closed(host, 55);
    let scope = scope("a");
    let view = host_view(&scope);
    let mut held = host.lock().unwrap();
    let board = held.board(&view, true).unwrap();
    assert_eq!(board["tasks"].as_array().unwrap().len(), 50);
    assert_eq!(board["closedMore"], true);
    let older = held.closed_tasks(&view, None).unwrap();
    let rows = older["closed"].as_array().unwrap();
    let ids: Vec<_> = rows.iter().map(|row| row["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, [5, 4, 3, 2, 1]);
    assert!(older.get("closedNext").is_none());

    // The file and the archive answer the same after a restart.
    let mut fresh = Workers::default();
    load(&mut fresh, dir.path(), "a");
    let fresh = Mutex::new(fresh);
    fresh
        .lock()
        .unwrap()
        .tasklists
        .create("a", "More", "", 2)
        .unwrap();
    tasks::flush_tasks(&fresh);
    let fresh = fresh.into_inner().unwrap();
    assert_eq!(fresh.closed_tasks(&view, None).unwrap(), older);

    let (id, revision) = (2, rows[3]["revision"].as_u64().unwrap());
    held.set_task_status(&view, id, revision, Status::Planned, false, 9, |_| Ok(()))
        .unwrap();
    assert_eq!(held.tasklists.task("a", id).unwrap().title, "T2");
    let left = held.closed_tasks(&view, None).unwrap();
    assert_eq!(left["closed"].as_array().unwrap().len(), 4);

    let preview = held.preview_cleanup(&view, 0).unwrap();
    assert_eq!(preview["count"], 54);
    let (until, digest) = (preview["until"].as_u64().unwrap(), &preview["digest"]);
    held.apply_cleanup(&view, until, digest.as_str().unwrap())
        .unwrap();
    assert_eq!(held.closed_tasks(&view, None).unwrap()["closed"], json!([]));
    let board = held.board(&view, true).unwrap();
    assert_eq!(board["closedMore"], false);
    assert_eq!(board["tasks"].as_array().unwrap().len(), 1);
}

#[test]
fn a_failed_page_keeps_its_tasks_in_the_list() {
    let (host, dir) = two_spaces();
    let path = super::super::super::task_list::tasklist_path(
        &dir.path().join("workspace.json"),
        "a",
        ROOT,
    )
    .unwrap();
    // A file where the folder of the archive belongs.
    let blocked = path.with_extension("closed");
    std::fs::write(&blocked, b"").unwrap();
    let host = closed(host, 55);
    assert_eq!(host.lock().unwrap().tasklists.tasks("a").len(), 55);
    let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(saved["tasks"].as_array().unwrap().len(), 55);
    std::fs::remove_file(&blocked).unwrap();
    host.lock()
        .unwrap()
        .tasklists
        .create("a", "More", "", 2)
        .unwrap();
    tasks::flush_tasks(&host);
    assert_eq!(host.lock().unwrap().tasklists.tasks("a").len(), 51);
}

#[test]
fn a_live_run_keeps_its_closed_task_in_the_list() {
    let (mut host, _dir) = two_spaces();
    host.tasklists.create("a", "Task", "", 1).unwrap();
    host.tasklists
        .start_run("a", Some(1), "run", "Task", false, 1)
        .unwrap();
    set(&mut host, 1, Status::Done, "");
    host.live.insert("run".into(), live("a"));
    let host = Mutex::new(host);
    for i in 2..=60 {
        let mut held = host.lock().unwrap();
        held.tasklists.create("a", "Task", "", 1).unwrap();
        finish(&mut held, i);
    }
    tasks::flush_tasks(&host);
    let host = host.into_inner().unwrap();
    assert_eq!(host.tasklists.run_task("a", "run"), Some(1));
    assert_eq!(host.tasklists.tasks("a").len(), 50);
}

#[test]
fn a_long_list_is_refused_whole_and_read_in_pages() {
    use tasks::page;
    let note = "\"".repeat(240);
    let rows: Vec<Value> = (1..=210)
        .rev()
        .map(|id| json!({"id": id, "note": note}))
        .collect();
    let list = json!({ "tasks": rows });
    let refused = page(list.clone(), &json!({})).unwrap_err();
    assert!(refused.starts_with("list_too_large:"), "{refused}");
    let (mut seen, mut after) = (Vec::new(), json!(0));
    while !after.is_null() {
        let mut answer = page(list.clone(), &json!({ "after": after })).unwrap();
        assert!(answer.to_string().len() < tyller_control_protocol::MAX_MESSAGE_BYTES - 4096);
        let rows = answer["tasks"].as_array().unwrap();
        seen.extend(rows.iter().map(|row| row["id"].as_u64().unwrap()));
        after = answer["nextAfter"].take();
    }
    assert_eq!(seen, (1..=210).collect::<Vec<_>>());
    let short = json!({ "tasks": [{"id": 1}] });
    assert_eq!(page(short.clone(), &Value::Null).unwrap(), short);
}
