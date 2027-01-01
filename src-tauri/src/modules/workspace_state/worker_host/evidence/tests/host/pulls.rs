use super::*;
use crate::modules::github::{
    checks::tests::{read, Fake},
    GithubState,
};
use crate::modules::workspace_state::worker_host::evidence::{
    pulls::{checked, At},
    Close,
};
use std::sync::atomic::Ordering::SeqCst;

fn finish(r: &mut Run, during_read: impl FnOnce(&Fixture)) -> Result<Status, String> {
    let source = Fake::default();
    source
        .states
        .lock()
        .unwrap()
        .insert(12, GithubState::Merged);
    let registry = &r.f.repo.registry;
    let proof = Some(Snapshot(r.frame()).probe(registry));
    let args = json!({"task":1,"revision":r.frame().revision,"status":"done","summary":{
        "done":"Combined","parts":["API","Client"],"files":["api","client"],
        "passed":2,"total":2,"unchecked":"none"}});
    let args = tyller_control_protocol::bot::validate_task("task_update", args).unwrap();
    let at = At::fixture(r.f._home.path(), &r.meta, &r.team);
    let result = checked(
        proof,
        |gate, proof| {
            let lists = &mut r.h.tasklists;
            at.update(gate, lists, &args)?;
            let candidate = proof
                .take()
                .unwrap()
                .confirm(lists, &r.meta, &r.team, registry)?;
            let mut change = Change {
                candidate: Some(candidate),
                status: Some(Status::Done),
                ..Default::default()
            };
            let old = lists.task(S, 1).unwrap();
            delegation::flow::merge(&mut change, old, &args, &r.team, &mut Default::default())?;
            change.coordinator(old, &args)?;
            let worker = lists.worker(S, 1, &r.h.live);
            lists
                .agent_update_detail(S, None, 1, old.revision, change, worker, 90)
                .map(|t| t.status)
                .map_err(|e| e.message)
        },
        |request| {
            during_read(&r.f);
            read(&source, request, None)
        },
        |p| Close::recheck(p, registry),
        |_| {},
    );
    assert_eq!(source.reads.load(SeqCst), 1);
    result
}

#[test]
fn git_after_pull_checks_rejects_worktree_index_and_tip_changes_in_both_modes() {
    for access in [CoordinatorAccess::Limited, CoordinatorAccess::Full] {
        let mut r = Run::new(access);
        commit(Path::new(&r.f.client.path), "client", "2,1");
        r.h.tasklists
            .edit(S, |list| list.tasks[0].links = vec!["#12".into()]);
        r.parts();
        r.f.merge();
        r.review("approved");
        r.test("ran");
        r.restart();
        let before = r.frame();
        for mutation in ["unstaged", "staged", "tip"] {
            let result = finish(&mut r, |f| {
                if mutation == "tip" {
                    f.git(&["commit", "--allow-empty", "-m", "changed"]);
                    return;
                }
                std::fs::write(f.path().join("api"), "3").unwrap();
                if mutation == "staged" {
                    f.git(&["add", "api"]);
                }
            });
            assert!(
                result.unwrap_err().starts_with("candidate_required:"),
                "{mutation}"
            );
            assert_eq!(before, r.frame());
            assert_ne!(r.h.tasklists.task(S, 1).unwrap().status, Status::Done);
            if mutation != "tip" {
                r.f.git(&["restore", "--source=HEAD", "--staged", "--worktree", "api"]);
            }
        }
        assert!(finish(&mut r, |_| {}).is_err());
        r.review("approved-again");
        r.test("ran-again");
        assert_eq!(finish(&mut r, |_| {}), Ok(Status::Done));
    }
}
