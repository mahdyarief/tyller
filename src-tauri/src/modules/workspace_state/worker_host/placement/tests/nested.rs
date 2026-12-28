use super::*;

#[test]
fn nested_repository_uses_shared_space_root_for_one_worker() {
    let (_tmp, root) = scratch();
    let repo = root.join("IDrouter");
    std::fs::create_dir(&repo).unwrap();
    crate::modules::git::testutil::git_in(&repo, &["init", "-q"]);
    let registry = WorkspaceRegistry::default();
    registry.authorize(&root).unwrap();
    let space = crate::modules::fs::to_canon(&root);
    let member = Member {
        task: Some(1),
        ..Default::default()
    };
    let plans = review(
        Some(&registry),
        &space,
        "nested",
        "host",
        &[member],
        &tasks::TaskLists::default(),
    )
    .unwrap();
    assert_eq!(plans[0].path(), space);
    assert!(plans[0].plan.is_none() && plans[0].implicit_shared);
    assert!(!root.join(".git").exists());
}
