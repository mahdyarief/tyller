use super::*;

const PORCELAIN: &str = "worktree /repo\nHEAD aaaaaaaa\nbranch refs/heads/main\n\nworktree /wt/feature\nHEAD bbbbbbbb\nbranch refs/heads/feature/x\nlocked in use by task\n\nworktree /wt/detached\nHEAD cccccccc\ndetached\nlocked\n\nworktree /wt/gone\nHEAD dddddddd\ndetached\nprunable gitdir file points to non-existent location\n\nworktree /bare\nbare\n";

#[test]
fn regenerable_means_a_dependency_or_cache_directory_anywhere_in_the_path() {
    for yes in [
        "node_modules/",
        "target/",
        ".venv/",
        "apps/web/node_modules/",
        "pkg/__pycache__/",
        ".next/",
        "node_modules/pkg/index.js",
    ] {
        assert!(is_regenerable(yes), "{yes}");
    }
    for no in [
        ".env",
        "local.sqlite",
        "data/",
        "secrets/prod.key",
        "dist/",
        "build/",
        "targets.txt",
        "my_node_modules/",
    ] {
        assert!(!is_regenerable(no), "{no}");
    }
}

#[test]
fn the_ignored_summary_counts_both_kinds_and_samples_only_the_data() {
    let mut listing = Vec::new();
    listing.extend_from_slice(b".env\0node_modules/\0local.sqlite\0target/\0\0");
    for i in 0..40 {
        listing.extend_from_slice(format!("data/f{i}\0").as_bytes());
    }
    let summary = summarize_ignored(&listing, |_| false);
    assert_eq!(summary.total, 42);
    assert_eq!(summary.regenerable, 2);
    assert_eq!(summary.sample.len(), MAX_IGNORED_SAMPLE);
    assert_eq!(&summary.sample[..2], [".env", "local.sqlite"]);
    assert_eq!(summarize_ignored(b"", |_| false), IgnoredSummary::default());
}

#[test]
fn existence_is_looked_up_through_the_workspace_env() {
    let dir = tempfile::tempdir().unwrap();
    let here = dir.path().to_string_lossy().into_owned();
    assert!(entry_exists(&WorkspaceEnv::Local, &here));
    assert!(!entry_exists(
        &WorkspaceEnv::Local,
        &format!("{here}/missing")
    ));
}

#[test]
fn parses_every_flag_of_the_porcelain_listing() {
    let entries = parse_worktree_list(PORCELAIN);
    assert_eq!(entries.len(), 5);
    assert!(entries[0].is_main && !entries[1].is_main);
    assert_eq!(entries[0].branch.as_deref(), Some("main"));
    assert_eq!(entries[0].head.as_deref(), Some("aaaaaaaa"));
    assert_eq!(entries[1].branch.as_deref(), Some("feature/x"));
    assert!(entries[1].locked);
    assert_eq!(entries[1].lock_reason.as_deref(), Some("in use by task"));
    assert!(entries[2].detached && entries[2].locked);
    assert_eq!(entries[2].lock_reason, None);
    assert!(entries[3].prunable);
    assert_eq!(
        entries[3].prunable_reason.as_deref(),
        Some("gitdir file points to non-existent location")
    );
    assert!(entries[4].bare);
}

#[test]
fn paths_with_spaces_and_unicode_survive_parsing() {
    let entries =
        parse_worktree_list("worktree /tmp/my repo/caf\u{e9}\nHEAD abc\nbranch refs/heads/main\n");
    assert_eq!(entries[0].path, "/tmp/my repo/caf\u{e9}");
}

#[test]
fn empty_listing_parses_to_nothing() {
    assert!(parse_worktree_list("").is_empty());
    assert!(parse_worktree_list("\n\n").is_empty());
}

#[test]
fn include_patterns_are_confined_to_the_repository() {
    for ok in [
        ".env",
        ".env.*",
        "config/local.json",
        "apps/*/.env",
        "**/.env.local",
        "dir/",
    ] {
        assert!(validate_include_pattern(ok).is_ok(), "{ok}");
    }
    for bad in [
        "",
        "/etc/passwd",
        "../secret",
        "a/../../b",
        "./x",
        "!x",
        ".git/config",
        "sub/.GIT/hooks",
        "C:/Windows",
        "a\\b",
        "a//b",
        "x\0y",
    ] {
        assert!(validate_include_pattern(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn static_prefix_stops_at_the_first_wildcard_directory() {
    assert_eq!(static_prefix(".env"), "");
    assert_eq!(static_prefix("**/.env"), "");
    assert_eq!(static_prefix("apps/web/.env*"), "apps/web");
    assert_eq!(static_prefix("apps/*/.env"), "apps");
    assert_eq!(static_prefix("a/b/c/*.json"), "a/b/c");
}

#[test]
fn walk_depth_counts_the_components_a_pattern_can_reach() {
    assert_eq!(walk_depth(".env.*", ""), Some(1));
    assert_eq!(walk_depth("*/.env", ""), Some(2));
    assert_eq!(walk_depth("apps/*/.env", "apps"), Some(2));
    assert_eq!(walk_depth("apps/web/.env*", "apps/web"), Some(1));
    assert_eq!(walk_depth("a/b/c/*.json", "a/b/c"), Some(1));
    assert_eq!(walk_depth("**/.env", ""), None);
    assert_eq!(walk_depth("apps/**/.env", "apps"), None);
    assert_eq!(walk_depth("{a,b/c}/.env", ""), None);
}

fn sources(files: &[&str]) -> (tempfile::TempDir, PathBuf, tempfile::TempDir, PathBuf) {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let src_root = std::fs::canonicalize(src.path()).unwrap();
    let dst_root = std::fs::canonicalize(dst.path()).unwrap();
    for file in files {
        let path = src_root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x\n").unwrap();
    }
    (src, src_root, dst, dst_root)
}

#[test]
fn a_single_star_stays_inside_one_directory_and_a_double_star_crosses_them() {
    let files = [
        "apps/a/.env",
        "apps/a/deep/.env",
        "apps/a/deep/er/.env",
        ".env.local",
        "sub/.env.local",
        "top.local",
        "sub/nested.local",
    ];
    let (_s, src, _d, dst) = sources(&files);
    let report = copy_included(
        &src,
        &dst,
        &["apps/*/.env".into(), ".env.*".into(), "*.local".into()],
    );
    assert_eq!(
        report.copied,
        vec![".env.local", "apps/a/.env", "top.local"],
        "{report:?}"
    );

    let (_s, src, _d, dst) = sources(&files);
    let report = copy_included(&src, &dst, &["apps/**/.env".into()]);
    assert_eq!(
        report.copied,
        vec!["apps/a/.env", "apps/a/deep/.env", "apps/a/deep/er/.env"]
    );
}

#[test]
fn a_wildcard_include_never_walks_the_repository_dependency_and_cache_trees() {
    let (_s, src, _d, dst) = sources(&[
        "src/.env.local",
        "target/debug/.env.local",
        "node_modules/pkg/.env.local",
        ".venv/lib/.env.local",
        ".cache/x/.env.local",
        "packages/web/.next/.env.local",
        "packages/web/.env.local",
    ]);
    let report = copy_included(&src, &dst, &["**/.env.local".into()]);
    assert_eq!(
        report.copied,
        vec!["packages/web/.env.local", "src/.env.local"],
        "{report:?}"
    );
    assert!(!dst.join("target").exists() && !dst.join(".venv").exists());
}

#[test]
fn a_probe_is_conclusive_only_when_git_finished_it() {
    use crate::modules::git::types::GitOutput;
    let output = |exit_code, timed_out, truncated| GitOutput {
        stdout: Vec::new(),
        stderr: Vec::new(),
        exit_code,
        timed_out,
        truncated,
    };
    assert!(probe_conclusive(&output(Some(0), false, false)));
    assert!(!probe_conclusive(&output(Some(1), false, false)));
    assert!(!probe_conclusive(&output(None, false, false)));
    assert!(!probe_conclusive(&output(Some(0), true, false)));
    assert!(!probe_conclusive(&output(Some(0), false, true)));
}

#[test]
fn project_slug_is_stable_readable_and_distinguishes_same_named_repos() {
    let a = default_location_slug(Path::new("/work/one/My App"));
    let b = default_location_slug(Path::new("/work/two/My App"));
    assert!(a.starts_with("my-app-"));
    assert_ne!(a, b);
    assert_eq!(a, default_location_slug(Path::new("/work/one/My App")));
}

#[test]
fn claimed_directories_never_collide() {
    let dir = tempfile::tempdir().unwrap();
    let first = claim_directory(dir.path(), "task").unwrap();
    let second = claim_directory(dir.path(), "task").unwrap();
    let third = claim_directory(dir.path(), "task").unwrap();
    assert_eq!(first.file_name().unwrap(), "task");
    assert_eq!(second.file_name().unwrap(), "task-2");
    assert_eq!(third.file_name().unwrap(), "task-3");
}

#[test]
fn status_parsing_separates_changes_from_untracked_and_skips_rename_sources() {
    let bytes = b" M src/a.rs\0A  new.rs\0?? scratch.txt\0R  moved.rs\0old.rs\0 D gone.rs\0!! ignored\0UU both.rs\0";
    let (changed, untracked) = parse_status_v1(bytes);
    assert_eq!(untracked, 1);
    let paths: Vec<_> = changed
        .iter()
        .map(|c| (c.path.as_str(), c.status))
        .collect();
    assert_eq!(
        paths,
        vec![
            ("src/a.rs", FileStatus::Modified),
            ("new.rs", FileStatus::Added),
            ("moved.rs", FileStatus::Renamed),
            ("gone.rs", FileStatus::Deleted),
            ("both.rs", FileStatus::Unmerged),
        ]
    );
}

#[test]
fn copying_respects_confinement_and_never_overwrites() {
    let src = tempfile::tempdir().unwrap();
    let dst = tempfile::tempdir().unwrap();
    let src_root = std::fs::canonicalize(src.path()).unwrap();
    let dst_root = std::fs::canonicalize(dst.path()).unwrap();
    std::fs::write(src_root.join(".env"), "SECRET=1\n").unwrap();
    std::fs::create_dir_all(src_root.join("apps/web")).unwrap();
    std::fs::write(src_root.join("apps/web/.env.local"), "A=1").unwrap();
    std::fs::create_dir_all(src_root.join("node_modules/x")).unwrap();
    std::fs::write(src_root.join("node_modules/x/.env.local"), "skip me").unwrap();
    std::fs::write(dst_root.join("keep.txt"), "mine").unwrap();
    std::fs::write(src_root.join("keep.txt"), "theirs").unwrap();
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("stolen"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path().join("stolen"), src_root.join("link")).unwrap();
        std::os::unix::fs::symlink(outside.path(), src_root.join("dir-link")).unwrap();
        let report = copy_included(
            &src_root,
            &dst_root,
            &["link".into(), "dir-link/stolen".into()],
        );
        assert!(report.copied.is_empty());
        let reasons: Vec<_> = report.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert_eq!(reasons, vec!["outside-repository", "symlink"]);
        assert!(!dst_root.join("stolen").exists());
    }
    let report = copy_included(
        &src_root,
        &dst_root,
        &[
            ".env".into(),
            "**/.env.local".into(),
            "keep.txt".into(),
            "missing".into(),
        ],
    );
    assert_eq!(report.copied, vec![".env", "apps/web/.env.local"]);
    assert_eq!(report.skipped.len(), 1);
    assert_eq!(report.skipped[0].reason, "already-exists");
    assert_eq!(
        std::fs::read_to_string(dst_root.join("keep.txt")).unwrap(),
        "mine"
    );
    assert_eq!(
        std::fs::read_to_string(dst_root.join(".env")).unwrap(),
        "SECRET=1\n"
    );
    assert!(!dst_root.join("node_modules").exists());
}

use super::super::testutil::{git_in, scratch, TestRepo};

#[test]
fn a_tag_does_not_prove_integration_even_with_force() {
    let repo = TestRepo::new();
    let (_keep, base) = scratch();
    let path = base.join("worker");
    let name = path.to_str().unwrap();
    repo.git(&["worktree", "add", "-b", "worker", name]);
    git_in(&path, &["commit", "--allow-empty", "-m", "task"]);
    git_in(&path, &["tag", "saved"]);
    list(&repo.registry, &repo.path(), &repo.ws).unwrap();
    let report = remove(&repo.registry, &repo.path(), name, true, &repo.ws).unwrap();
    assert!(!report.removed && path.exists());
    assert!(report.inconclusive.iter().any(|s| s == "integration-ref"));
    let checked = repo.remove_manual(name, Default::default());
    assert!(checked.blockers.contains(&RemoveBlocker::Unmerged));
}

fn worker_fixture() -> (TestRepo, tempfile::TempDir, PathBuf) {
    let repo = TestRepo::new();
    let (keep, base) = scratch();
    let path = base.join("worker");
    repo.git(&["worktree", "add", "-b", "worker", path.to_str().unwrap()]);
    list(&repo.registry, &repo.path(), &repo.ws).unwrap();
    (repo, keep, path)
}

fn recorded(tip: &str) -> RemovalTarget<'_> {
    RemovalTarget {
        branch: "worker",
        expected_tip: tip,
        initial_tip: None,
        integration_ref: "refs/heads/main",
        publication: Publication::LocalOnly,
        created_by_tyller: true,
        usage: Usage::Released,
    }
}

#[test]
fn recorded_destination_rejects_squash_wrong_branch_and_stale_publication() {
    let (repo, _keep, path) = worker_fixture();
    let name = path.to_str().unwrap();
    let check =
        |target| preview_removal(&repo.registry, &repo.path(), name, &repo.ws, target).unwrap();
    let base = repo.git(&["rev-parse", "HEAD"]);
    std::fs::write(path.join("README.md"), "task").unwrap();
    git_in(&path, &["commit", "-am", "task"]);
    let tip = repo.git(&["rev-parse", "worker"]);
    let mut target = recorded(tip.trim());
    repo.git(&["branch", "other", "worker"]);
    repo.write("README.md", "task");
    repo.commit_all("squash with the same tree");
    assert!(check(target).blockers.contains(&RemoveBlocker::Unmerged));
    target.integration_ref = "refs/heads/other";
    assert!(check(target).blockers.is_empty());
    repo.git(&["update-ref", "refs/remotes/origin/main", base.trim()]);
    let remote = |fresh_tip| Publication::Remote {
        tracking_ref: "refs/remotes/origin/main",
        fresh_tip,
    };
    target.publication = remote(Some(base.trim()));
    assert!(check(target).blockers.contains(&RemoveBlocker::Unpublished));
    target.publication = remote(Some(tip.trim()));
    assert!(check(target)
        .blockers
        .contains(&RemoveBlocker::StaleTrackingRef));
    repo.git(&["update-ref", "refs/remotes/origin/main", tip.trim()]);
    assert!(check(target).blockers.is_empty());
    target.publication = remote(None);
    assert!(check(target)
        .blockers
        .contains(&RemoveBlocker::StaleTrackingRef));
    target.expected_tip = base.trim();
    assert!(check(target).blockers.contains(&RemoveBlocker::ChangedTip));
    assert!(path.is_dir());
}

#[test]
fn preview_keeps_active_dirty_ignored_locked_and_revoked_checkouts() {
    let (repo, _keep, path) = worker_fixture();
    let name = path.to_str().unwrap();
    let check = |target| preview_removal(&repo.registry, &repo.path(), name, &repo.ws, target);
    let tip = repo.git(&["rev-parse", "HEAD"]);
    let mut target = recorded(tip.trim());
    target.initial_tip = Some(tip.trim());
    target.publication = Publication::Unknown;
    assert!(check(target).unwrap().blockers.is_empty());
    for (usage, reason) in [
        (Usage::LiveProcess, RemoveBlocker::LiveProcess),
        (Usage::OpenTab, RemoveBlocker::OpenTab),
        (Usage::Unknown, RemoveBlocker::Inconclusive),
    ] {
        target.usage = usage;
        assert!(check(target).unwrap().blockers.contains(&reason));
    }
    target.usage = Usage::Released;
    std::fs::write(path.join(".gitignore"), "private\n").unwrap();
    std::fs::write(path.join("private"), "keep").unwrap();
    std::fs::write(path.join("README.md"), "stage").unwrap();
    git_in(&path, &["add", "README.md"]);
    std::fs::write(path.join("README.md"), "edit").unwrap();
    let index =
        PathBuf::from(git_in(&path, &["rev-parse", "--absolute-git-dir"]).trim()).join("index");
    let before = std::fs::read(&index).unwrap();
    let report = check(target).unwrap();
    for reason in [
        RemoveBlocker::DirtyIndex,
        RemoveBlocker::Edits,
        RemoveBlocker::Untracked,
        RemoveBlocker::Ignored,
    ] {
        assert!(report.blockers.contains(&reason), "{report:?}");
    }
    assert_eq!(std::fs::read(index).unwrap(), before);
    repo.git(&["worktree", "lock", name]);
    assert!(check(target)
        .unwrap()
        .blockers
        .contains(&RemoveBlocker::Locked));
    repo.git(&["worktree", "unlock", name]);
    assert!(repo.registry.revoke_derived(&path));
    assert!(check(target).is_err());
    assert!(!repo.registry.is_authorized(&path));
}

#[test]
fn verified_removal_rechecks_usage_and_preserves_foreign_branches() {
    for owned in [false, true] {
        let (repo, _keep, path) = worker_fixture();
        let name = path.to_str().unwrap();
        let tip = repo.git(&["rev-parse", "HEAD"]);
        let mut target = recorded(tip.trim());
        target.created_by_tyller = owned;
        let attempt = |target| {
            remove_verified(&repo.registry, &repo.path(), name, &repo.ws, || Ok(target)).unwrap()
        };
        let (blocked, deleted) = attempt(RemovalTarget {
            usage: Usage::OpenTab,
            ..target
        });
        assert!(!blocked.removed && !deleted && path.is_dir());
        let (removed, deleted) = attempt(target);
        assert!(removed.removed && !path.exists(), "{removed:?}");
        assert!(!repo.registry.is_authorized(&path));
        assert_eq!(deleted, owned);
        assert_eq!(
            repo.git(&["branch", "--list", "worker"]).trim().is_empty(),
            owned
        );
        assert!(
            remove_verified(&repo.registry, &repo.path(), name, &repo.ws, || Ok(target)).is_err()
        );
    }
}

#[test]
fn archive_preview_never_snapshots_or_grants_access() {
    use super::super::task_worktree::{self as tasks, TaskCreateRequest};
    let repo = TestRepo::new();
    let (_keep, home) = scratch();
    let task = tasks::create(
        &repo.registry,
        &repo.path(),
        &TaskCreateRequest {
            name: "preview".into(),
            base: None,
        },
        &repo.ws,
        &home,
    )
    .unwrap()
    .task;
    let tip = repo.git(&["rev-parse", "HEAD"]);
    let target = RemovalTarget {
        branch: &task.branch,
        ..recorded(tip.trim())
    };
    let refs = repo.git(&["show-ref"]);
    let store = home.join(".tyller/task-worktrees.json");
    let before = std::fs::read(&store).unwrap();
    let preview = || tasks::preview_archive(&repo.registry, &task, &repo.ws, target);
    assert!(preview().unwrap().blockers.is_empty());
    assert_eq!(refs, repo.git(&["show-ref"]));
    assert_eq!(before, std::fs::read(store).unwrap());
    assert!(repo.registry.revoke_derived(Path::new(&task.path)));
    assert!(preview().is_err());
    assert!(!repo.registry.is_authorized(Path::new(&task.path)));
    repo.registry
        .authorize_derived(Path::new(&task.path), &repo.root)
        .unwrap();
    let request = ManualRemoval {
        branch: task.branch.clone(),
        expected_tip: tip.trim().to_string(),
        integration_ref: "refs/heads/main".into(),
    };
    let opened = open_worktree(&repo.registry, &repo.path(), &repo.ws).unwrap();
    let blocked = tasks::archive_verified(
        &repo.registry,
        &repo.path(),
        &task.id,
        &repo.ws,
        &home,
        |_| Ok(Some(request.target(&opened, Usage::OpenTab))),
    )
    .unwrap();
    assert!(!blocked.removal.removed);
    assert!(blocked.removal.blockers.contains(&RemoveBlocker::OpenTab));
    let archived = tasks::archive_verified(
        &repo.registry,
        &repo.path(),
        &task.id,
        &repo.ws,
        &home,
        |_| Ok(Some(request.target(&opened, Usage::Released))),
    )
    .unwrap();
    assert!(archived.removal.removed);
    assert!(!Path::new(&task.path).exists());
}

#[test]
fn submodules_and_offline_folders_cannot_be_forced_away() {
    let (repo, _keep, path) = worker_fixture();
    let name = path.to_str().unwrap();
    let tip = repo.git(&["rev-parse", "HEAD"]);
    git_in(
        &path,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            "160000",
            tip.trim(),
            "nested",
        ],
    );
    let report = remove(&repo.registry, &repo.path(), name, true, &repo.ws).unwrap();
    assert!(report.blockers.contains(&RemoveBlocker::Submodule));
    let offline = path.with_file_name("offline");
    std::fs::rename(&path, &offline).unwrap();
    let report = remove(&repo.registry, &repo.path(), name, true, &repo.ws).unwrap();
    assert!(report.blockers.contains(&RemoveBlocker::Inconclusive));
    assert!(repo
        .git(&["worktree", "list", "--porcelain"])
        .contains("refs/heads/worker"));
}

impl TestRepo {
    /// Simulate confirmation of the fixture's explicit main destination.
    pub(crate) fn remove_manual(&self, path: &str, limits: RemoveLimits) -> WorktreeRemoveReport {
        let entry = list(&self.registry, &self.path(), &self.ws)
            .unwrap()
            .into_iter()
            .find(|entry| Path::new(&entry.path) == Path::new(path))
            .unwrap();
        let request = ManualRemoval {
            branch: entry.branch.unwrap(),
            expected_tip: entry.head.unwrap(),
            integration_ref: "refs/heads/main".into(),
        };
        remove_manual(
            &self.registry,
            &self.path(),
            path,
            &self.ws,
            &request,
            limits,
            || Usage::Released,
        )
        .unwrap()
    }
}

#[test]
fn manual_removal_requires_the_selected_destination_and_rechecks_usage() {
    let (repo, _keep, path) = worker_fixture();
    let name = path.to_str().unwrap();
    let mut request = ManualRemoval {
        branch: "worker".into(),
        expected_tip: repo.git(&["rev-parse", "worker"]).trim().into(),
        integration_ref: String::new(),
    };
    let attempt = |request: &ManualRemoval, usage: &dyn Fn() -> Usage| {
        remove_manual(
            &repo.registry,
            &repo.path(),
            name,
            &repo.ws,
            request,
            Default::default(),
            usage,
        )
        .unwrap()
    };
    assert!(attempt(&request, &|| Usage::Released)
        .inconclusive
        .iter()
        .any(|s| s == "integration-ref"));
    request.integration_ref = "refs/heads/main".into();
    let checked = std::cell::Cell::new(false);
    let active = attempt(&request, &|| {
        if checked.replace(true) {
            Usage::LiveProcess
        } else {
            Usage::Released
        }
    });
    assert!(!active.removed && active.blockers.contains(&RemoveBlocker::LiveProcess));
    assert!(attempt(&request, &|| Usage::OpenTab)
        .blockers
        .contains(&RemoveBlocker::OpenTab));
    git_in(&path, &["commit", "--allow-empty", "-m", "new tip"]);
    assert!(attempt(&request, &|| Usage::Released)
        .blockers
        .contains(&RemoveBlocker::ChangedTip));
    request.expected_tip = repo.git(&["rev-parse", "worker"]).trim().into();
    assert!(attempt(&request, &|| Usage::Released)
        .blockers
        .contains(&RemoveBlocker::Unmerged));
    repo.git(&["branch", "integrated", "worker"]);
    request.integration_ref = "refs/heads/integrated".into();
    assert!(attempt(&request, &|| Usage::Released).removed);
    assert!(!repo.registry.is_authorized(&path));
}

#[test]
fn an_empty_new_branch_needs_no_remote_contact_but_a_task_commit_does() {
    use super::super::task_worktree::{self as tasks, TaskCreateRequest};
    let repo = TestRepo::new();
    let (_keep, home) = scratch();
    repo.git(&["remote", "add", "origin", "offline-fixture"]);
    let create = |name: &str| {
        tasks::create(
            &repo.registry,
            &repo.path(),
            &TaskCreateRequest {
                name: name.into(),
                base: None,
            },
            &repo.ws,
            &home,
        )
        .unwrap()
        .task
    };
    let empty = create("empty");
    assert!(repo.remove_manual(&empty.path, Default::default()).removed);
    let edited = create("edited");
    git_in(
        Path::new(&edited.path),
        &["commit", "--allow-empty", "-m", "change"],
    );
    repo.git(&["branch", "reviewed", &edited.branch]);
    let request = ManualRemoval {
        integration_ref: "refs/heads/reviewed".into(),
        branch: edited.branch.clone(),
        expected_tip: repo.git(&["rev-parse", &edited.branch]).trim().into(),
    };
    let report = remove_manual(
        &repo.registry,
        &repo.path(),
        &edited.path,
        &repo.ws,
        &request,
        Default::default(),
        || Usage::Released,
    )
    .unwrap();
    assert!(!report.removed);
    assert!(report.inconclusive.iter().any(|s| s == "publication"));
}
