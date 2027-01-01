use super::*;
use crate::modules::workspace_state::task_list;
use crate::modules::workspace_state::task_list::flow::{self, Flow, JobState, Kind, Phase};

fn split() -> Workers {
    let mut host = host();
    let part = add(&mut host, "Rows", Some(1));
    run(&mut host, part, "rows");
    host.tasklists.edit(SPACE, |list| {
        list.tasks[0].flow = Some(Flow::new(Kind::Fix));
        flow::begin(list, 1, "lead", "lead", Some(Phase::Execute));
        flow::begin(list, part, "rows", "rows", None);
    });
    host
}

fn accept(host: &mut Workers, name: &str, revision: u32) -> Result<Value, String> {
    accept_from(host, None, name, revision)
}

fn accept_from(
    host: &mut Workers,
    by: Option<&str>,
    name: &str,
    revision: u32,
) -> Result<Value, String> {
    let item = public_run(name, &host.live[name], &Settings::default());
    let args = json!({"name":name,"revision":revision});
    let fake = crate::modules::github::checks::tests::Fake::default();
    check_from(host, by, &item, &args, &fake)
}

fn check_from(
    host: &mut Workers,
    by: Option<&str>,
    item: &Value,
    args: &Value,
    fake: &crate::modules::github::checks::tests::Fake,
) -> Result<Value, String> {
    let mut model = Workspace::new();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "Test".into(),
                root: Some("/work".into()),
                env: WorkspaceEnv::Local,
            },
            1.0,
        )
        .unwrap();
    let mut meta = model.spaces()[0].meta.clone();
    meta.id = SPACE.to_owned();
    let team = team(2);
    let at = evidence::pulls::At::fixture(Path::new("child-completion"), &meta, &team);
    evidence::pulls::checked(
        (),
        |gate, _| {
            dispatch::complete(
                by,
                item,
                args,
                (&at, gate),
                &mut host.live,
                &mut host.tasks,
                &mut host.tasklists,
            )
        },
        |request| crate::modules::github::checks::tests::read(fake, request, None),
        |_| Ok(()),
        |_| {},
    )
}

fn job(host: &Workers) -> JobState {
    let flow = host
        .tasklists
        .task(SPACE, 1)
        .unwrap()
        .flow
        .as_ref()
        .unwrap();
    let job = &flow.jobs[1];
    assert_eq!(job.run, "rows");
    job.state
}

fn refused(host: &mut Workers, name: &str, revision: u32) -> String {
    let before = host.tasklists.tasks(SPACE).to_vec();
    let free = host.live[name].is_free();
    let updated = host.live[name].updated_at;
    let reserved = taken(&host.live, &before, None);
    let mut terminal = String::new();
    for by in [None, Some("lead")] {
        let result = accept_from(host, by, name, revision);
        assert_eq!(host.tasklists.tasks(SPACE), before, "{result:?}");
        assert!(!host.live[name].complete, "{result:?}");
        assert_eq!(host.live[name].is_free(), free);
        assert_eq!(host.live[name].updated_at, updated);
        assert_eq!(taken(&host.live, &before, None), reserved);
        let reason = code(result);
        if by.is_none() {
            terminal = reason;
        } else if !reserved.is_empty() {
            assert_eq!(reason, terminal);
        }
    }
    terminal
}

#[test]
fn progress_does_not_close_a_part_or_block_its_final_report() {
    let mut host = split();
    report(&mut host, "rows", "progress", "Testing");
    refused(&mut host, "rows", 1);
    assert_eq!(job(&host), JobState::Open);
    assert!(check_done(host.tasklists.tasks(SPACE), Some(1)).is_err());
    report(&mut host, "rows", "done", "Twelve rows");
    refused(&mut host, "rows", 1);
    assert_eq!(accept(&mut host, "rows", 2).unwrap()["status"], "complete");
    assert!(host.live["rows"].complete);
    assert_eq!(host.tasklists.task(SPACE, 2).unwrap().status, Status::Done);
    assert_eq!(job(&host), JobState::Done);
    assert_eq!(check_done(host.tasklists.tasks(SPACE), Some(1)), Ok(()));
    report(&mut host, "lead", "done", "Rows verified");
    let parent = host.tasklists.task(SPACE, 1).unwrap();
    assert_eq!(parent.status, Status::Waiting);
    assert_eq!(
        parent.flow.as_ref().unwrap().progress().1,
        Some(Phase::Test)
    );
}

#[test]
fn failed_is_not_a_successful_completion() {
    let mut host = split();
    report(&mut host, "rows", "failed", "No access");
    refused(&mut host, "rows", 1);
    assert_eq!(job(&host), JobState::Ended);
}

#[test]
fn rejected_card_update_can_be_retried() {
    let mut host = split();
    run(&mut host, 2, "second");
    host.tasklists
        .edit(SPACE, |list| flow::begin(list, 2, "second", "second", None));
    report(&mut host, "second", "done", "Ready");
    assert_eq!(refused(&mut host, "second", 1), "worker_running");
    report(&mut host, "rows", "done", "Also ready");
    refused(&mut host, "rows", 2);
    accept(&mut host, "second", 1).unwrap();
    assert_eq!(host.tasklists.task(SPACE, 2).unwrap().status, Status::Done);
}

#[test]
fn a_question_is_not_a_result_even_after_the_reply() {
    let mut host = split();
    report(&mut host, "rows", "question", "How many?");
    refused(&mut host, "rows", 1);
    report_answer(&mut host);
    refused(&mut host, "rows", 1);
    report(&mut host, "rows", "done", "Twelve");
    accept(&mut host, "rows", 2).unwrap();
    assert_eq!(job(&host), JobState::Done);
}

#[test]
fn a_previous_attempt_cannot_close_the_replacement() {
    let mut host = split();
    report(&mut host, "rows", "done", "First");
    run(&mut host, 2, "replacement");
    host.tasklists.edit(SPACE, |list| {
        flow::begin(list, 2, "replacement", "replacement", None)
    });
    report(&mut host, "replacement", "done", "New result");
    refused(&mut host, "rows", 1);
    refused(&mut host, "replacement", 1);
    accept(&mut host, "replacement", 2).unwrap();
    assert_eq!(
        host.tasklists.task(SPACE, 2).unwrap().last_report(),
        Some("New result")
    );
}

#[test]
fn the_owner_can_cancel_without_accepting_a_report() {
    let mut host = split();
    report(&mut host, "rows", "done", "Twelve");
    let rev = revision(&host.tasklists, 2);
    host.tasklists
        .update_person(SPACE, 2, rev, change(Status::Canceled), 9)
        .unwrap();
    refused(&mut host, "rows", 1);
    assert_eq!(
        host.tasklists.task(SPACE, 2).unwrap().status,
        Status::Canceled
    );
}

#[test]
fn completion_requires_the_current_leader_and_a_final_report() {
    let mut host = split();
    report(&mut host, "rows", "progress", "Checking");
    assert!(accept_from(&mut host, Some("lead"), "rows", 1).is_err());
    assert_eq!(job(&host), JobState::Open);
    assert!(!host.live["rows"].complete);
    assert!(!host.live["rows"].is_free());

    let raw = json!({"message":"Twelve","state":"done","verified":"Read CSV","files":"rows.rs"});
    let checked = delegation::report::whole("task_report", &raw).unwrap();
    let text = checked["message"].as_str().unwrap();
    report(&mut host, "rows", "done", text);
    let before = host.tasklists.tasks(SPACE).to_vec();
    report(&mut host, "rows", "done", text);
    assert_eq!(host.tasklists.tasks(SPACE), before);
    assert_eq!(host.report_seq, 2);
    assert_eq!(inbox(&host, "lead").len(), 1);
    assert_eq!(job(&host), JobState::Done);
    assert_eq!(
        host.tasklists.task(SPACE, 2).unwrap().status,
        Status::Waiting
    );

    run(&mut host, 1, "next");
    let accepted = |host: &mut Workers, lead| accept_from(host, Some(lead), "rows", 2);
    assert_eq!(code(accepted(&mut host, "lead")), "not_your_part");
    assert!(!host.live["rows"].complete);
    accepted(&mut host, "next").unwrap();
    let after = host.tasklists.tasks(SPACE).to_vec();
    assert!(accepted(&mut host, "next").is_err());
    assert!(accept(&mut host, "rows", 2).is_err());
    assert_eq!(host.tasklists.tasks(SPACE), after);
    let child = host.tasklists.task(SPACE, 2).unwrap();
    assert_eq!(child.last_report(), Some(text));
    assert_eq!(
        child
            .history
            .iter()
            .filter(|e| e.status == Some(Status::Done))
            .count(),
        1
    );
}

#[test]
fn an_owner_question_blocks_acceptance_but_preserves_the_report() {
    let mut host = split();
    report(&mut host, "rows", "done", "Twelve");
    let ask = json!({"task":2,"context":"Rows","question":"Format?","choices":["CSV","PDF"]});
    let worker = host.tasklists.worker(SPACE, 2, &host.live);
    let question = host.tasklists.ask_owner(SPACE, &ask, worker, 4).unwrap();
    assert_eq!(refused(&mut host, "rows", 1), "owner_answer_pending");
    host.tasklists.edit(SPACE, |list| {
        task_list::answer(list, 2, question.revision, "CSV", false, 5).unwrap();
    });
    accept(&mut host, "rows", 1).unwrap();
    assert_eq!(
        host.tasklists.task(SPACE, 2).unwrap().last_report(),
        Some("Twelve")
    );
}

#[test]
fn restart_keeps_the_actual_child_result_and_settles_only_lost_jobs() {
    for done in [false, true] {
        let mut host = split();
        report(&mut host, "rows", "progress", "Checking");
        refused(&mut host, "rows", 1);
        if done {
            report(&mut host, "rows", "done", "Twelve");
            accept(&mut host, "rows", 2).unwrap();
        }
        let bytes = task_list::encode_list(host.tasklists.list(SPACE).unwrap()).unwrap();
        let mut recovered: task_list::TaskList = serde_json::from_slice(&bytes).unwrap();
        task_list::after_restart(&mut recovered, &[], false, 100);
        let parent = recovered.task(1).unwrap();
        let child = recovered.task(2).unwrap();
        let jobs = &parent.flow.as_ref().unwrap().jobs;
        assert_eq!(jobs[0].state, JobState::Ended);
        assert!(!parent.status.is_closed());
        assert_eq!(
            jobs[1].state,
            if done {
                JobState::Done
            } else {
                JobState::Ended
            }
        );
        assert_eq!(child.status == Status::Done, done);
        assert_eq!(child.last_report(), done.then_some("Twelve"));
        assert_eq!(check_done(&recovered.tasks, Some(1)).is_ok(), done);
        assert_eq!(task_list::after_restart(&mut recovered, &[], false, 101), 0);
    }
}

#[test]
fn a_failed_phase_needs_a_fresh_attempt_or_an_explicit_decision() {
    let mut host = split();
    report(&mut host, "rows", "failed", "No access");
    report(&mut host, "rows", "done", "Late result");
    assert_eq!(refused(&mut host, "rows", 2), "phase_open");
    assert_eq!(job(&host), JobState::Ended);
    run(&mut host, 2, "retry");
    host.tasklists
        .edit(SPACE, |list| flow::begin(list, 2, "retry", "retry", None));
    report(&mut host, "retry", "done", "Fixed");
    accept_from(&mut host, Some("lead"), "retry", 3).unwrap();
    assert_eq!(job(&host), JobState::Ended);
    let parent = host
        .tasklists
        .task(SPACE, 1)
        .unwrap()
        .flow
        .as_ref()
        .unwrap();
    assert_eq!(parent.jobs[2].state, JobState::Done);
    assert_eq!(host.tasklists.task(SPACE, 2).unwrap().status, Status::Done);
}

#[test]
fn a_live_question_supersedes_a_saved_result_until_another_final_report() {
    let mut host = split();
    report(&mut host, "rows", "done", "Draft");
    report(
        &mut host,
        "rows",
        "question",
        "Should I include the header?",
    );
    let worker = host.tasklists.worker(SPACE, 2, &host.live);
    assert!(worker.running && !worker.reported_done);
    refused(&mut host, "rows", 2);
    report_answer(&mut host);
    refused(&mut host, "rows", 2);
    report(&mut host, "rows", "done", "With header");
    accept_from(&mut host, Some("lead"), "rows", 3).unwrap();
    let child = host.tasklists.task(SPACE, 2).unwrap();
    assert_eq!(child.last_report(), Some("With header"));
    assert_eq!(child.status, Status::Done);
}

#[test]
fn progress_keeps_the_slot_and_a_missing_card_cannot_return_success() {
    let mut host = split();
    for name in ["one", "two"] {
        let id = add(&mut host, name, None);
        run(&mut host, id, name);
    }
    report(&mut host, "rows", "progress", "Testing");
    assert!(allow::at_capacity(&host.live, SPACE, 5));
    refused(&mut host, "rows", 1);
    assert!(allow::at_capacity(&host.live, SPACE, 5));
    assert!(!host.live["rows"].is_free());
    report(&mut host, "rows", "done", "Twelve");
    host.tasklists.forget(SPACE);
    assert_eq!(refused(&mut host, "rows", 2), "not_found");
    assert!(allow::at_capacity(&host.live, SPACE, 5));
}

#[test]
fn results_first_final_is_delivered_once_from_the_initial_revision() {
    let mut host = split();
    host.live.get_mut("rows").unwrap().task_revision = 1;
    assert_eq!(host.report_seq, 0);
    for _ in 0..2 {
        report(&mut host, "rows", "done", "Twelve");
        assert_eq!(inbox(&host, "lead").len(), 1);
    }
    assert_eq!(host.report_seq, 2);
    assert_eq!(job(&host), JobState::Done);
    refused(&mut host, "rows", 1);
    accept_from(&mut host, Some("lead"), "rows", 2).unwrap();
}

#[test]
fn a_leader_and_terminal_wait_for_the_same_required_pulls() {
    use crate::modules::github::{checks::tests::Fake, GithubState};
    let mut host = split();
    report(&mut host, "rows", "done", "Twelve rows");
    host.tasklists.edit(SPACE, |list| {
        list.tasks[1].links = vec!["#12".into(), "#13".into()]
    });
    let item = public_run("rows", &host.live["rows"], &Settings::default());
    let args = json!({"name":"rows","revision":1});
    let fake = Fake::default();
    for by in [None, Some("lead")] {
        let problem = check_from(&mut host, by, &item, &args, &fake).unwrap_err();
        assert!(problem.starts_with("task_held: pull request #12"));
        assert!(!host.live["rows"].complete);
        assert_eq!(
            host.tasklists.task(SPACE, 2).unwrap().status,
            Status::Waiting
        );
    }
    fake.states.lock().unwrap().insert(12, GithubState::Merged);
    check_from(&mut host, Some("lead"), &item, &args, &fake).unwrap();
    assert!(host.live["rows"].complete);
    assert_eq!(host.tasklists.task(SPACE, 2).unwrap().status, Status::Done);
}
