use super::*;

fn single(access: CoordinatorAccess) -> Run {
    let mut r = Run::new(access);
    r.h.tasklists.edit(S, |l| l.tasks.truncate(1));
    r.begin(1, "author", Phase::Execute).unwrap();
    r.report("author", json!({})).unwrap();
    r
}

fn combined() -> Run {
    let mut r = Run::new(CoordinatorAccess::Limited);
    commit(Path::new(&r.f.client.path), "client", "2,1");
    r.parts();
    r.f.merge();
    r
}

fn fail(r: &mut Run, name: &str) {
    let h = &mut r.h;
    delegation::worker_call(
        "task_report",
        &json!({"state":"failed","message":"Regression on rerun"}),
        &r.meta,
        (name.into(), h.live.get_mut(name).unwrap()),
        (&mut h.tasks, &mut h.tasklists),
        (&mut h.report_seq, None),
        (true, false),
    )
    .unwrap();
}

#[test]
fn single_failed_counts_survive_reload_and_need_a_passing_retry() {
    for access in [CoordinatorAccess::Full, CoordinatorAccess::Limited] {
        let mut r = single(access);
        r.review("review");
        r.begin(1, "red", Phase::Test).unwrap();
        r.report("red", json!({"passed":1,"total":2})).unwrap();
        r.restart();
        assert!(r.close(2, 2).is_err());
        assert_eq!(r.row()["phase"], "test");
        assert_eq!(r.row()["testOutcome"], "failed");
        r.test("green");
        assert!(r.close(3, 3).is_err());
        assert_eq!(r.close(2, 2), Ok(Status::Done));
    }
}

#[test]
fn single_failed_review_blocks_even_a_green_test() {
    let mut r = single(CoordinatorAccess::Limited);
    r.begin(1, "findings", Phase::Review).unwrap();
    r.report("findings", json!({"reviewResult":"failed"}))
        .unwrap();
    r.test("green");
    r.restart();
    assert!(r.close(2, 2).is_err());
    assert_eq!(r.row()["phase"], "review");
    assert_eq!(r.row()["reviewResult"], "failed");
    r.review("checked");
    r.test("again");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
}

#[test]
fn failed_followup_retires_a_combined_pass() {
    let mut r = combined();
    r.review("read");
    r.test("ran");
    fail(&mut r, "ran");
    r.restart();
    assert!(r.close(2, 2).is_err());
    assert_eq!(r.row()["phase"], "test");
    assert_ne!(r.row()["testOutcome"], "passed");
    r.test("retry");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
}

#[test]
fn unused_canceled_step_does_not_become_a_required_commit() {
    let mut r = combined();
    let l = &mut r.h.tasklists;
    let extra = l.create(S, "Unused", "", 2).unwrap();
    l.set_parent(S, extra.id, 1).unwrap();
    let rev = l.task(S, extra.id).unwrap().revision;
    l.update_person(
        S,
        extra.id,
        rev,
        Change {
            status: Some(Status::Canceled),
            ..Default::default()
        },
        3,
    )
    .unwrap();
    r.review("read");
    r.test("ran");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
}

#[test]
fn investigation_leaves_the_worktree_unchanged() {
    let mut r = Run::new(CoordinatorAccess::Full);
    r.h.tasklists.edit(S, |l| {
        l.tasks.truncate(2);
        let t = &mut l.tasks[0];
        t.flow = None;
        t.flow = flow::merge(t, &json!({"kind":"fix","testPolicy":"investigation"})).unwrap();
    });
    r.f.api.base = Some(
        crate::modules::git::testutil::git_in(Path::new(&r.f.api.path), &["rev-parse", "HEAD"])
            .trim()
            .into(),
    );
    r.part(2, "audit");
    assert_eq!(r.row()["testPolicy"], "investigation");
    assert_eq!(r.close(1, 2), Ok(Status::Done));
    assert_eq!(r.row()["testOutcome"], "failed");
}

#[test]
fn result_must_include_the_assigned_parent_base() {
    let mut r = combined();
    r.f.repo.write("extra", "base");
    r.f.integration.base = Some(r.f.repo.commit_all("new parent base"));
    assert!(r.begin(1, "review", Phase::Review).is_err());
}

#[test]
fn admission_rechecks_the_current_version_and_access() {
    for changed in [true, false] {
        let mut r = combined();
        r.review("read");
        r.test("ran");
        let pending = Snapshot(r.frame()).probe(&r.f.repo.registry);
        if changed {
            commit(r.f.path(), "extra", "after verification");
        } else {
            assert!(r.f.repo.registry.revoke_derived(r.f.path()));
        }
        assert!(pending
            .confirm(&mut r.h.tasklists, &r.meta, &r.team, &r.f.repo.registry)
            .is_err());
        assert_eq!(r.row()["phase"], "review");
    }
}

#[test]
fn a_single_check_requires_a_verdict_and_replacement_after_failure() {
    for access in [CoordinatorAccess::Full, CoordinatorAccess::Limited] {
        let mut r = single(access);
        r.begin(1, "review", Phase::Review).unwrap();
        assert!(r.report("review", json!({})).is_err());
        r.report("review", json!({"reviewResult":"unchecked"}))
            .unwrap();
        assert!(r.close(2, 2).is_err());
        r.review("verified");
        r.test("first");
        r.begin(1, "rerun", Phase::Test).unwrap();
        assert!(r.report("rerun", json!({})).is_err());
        assert!(r.close(2, 2).is_err());
        r.report("rerun", json!({"passed":0,"total":0})).unwrap();
        assert!(r.report("rerun", json!({"passed":2,"total":2})).is_err());
        assert_eq!(r.row()["testOutcome"], "untested");
        assert!(r.close(2, 2).is_err());
        r.test("fixed");
        r.restart();
        assert_eq!(r.close(2, 2), Ok(Status::Done));
    }
}

#[test]
fn an_investigation_cannot_exempt_committed_changes() {
    let mut r = Run::new(CoordinatorAccess::Limited);
    r.h.tasklists.edit(S, |l| {
        let t = &mut l.tasks[0];
        t.flow = None;
        t.flow = flow::merge(t, &json!({"kind":"fix","testPolicy":"investigation"})).unwrap();
    });
    r.begin(2, "investigator", Phase::Execute).unwrap();
    let err = r.report("investigator", json!({})).unwrap_err();
    assert!(err.starts_with("test_policy:"), "{err}");
    assert!(r.close(2, 2).is_err());
}

#[test]
fn non_code_results_preserve_the_reported_outcome_in_limited_access() {
    for (policy, passed, total, outcome) in [
        ("not_applicable", 0, 0, "not_applicable"),
        ("investigation", 1, 2, "failed"),
    ] {
        let mut r = Run::new(CoordinatorAccess::Limited);
        r.h.tasklists.edit(S, |l| {
            l.tasks.truncate(1);
            let task = &mut l.tasks[0];
            task.flow = None;
            task.flow = flow::merge(task, &json!({"kind":"fix","testPolicy":policy})).unwrap();
        });
        r.begin(1, "author", Phase::Execute).unwrap();
        r.report("author", json!({})).unwrap();
        assert!(r.close(passed, total).is_err());
        r.begin(1, "test", Phase::Test).unwrap();
        r.report("test", json!({"passed":passed,"total":total}))
            .unwrap();
        r.restart();
        assert!(r.close(2, 2).is_err());
        assert_eq!(r.close(passed, total), Ok(Status::Done));
        assert_eq!(r.row()["testOutcome"], outcome);
    }
}

#[test]
fn old_checks_load_but_missing_evidence_cannot_pass_a_required_test() {
    let mut r = single(CoordinatorAccess::Limited);
    r.review("read");
    r.test("ran");
    r.h.tasklists.edit(S, |l| {
        let flow = l.tasks[0].flow.as_mut().unwrap();
        let mut old = json!(flow);
        old["jobs"][2].as_object_mut().unwrap().remove("result");
        *flow = serde_json::from_value(old).unwrap();
    });
    r.restart();
    assert!(r.close(2, 2).is_err());
    r.test("rerun");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
}
