use super::super::super::super::coordinator_bot::SpaceKey;
use super::*;

fn bot() -> Owner {
    let id = SpaceKey {
        id: "s".into(),
        root: "/project".into(),
    };
    Owner::Bot(id, 5)
}

fn plan() -> Value {
    json!({"goal":"Export as CSV","verify":"Open it",
        "parts":[{"work":"Write it","worker":"oak","files":"src"}]})
}

fn made(args: Value, team: &Team) -> (tasks::TaskLists, Task) {
    let mut lists = tasks::TaskLists::default();
    let task = lists.create("s", "Export", "", 1).unwrap();
    let task = created(&mut lists, "s", task, &args, team).unwrap();
    (lists, task)
}

#[test]
fn a_feature_starts_after_its_plan_and_the_start_is_recorded() {
    let team = Team::default();
    let (mut lists, task) = made(json!({"kind":"feature"}), &team);
    assert_eq!(task.revision, 1, "part of making it");
    let args = json!({"phase":"execute"});
    let start = |lists: &tasks::TaskLists, owner: &Owner| {
        may_start(owner, lists, ("s", 1), "oak", &args, &team)
    };
    assert!(start(&lists, &bot())
        .unwrap_err()
        .starts_with("plan_missing: "));
    start(&lists, &Owner::Terminal(1)).unwrap();

    let mut change = Change::default();
    merge(
        &mut change,
        &task,
        &json!({"plan":plan()}),
        &team,
        &mut HashSet::new(),
    )
    .unwrap();
    ask(&mut change, &task, &json!({"plan":plan()}), &team);
    assert!(change.ask.is_none(), "shown, and the work goes on");
    let worker = Default::default();
    lists
        .agent_update("s", None, 1, 1, change, worker, 2)
        .unwrap();
    start(&lists, &bot()).unwrap();
    let member = Member {
        phase: phase(&args),
        ..Default::default()
    };
    lists
        .start_member(("s", 1), "r1", &member, "oak", false, None)
        .unwrap();
    let task = lists.task("s", 1).unwrap();
    let job = &task.flow.as_ref().unwrap().jobs[0];
    assert_eq!((job.run.as_str(), job.worker.as_str()), ("r1", "oak"));
    let error = may_start(
        &bot(),
        &lists,
        ("s", 1),
        "oak",
        &json!({"phase":"test"}),
        &team,
    );
    assert!(error.unwrap_err().starts_with("own_work: "));
}

#[test]
fn with_the_setting_a_new_plan_is_one_question_for_the_owner() {
    let team = Team {
        plan_first: true,
        ..Team::default()
    };
    let (mut lists, task) = made(json!({"kind":"feature","plan":plan()}), &team);
    assert!(task.pending());
    assert_eq!(
        tasks::task_json(&task, None, false)["decision"]["planApproval"],
        true
    );
    assert_eq!(task.decision.unwrap().choices.len(), 2);
    // Also when the message was about a task that is closed.
    lists.create("s", "Old", "", 1).unwrap();
    let error = may_start(&bot(), &lists, ("s", 1), "oak", &json!({}), &team).unwrap_err();
    assert!(error.starts_with("plan_not_approved: "));
    // A fix has no plan to approve.
    assert!(!made(json!({"kind":"fix"}), &team).1.pending());
}

#[test]
fn the_panel_and_the_agents_read_the_phases() {
    let team = Team::default();
    let (_, task) = made(json!({"kind":"feature","plan":plan()}), &team);
    let panel = tasks::task_json(&task, None, false);
    assert_eq!(
        panel["phases"][0],
        json!({"name":"plan","done":true,"now":false})
    );
    assert_eq!(
        panel["phases"][1],
        json!({"name":"execute","done":false,"now":true})
    );
    assert_eq!(panel["plan"]["parts"][0]["worker"], "oak");
    let agent = tasks::task_json(&task, None, true);
    assert_eq!(
        (&agent["phase"], &agent["kind"]),
        (&json!("execute"), &json!("feature"))
    );
    let live = HashMap::new();
    let attempts = tasks::Attempts {
        seen: HashMap::new(),
        live: &live,
        finished: &[],
    };
    let row = attempts.describe(&task);
    assert_eq!(
        (&row["phase"], &row["kind"]),
        (&agent["phase"], &agent["kind"])
    );
    assert_eq!(row["plan"]["parts"][0]["worker"], "oak");
    let open = super::super::next_move::describe(&task, None, None, 1);
    assert_eq!(open.text["phase"], "execute");
    let old = made(json!({}), &team).1;
    let old = tasks::task_json(&old, None, false);
    assert!(old.get("phases").is_none() && old.get("kind").is_none());
}

#[test]
fn the_summary_is_the_note_and_limited_access_needs_a_tester() {
    let limited = Team {
        access: Some(super::super::super::super::worker_roles::CoordinatorAccess::Limited),
        ..Team::default()
    };
    let (_, task) = made(json!({"kind":"fix"}), &limited);
    let args = json!({"summary":{"done":"It opens","parts":["Fixed"],"files":[],"passed":1,"total":1,"unchecked":"Nothing"}});
    let close = |team: &Team| {
        let mut change = Change {
            status: Some(Status::Done),
            ..Default::default()
        };
        merge(&mut change, &task, &args, team, &mut HashSet::new()).map(|()| change.note)
    };
    assert_eq!(
        close(&Team::default()).unwrap().as_deref(),
        Some("It opens")
    );
    assert!(close(&limited).unwrap_err().contains("phase test"));
    // Without a note it hears about the summary, not about a note.
    let mut change = Change {
        status: Some(Status::Done),
        ..Default::default()
    };
    let refused = change.coordinator(&task, &json!({})).unwrap_err();
    assert!(refused.starts_with("phase_open: ") && refused.contains("Send summary"));
}

/// The work is done and only the summary never comes. That is nothing for the owner.
#[test]
fn a_missing_summary_is_asked_for_once_and_then_the_note_closes_the_task() {
    let limited = Team {
        access: Some(super::super::super::super::worker_roles::CoordinatorAccess::Limited),
        ..Team::default()
    };
    for (team, closes) in [(Team::default(), true), (limited, false)] {
        let (_, mut task) = made(json!({}), &team);
        task.flow = serde_json::from_value(json!({"kind":"fix"})).unwrap();
        let mut late = HashSet::new();
        let mut close = |note: &str| {
            let mut change = Change {
                status: Some(Status::Done),
                note: Some(note.into()),
                ..Default::default()
            };
            merge(&mut change, &task, &json!({}), &team, &mut late).map(|()| change.flow)
        };
        assert_eq!(
            close("It opens"),
            Ok(None),
            "the list refuses it and says why"
        );
        assert_eq!(close(" "), Ok(None), "without a word of what was done");
        let flow = close("It opens");
        // Limited access still needs a test by somebody else.
        assert_eq!(flow.is_ok(), closes);
        let Ok(Some(flow)) = flow else { continue };
        let summary = flow.summary.as_ref().unwrap();
        assert_eq!((summary.done.as_str(), summary.total), ("It opens", 0));
        assert!(summary.unchecked.contains("no test numbers"));
        assert!(!flow.lacks_summary(&task));
    }
}

fn update(lists: &mut tasks::TaskLists, team: &Team, args: Value) -> Result<Task, String> {
    let old = lists.task("s", 1).unwrap();
    let mut change = Change {
        status: args["status"].as_str().and_then(Status::parse),
        note: args["note"].as_str().map(str::to_owned),
        ..Default::default()
    };
    merge(&mut change, old, &args, team, &mut HashSet::new())?;
    change.names_wait(old)?;
    change.coordinator(old, &args)?;
    ask(&mut change, old, &args, team);
    lists
        .agent_update_detail("s", None, 1, old.revision, change, Default::default(), 8)
        .map_err(tasks::error_code)
}

fn finish(lists: &mut tasks::TaskLists, run: &str, phase: flow::Phase) {
    use super::super::super::super::task_list::WorkerEvent;
    lists.edit("s", |list| {
        flow::begin(list, 1, run, run, Some(phase));
        let args = match phase {
            flow::Phase::Review => json!({"reviewResult":"passed"}),
            flow::Phase::Test => json!({"passed":4,"total":4}),
            _ => json!({}),
        };
        flow::record_report(list, run, "done", &args).unwrap();
        assert!(flow::settle(
            list,
            &WorkerEvent::ReportedDone { run: run.into() }
        ));
    });
}

fn result() -> Value {
    json!({"status":"done","summary":{"done":"CSV opens","parts":["Exported"],"files":[],
        "passed":4,"total":4,"unchecked":"Nothing"}})
}

#[test]
fn approval_follows_the_saved_plan_through_done() {
    use super::super::super::super::task_list::approve_plan;
    let team = Team {
        plan_first: true,
        ..Default::default()
    };
    let (mut lists, first) = made(json!({"kind":"feature","plan":plan()}), &team);
    let approve = |lists: &mut tasks::TaskLists, revision| {
        lists.edit("s", |list| approve_plan(list, 1, revision, 4))
    };
    let approved = approve(&mut lists, first.revision).unwrap();
    assert_eq!(
        update(&mut lists, &team, json!({"plan":plan()})).unwrap(),
        approved
    );
    finish(&mut lists, "ash", flow::Phase::Review);
    finish(&mut lists, "fir", flow::Phase::Test);
    let before = lists.task("s", 1).unwrap().clone();
    let mut other = plan();
    other["parts"][0]["files"] = json!("desktop");
    let mut done = result();
    done["plan"] = other.clone();
    assert!(update(&mut lists, &team, done)
        .unwrap_err()
        .starts_with("plan_changed:"));
    assert_eq!(lists.task("s", 1), Some(&before));

    let saved = update(&mut lists, &team, json!({"plan":other})).unwrap();
    assert!(saved.pending());
    assert!(approve(&mut lists, first.revision).is_err());
    assert!(update(&mut lists, &team, json!({"plan":other})).is_err());
    assert!(update(&mut lists, &team, result()).is_err());
    assert_eq!(lists.task("s", 1), Some(&saved));
    assert!(may_start(&bot(), &lists, ("s", 1), "oak", &json!({}), &team).is_err());
    let approved = approve(&mut lists, saved.revision).unwrap();
    let flow = approved.flow.as_ref().unwrap();
    assert_eq!(flow.tester(), None);
    assert_eq!(flow.current_check(flow::Phase::Review), None);
    assert!(update(&mut lists, &team, result())
        .unwrap_err()
        .starts_with("phase_open:"));
    finish(&mut lists, "elm", flow::Phase::Review);
    finish(&mut lists, "yew", flow::Phase::Test);
    let closed = update(&mut lists, &team, result()).unwrap();
    assert_eq!(closed.status, Status::Done);
    assert_eq!(
        closed.flow.unwrap().summary.unwrap().tested_by.as_deref(),
        Some("yew")
    );
}

#[test]
fn approval_cannot_come_from_an_unrelated_question_with_the_same_labels() {
    use super::super::super::super::task_list::{answer, approve_plan};
    let team = Team {
        plan_first: true,
        ..Default::default()
    };
    let (mut lists, first) = made(json!({"kind":"feature","plan":plan()}), &team);
    let decision = first.decision.unwrap();
    let replacement = json!({"task":1,"context":"Another decision","question":decision.question,
        "choices":decision.choices,"recommended":decision.recommended});
    let asked = lists
        .ask_owner("s", &replacement, Default::default(), 3)
        .unwrap();
    assert_eq!(
        tasks::task_json(&asked, None, false)["decision"]["planApproval"],
        false
    );
    assert!(lists
        .edit("s", |list| approve_plan(list, 1, asked.revision, 4))
        .is_err());
    let saved = lists
        .edit("s", |list| {
            answer(list, 1, asked.revision, "Start with this plan", false, 4)
        })
        .unwrap();
    assert_eq!(saved.flow.unwrap().plan.unwrap().approved, Some(false));
    assert!(update(&mut lists, &team, result())
        .unwrap_err()
        .starts_with("plan_not_approved:"));
}

#[test]
fn approval_enabled_after_work_started_still_applies_to_done() {
    let (mut lists, _) = made(json!({"kind":"feature","plan":plan()}), &Team::default());
    finish(&mut lists, "ash", flow::Phase::Review);
    let team = Team {
        plan_first: true,
        ..Default::default()
    };
    assert!(update(&mut lists, &team, result())
        .unwrap_err()
        .starts_with("plan_not_approved:"));
    assert!(update(&mut lists, &team, json!({"plan":plan()}))
        .unwrap()
        .pending());
}

#[test]
fn repeated_notes_are_never_a_substitute_for_required_checks() {
    let team = Team::default();
    let (mut lists, task) = made(json!({"kind":"fix"}), &team);
    let mut late = HashSet::new();
    for _ in 0..3 {
        let mut change = Change {
            status: Some(Status::Done),
            note: Some("Looks good".into()),
            ..Default::default()
        };
        merge(&mut change, &task, &json!({}), &team, &mut late).unwrap();
        assert!(late.is_empty());
        let reply =
            lists.agent_update_detail("s", None, 1, task.revision, change, Default::default(), 7);
        assert_eq!(reply.unwrap_err().code, "phase_open");
        assert_eq!(lists.task("s", 1), Some(&task));
    }
    assert_eq!(
        update(&mut lists, &team, result()).unwrap().status,
        Status::Done
    );
}

#[test]
fn limited_access_needs_a_current_tester_and_a_passing_result() {
    let team = Team {
        access: Some(super::super::super::super::worker_roles::CoordinatorAccess::Limited),
        ..Team::default()
    };
    let (mut lists, _) = made(json!({"kind":"fix","testPolicy":"must_pass"}), &team);
    finish(&mut lists, "fir", flow::Phase::Test);
    finish(&mut lists, "oak", flow::Phase::Execute);
    assert!(update(&mut lists, &team, result())
        .unwrap_err()
        .contains("phase test"));
    finish(&mut lists, "elm", flow::Phase::Test);
    let before = lists.task("s", 1).unwrap().clone();
    for (passed, total, reason) in [(3, 4, "tests_failed:"), (0, 0, "tests_missing:")] {
        let mut done = result();
        done["summary"]["passed"] = json!(passed);
        done["summary"]["total"] = json!(total);
        let error = update(&mut lists, &team, done).unwrap_err();
        assert!(error.starts_with(reason), "{error}");
        assert_eq!(lists.task("s", 1), Some(&before));
    }
    let task = update(&mut lists, &team, result()).unwrap();
    assert_eq!(task.status, Status::Done);
    assert_eq!(
        task.flow.unwrap().summary.unwrap().tested_by.as_deref(),
        Some("elm")
    );
}

#[test]
fn repeating_a_declined_plan_never_repeats_the_question() {
    use super::super::super::super::task_list::answer;
    let team = Team {
        plan_first: true,
        ..Default::default()
    };
    let (mut lists, first) = made(json!({"kind":"feature","plan":plan()}), &team);
    let declined = lists
        .edit("s", |list| {
            answer(list, 1, first.revision, "Change the plan", false, 4)
        })
        .unwrap();
    assert_eq!(
        update(&mut lists, &team, json!({"plan":plan()})).unwrap(),
        declined
    );
    let mut other = plan();
    other["goal"] = json!("Export JSON");
    assert!(update(&mut lists, &team, json!({"plan":other}))
        .unwrap()
        .pending());
}

#[test]
fn the_receipt_distinguishes_a_negative_finding_from_untested_work() {
    let team = Team::default();
    for (total, expected) in [(1, "failed"), (0, "untested")] {
        let (mut lists, _) = made(json!({"kind":"fix","testPolicy":"investigation"}), &team);
        let mut done = result();
        done["summary"]["passed"] = json!(0);
        done["summary"]["total"] = json!(total);
        let task = update(&mut lists, &team, done).unwrap();
        let mut receipt = json!({});
        verification(&task, &mut receipt);
        assert_eq!(
            receipt,
            json!({"testPolicy":"investigation","testOutcome":expected})
        );
        assert_eq!(task.checked, total > 0);
    }
}

#[test]
fn reusing_a_worker_cannot_silently_drop_the_requested_policy() {
    let team = Team::default();
    let (lists, _) = made(json!({"kind":"fix","testPolicy":"investigation"}), &team);
    let assign = |policy| {
        may_start(
            &bot(),
            &lists,
            ("s", 1),
            "oak",
            &json!({"testPolicy":policy}),
            &team,
        )
    };
    assert!(assign("must_pass").unwrap_err().starts_with("test_policy:"));
    assign("investigation").unwrap();
}
