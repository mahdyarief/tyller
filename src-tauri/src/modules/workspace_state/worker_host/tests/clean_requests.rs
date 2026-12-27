use super::*;
use crate::modules::git::testutil::git_in;

fn enabled() -> AutoRig {
    let mut rig = AutoRig::new(Approval::Ask);
    rig.settings.auto_approve_worker_requests = true;
    let root = Path::new(rig.meta.root.as_deref().unwrap());
    git_in(root, &["init", "-q", "-b", "main"]);
    git_in(root, &["commit", "--allow-empty", "-m", "base"]);
    rig
}

fn pending(rig: &AutoRig) {
    let host = rig.workers.lock().unwrap();
    let proposals = &host.coordinators[&rig.space].proposals;
    assert_eq!(proposals.len(), 1);
    assert!(proposals.values().next().unwrap().member.is_some());
    assert!(host.tickets.is_empty());
}

#[test]
fn default_and_disabled_wait_for_a_person() {
    let mut rig = AutoRig::new(Approval::Ask);
    assert!(!rig.settings.auto_approve_worker_requests);
    assert!(rig.admit(&spawn_args("w", "r"), false, false).is_none());
    rig.settings.auto_approve_worker_requests = true;
    pending(&rig);
    rig.settings.auto_approve_worker_requests = false;
    assert!(rig
        .admit(&spawn_args("second", "s"), false, false)
        .is_none());
}

#[test]
fn freebuff_and_non_local_requests_stay_pending() {
    let mut rig = enabled();
    let mut args = spawn_args("w", "r");
    args["provider"] = json!("freebuff");
    assert!(rig.admit(&args, false, false).is_none());
    pending(&rig);
    rig = enabled();
    rig.meta.env = serde_json::from_value(json!({"kind":"ssh","host":"example"})).unwrap();
    assert!(rig.admit(&spawn_args("w", "r"), false, false).is_none());
    pending(&rig);
}

#[test]
fn dirty_detached_and_shared_with_a_writer_return_to_review() {
    for case in ["dirty", "detached", "shared"] {
        let rig = enabled();
        let root = Path::new(rig.meta.root.as_deref().unwrap());
        let mut args = spawn_args("w", "r");
        match case {
            "dirty" => std::fs::write(root.join("untracked"), "edit").unwrap(),
            "detached" => {
                git_in(root, &["switch", "--detach"]);
            }
            _ => {
                args["placement"] = json!("shared");
                start_run(&mut rig.workers.lock().unwrap(), &rig.space, "writer", 8);
            }
        }
        let start = rig.admit(&args, false, false).unwrap();
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |s| rig.reserve_real(s),
            |_, _| panic!("{case} reached approval"),
        );
        assert!(matches!(result, AutoResult::Asked));
        pending(&rig);
    }
}

#[test]
fn clean_starts_automatically_but_changed_head_restores_the_proposal() {
    for changed in [false, true] {
        let rig = enabled();
        let start = rig.admit(&spawn_args("w", "r"), false, false).unwrap();
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |s| {
                Ok(rig
                    .reserve_real(s)
                    .expect("reserve clean worktree before changing HEAD"))
            },
            |s, id| {
                let root = rig.meta.root.as_deref().unwrap();
                if changed {
                    git_in(
                        Path::new(root),
                        &["commit", "--allow-empty", "-m", "changed"],
                    );
                }
                let registry = workspace::WorkspaceRegistry::default();
                registry.authorize(Path::new(root)).unwrap();
                let mut host = rig.workers.lock().unwrap();
                let current = placement::review(
                    Some(&registry),
                    root,
                    &rig.space,
                    &desktop_session(&s.caller),
                    std::slice::from_ref(&s.member),
                    &host.tasklists,
                )
                .expect("review worktree again after reservation");
                let comparison = check_placements(current, &host.tickets[id].placements, Some(s));
                if changed {
                    assert_eq!(comparison, Err("stale_context".into()));
                }
                comparison?;
                start_run(&mut host, &rig.space, "started", 9);
                Ok(json!({}))
            },
        );
        if changed {
            assert!(matches!(result, AutoResult::Asked));
            pending(&rig);
        } else {
            assert!(matches!(result, AutoResult::Started));
            assert!(rig.workers.lock().unwrap().live.contains_key("started"));
        }
    }
}

#[test]
fn only_worker_operations_qualify_and_allowance_limits_still_apply() {
    let rig = enabled();
    assert!(rig
        .admit_op("task_create", &spawn_args("w", "r"), false, false)
        .is_none());
    pending(&rig);
    assert!(rig
        .admit_op("agent_assign", &spawn_args("a", "a"), false, false)
        .is_some());
    rig.install_allowance("codex", None);
    assert!(rig.admit(&spawn_args("b", "b"), false, false).is_none());
}

#[test]
fn a_warning_does_not_release_the_session_restrictions() {
    let rig = enabled();
    rig.install_allowance("claude", None);
    let mut args = spawn_args("w", "r");
    args["placement"] = json!("shared");
    let start = rig.admit(&args, false, false).unwrap();
    let result = auto_start_with(
        &rig.workers,
        &start,
        None,
        |s| rig.reserve_real(s),
        |_, _| panic!("shared placement reached approval"),
    );
    assert!(matches!(result, AutoResult::Asked));
    pending(&rig);
    let host = rig.workers.lock().unwrap();
    let allowance = host.coordinators[&rig.space].allow.as_ref().unwrap();
    assert_eq!((allowance.used, allowance.active), (0, 0));
}
