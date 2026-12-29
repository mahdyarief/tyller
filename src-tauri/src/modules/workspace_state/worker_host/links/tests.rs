use super::*;
use crate::modules::git::testutil::git_in;

#[test]
fn an_origin_on_github_gives_an_address_without_a_secret() {
    let of = |url: &str| web_address(&format!("remote.fork.url x\nremote.origin.url {url}\n"));
    let page = Some("https://github.com/o/r".to_owned());
    for url in [
        "git@github.com:o/r.git",
        "ssh://git@github.com/o/r.git",
        "https://github.com/o/r",
        "https://me:secret@github.com/o/r.git/",
    ] {
        assert_eq!(of(url), page, "{url}");
    }
    for url in [
        "/srv/r.git",
        "git@gitlab.com:o/r.git",
        "https://github.com/o",
        "",
    ] {
        assert_eq!(of(url), None, "{url}");
    }
}

#[test]
fn a_worktree_gives_only_the_commits_of_its_worker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap().join("main");
    std::fs::create_dir(&root).unwrap();
    let commit = |at: &Path, name: &str| {
        std::fs::write(at.join(name), name).unwrap();
        git_in(at, &["add", name]);
        git_in(at, &["commit", "-m", name]);
        git_in(at, &["rev-parse", "HEAD"]).trim().to_owned()
    };
    git_in(&root, &["init", "-b", "main"]);
    let base = commit(&root, "base");
    let tree = root.with_file_name("tree");
    let tree_path = tree.to_str().unwrap().to_owned();
    git_in(&root, &["worktree", "add", "-b", "work", &tree_path]);
    let registry = WorkspaceRegistry::default();
    registry.authorize(&tree).unwrap();
    let place = Place {
        space: "s".into(),
        task: 1,
        path: tree_path.clone(),
        base,
        branch: "work".into(),
        into: Some("refs/heads/main".into()),
    };
    assert_eq!(commits(&registry, &place), Some(vec![]));
    let first = commit(&tree, "first");
    // Somebody else goes on with main, and the worker takes that in.
    commit(&root, "other");
    git_in(&tree, &["merge", "main", "-m", "take in main"]);
    let second = commit(&tree, "second");
    assert_eq!(
        commits(&registry, &place),
        Some(vec![first.clone(), second.clone()])
    );
    git_in(
        &root,
        &["remote", "add", "origin", "git@github.com:o/r.git"],
    );
    let linked = commits(&registry, &place).unwrap();
    assert_eq!(linked[1], format!("https://github.com/o/r/commit/{second}"));
    for number in 0..12 {
        commit(&tree, &format!("more{number}"));
    }
    assert_eq!(commits(&registry, &place).unwrap().len(), MAX_LINKS);
    let gone = Place {
        path: root.with_file_name("gone").to_str().unwrap().into(),
        ..place
    };
    assert_eq!(commits(&registry, &gone), None);
}

#[test]
fn a_report_and_an_end_name_the_place_once_and_a_shared_folder_none() {
    let mut host = Workers::default();
    let dir = tempfile::tempdir().unwrap();
    host.tasks.ensure("s", dir.path().join("tasks.json"));
    host.ensure_tasklist("s", dir.path().join("list.json"));
    let mut places = Vec::new();
    for run in ["own", "shared"] {
        let mut live = super::super::tests::live("s");
        if run == "own" {
            live.talk.checkout = Some(placement::Summary {
                root: "/r".into(),
                task: Some(1),
                path: "/r/tree".into(),
                branch: Some("work".into()),
                base: Some("983618b".into()),
                integration_ref: None,
                dirty: false,
                approved_automatically: false,
                low_disk: false,
                exited: false,
                history: Vec::new(),
                pin: None,
                state: "assigned".into(),
            });
        }
        host.live.insert(run.into(), live);
        let started = task_list::WorkerEvent::Started { run: run.into() };
        host.tasklists.run_event("s", run, run, started, true, 1);
        assert!(host.take_places().is_empty(), "it only started");
        let done = task_list::WorkerEvent::ReportedDone { run: run.into() };
        host.tasklists.run_event("s", run, run, done, true, 2);
        places.extend(host.take_places());
    }
    assert_eq!(places.len(), 1);
    assert_eq!(
        (places[0].path.as_str(), places[0].branch.as_str()),
        ("/r/tree", "work")
    );
    assert!(host.take_places().is_empty());
    let (task, revision) = {
        let task = host.tasklists.task("s", places[0].task).unwrap();
        (task.id, task.revision)
    };
    let found = ["983618b".to_owned()];
    assert!(host.tasklists.found_commits("s", task, "work", &found, 9));
    assert!(!host.tasklists.found_commits("s", task, "work", &found, 9));
    let linked = host.tasklists.task("s", task).unwrap();
    assert_eq!((linked.revision, &linked.links[..]), (revision, &found[..]));
}
