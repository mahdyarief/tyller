use super::*;
use tasks::{AssignmentRequest, AssignmentStage, InventoryReason, Publication};

fn request(repo: &TestRepo) -> AssignmentRequest {
    AssignmentRequest {
        space_id: "space".into(),
        task_id: 42,
        owner: "worker".into(),
        initial_agent: "Codex".into(),
        title: "Parser".into(),
        run_id: "run".into(),
        base_commit: repo.git(&["rev-parse", "HEAD"]).trim().into(),
        integration_ref: "refs/heads/main".into(),
        publication: Publication::Local,
    }
}

fn reserve(repo: &TestRepo, home: &Path, req: &AssignmentRequest) -> tasks::TaskRecord {
    tasks::reserve_assignment(&repo.registry, &repo.path(), home, req).unwrap()
}

fn inventory(repo: &TestRepo, home: &Path) -> Vec<tasks::AssignmentRow> {
    tasks::reconcile(&repo.registry, &repo.path(), home, |_, _| None).unwrap()
}

#[test]
fn replay_freezes_placement_and_rejects_a_second_writer() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let mut req = request(&repo);
    let task = reserve(&repo, &home, &req);
    assert!(task.branch.starts_with("tyller/t42-parser-codex-"));
    assert!(Path::new(&task.path).starts_with(home.join(".tyller/worktrees")));
    req.initial_agent = "other".into();
    req.title = "renamed".into();
    let replay = reserve(&repo, &home, &req);
    assert!(tasks::list(&repo.registry, &repo.path(), &repo.ws, &home)
        .unwrap()
        .is_empty());
    assert_eq!(task.id, replay.id);
    assert_eq!(task.path, replay.path);
    assert_eq!(replay.assignment.unwrap().initial_agent, "Codex");
    req.run_id = "other".into();
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    assert_eq!(inventory(&repo, &home).len(), 1);
    let revoked = Default::default();
    assert!(tasks::reconcile(&revoked, &repo.path(), &home, |_, _| None).is_err());
    assert!(tasks::reserve_assignment(&revoked, &repo.path(), &home, &req).is_err());
}

#[test]
fn same_named_repositories_have_distinct_directories() {
    let a = location_repo();
    let b = location_repo();
    let (_home, home) = scratch();
    let first = reserve(&a, &home, &request(&a));
    let mut req = request(&b);
    req.space_id = "other".into();
    let second = reserve(&b, &home, &req);
    assert_ne!(
        Path::new(&first.path).parent(),
        Path::new(&second.path).parent()
    );
    assert_ne!(first.branch, second.branch);
}

#[test]
fn interrupted_creation_and_unknown_process_are_never_adopted() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let req = request(&repo);
    let mut task = reserve(&repo, &home, &req);
    let ready = task.clone();
    task.status = TaskStatus::Creating;
    let a = task.assignment.as_mut().unwrap();
    a.created_by_tyller = false;
    a.stage = AssignmentStage::Reserved;
    Store::open(&home).unwrap().put(task.clone()).unwrap();
    let moved = home.join("held");
    std::fs::rename(&task.path, &moved).unwrap();
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::InterruptedCreation
    );
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    std::fs::rename(&moved, &task.path).unwrap();
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::InterruptedCreation
    );
    Store::open(&home).unwrap().put(ready).unwrap();
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::InterruptedCreation
    );
    assert!(
        tasks::bind_assignment(&repo.registry, &repo.path(), &home, &task.id, "wrong").is_err()
    );
    tasks::bind_assignment(&repo.registry, &repo.path(), &home, &task.id, &req.run_id).unwrap();
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::UnknownProcess
    );
    let rows = tasks::reconcile(&repo.registry, &repo.path(), &home, |a, path| {
        assert_eq!(a.run_id, req.run_id);
        assert_eq!(path, task.path);
        Some(17)
    })
    .unwrap();
    assert_eq!(rows[0].reason, InventoryReason::ExactMatch);
    assert_eq!(rows[0].live_pty, Some(17));
    git_in(Path::new(&task.path), &["switch", "-c", "unrelated"]);
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::MismatchedBranch
    );
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    std::fs::rename(&task.path, &moved).unwrap();
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::MissingFolder
    );
}

#[test]
fn unclaimed_worktrees_are_read_only_even_with_managed_names() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let external = home.join("outside");
    repo.git(&[
        "worktree",
        "add",
        "-b",
        "tyller/looks-owned",
        external.to_str().unwrap(),
    ]);
    let rows = inventory(&repo, &home);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].reason, InventoryReason::Unclaimed);
    assert!(rows[0].task.is_none());
    assert!(!repo.registry.is_authorized(&external));
}

#[test]
fn collisions_never_pick_an_alternate_path_or_branch() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let req = request(&repo);
    let task = reserve(&repo, &home, &req);
    Store::open(&home).unwrap().forget(&task.id).unwrap();
    repo.git(&["worktree", "remove", &task.path]);
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    repo.git(&["branch", "-m", &task.branch, "parked"]);
    std::fs::create_dir_all(&task.path).unwrap();
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    let rows = inventory(&repo, &home);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].orphan_path.as_ref(), Some(&task.path));
    assert!(rows[0].task.is_none());

    // Windows supplies a verbatim prefix only on the canonical spelling.
    let canonical = home.canonicalize().unwrap();
    let again = inventory(&repo, &canonical);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].orphan_path.as_ref(), Some(&task.path));
    assert!(again[0].task.is_none());

    // A home alias that traverses another component is still rejected.
    let alias = home.join(".tyller").join("..");
    assert!(inventory(&repo, &alias).is_empty());
    assert!(Path::new(&task.path).is_dir());
}

#[test]
fn parallel_replay_creates_only_one_checkout_and_manual_archive_refuses_it() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let req = request(&repo);
    let task = std::thread::scope(|scope| {
        let one = scope.spawn(|| reserve(&repo, &home, &req));
        let two = reserve(&repo, &home, &req);
        assert_eq!(one.join().unwrap().id, two.id);
        two
    });
    assert_eq!(inventory(&repo, &home).len(), 1);
    assert!(tasks::archive(
        &repo.registry,
        &repo.path(),
        &task.id,
        true,
        &repo.ws,
        &home
    )
    .is_err());
    assert!(Path::new(&task.path).exists());
}

#[cfg(unix)]
#[test]
fn managed_root_may_not_redirect_creation() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let (_outside, outside) = scratch();
    std::fs::create_dir(home.join(".tyller")).unwrap();
    std::os::unix::fs::symlink(&outside, home.join(".tyller/worktrees")).unwrap();
    assert!(
        tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &request(&repo)).is_err()
    );
    assert_eq!(std::fs::read_dir(outside).unwrap().count(), 0);
}

#[test]
fn refuses_invalid_base_and_unqualified_destination_before_reservation() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let mut req = request(&repo);
    req.integration_ref = "main".into();
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    req.integration_ref = "refs/heads/main".into();
    req.base_commit = "HEAD".into();
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    assert!(inventory(&repo, &home).is_empty());
}

#[test]
fn revoked_checkout_grant_is_not_restored_by_inventory_or_replay() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let req = request(&repo);
    let task = reserve(&repo, &home, &req);
    let path = Path::new(&task.path);
    assert!(repo.registry.revoke_derived(path));
    assert_eq!(inventory(&repo, &home).len(), 1);
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
    assert!(!repo.registry.is_authorized(path));
}

#[test]
fn replaced_backlink_cannot_be_an_exact_match() {
    let repo = location_repo();
    let (_home, home) = scratch();
    let req = request(&repo);
    let task = reserve(&repo, &home, &req);
    std::fs::write(Path::new(&task.path).join(".git"), "gitdir: elsewhere").unwrap();
    assert_eq!(
        inventory(&repo, &home)[0].reason,
        InventoryReason::UnverifiedCheckout
    );
    assert!(tasks::reserve_assignment(&repo.registry, &repo.path(), &home, &req).is_err());
}

#[test]
fn only_bound_assignments_can_supply_a_target_and_never_guess_publication() {
    use super::super::worktree::{Publication as Evidence, Usage};
    let repo = location_repo();
    let (_home, home) = scratch();
    let mut req = request(&repo);
    req.publication = Publication::Remote {
        remote: "origin".into(),
        destination: "refs/heads/release/v1".into(),
    };
    let task = reserve(&repo, &home, &req);
    assert!(task
        .with_removal_target(Usage::Released, None, |_| ())
        .is_none());
    let bound =
        tasks::bind_assignment(&repo.registry, &repo.path(), &home, &task.id, &req.run_id).unwrap();
    bound
        .with_removal_target(Usage::Unknown, None, |target| {
            assert_eq!(target.branch, task.branch);
            assert_eq!(target.expected_tip, req.base_commit);
            assert_eq!(target.initial_tip, Some(req.base_commit.as_str()));
            assert_eq!(target.integration_ref, req.integration_ref);
            assert!(target.created_by_tyller);
            assert!(matches!(target.usage, Usage::Unknown));
            assert!(matches!(
                target.publication,
                Evidence::Remote {
                    tracking_ref: "refs/remotes/origin/release/v1",
                    fresh_tip: None
                }
            ));
        })
        .unwrap();
}
