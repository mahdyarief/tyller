//! Tasks to a file and back.
use super::*;
use crate::modules::workspace_state::task_list::MAX_CLOSED;
use crate::modules::workspace_state::worker_request::ImportRow;

fn rows(rows: &[(&str, &str)]) -> Vec<ImportRow> {
    rows.iter()
        .map(|(title, note)| ImportRow {
            title: (*title).into(),
            note: (*note).into(),
        })
        .collect()
}

fn exported(host: &Workers, view: &HostView) -> Vec<Value> {
    let (mut all, mut before) = (Vec::new(), None);
    loop {
        let page = host.export_tasks(view, before, None).unwrap();
        all.extend(page["tasks"].as_array().unwrap().clone());
        let Some(next) = page["next"].as_u64() else {
            return all;
        };
        before = Some(next as u32);
    }
}

#[test]
fn an_export_has_every_task_once_from_the_list_and_the_archive() {
    let (host, dir) = two_spaces();
    let host = closed(host, 730).into_inner().unwrap();
    let scope = scope("a");
    let view = host_view(&scope);
    let mut host = host;
    host.add_task(&view, "r", "Open", "With a note").unwrap();
    assert_eq!(host.tasklists.tasks("a").len(), MAX_CLOSED + 1);
    let all = exported(&host, &view);
    let ids: Vec<_> = all.iter().map(|row| row["id"].as_u64().unwrap()).collect();
    assert_eq!(ids, (1..=731).rev().collect::<Vec<_>>());
    let fields: Vec<_> = all[0].as_object().unwrap().keys().cloned().collect();
    assert_eq!(
        fields,
        [
            "createdAt",
            "id",
            "links",
            "note",
            "status",
            "title",
            "updatedAt"
        ],
        "no runs, reports or chat leave"
    );
    assert_eq!(
        (&all[0]["note"], &all[1]["status"]),
        (&json!("With a note"), &json!("done"))
    );

    // A damaged page is an error, never a file with tasks missing.
    let page = dir
        .path()
        .read_dir()
        .unwrap()
        .flatten()
        .find(|entry| entry.path().extension().is_some_and(|e| e == "closed"));
    std::fs::write(page.unwrap().path().join("0.json"), b"{").unwrap();
    let last = host.export_tasks(&view, Some(200), None);
    assert_eq!(last.unwrap_err(), "unavailable");
}

#[test]
fn a_preview_changes_nothing_and_the_import_adds_what_it_said() {
    let (host, _dir) = two_spaces();
    // Number 1 is in the archive.
    let mut host = closed(host, 60).into_inner().unwrap();
    let scope = scope("a");
    let view = host_view(&scope);
    let long = "n".repeat(241);
    let given = rows(&[
        ("T1", ""),
        (" New ", "=1+1"),
        ("New", "=1+1"),
        ("", "No title"),
        ("Two\nlines", ""),
        ("Fine", &long),
        ("New", "Another note"),
    ]);
    let preview = host.import_tasks(&view, &given, false).unwrap();
    assert_eq!(
        preview,
        json!({"count": 2, "duplicates": 2, "room": 200, "invalid": [
            {"index": 3, "field": "title"},
            {"index": 4, "field": "title"},
            {"index": 5, "field": "note"},
        ]})
    );
    assert_eq!(host.tasklists.open_count("a"), 0);
    assert_eq!(host.import_tasks(&view, &given, true).unwrap(), preview);
    let added = |id| {
        let task = host.tasklists.task("a", id).unwrap();
        (
            task.title.as_str(),
            task.note.as_str(),
            task.status,
            task.set_by,
        )
    };
    assert_eq!(added(61), ("New", "=1+1", Status::Planned, SetBy::Person));
    assert_eq!(added(62).1, "Another note");
    assert!(host.tasklists.tasks("b").is_empty());
    assert!(
        host.live.is_empty() && host.tickets.is_empty(),
        "nothing starts"
    );

    // The answer was lost and the person tries again.
    let again = host.import_tasks(&view, &given, true).unwrap();
    assert_eq!(
        (&again["count"], &again["duplicates"]),
        (&json!(0), &json!(4))
    );
    assert_eq!(host.tasklists.open_count("a"), 2);
}

#[test]
fn an_import_that_does_not_fit_or_is_not_saved_adds_nothing() {
    let (mut host, dir) = two_spaces();
    let scope = scope("a");
    let view = host_view(&scope);
    for id in 0..MAX_OPEN - 1 {
        host.tasklists
            .create("a", &format!("Old {id}"), "", 1)
            .unwrap();
    }
    let two = rows(&[("One", ""), ("Two", "")]);
    let preview = host.import_tasks(&view, &two, false).unwrap();
    assert_eq!(
        (&preview["count"], &preview["room"]),
        (&json!(2), &json!(1))
    );
    assert_eq!(
        host.import_tasks(&view, &two, true).unwrap_err(),
        "queue_full"
    );
    assert_eq!(host.tasklists.open_count("a"), MAX_OPEN - 1);
    host.import_tasks(&view, &two[..1], true).unwrap();
    assert_eq!(host.tasklists.open_count("a"), MAX_OPEN);

    let b = super::scope("b");
    let gone = dir.path().to_path_buf();
    drop(dir);
    assert!(!gone.exists());
    let failed = host.import_tasks(&host_view(&b), &two, true).unwrap_err();
    assert!(failed.starts_with("Could not save the tasks."), "{failed}");
    assert!(host.tasklists.tasks("b").is_empty());
}

#[test]
fn an_import_needs_assign_and_an_export_only_reads() {
    let (mut host, _dir) = two_spaces();
    let scope = scope("a");
    let view = HostView {
        permissions: Permissions::none(),
        ..host_view(&scope)
    };
    assert_eq!(
        host.export_tasks(&view, None, None).unwrap()["tasks"],
        json!([])
    );
    for apply in [false, true] {
        let refused = host.import_tasks(&view, &rows(&[("One", "")]), apply);
        assert_eq!(refused.unwrap_err(), "permission denied");
    }
    let many: Vec<_> = (0..=super::super::transfer::MAX_ROWS)
        .map(|_| ImportRow {
            title: "T".into(),
            note: String::new(),
        })
        .collect();
    assert!(host.import_tasks(&host_view(&scope), &many, false).is_err());
}

#[test]
fn links_and_the_branch_survive_the_archive_and_the_links_the_export() {
    let (mut host, dir) = two_spaces();
    host.tasklists.create("a", "T1", "", 1).unwrap();
    let found = ["https://github.com/o/r/commit/983618b".to_owned()];
    assert!(host.tasklists.found_commits("a", 1, "work", &found, 9));
    finish(&mut host, 1);
    for id in 2..=60 {
        host.tasklists.create("a", "Task", "", 1).unwrap();
        finish(&mut host, id);
    }
    let host = Mutex::new(host);
    tasks::flush_tasks(&host);
    // The list leaves out what is in a page from its next change on.
    host.lock()
        .unwrap()
        .tasklists
        .create("a", "More", "", 1)
        .unwrap();
    tasks::flush_tasks(&host);
    let mut host = Workers::default();
    load(&mut host, dir.path(), "a");
    let scope = scope("a");
    let view = host_view(&scope);
    assert!(
        host.tasklists.task("a", 1).is_none(),
        "it is in the archive"
    );
    let older = host.closed_tasks(&view, None).unwrap();
    let last = older["closed"].as_array().unwrap().last().unwrap();
    assert_eq!(
        (&last["links"], &last["branch"]),
        (&json!(found), &json!("work"))
    );
    assert_eq!(
        exported(&host, &view).last().unwrap()["links"],
        json!(found)
    );
}
