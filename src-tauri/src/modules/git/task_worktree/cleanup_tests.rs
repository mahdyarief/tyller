use super::*;
use crate::modules::git::testutil::{git_in, scratch, TestRepo};

const RELEASED: Evidence = Evidence {
    enabled: true,
    hold: None,
    usage: Usage::Released,
};

fn worker(repo: &TestRepo, home: &Path, id: u32) -> TaskRecord {
    let root = repo.space_root();
    let batch = placement::Batch::review(&repo.registry, &root, home)
        .unwrap()
        .unwrap();
    let plan = batch
        .plan("space", id, "parser", "agent", "host", None)
        .unwrap();
    let run = format!("run-{id}");
    let record = plan.reserve(&repo.registry, &root, home, &run).unwrap();
    bind_assignment(&repo.registry, &root, home, &record.id, &run).unwrap()
}

fn check(repo: &TestRepo, home: &Path, task: &TaskRecord, evidence: Evidence) -> CleanupReceipt {
    let latest = Store::open(home)
        .unwrap()
        .by_id(&repo.space_root(), &task.id)
        .unwrap();
    inspect(&repo.registry, home, &latest, evidence, 100, |remove| {
        remove()
    })
    .unwrap()
}

fn commit(task: &TaskRecord) {
    let path = Path::new(&task.path);
    std::fs::write(path.join("README.md"), "reviewed work\n").unwrap();
    git_in(path, &["commit", "-am", "work"]);
}

#[test]
fn two_tasks_remove_only_the_integrated_checkout_and_branch() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let clean = worker(&repo, &home, 1);
    let dirty = worker(&repo, &home, 2);
    commit(&clean);
    std::fs::write(Path::new(&dirty.path).join("notes"), "unfinished").unwrap();
    let first = check(&repo, &home, &clean, RELEASED);
    assert!(
        !first.removed && first.reason.contains("destination"),
        "{first:?}"
    );
    repo.git(&["merge", "--ff-only", &clean.branch]);
    let removed = check(&repo, &home, &clean, RELEASED);
    let kept = check(&repo, &home, &dirty, RELEASED);
    eprintln!(
        "root={} clean={} {} dirty={} {}",
        repo.space_root(),
        clean.branch,
        removed.reason,
        dirty.branch,
        kept.reason
    );
    assert!(removed.removed && !removed.branch_kept, "{removed:?}");
    assert!(!Path::new(&clean.path).exists());
    assert!(repo.git(&["branch", "--list", &clean.branch]).is_empty());
    assert!(
        !kept.removed && kept.reason.contains("Untracked"),
        "{kept:?}"
    );
    assert!(!repo.git(&["branch", "--list", &dirty.branch]).is_empty());
    assert_eq!(
        std::fs::read_to_string(Path::new(&dirty.path).join("notes")).unwrap(),
        "unfinished"
    );
    assert!(repo.git(&["status", "--porcelain"]).is_empty());
}

#[test]
fn holds_are_specific_and_do_not_duplicate_history() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let task = worker(&repo, &home, 1);
    for (evidence, word) in [
        (
            Evidence {
                enabled: false,
                ..RELEASED
            },
            "off",
        ),
        (
            Evidence {
                hold: Some("The task is still open."),
                ..RELEASED
            },
            "open",
        ),
        (
            Evidence {
                usage: Usage::LiveProcess,
                ..RELEASED
            },
            "process",
        ),
        (
            Evidence {
                usage: Usage::OpenTab,
                ..RELEASED
            },
            "editor",
        ),
        (
            Evidence {
                usage: Usage::Unknown,
                ..RELEASED
            },
            "verified",
        ),
    ] {
        let held = check(&repo, &home, &task, evidence);
        assert!(!held.removed && held.reason.contains(word), "{held:?}");
        check(&repo, &home, &task, evidence);
    }
    set_pin(&home, &repo.space_root(), "space", &task.id, "run-1", true).unwrap();
    assert!(check(&repo, &home, &task, RELEASED)
        .reason
        .contains("Pinned"));
    assert_eq!(
        records(&home).unwrap()[0]
            .assignment
            .as_ref()
            .unwrap()
            .cleanup
            .as_ref()
            .unwrap()
            .history
            .len(),
        6
    );
    assert!(Path::new(&task.path).exists());
}

#[test]
fn stale_or_unpublished_remote_destination_keeps_commits() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let remote = TestRepo::new();
    repo.git(&["remote", "add", "origin", &remote.path()]);
    let remote_tip = remote.git(&["rev-parse", "HEAD"]);
    repo.git(&["fetch", "origin", "main"]);
    repo.git(&["branch", "--set-upstream-to=origin/main", "main"]);
    let task = worker(&repo, &home, 1);
    commit(&task);
    repo.git(&["merge", "--ff-only", &task.branch]);
    let held = check(&repo, &home, &task, RELEASED);
    assert!(
        !held.removed && held.reason.contains("remote destination"),
        "{held:?}"
    );
    assert_eq!(remote.git(&["rev-parse", "HEAD"]), remote_tip);
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    assert!(check(&repo, &home, &task, RELEASED)
        .reason
        .contains("verified"));
}

#[test]
fn interrupted_removal_never_deletes_a_replacement_or_a_remaining_branch() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let mut task = worker(&repo, &home, 1);
    task.assignment
        .as_mut()
        .unwrap()
        .cleanup
        .as_mut()
        .unwrap()
        .removing = true;
    Store::open(&home).unwrap().put(task.clone()).unwrap();
    repo.git(&["worktree", "remove", &task.path]);
    let receipt = check(&repo, &home, &task, RELEASED);
    assert!(receipt.removed && receipt.branch_kept);
    let saved = records(&home).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].status, TaskStatus::Archived);
    assert_eq!(check(&repo, &home, &saved[0], RELEASED), receipt);
    repo.git(&["worktree", "add", &task.path, &task.branch]);
    check(&repo, &home, &task, RELEASED);
    assert!(Path::new(&task.path).is_dir());
}

#[test]
fn changed_tip_or_new_reservation_during_review_blocks_removal() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let task = worker(&repo, &home, 1);
    let held = inspect(&repo.registry, &home, &task, RELEASED, 100, |remove| {
        commit(&task);
        remove()
    })
    .unwrap();
    assert!(!held.removed && held.reason.contains("tip"), "{held:?}");
    assert!(Path::new(&task.path).exists());
    let next = worker(&repo, &home, 2);
    let result = inspect(&repo.registry, &home, &next, RELEASED, 101, |remove| {
        set_pin(&home, &repo.space_root(), "space", &next.id, "run-2", true).unwrap();
        remove()
    });
    assert!(result.is_err());
    assert!(Path::new(&next.path).exists());
}

#[test]
fn missing_directory_is_marked_but_unclaimed_checkout_is_never_adopted() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let owned = worker(&repo, &home, 1);
    let orphan = worker(&repo, &home, 2);
    Store::open(&home).unwrap().forget(&orphan.id).unwrap();
    repo.git(&["worktree", "remove", &owned.path]);
    let receipt = check(&repo, &home, &owned, RELEASED);
    assert!(!receipt.removed && receipt.reason.contains("missing"));
    let extra = Path::new(&owned.path).parent().unwrap().join("interrupted");
    std::fs::create_dir(&extra).unwrap();
    let rows = reconcile(&repo.registry, &repo.space_root(), &home, |_, _| None).unwrap();
    assert!(rows.iter().any(|r| r.reason == InventoryReason::Unclaimed));
    assert!(rows
        .iter()
        .any(|r| r.orphan_path.as_ref() == Some(&to_canon(&extra))));
    assert!(extra.exists() && Path::new(&orphan.path).is_dir());
}

#[test]
fn branch_refusal_records_partial_success_and_never_retries_the_delete() {
    let repo = TestRepo::new();
    let (_dir, home) = scratch();
    let task = worker(&repo, &home, 1);
    repo.git(&["branch", "behind", "HEAD"]);
    repo.git(&["branch", "--set-upstream-to=behind", &task.branch]);
    commit(&task);
    repo.git(&["merge", "--ff-only", &task.branch]);
    let receipt = check(&repo, &home, &task, RELEASED);
    assert!(receipt.removed && receipt.branch_kept, "{receipt:?}");
    let saved = records(&home).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].status, TaskStatus::Archived);
    assert_eq!(check(&repo, &home, &saved[0], RELEASED), receipt);
    assert!(!repo.git(&["branch", "--list", &task.branch]).is_empty());
}
