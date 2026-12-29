//! Old finished tasks go: by hand after a preview, and automatically.
use super::*;
use crate::modules::workspace_state::task_list::{days, GRACE_MS, KEEP_MS};

const NOW: u64 = 1_800_000_000_000;

/// Task `id` of Space `a`, closed at `at`.
fn close_at(host: &mut Workers, id: u32, at: u64) {
    let revision = host.tasklists.task("a", id).unwrap().revision;
    let change = Change {
        status: Some(Status::Done),
        ..Default::default()
    };
    host.tasklists
        .update_person("a", id, revision, change, at)
        .unwrap();
}

/// Closed tasks, each with the time it was closed.
fn with_closed(times: &[u64]) -> (Workers, tempfile::TempDir) {
    let (mut host, dir) = two_spaces();
    for at in times {
        let id = host.tasklists.create("a", "Task", "", 1).unwrap().id;
        close_at(&mut host, id, *at);
    }
    (host, dir)
}

fn left(host: &Workers) -> Vec<u32> {
    let mut ids: Vec<_> = host.tasklists.tasks("a").iter().map(|t| t.id).collect();
    ids.sort_unstable();
    ids
}

fn apply(host: &mut Workers, preview: &Value) -> Result<Value, String> {
    let scope = scope("a");
    let digest = preview["digest"].as_str().unwrap();
    host.apply_cleanup(
        &host_view(&scope),
        preview["until"].as_u64().unwrap(),
        digest,
    )
}

#[test]
fn the_first_automatic_cleanup_waits_seven_days_and_is_announced() {
    let (mut host, dir) = with_closed(&[
        NOW - KEEP_MS,
        NOW + GRACE_MS - KEEP_MS,
        NOW + GRACE_MS - KEEP_MS + 1,
    ]);
    host.tasklists.create("a", "Open", "", 1).unwrap();
    let scope = scope("a");
    assert_eq!(host.clean_up("a", NOW), Ok(0));
    let board = host.board(&host_view(&scope), true).unwrap();
    assert_eq!(board["cleanupAt"], json!(NOW + GRACE_MS));
    assert_eq!(host.clean_up("a", NOW + GRACE_MS - 1), Ok(0));
    assert_eq!(left(&host), [1, 2, 3, 4]);

    // A restart does not start the seven days again.
    let host = Mutex::new(host);
    tasks::flush_tasks(&host);
    let mut fresh = Workers::default();
    load(&mut fresh, dir.path(), "a");
    assert_eq!(fresh.clean_up("a", NOW + GRACE_MS), Ok(2));
    assert_eq!(left(&fresh), [3, 4], "exactly 90 days is old, less is not");
    let board = fresh.board(&host_view(&scope), true).unwrap();
    assert_eq!(
        (&board["cleanupAt"], &board["cleaned"]),
        (&Value::Null, &json!(1))
    );
    assert_eq!(fresh.clean_up("a", NOW + GRACE_MS + 1), Ok(1));
    assert_eq!(left(&fresh), [4], "open tasks stay for ever");
}

#[test]
fn a_space_without_old_tasks_announces_nothing() {
    let (mut host, _dir) = with_closed(&[NOW]);
    assert_eq!(host.clean_up("a", NOW), Ok(0));
    assert_eq!(host.clean_up("b", NOW), Ok(0));
    for space in ["a", "b"] {
        assert_eq!(host.tasklists.cleanup_state(space), (None, 0));
    }
    assert_eq!(
        host.tasklists.auto_cleanup("a", NOW),
        (true, Some(NOW + GRACE_MS))
    );
    assert_eq!(
        host.tasklists.auto_cleanup("b", NOW),
        (true, None),
        "nothing is written"
    );
}

#[test]
fn a_space_can_turn_it_off_and_gets_seven_days_again_when_on() {
    let (mut host, dir) = with_closed(&[1]);
    let scope = scope("a");
    let view = host_view(&scope);
    host.clean_up("a", NOW).unwrap();
    assert_eq!(
        host.set_cleanup(&view, false).unwrap(),
        json!({"auto": false})
    );
    assert_eq!(host.tasklists.cleanup_state("a").0, None);
    let host = Mutex::new(host);
    tasks::flush_tasks(&host);
    let mut host = Workers::default();
    load(&mut host, dir.path(), "a");
    assert_eq!(host.clean_up("a", NOW + 10 * KEEP_MS), Ok(0));
    assert_eq!(left(&host), [1]);

    let before = clock();
    let on = host.set_cleanup(&view, true).unwrap();
    let from = on["autoFrom"].as_u64().unwrap();
    assert!(from >= before + GRACE_MS);
    assert_eq!(host.tasklists.cleanup_state("a").0, Some(from));
    // On already: the time does not move.
    assert_eq!(
        host.set_cleanup(&view, true).unwrap()["autoFrom"],
        json!(from)
    );
    assert_eq!(host.clean_up("a", from - 1), Ok(0));
    assert_eq!(host.clean_up("a", from), Ok(1));
}

#[test]
fn a_cleanup_by_hand_removes_what_the_preview_counted_or_nothing() {
    let now = clock();
    let (mut host, _dir) = with_closed(&[1, now - days(31), now - days(29), now]);
    let scope = scope("a");
    let view = host_view(&scope);
    let count =
        |host: &mut Workers, age| host.preview_cleanup(&view, age).unwrap()["count"].clone();
    assert_eq!(
        [90, 30, 7, 0].map(|age| count(&mut host, age)),
        [1, 2, 3, 4]
    );

    let preview = host.preview_cleanup(&view, 30).unwrap();
    let until = preview["until"].as_u64();
    let export = host.export_tasks(&view, None, until).unwrap();
    let ids: Vec<_> = export["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["id"])
        .collect();
    assert_eq!(ids, [2, 1], "the export has the same selection");

    // One is reopened after the preview.
    host.set_task_status(&view, 1, 2, Status::Planned, false, 9, |_| Ok(()))
        .unwrap();
    let refused = apply(&mut host, &preview).unwrap_err();
    assert!(
        refused.starts_with("The tasks changed meanwhile."),
        "{refused}"
    );
    assert_eq!(left(&host), [1, 2, 3, 4]);
    let preview = host.preview_cleanup(&view, 30).unwrap();
    assert_eq!(apply(&mut host, &preview).unwrap(), json!({"removed": 1}));
    assert_eq!(left(&host), [1, 3, 4]);
    // The answer was lost and the person tries again.
    assert!(apply(&mut host, &preview).is_err());
    assert_eq!(left(&host), [1, 3, 4]);
}

#[test]
fn removed_tasks_stay_away_after_a_restart_and_their_runs_are_kept() {
    let (mut host, dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    host.tasklists.create("a", "Task", "", 1).unwrap();
    host.tasklists
        .start_run("a", Some(1), "run", "Task", false, 1)
        .unwrap();
    host.live.insert("run".into(), live("a"));
    close_at(&mut host, 1, 2);
    assert_eq!(
        host.preview_cleanup(&view, 0).unwrap()["count"],
        0,
        "its worker runs"
    );
    let run = host.live.remove("run").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("run", &run, "done", 3));
    for id in 2..=60 {
        host.tasklists.create("a", "Task", "", 1).unwrap();
        close_at(&mut host, id, 2);
    }
    let host = Mutex::new(host);
    tasks::flush_tasks(&host);
    let mut held = host.lock().unwrap();
    assert!(held.tasklists.has_older("a"));
    let preview = held.preview_cleanup(&view, 0).unwrap();
    assert_eq!(apply(&mut held, &preview).unwrap(), json!({"removed": 60}));
    assert!(!held.tasklists.has_older("a"));
    drop(held);
    tasks::flush_tasks(&host);

    let mut fresh = Workers::default();
    load(&mut fresh, dir.path(), "a");
    assert!(left(&fresh).is_empty());
    assert_eq!(fresh.tasks.finished("a").len(), 1);
    assert_eq!(fresh.tasklists.create("a", "Next", "", 1).unwrap().id, 61);
}

#[test]
fn a_damaged_page_removes_nothing_and_says_so() {
    let (host, dir) = two_spaces();
    let mut host = closed(host, 60).into_inner().unwrap();
    let mut folder = dir.path().read_dir().unwrap().flatten().map(|e| e.path());
    let folder = folder.find(|p| p.extension().is_some_and(|e| e == "closed"));
    std::fs::write(folder.unwrap().join("0.json"), b"{").unwrap();
    let scope = scope("a");
    let refused = host.preview_cleanup(&host_view(&scope), 0);
    assert_eq!(refused.unwrap_err(), "unavailable");
    host.clean_up("a", NOW).unwrap_err();
    host.clean_up("a", NOW + KEEP_MS).unwrap_err();
    assert_eq!(left(&host).len(), 50);
}

#[test]
fn only_assign_may_clean_up_as_it_was_for_clear() {
    let (mut host, _dir) = with_closed(&[1]);
    let scope = scope("a");
    let view = HostView {
        permissions: Permissions::none().allow(Permission::Stop),
        ..host_view(&scope)
    };
    let preview = host.preview_cleanup(&host_view(&scope), 0).unwrap();
    let digest = preview["digest"].as_str().unwrap();
    let until = preview["until"].as_u64().unwrap();
    for refused in [
        host.preview_cleanup(&view, 0),
        host.apply_cleanup(&view, until, digest),
        host.set_cleanup(&view, false),
    ] {
        assert_eq!(refused.unwrap_err(), "permission denied");
    }
    assert_eq!(left(&host), [1]);
}

#[test]
fn the_daily_cleanup_visits_only_spaces_with_orchestration_on() {
    use super::super::super::retention::clean_space;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let (mut model, [on, off]) = model(["On", "Off"]);
    turn(&mut model, &on, true);
    let mut host = Workers::default();
    for space in [&on, &off] {
        load(&mut host, dir.path(), space);
        let id = host.tasklists.create(space, "Old", "", 1).unwrap().id;
        let change = Change {
            status: Some(Status::Canceled),
            ..Default::default()
        };
        host.tasklists
            .update_person(space, id, 1, change, 1)
            .unwrap();
        for now in [NOW, NOW + GRACE_MS] {
            clean_space(&mut host, &model, &path, space, now).unwrap();
        }
    }
    assert!(host.tasklists.tasks(&on).is_empty());
    assert_eq!(host.tasklists.tasks(&off).len(), 1);
    assert_eq!(clean_space(&mut host, &model, &path, "gone", NOW), Ok(0));
}
