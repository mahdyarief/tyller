use super::*;

#[test]
fn count_assignments_not_cards_or_idle_terminals() {
    let (mut host, _dir) = started();
    host.tasklists
        .start_run("a", Some(1), "new", "Task", false, 3)
        .unwrap();
    let mut newer = live("a");
    newer.name = "New".into();
    host.live.insert("new".into(), newer);
    let count = |host: &Workers| {
        let reply = board(host);
        let item = row(&reply, 1);
        assert_eq!(item["agent"]["name"], "New");
        (item["activeRuns"].clone(), item["run"]["active"].clone())
    };
    assert_eq!(count(&host), (json!(2), json!(true)));
    let latest = host.live.remove("new").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("new", &latest, "done", 5));
    assert_eq!(count(&host), (json!(1), json!(false)));
    let older = host.live.remove("run").unwrap();
    host.tasks
        .finish("a", tasks::Task::finished("run", &older, "done", 6));
    assert_eq!(count(&host), (json!(0), json!(false)));
    assert_eq!(row(&board(&host), 1)["run"]["endedAt"], 5);
}

#[test]
fn exclude_free_complete_missing_and_out_of_scope_workers() {
    let (mut host, _dir) = started();
    let count = |host: &Workers| row(&board(host), 1)["activeRuns"].clone();
    host.live
        .get_mut("run")
        .unwrap()
        .set_report_state("done", None, Some("done"));
    assert!(host.live["run"].is_free());
    assert_eq!(row(&board(&host), 1)["run"]["active"], false);
    assert_eq!(count(&host), 0);
    for worker in [
        Live {
            complete: true,
            manual: true,
            ..live("a")
        },
        Live {
            taken_over: true,
            ..live("a")
        },
        Live {
            hidden: true,
            ..live("a")
        },
        Live {
            epoch: 4,
            ..live("a")
        },
        Live {
            manual: true,
            ..live("a")
        },
        Live {
            report_state: Some("failed".into()),
            ..live("a")
        },
        live("b"),
    ] {
        host.live.insert("run".into(), worker);
        assert_eq!(count(&host), 0);
    }
    host.live.insert("run".into(), live("a"));
    host.live.get_mut("run").unwrap().talk.end();
    assert_eq!(count(&host), 0);
    host.live.clear();
    assert_eq!(count(&host), 0);
}

#[test]
fn keep_questions_and_progress_within_the_viewed_space() {
    let (mut host, _dir) = started();
    host.live
        .get_mut("run")
        .unwrap()
        .set_report_state("question", None, Some("question"));
    host.tasklists
        .start_run("a", Some(1), "more", "Task", false, 3)
        .unwrap();
    let mut more = live("a");
    more.set_report("working", None);
    host.live.insert("more".into(), more);
    host.tasklists
        .start_run("b", None, "elsewhere", "Elsewhere", false, 4)
        .unwrap();
    host.live.insert("elsewhere".into(), live("b"));
    for (space, total) in [("a", 2), ("b", 1)] {
        let scope = scope(space);
        let viewer = HostView {
            permissions: Permissions::none(),
            ..host_view(&scope)
        };
        let reply = host.board(&viewer, true).unwrap();
        assert_eq!(row(&reply, 1)["activeRuns"], total);
        assert_eq!(reply["canAdd"], false);
        assert_eq!(reply["canSetStatus"], false);
    }
    host.live.get_mut("run").unwrap().complete = true;
    assert_eq!(row(&board(&host), 1)["activeRuns"], 1);
    assert_eq!(row(&board(&host), 1)["run"]["active"], true);
}

#[test]
fn one_run_referenced_by_two_tasks_counts_once() {
    let (mut host, _dir) = started();
    host.tasklists
        .start_run("a", None, "run", "Another", false, 3)
        .unwrap();
    let reply = board(&host);
    let rows = reply["tasks"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().filter(|t| t["activeRuns"] == 1).count(), 1);
    assert_eq!(
        rows.iter().filter(|t| t["run"]["active"] == true).count(),
        1
    );
}
