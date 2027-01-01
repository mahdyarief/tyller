use super::*;
use serde_json::{json, Value};

fn plan() -> Value {
    json!({"goal":"Export as CSV","verify":"Open the file","parts":[
        {"work":"Write the export","worker":"oak","files":"src/export.rs"},
        {"work":"Add the button","worker":"elm","files":"web/Export.tsx"}]})
}

fn summary(parts: usize) -> Value {
    json!({"done":"Export works","parts":vec!["Done"; parts],"files":["a.rs"],
        "passed":4,"total":4,"unchecked":"A large file"})
}

/// One task of this kind, saved as the Coordinator's tools do.
fn with(args: Value) -> TaskList {
    let mut list = TaskList::new();
    create_with_criteria(&mut list, "Export", "", "The file opens", 1).unwrap();
    list.tasks[0].flow = merge(&list.tasks[0], &args).unwrap();
    list
}

fn event(list: &mut TaskList, id: u32, event: WorkerEvent) {
    settle(list, &event);
    worker_event(list, id, event, true, 2).unwrap();
}

fn start(list: &mut TaskList, worker: &str, phase: Option<Phase>) {
    may_start(list, 1, worker, phase, false).unwrap();
    begin(list, 1, worker, worker, phase);
    event(list, 1, WorkerEvent::Started { run: worker.into() });
}

fn report(list: &mut TaskList, run: &str) {
    let job = list.tasks[0]
        .flow
        .as_ref()
        .unwrap()
        .jobs
        .iter()
        .find(|job| job.run == run)
        .unwrap();
    let args = match job.phase {
        Phase::Review => json!({"reviewResult":"passed"}),
        Phase::Test => json!({"passed":4,"total":4}),
        _ => json!({}),
    };
    record_report(list, run, "done", &args).unwrap();
    event(list, 1, WorkerEvent::ReportedDone { run: run.into() });
}

/// As the card shows it: `+` is over, `*` is the current one.
fn line(list: &TaskList) -> String {
    let (steps, now) = list.tasks[0].flow.as_ref().unwrap().progress();
    let step = |(phase, done): (Phase, bool)| {
        let mark = if now == Some(phase) { "*" } else { "" };
        format!("{phase:?}{}{mark}", if done { "+" } else { "" })
    };
    steps.into_iter().map(step).collect::<Vec<_>>().join(" ")
}

fn close(list: &mut TaskList, args: Value) -> Result<Update, TaskError> {
    let task = list.tasks[0].clone();
    let change = Change {
        status: Some(Status::Done),
        note: Some("Export works".into()),
        flow: merge(&task, &args)?,
        ..Default::default()
    };
    let worker = WorkerView {
        running: true,
        reported_done: true,
    };
    agent_update(list, 1, task.revision, change, worker, 9)
}

#[test]
fn a_feature_moves_only_by_what_happened() {
    let mut list = with(json!({"kind":"feature"}));
    assert_eq!(line(&list), "Plan* Execute Review Test");
    let refused = may_start(&list, 1, "oak", None, false).unwrap_err();
    assert_eq!(refused.code, "plan_missing");
    assert!(refused.message.contains("goal, parts") && refused.message.contains("#1"));

    list.tasks[0].flow = merge(&list.tasks[0], &json!({"plan":plan()})).unwrap();
    assert_eq!(line(&list), "Plan+ Execute* Review Test");
    start(&mut list, "oak", None);
    report(&mut list, "oak");
    // The plan names a second worker that did not start yet.
    assert_eq!(line(&list), "Plan+ Execute* Review Test");
    start(&mut list, "elm", None);
    assert_eq!(line(&list), "Plan+ Execute* Review Test");
    report(&mut list, "elm");
    assert_eq!(line(&list), "Plan+ Execute+ Review* Test");
    start(&mut list, "ash", Some(Phase::Review));
    assert_eq!(line(&list), "Plan+ Execute+ Review* Test");
    report(&mut list, "ash");
    assert_eq!(line(&list), "Plan+ Execute+ Review+ Test*");

    // Fixing the findings requires a fresh review and tests.
    begin(&mut list, 1, "oak-2", "oak", None);
    event(
        &mut list,
        1,
        WorkerEvent::Started {
            run: "oak-2".into(),
        },
    );
    assert_eq!(line(&list), "Plan+ Execute* Review Test");
    report(&mut list, "oak-2");
    assert_eq!(line(&list), "Plan+ Execute+ Review* Test");
    start(&mut list, "yew", Some(Phase::Review));
    report(&mut list, "yew");
    assert_eq!(line(&list), "Plan+ Execute+ Review+ Test*");
    start(&mut list, "fir", Some(Phase::Test));
    assert!(close(&mut list, json!({"summary":summary(2)}))
        .unwrap_err()
        .message
        .contains("still tests"));
    report(&mut list, "fir");
    assert_eq!(line(&list), "Plan+ Execute+ Review+ Test+");

    let closed = close(&mut list, json!({"summary":summary(2)}))
        .unwrap()
        .task;
    let summary = closed.flow.unwrap().summary.unwrap();
    assert_eq!(summary.tested_by.as_deref(), Some("fir"));
    let written = serde_json::to_string(&list).unwrap();
    assert_eq!(serde_json::from_str::<TaskList>(&written).unwrap(), list);
}

#[test]
fn a_fix_is_shorter_and_a_question_has_no_phases() {
    let mut list = with(json!({"kind":"fix"}));
    assert_eq!(line(&list), "Execute* Test");
    start(&mut list, "oak", None);
    report(&mut list, "oak");
    assert_eq!(line(&list), "Execute+ Test*");
    // The Coordinator's own run counts, and is said to be its own.
    let mut own = list.clone();
    let closed = close(&mut own, json!({"summary":summary(1)})).unwrap().task;
    assert_eq!(closed.flow.unwrap().summary.unwrap().tested_by, None);
    assert_eq!(line(&own), "Execute+ Test+");
    // It turned out risky.
    start(&mut list, "ash", Some(Phase::Review));
    assert_eq!(line(&list), "Execute+ Review* Test");
    assert_eq!(
        line(&with(json!({"kind":"risky_fix"}))),
        "Execute* Review Test"
    );

    let mut study = with(json!({"kind":"question"}));
    assert_eq!(line(&study), "");
    start(&mut study, "oak", None);
    report(&mut study, "oak");
    assert!(close(&mut study, json!({})).unwrap().changed);
    let refused = merge(&study.tasks[0], &json!({"summary":summary(1)})).unwrap_err();
    assert_eq!(refused.code, "summary_not_used");
}

#[test]
fn the_author_neither_reviews_nor_tests() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    start(&mut list, "oak", None);
    for phase in [Phase::Review, Phase::Test] {
        let refused = may_start(&list, 1, "oak", Some(phase), false).unwrap_err();
        assert!(refused.code == "own_work" && refused.message.contains("newWorker true"));
        may_start(&list, 1, "ash", Some(phase), false).unwrap();
    }
    assert_eq!(authors(&list.tasks, 1), ["oak"]);
    // A reviewer that is asked again still reviews.
    start(&mut list, "ash", Some(Phase::Review));
    begin(&mut list, 1, "ash-2", "ash", None);
    let jobs = &list.tasks[0].flow.as_ref().unwrap().jobs;
    assert_eq!(jobs.last().unwrap().phase, Phase::Review);
}

#[test]
fn done_needs_every_phase_and_a_whole_summary() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    let refuse = |list: &mut TaskList, args: Value, part: &str| {
        let before = list.clone();
        let error = close(list, args).unwrap_err();
        assert!(
            error.code == "phase_open" && error.message.contains(part),
            "{error}"
        );
        assert_eq!(*list, before);
    };
    start(&mut list, "oak", None);
    refuse(
        &mut list,
        json!({"summary":summary(2)}),
        "Execute is not finished",
    );
    report(&mut list, "oak");
    start(&mut list, "ash", Some(Phase::Review));
    event(
        &mut list,
        1,
        WorkerEvent::Ended {
            run: "ash".into(),
            reason: None,
        },
    );
    refuse(
        &mut list,
        json!({"summary":summary(2)}),
        "Nobody has reviewed it",
    );
    start(&mut list, "fir", Some(Phase::Review));
    report(&mut list, "fir");
    refuse(&mut list, json!({}), "Send summary");
    refuse(
        &mut list,
        json!({"summary":summary(1)}),
        "has 2 parts and summary.parts has 1",
    );
    close(&mut list, json!({"summary":summary(2)})).unwrap();
    // Reopened, it closes again only with a new summary.
    let revision = list.tasks[0].revision;
    let again = Change {
        status: Some(Status::InProgress),
        ..Default::default()
    };
    agent_update(&mut list, 1, revision, again, WorkerView::default(), 10).unwrap();
    assert!(list.tasks[0].flow.as_ref().unwrap().summary.is_none());
    // The owner can always close it.
    let revision = list.tasks[0].revision;
    let done = Change {
        status: Some(Status::Done),
        ..Default::default()
    };
    assert!(
        person_update(&mut list, 1, revision, done, 11)
            .unwrap()
            .changed
    );
}

#[test]
fn a_report_alone_never_closes_a_task_with_phases() {
    let mut list = with(json!({"kind":"fix"}));
    start(&mut list, "oak", None);
    worker_event(
        &mut list,
        1,
        WorkerEvent::ReportedDone { run: "oak".into() },
        false,
        3,
    )
    .unwrap();
    assert_eq!(list.tasks[0].status, Status::Waiting);
}

#[test]
fn parts_move_the_phases_of_the_task_they_belong_to() {
    let mut list = with(json!({"kind":"feature"}));
    create(&mut list, "Export of dates", "", 2).unwrap();
    list.tasks[1].parent_task = Some(1);
    assert_eq!(
        may_start(&list, 2, "oak", None, false).unwrap_err().code,
        "plan_missing"
    );
    list.tasks[0].flow = merge(&list.tasks[0], &json!({"plan":plan()})).unwrap();
    may_start(&list, 2, "oak", None, false).unwrap();
    begin(&mut list, 2, "oak", "oak", None);
    event(&mut list, 2, WorkerEvent::Started { run: "oak".into() });
    assert_eq!(authors(&list.tasks, 1), ["oak"]);
    // A reviewer that splits its work off gets no authors below it.
    start(&mut list, "ash", Some(Phase::Review));
    create(&mut list, "Review the dates", "", 3).unwrap();
    (list.tasks[2].parent_task, list.tasks[2].by_worker) = (Some(1), true);
    begin(&mut list, 3, "yew", "yew", None);
    assert_eq!(authors(&list.tasks, 1), ["oak"]);
}

#[test]
fn work_from_before_kinds_goes_on_and_new_work_says_its_kind() {
    let mut list = TaskList::new();
    create(&mut list, "Export", "", 1).unwrap();
    let refused = may_start(&list, 1, "oak", None, false).unwrap_err();
    assert!(refused.code == "kind_missing" && refused.message.contains("task_update"));
    let old: Task = serde_json::from_value(
        json!({"id":1,"title":"Old","status":"in_progress","runs":["r"],
        "setBy":"agent","revision":3,"personRevision":0,"createdAt":1,"updatedAt":1}),
    )
    .unwrap();
    list.tasks[0] = old;
    may_start(&list, 1, "oak", Some(Phase::Review), true).unwrap();
    begin(&mut list, 1, "oak", "oak", None);
    assert!(list.tasks[0].flow.is_none() && !list.tasks[0].phased());
    assert!(close(&mut list, json!({})).unwrap().changed);
    // Never started, and a part of it made since.
    list.tasks[0].runs.clear();
    assert!(
        may_start(&list, 1, "oak", None, true).is_err(),
        "made after"
    );
    list.kinds_from = Some(2);
    create(&mut list, "Part", "", 2).unwrap();
    assert!(may_start(&list, 2, "oak", None, true).is_err());
    list.tasks[1].parent_task = Some(1);
    may_start(&list, 2, "oak", None, true).unwrap();
    may_start(&list, 1, "oak", None, true).unwrap();
}

#[test]
fn a_file_from_before_kinds_marks_its_tasks_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list.json");
    let mut list = TaskList::new();
    create(&mut list, "Old", "", 1).unwrap();
    let mut old = serde_json::to_value(&list).unwrap();
    old.as_object_mut().unwrap().remove("kindsFrom");
    std::fs::write(&path, old.to_string()).unwrap();
    let mut list = load(&path).unwrap();
    create(&mut list, "New", "", 1).unwrap();
    std::fs::write(&path, encode_list(&list).unwrap()).unwrap();
    let list = load(&path).unwrap();
    assert!(may_start(&list, 1, "oak", None, true).is_ok());
    let refused = may_start(&list, 2, "oak", None, true).unwrap_err();
    assert_eq!(refused.code, "kind_missing");
    assert_eq!(load(&dir.path().join("none")).unwrap().kinds_from, Some(1));
}

#[test]
fn a_kind_is_fixed_once_work_began_and_a_plan_can_change() {
    let mut list = with(json!({"kind":"fix"}));
    list.tasks[0].flow = merge(&list.tasks[0], &json!({"kind":"feature","plan":plan()})).unwrap();
    start(&mut list, "oak", None);
    let easier = merge(&list.tasks[0], &json!({"kind":"question"})).unwrap_err();
    assert_eq!(easier.code, "kind_fixed");
    let mut other = plan();
    other["goal"] = json!("Export as XLSX");
    let changed = merge(&list.tasks[0], &json!({"plan":other}))
        .unwrap()
        .unwrap();
    assert_eq!(
        (changed.plan.unwrap().goal.as_str(), changed.jobs.len()),
        ("Export as XLSX", 1)
    );
}

#[test]
fn the_owner_approves_exactly_this_plan() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    let ask = |list: &mut TaskList, args: Value| {
        let task = list.tasks[0].clone();
        let mut flow = merge(&task, &args).unwrap().unwrap();
        let question = flow.ask_for_plan(task.revision + 1);
        let change = Change {
            status: question.is_some().then_some(Status::NeedsYou),
            note: Some("Waits".into()),
            ask: question,
            flow: Some(flow),
            ..Default::default()
        };
        agent_update(list, 1, task.revision, change, WorkerView::default(), 2)
            .unwrap()
            .task
    };
    let start = |list: &TaskList| may_start(list, 1, "oak", None, true).map_err(|e| e.message);
    assert!(start(&list).unwrap_err().contains("Save the plan again"));
    let asked = ask(&mut list, json!({"plan":plan()}));
    assert!(asked.pending() && line(&list) == "Plan* Execute Review Test");
    assert!(start(&list).unwrap_err().contains("not answered yet"));

    answer(&mut list, 1, asked.revision, "Use XLSX", false, 3).unwrap();
    assert!(start(&list)
        .unwrap_err()
        .contains("changed as the owner asked"));
    let mut other = plan();
    other["goal"] = json!("Export as XLSX");
    let asked = ask(&mut list, json!({"plan":other}));
    let before = list.clone();
    assert!(answer(
        &mut list,
        1,
        asked.revision,
        " Start with this plan ",
        false,
        4
    )
    .is_err());
    assert_eq!(list, before);
    approve_plan(&mut list, 1, asked.revision, 4).unwrap();
    assert_eq!(line(&list), "Plan+ Execute* Review Test");
    start(&list).unwrap();
    // The same plan is not asked twice, another one is.
    assert!(!ask(&mut list, json!({"plan":other})).pending());
    assert!(ask(&mut list, json!({"plan":plan()})).pending());
    assert!(start(&list).is_err());
}

#[test]
fn a_restart_ends_the_jobs_nobody_works_on() {
    let mut list = with(json!({"kind":"fix"}));
    start(&mut list, "oak", None);
    assert_eq!(lost(&mut list, &["oak".into()]), 0);
    assert_eq!(lost(&mut list, &[]), 1);
    assert_eq!(line(&list), "Execute* Test");
    start(&mut list, "elm", None);
    report(&mut list, "elm");
    assert_eq!(line(&list), "Execute+ Test*");
}

#[test]
fn the_last_closed_part_leads_to_its_task() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    for part in [2usize, 3] {
        create(&mut list, "Part", "", 2).unwrap();
        list.tasks[part - 1].parent_task = Some(1);
    }
    list.tasks[1].status = Status::Done;
    assert_eq!(after_part(&list.tasks, 2), None, "the other part is open");
    list.tasks[2].status = Status::Done;
    assert_eq!(after_part(&list.tasks, 3), Some(1));
    assert_eq!(after_part(&list.tasks, 1), None);
    list.tasks[0].status = Status::Done;
    assert_eq!(after_part(&list.tasks, 3), None);
}

#[test]
fn a_finding_goes_to_the_worker_that_made_it() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    for (worker, phase) in [
        ("oak", Phase::Execute),
        ("elm", Phase::Execute),
        ("ash", Phase::Review),
    ] {
        begin(&mut list, 1, &format!("{worker}-1"), worker, Some(phase));
    }
    begin(&mut list, 1, "oak-2", "oak", None);
    let to = |worker: &str| meant(&list.tasks, 1, worker, "ash-1");
    assert_eq!(to("oak").as_deref(), Some("oak-2"));
    assert_eq!(to("elm").as_deref(), Some("elm-1"));
    assert_eq!(to("ash").as_deref(), Some("ash-1"));
    assert_eq!(to("fir"), None, "it may check the work, found by its name");
    // Without phases only the reviewed worker can be meant, whatever its name is.
    list.tasks[0].flow = None;
    assert_eq!(
        meant(&list.tasks, 1, "fir", "ash-1").as_deref(),
        Some("ash-1")
    );
}

#[test]
fn done_rules_do_not_replace_an_approved_plan() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    list.tasks[0]
        .flow
        .as_mut()
        .unwrap()
        .plan
        .as_mut()
        .unwrap()
        .approved = Some(true);
    start(&mut list, "ash", Some(Phase::Review));
    report(&mut list, "ash");
    let before = list.clone();
    let mut changed = plan();
    changed["verify"] = json!("Skip opening the file");
    let result = close(&mut list, json!({"plan": changed, "summary":summary(2)}));
    assert_eq!(result.unwrap_err().code, "plan_changed");
    assert_eq!(list, before);
    close(&mut list, json!({"plan": plan(), "summary":summary(2)})).unwrap();
}

#[test]
fn done_rules_require_review_after_the_last_execute() {
    let mut list = with(json!({"kind":"risky_fix"}));
    start(&mut list, "ash", Some(Phase::Review));
    report(&mut list, "ash");
    start(&mut list, "oak", Some(Phase::Execute));
    report(&mut list, "oak");
    let before = list.clone();
    let error = close(&mut list, json!({"summary":summary(1)})).unwrap_err();
    assert_eq!(error.code, "phase_open");
    assert_eq!(list, before);
    start(&mut list, "elm", Some(Phase::Review));
    report(&mut list, "elm");
    close(&mut list, json!({"summary":summary(1)})).unwrap();
}

#[test]
fn a_check_started_while_writing_does_not_cover_the_final_change() {
    let mut list = with(json!({"kind":"risky_fix"}));
    for (run, phase) in [
        ("oak", Phase::Execute),
        ("ash", Phase::Review),
        ("elm", Phase::Test),
    ] {
        begin(&mut list, 1, run, run, Some(phase));
    }
    for run in ["oak", "ash", "elm"] {
        assert!(settle(
            &mut list,
            &WorkerEvent::ReportedDone { run: run.into() }
        ));
    }
    let flow = list.tasks[0].flow.as_ref().unwrap();
    assert!(flow.current_check(Phase::Review).is_none() && flow.tester().is_none());
    assert_eq!(
        close(&mut list, json!({"summary":summary(1)}))
            .unwrap_err()
            .code,
        "phase_open"
    );
}

#[test]
fn approval_survives_loading_a_pending_plan_from_an_older_build() {
    let mut list = with(json!({"kind":"feature","plan":plan()}));
    let task = &mut list.tasks[0];
    task.decision = task.flow.as_mut().unwrap().ask_for_plan(task.revision);
    task.status = Status::NeedsYou;
    let mut saved = serde_json::to_value(&list).unwrap();
    saved["tasks"][0]["flow"]
        .as_object_mut()
        .unwrap()
        .remove("approvalRevision");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list.json");
    std::fs::write(&path, saved.to_string()).unwrap();
    let mut loaded = load(&path).unwrap();
    let task = approve_plan(&mut loaded, 1, list.tasks[0].revision, 9).unwrap();
    assert_eq!(task.flow.unwrap().plan.unwrap().approved, Some(true));
}

#[test]
fn done_rules_require_a_green_run() {
    for (passed, total, code) in [(3, 4, "tests_failed"), (0, 0, "tests_missing")] {
        let mut list = with(json!({"kind":"fix","testPolicy":"must_pass"}));
        let before = list.clone();
        let mut result = summary(1);
        result["passed"] = json!(passed);
        result["total"] = json!(total);
        let error = close(&mut list, json!({"summary":result})).unwrap_err();
        assert_eq!(error.code, code);
        assert_eq!(list, before);
        close(&mut list, json!({"summary":summary(1)})).unwrap();
    }
}

#[test]
fn audits_and_unchecked_work_never_invent_a_green_test() {
    for (policy, passed, total, outcome) in [
        ("investigation", 3, 4, TestOutcome::Failed),
        ("investigation", 0, 0, TestOutcome::Untested),
        ("not_applicable", 0, 0, TestOutcome::NotApplicable),
        ("must_pass", 4, 4, TestOutcome::Passed),
    ] {
        let mut list = with(json!({"kind":"fix","testPolicy":policy}));
        let mut result = summary(1);
        result["passed"] = json!(passed);
        result["total"] = json!(total);
        result["unchecked"] = json!("Only the report was requested");
        let task = close(&mut list, json!({"summary":result})).unwrap().task;
        assert_eq!(task.status, Status::Done);
        assert_eq!(
            task.flow.unwrap().summary.unwrap().test_outcome,
            Some(outcome)
        );
        let bytes = encode_list(&list).unwrap();
        assert_eq!(serde_json::from_slice::<TaskList>(&bytes).unwrap(), list);
    }
}

#[test]
fn a_saved_requirement_cannot_be_relaxed_to_close_work() {
    let mut list = with(json!({"kind":"fix"}));
    let before = list.clone();
    for policy in ["investigation", "not_applicable"] {
        let args = json!({"testPolicy":policy,"summary":summary(1)});
        assert_eq!(close(&mut list, args).unwrap_err().code, "test_policy");
        assert_eq!(
            merge(&list.tasks[0], &json!({"testPolicy":policy}))
                .unwrap_err()
                .code,
            "test_policy"
        );
    }
    assert_eq!(
        close(&mut list, json!({"kind":"question"}))
            .unwrap_err()
            .code,
        "kind_fixed"
    );
    assert_eq!(list, before);
    let mut exempt = with(json!({"kind":"fix","testPolicy":"not_applicable"}));
    assert_eq!(
        close(&mut exempt, json!({"summary":summary(1)}))
            .unwrap_err()
            .code,
        "test_policy"
    );
    let mut result = summary(1);
    result["passed"] = json!(0);
    result["total"] = json!(0);
    result["unchecked"] = json!(" ");
    assert_eq!(
        close(&mut exempt, json!({"summary":result}))
            .unwrap_err()
            .code,
        "test_policy"
    );
}

#[test]
fn required_checks_survive_restart_and_only_the_owner_can_skip_them() {
    let mut list = with(json!({"kind":"fix"}));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("list.json");
    std::fs::write(&path, encode_list(&list).unwrap()).unwrap();
    list = load(&path).unwrap();
    assert_eq!(
        list.tasks[0].flow.as_ref().unwrap().test_policy,
        Some(TestPolicy::MustPass)
    );
    let revision = list.tasks[0].revision;
    let done = Change {
        status: Some(Status::Done),
        note: Some("Looks good".into()),
        ..Default::default()
    };
    assert_eq!(
        agent_update(
            &mut list,
            1,
            revision,
            done.clone(),
            WorkerView::default(),
            2
        )
        .unwrap_err()
        .code,
        "phase_open"
    );
    let closed = person_update(&mut list, 1, revision, done, 3).unwrap().task;
    assert!(closed.closed_by_person() && !closed.checked);
}
