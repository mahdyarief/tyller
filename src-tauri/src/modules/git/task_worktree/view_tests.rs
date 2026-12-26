use super::*;
use crate::modules::git::testutil::{git_in, scratch, TestRepo};

#[test]
fn confirmed_checkout_rejects_stale_tip_and_missing_folder_that_returns() {
    let repo = TestRepo::new();
    let (_tmp, home) = scratch();
    let tree = home.join("checkout");
    let path = tree.to_str().unwrap();
    repo.git(&["worktree", "add", "-b", "review", path]);
    let root = open(&repo.registry, &repo.path(), &repo.ws).unwrap();
    let common = common_dir(&root).unwrap();
    let request = TreeRequest {
        path: to_canon(&tree),
        id: None,
        branch: Some("review".into()),
        tip: Some(repo.git(&["rev-parse", "HEAD"]).trim().into()),
        operation: TreeOperation::Remove,
        revision: None,
        destination: Some("refs/heads/main".into()),
    };
    let matches = || matching_entry(&inventory::entries(&root).unwrap(), &request, &common).is_ok();
    assert!(matches());
    let moved = home.join("offline");
    std::fs::rename(&tree, &moved).unwrap();
    assert!(missing(path));
    assert!(!matches());
    std::fs::rename(&moved, &tree).unwrap();
    assert!(!missing(path));
    git_in(&tree, &["commit", "--allow-empty", "-m", "late"]);
    assert!(!matches());
    assert!(!repo.registry.is_authorized(&tree));
}

#[test]
fn joins_manual_record_once_and_retains_missing_metadata_without_grants() {
    let repo = TestRepo::new();
    let (_tmp, home) = scratch();
    let tree = home.join("checkout");
    let path = tree.to_str().unwrap();
    repo.git(&["worktree", "add", "-b", "review", path]);
    let task: TaskRecord = serde_json::from_value(serde_json::json!({
        "root": repo.space_root(), "id":"one", "name":"manual", "path":to_canon(&tree), "status":"active",
        "branch":"review", "port":0, "portCount":0, "archiveScript":"", "include":[], "shared":[]
    }))
    .unwrap();
    Store::open(&home).unwrap().put(task).unwrap();
    let read = || joined(&repo.registry, &repo.path(), &home, |_, _| None).unwrap();
    let rows = read();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].task.as_ref().unwrap().id, "one");
    assert!(!repo.registry.is_authorized(&tree));
    std::fs::rename(&tree, home.join("offline")).unwrap();
    assert_eq!(read()[0].reason, InventoryReason::MissingFolder);
}

#[test]
fn clients_cannot_supply_release_proof_or_force() {
    for key in ["force", "usage", "published"] {
        let request = serde_json::json!({"path":"test","operation":"remove",key:true});
        assert!(serde_json::from_value::<TreeRequest>(request).is_err());
    }
}

#[test]
fn managed_review_rechecks_usage_work_and_destination_before_removal() {
    let repo = TestRepo::new();
    let (_tmp, home) = scratch();
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let request = AssignmentRequest {
        space_id: "demo".into(),
        task_id: 9,
        title: "Changes".into(),
        initial_agent: "Codex".into(),
        owner: "owner".into(),
        run_id: "run".into(),
        base_commit: base.clone(),
        integration_ref: "refs/heads/main".into(),
        publication: Publication::Local,
    };
    let task = reserve_assignment(&repo.registry, &repo.path(), &home, &request).unwrap();
    let a = task.assignment.as_ref().unwrap();
    let attempt = |tip: &str, usage| {
        worktree::remove_verified(&repo.registry, &repo.path(), &task.path, &repo.ws, || {
            Ok(managed(&task, a, tip, usage))
        })
        .unwrap()
        .0
    };
    assert!(!attempt(&base, Usage::LiveProcess).removed);
    let path = Path::new(&task.path);
    std::fs::write(path.join("new-file"), "save me").unwrap();
    assert_eq!(attempt(&base, Usage::Released).untracked_count, 1);
    git_in(path, &["add", "new-file"]);
    git_in(path, &["commit", "-m", "update"]);
    let tip = git_in(path, &["rev-parse", "HEAD"]).trim().to_owned();
    assert!(!attempt(&base, Usage::Released).removed);
    assert_eq!(attempt(&tip, Usage::Released).unmerged_commits, 1);
    repo.git(&["merge", "--ff-only", &task.branch]);
    let mut remote = a.clone();
    remote.publication = Publication::Remote {
        remote: "origin".into(),
        destination: "refs/heads/main".into(),
    };
    let review = worktree::preview_removal(
        &repo.registry,
        &repo.path(),
        &task.path,
        &repo.ws,
        managed(&task, &remote, &tip, Usage::Released),
    )
    .unwrap();
    assert!(review.inconclusive.contains(&"publication".to_owned()));
    assert!(path.is_dir());
    assert!(attempt(&tip, Usage::Released).removed);
    assert_eq!(repo.git(&["rev-parse", &task.branch]).trim(), tip);
}
