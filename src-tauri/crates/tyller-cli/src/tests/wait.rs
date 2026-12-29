use super::*;
use std::cell::{Cell, RefCell};

fn run_named(id: &str, report: &str) -> Value {
    json!([{"runId":id,"name":"w","revision":1,"report":report,"complete":false,"status":"running"}])
}

fn run(report: &str) -> Value {
    run_named("r", report)
}

fn task(status: &str, revision: u64, person_revision: u64) -> Value {
    json!([{"id":3,"title":"Fix","status":status,"revision":revision,"personRevision":person_revision}])
}

fn state(agents: Value, tasks: Value) -> WaitState {
    WaitState { agents, tasks }
}

fn steps(values: Vec<WaitState>) -> impl FnMut() -> Result<WaitState, CliError> {
    let index = RefCell::new(0usize);
    move || {
        let i = *index.borrow();
        *index.borrow_mut() = i + 1;
        Ok(values[i.min(values.len() - 1)].clone())
    }
}

fn done(outcome: WaitOutcome) -> Value {
    match outcome {
        WaitOutcome::Done(value, _) => value,
        WaitOutcome::Stopped(stop) => panic!("wait stopped: {stop:?}"),
    }
}

#[test]
fn wait_returns_on_a_report_on_an_exit_and_at_the_end_of_time() {
    let since = cursor_of(&run("working"), &json!([]));
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            steps(vec![
                state(run("working"), json!([])),
                state(run("finished"), json!([])),
            ]),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(result["agents"][0]["report"], "finished");
    assert_ne!(result["cursor"], json!(since));
    assert_eq!(result["tasks"], json!([]));

    let since = cursor_of(&run("working"), &json!([]));
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            steps(vec![
                state(run("working"), json!([])),
                state(json!([]), json!([])),
            ]),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(
        result["agents"],
        json!([{"runId":"r","name":"w","status":"gone"}]),
        "a run that left the list is named as gone"
    );
    assert_ne!(result["cursor"], json!(since));

    let calls = Cell::new(0);
    let sleeps = Cell::new(0);
    let since = cursor_of(&run("working"), &json!([]));
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            || {
                calls.set(calls.get() + 1);
                Ok(state(run("working"), json!([])))
            },
            |millis| {
                assert_eq!(millis, 1000);
                sleeps.set(sleeps.get() + 1);
                None
            },
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], false);
    assert_eq!(result["cursor"], json!(since));
    assert_eq!(
        result.as_object().unwrap().keys().collect::<Vec<_>>(),
        vec!["changed", "cursor"],
        "a wait with nothing changed carries no agents or tasks"
    );
    assert_eq!((calls.get(), sleeps.get()), (2, 1));

    let mut first = true;
    let result = done(
        wait_loop(
            &json!({"seconds": 1}),
            || {
                let value = if std::mem::replace(&mut first, false) {
                    json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":false,"status":"running"}])
                } else {
                    run("b")
                };
                Ok(state(value, json!([])))
            },
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(result["agents"][0]["report"], "b");
}

#[test]
fn a_first_wait_without_a_cursor_returns_at_once_for_settled_workers_and_always_lists_current_items(
) {
    let task_now = task("in_progress", 2, 0);
    for agents in [
        json!([{"runId":"r","name":"w","revision":1,"report":"done","complete":false,"status":"reported"}]),
        json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":true,"status":"complete"}]),
        json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":false,"status":"ended"}]),
    ] {
        let sleeps = Cell::new(0);
        let result = done(
            wait_loop(
                &json!({"seconds": 50}),
                || Ok(state(agents.clone(), task_now.clone())),
                |_| {
                    sleeps.set(sleeps.get() + 1);
                    None
                },
            )
            .unwrap(),
        );
        assert_eq!(result["changed"], true, "{agents}");
        assert_eq!(result["agents"], agents);
        assert_eq!(result["tasks"][0]["id"], 3);
        assert_eq!(
            sleeps.get(),
            0,
            "a settled worker answers at the first look"
        );
    }

    let calls = Cell::new(0);
    let running = json!([{"runId":"r","name":"w","revision":1,"report":null,"complete":false,"status":"running"}]);
    let result = done(
        wait_loop(
            &json!({"seconds": 1}),
            || {
                calls.set(calls.get() + 1);
                Ok(state(running.clone(), task_now.clone()))
            },
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], false);
    assert_eq!(
        result["agents"], running,
        "a first wait with no cursor never hides current runs"
    );
    assert_eq!(result["tasks"][0]["id"], 3, "nor current tasks");
    assert_eq!(calls.get(), 2);
}

#[test]
fn a_worker_report_returns_its_task_with_the_current_revision() {
    let agents_before = json!([
        {"runId":"r1","name":"backend","revision":1,"report":null,"complete":false,"status":"running"},
        {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
    ]);
    let tasks_before = json!([
        {"id":3,"title":"Backend","status":"in_progress","revision":2,"personRevision":0,"runs":["r1"]},
        {"id":4,"title":"Frontend","status":"in_progress","revision":1,"personRevision":0,"runs":["r2"]}
    ]);
    let since = cursor_of(&agents_before, &tasks_before);
    assert_eq!(since, cursor_of(&agents_before, &json!([])));
    let agents_after = json!([
        {"runId":"r1","name":"backend","revision":2,"report":"finished","complete":false,"status":"reported"},
        {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
    ]);
    let tasks_after = json!([
        {"id":3,"title":"Backend","status":"waiting","revision":3,"personRevision":0,"runs":["r1"]},
        {"id":4,"title":"Frontend","status":"in_progress","revision":1,"personRevision":0,"runs":["r2"]}
    ]);
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            || Ok(state(agents_after.clone(), tasks_after.clone())),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(result["agents"].as_array().unwrap().len(), 1);
    assert_eq!(result["agents"][0]["runId"], "r1");
    let tasks = result["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1, "the report's task comes along: {tasks:?}");
    assert_eq!(tasks[0]["id"], 3);
    assert_eq!(tasks[0]["revision"], 3);
    assert_eq!(tasks[0]["status"], "waiting");
    assert!(
        !result["cursor"].as_str().unwrap().contains("[3,"),
        "the cursor stays as it is"
    );
}

#[test]
fn output_and_silence_do_not_wake_a_wait_but_the_end_does() {
    let run = json!({"runId":"r","name":"w","revision":1,"complete":false,"status":"running"});
    let mut quiet = run.clone();
    quiet["lastOutputAt"] = json!(5);
    quiet["quiet"] = json!(true);
    let at = |runs: Value| Snapshot::of(&runs, &json!([]));
    assert_eq!(at(json!([run])), at(json!([quiet])));
    assert_ne!(at(json!([quiet])), at(json!([])));
}

#[test]
fn a_run_that_left_the_list_is_returned_as_gone_from_the_cursor() {
    let agents_before = json!([
        {"runId":"r1","name":"backend","revision":1,"report":null,"complete":false,"status":"running"},
        {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
    ]);
    let since = cursor_of(&agents_before, &json!([]));
    let agents_after = json!([
        {"runId":"r2","name":"frontend","revision":1,"report":null,"complete":false,"status":"running"}
    ]);
    let tasks_after = json!([
        {"id":3,"title":"Backend","status":"waiting","revision":4,"personRevision":0,"runs":["r1","old-run"]}
    ]);
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            || Ok(state(agents_after.clone(), tasks_after.clone())),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(
        result["agents"],
        json!([{"runId":"r1","name":"backend","status":"gone"}])
    );
    let tasks = result["tasks"].as_array().unwrap();
    assert_eq!(
        tasks.len(),
        1,
        "the gone run's task is returned with its revision: {tasks:?}"
    );
    assert_eq!(tasks[0]["revision"], 4);
}

#[test]
fn wait_wakes_on_a_persons_task_change_and_not_the_coordinators() {
    let since = cursor_of(&json!([]), &task("in_progress", 2, 0));
    assert_eq!(
        since, "[]",
        "a task a person never touched stays out of the cursor"
    );
    // A coordinator update raises revision and changes status, not personRevision.
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            steps(vec![
                state(json!([]), task("done", 3, 0)),
                state(json!([]), task("done", 4, 0)),
            ]),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], false);
    assert!(result.get("tasks").is_none());
    assert!(result.get("agents").is_none());
    assert_eq!(result["cursor"], json!(since));

    // A person's change raises personRevision, so it wakes and returns that task.
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            steps(vec![
                state(json!([]), task("done", 3, 0)),
                state(json!([]), task("canceled", 5, 1)),
            ]),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(result["tasks"][0]["status"], "canceled");
    assert_eq!(result["tasks"][0]["personRevision"], 1);
    assert_ne!(result["cursor"], json!(since));
}

#[test]
fn wait_ignores_coordinator_changes_to_a_task_a_person_already_touched() {
    let changed_by_person = task("in_progress", 4, 1);
    let since = cursor_of(&json!([]), &changed_by_person);
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            steps(vec![
                state(json!([]), changed_by_person),
                state(json!([]), task("done", 9, 1)),
            ]),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(
        result["changed"], false,
        "only personRevision wakes the wait"
    );
    assert_eq!(result["cursor"], json!(since));
    assert!(result.get("tasks").is_none());
}

#[test]
fn wait_accepts_a_cursor_without_tasks_and_ones_holding_untouched_tasks() {
    let old_agents = r#"[["r","w",1,"working",false,"running"]]"#;
    let current = state(run("working"), task("in_progress", 2, 0));
    let result = done(
        wait_loop(
            &json!({"since": old_agents, "seconds": 1}),
            || Ok(current.clone()),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(
        result["changed"], false,
        "an old cursor does not wake for existing tasks"
    );
    assert!(result.get("tasks").is_none());
    let since = result["cursor"].as_str().unwrap().to_string();

    // An earlier cursor carried every task, untouched ones included.
    let old_with_zero = r#"[["r","w",1,"working",false,"running"],[3,0]]"#;
    let result = done(
        wait_loop(
            &json!({"since": old_with_zero, "seconds": 1}),
            || Ok(current.clone()),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(
        result["changed"], false,
        "an old task tuple with personRevision 0 is ignored"
    );

    // A person's change wakes it and the returned cursor carries the task.
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            || Ok(state(run("working"), task("canceled", 5, 1))),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    assert_eq!(result["tasks"][0]["personRevision"], 1);
    assert!(result["cursor"].as_str().unwrap().contains("[3,1]"));
}

#[test]
fn wait_returns_only_the_agents_and_tasks_changed_since_the_cursor() {
    let agents_before = json!([
        {"runId":"a","name":"a","revision":1,"report":"working","complete":false,"status":"running"},
        {"runId":"b","name":"b","revision":1,"report":"working","complete":false,"status":"running"}
    ]);
    let tasks_before = json!([
        {"id":1,"title":"One","status":"in_progress","revision":2,"personRevision":1},
        {"id":2,"title":"Two","status":"planned","revision":1,"personRevision":0}
    ]);
    let since = cursor_of(&agents_before, &tasks_before);
    assert!(since.contains("[1,1]"));
    assert!(
        !since.contains("[2,0]"),
        "an untouched task stays out of the cursor"
    );
    let agents_after = json!([
        {"runId":"a","name":"a","revision":1,"report":"working","complete":false,"status":"running"},
        {"runId":"b","name":"b","revision":2,"report":"finished","complete":true,"status":"done"},
        {"runId":"c","name":"c","revision":1,"report":"working","complete":false,"status":"running"}
    ]);
    let tasks_after = json!([
        {"id":1,"title":"One","status":"done","revision":3,"personRevision":1},
        {"id":2,"title":"Two","status":"needs_you","revision":2,"personRevision":0},
        {"id":3,"title":"Three","status":"canceled","revision":1,"personRevision":1}
    ]);
    let result = done(
        wait_loop(
            &json!({"since": since, "seconds": 1}),
            || Ok(state(agents_after.clone(), tasks_after.clone())),
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], true);
    let agents = result["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 2, "unchanged run a is left out: {agents:?}");
    assert!(agents.iter().all(|run| run["runId"] != "a"));
    assert!(agents
        .iter()
        .any(|run| run["runId"] == "b" && run["report"] == "finished"));
    assert!(agents.iter().any(|run| run["runId"] == "c"));
    let tasks = result["tasks"].as_array().unwrap();
    assert_eq!(
        tasks.len(),
        1,
        "only the person-changed task is returned: {tasks:?}"
    );
    assert_eq!(tasks[0]["id"], 3);
    assert_eq!(tasks[0]["personRevision"], 1);
}

#[test]
fn a_first_wait_without_a_cursor_gives_all_current_items_on_a_change() {
    let before = state(
        json!([
            {"runId":"a","name":"a","revision":1,"report":null,"complete":false,"status":"running"},
            {"runId":"b","name":"b","revision":1,"report":null,"complete":false,"status":"running"}
        ]),
        task("in_progress", 2, 0),
    );
    let after_agents = json!([
        {"runId":"a","name":"a","revision":2,"report":"finished","complete":true,"status":"done"},
        {"runId":"b","name":"b","revision":1,"report":"working","complete":false,"status":"running"}
    ]);
    let after = state(after_agents.clone(), task("in_progress", 2, 0));
    let result =
        done(wait_loop(&json!({"seconds": 1}), steps(vec![before, after]), |_| None).unwrap());
    assert_eq!(result["changed"], true);
    assert_eq!(
        result["agents"], after_agents,
        "without a cursor every current run is shown"
    );
    assert_eq!(
        result["tasks"][0]["id"], 3,
        "without a cursor every listed task is shown"
    );
    let cursor = result["cursor"].as_str().unwrap().to_string();
    assert!(cursor.contains("\"a\""));
    assert!(!cursor.contains("[3,0]"));
}

#[test]
fn a_wait_after_a_new_proposal_holds_although_another_worker_is_complete() {
    let agents = json!([{"runId":"r","name":"w","revision":1,"report":"done","complete":true,"status":"complete"}]);
    let proposed =
        json!([{"id":4,"status":"needs_you","stored":"planned","proposed":true,"runs":[]}]);
    let slept = Cell::new(0);
    let result = done(
        wait_loop(
            &json!({}),
            || Ok(state(agents.clone(), proposed.clone())),
            |millis| {
                slept.set(slept.get() + millis);
                None
            },
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], false);
    assert_eq!(
        slept.get(),
        50_000,
        "the default stays under a 60 second tool limit"
    );
}

#[test]
fn slow_answers_count_as_waiting_time() {
    let calls = Cell::new(0);
    let result = done(
        wait_loop(
            &json!({"since": "[]", "seconds": 1}),
            || {
                calls.set(calls.get() + 1);
                std::thread::sleep(Duration::from_millis(1100));
                Ok(state(json!([]), json!([])))
            },
            |_| None,
        )
        .unwrap(),
    );
    assert_eq!(result["changed"], false);
    assert_eq!(calls.get(), 1);
}

#[test]
fn a_wait_reads_a_list_without_workers_as_empty() {
    let hint = json!({"workers":[],"next":"You have no worker."});
    let state = wait_state(&mut false, |_, _| Ok(hint.clone())).unwrap();
    assert_eq!(state.agents, json!([]));
}

#[test]
fn wait_ends_with_the_error_of_a_refused_agent_list() {
    let error = wait_loop(
        &json!({"since": "c", "seconds": 5}),
        || Err(CliError::new("stale_context", "not a worker", EXIT_REQUEST)),
        |_| None,
    )
    .unwrap_err();
    assert_eq!(error.code, "stale_context");
    for seconds in [0, 601] {
        assert!(wait_loop(
            &json!({"seconds": seconds}),
            || Ok(state(json!([]), json!([]))),
            |_| None
        )
        .is_err());
    }
}

#[test]
fn wait_stops_at_once_when_the_caller_cancels_or_closes() {
    let calls = Cell::new(0);
    let since = cursor_of(&run("working"), &json!([]));
    for stop in [WaitStop::Cancelled, WaitStop::Closed] {
        let outcome = wait_loop(
            &json!({"since": since, "seconds": 50}),
            || {
                calls.set(calls.get() + 1);
                Ok(state(run("working"), json!([])))
            },
            |_| Some(stop),
        )
        .unwrap();
        assert!(matches!(outcome, WaitOutcome::Stopped(value) if value == stop));
    }
    assert_eq!(calls.get(), 2);
}

#[test]
fn a_long_task_list_is_put_together_from_its_pages() {
    let large = || tyller_sdk::Error {
        code: "list_too_large".into(),
        message: "Pass after".into(),
    };
    let mut asked = Vec::new();
    let all = all_tasks(|args| {
        asked.push(args.clone());
        match args["after"].as_u64() {
            None => Err(large()),
            Some(0) => Ok(json!({"tasks": [{"id": 1}, {"id": 4}], "nextAfter": 4})),
            Some(_) => Ok(json!({"tasks": [{"id": 9}]})),
        }
    })
    .unwrap();
    assert_eq!(all, json!({"tasks": [{"id": 1}, {"id": 4}, {"id": 9}]}));
    assert_eq!(asked, [json!({}), json!({"after": 0}), json!({"after": 4})]);

    // A host from before the pages gets the call it knows, once.
    let mut calls = 0;
    let old = all_tasks(|args| {
        calls += 1;
        assert_eq!(args, json!({}));
        Ok(json!({"tasks": []}))
    });
    assert_eq!((old.unwrap(), calls), (json!({"tasks": []}), 1));
    // A page that fails is an error, never a shorter list.
    let failed = all_tasks(|args| match args["after"].as_u64() {
        Some(0) => Ok(json!({"tasks": [{"id": 1}], "nextAfter": 1})),
        _ if args["after"].is_null() => Err(large()),
        _ => Err(tyller_sdk::Error {
            code: "busy".into(),
            message: String::new(),
        }),
    });
    assert_eq!(failed.unwrap_err().code, "busy");
}
