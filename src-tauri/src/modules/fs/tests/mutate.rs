use super::*;
use std::sync::Arc;

fn local() -> Arc<dyn Workspace> {
    backend_for(&WorkspaceEnv::Local)
}

fn at(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn s(p: std::path::PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

fn move_path(
    root: &Path,
    from: &Path,
    to: &Path,
    expected_conflict: Option<&str>,
) -> Result<FsMoveResult, String> {
    let root = local().canonicalize(&at(root)).unwrap();
    fs_move_impl(
        &*local(),
        &s(from.to_path_buf()),
        &s(to.to_path_buf()),
        &root,
        expected_conflict,
    )
}

fn conflict(result: FsMoveResult) -> (bool, String) {
    match result {
        FsMoveResult::Conflict { replaceable, token } => (replaceable, token),
        FsMoveResult::Moved => panic!("expected conflict"),
    }
}

#[test]
fn create_file_makes_empty_and_refuses_to_clobber() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("new.txt");
    create_file(&*local(), &at(&f)).expect("create");
    assert!(f.exists());
    assert_eq!(std::fs::read(&f).unwrap(), b"");

    // A second create must error, not truncate existing content.
    std::fs::write(&f, b"data").unwrap();
    let err = create_file(&*local(), &at(&f)).unwrap_err();
    assert!(err.contains("already exists"), "got: {err}");
    assert_eq!(std::fs::read(&f).unwrap(), b"data");
}

#[test]
fn create_dir_builds_nested_chain_and_refuses_existing() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("a/b/c");
    create_dir(&*local(), &at(&nested)).expect("create dir");
    assert!(nested.is_dir());
    let err = create_dir(&*local(), &at(&nested)).unwrap_err();
    assert!(err.contains("already exists"), "got: {err}");
}

#[test]
fn rename_moves_and_never_overwrites() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("a.txt");
    let to = dir.path().join("b.txt");
    std::fs::write(&from, b"payload").unwrap();

    rename(&*local(), &at(&from), &at(&to)).expect("rename");
    assert!(!from.exists());
    assert_eq!(std::fs::read(&to).unwrap(), b"payload");

    // Missing source is reported, not silently ignored.
    let err = rename(&*local(), &at(&from), &at(&dir.path().join("c.txt"))).unwrap_err();
    assert!(err.contains("not found"), "got: {err}");

    // Refusing to overwrite an existing target is the data-loss guard.
    let occupied = dir.path().join("keep.txt");
    std::fs::write(&occupied, b"keep").unwrap();
    let err = rename(&*local(), &at(&to), &at(&occupied)).unwrap_err();
    assert!(err.contains("already exists"), "got: {err}");
    assert_eq!(std::fs::read(&occupied).unwrap(), b"keep");
    assert!(to.exists());
}

#[test]
fn move_reports_conflict_without_changing_either_file() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from.txt");
    let to = dir.path().join("to.txt");
    std::fs::write(&from, b"from").unwrap();
    std::fs::write(&to, b"to").unwrap();

    let result = move_path(dir.path(), &from, &to, None).unwrap();

    assert!(conflict(result).0);
    assert_eq!(std::fs::read(from).unwrap(), b"from");
    assert_eq!(std::fs::read(to).unwrap(), b"to");
}

#[cfg(unix)]
#[test]
fn move_treats_a_broken_destination_symlink_as_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from.txt");
    let to = dir.path().join("to.txt");
    std::fs::write(&from, b"from").unwrap();
    std::os::unix::fs::symlink(dir.path().join("missing"), &to).unwrap();

    let result = move_path(dir.path(), &from, &to, None).unwrap();

    assert!(conflict(result).0);
    assert_eq!(std::fs::read(from).unwrap(), b"from");
    assert!(std::fs::symlink_metadata(to)
        .unwrap()
        .file_type()
        .is_symlink());
}

#[test]
fn move_result_serializes_the_frontend_contract() {
    assert_eq!(
        serde_json::to_value(FsMoveResult::Conflict {
            replaceable: false,
            token: "opaque".into()
        })
        .unwrap(),
        serde_json::json!({
            "status": "conflict",
            "replaceable": false,
            "token": "opaque"
        })
    );
    assert_eq!(
        serde_json::to_value(FsMoveResult::Moved).unwrap(),
        serde_json::json!({ "status": "moved" })
    );
}

#[test]
fn move_replaces_a_file_after_explicit_approval() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from.txt");
    let to = dir.path().join("to.txt");
    std::fs::write(&from, b"new").unwrap();
    std::fs::write(&to, b"old").unwrap();

    let (_, token) = conflict(move_path(dir.path(), &from, &to, None).unwrap());
    let result = move_path(dir.path(), &from, &to, Some(&token)).unwrap();

    assert_eq!(result, FsMoveResult::Moved);
    assert!(!from.exists());
    assert_eq!(std::fs::read(to).unwrap(), b"new");
}

#[test]
fn move_does_not_replace_a_conflict_that_changed_after_approval() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from.txt");
    let to = dir.path().join("to.txt");
    std::fs::write(&from, b"new").unwrap();
    std::fs::write(&to, b"old").unwrap();
    let (_, token) = conflict(move_path(dir.path(), &from, &to, None).unwrap());
    std::fs::write(&to, b"changed after prompt").unwrap();

    let result = move_path(dir.path(), &from, &to, Some(&token)).unwrap();

    assert!(conflict(result).0);
    assert_eq!(std::fs::read(from).unwrap(), b"new");
    assert_eq!(std::fs::read(to).unwrap(), b"changed after prompt");
}

#[test]
fn move_rejects_paths_outside_the_authorized_workspace() {
    let allowed = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let from = outside.path().join("from.txt");
    let to = allowed.path().join("to.txt");
    std::fs::write(&from, b"keep").unwrap();
    let root = local().canonicalize(&at(allowed.path())).unwrap();

    let error =
        fs_move_impl(&*local(), &s(from.clone()), &s(to), &root, None).unwrap_err();

    assert!(error.contains("outside the authorized workspace"));
    assert_eq!(std::fs::read(from).unwrap(), b"keep");
}

#[test]
fn move_refuses_to_replace_a_directory() {
    let dir = tempfile::tempdir().unwrap();
    let from = dir.path().join("from");
    let to = dir.path().join("to");
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&to).unwrap();
    std::fs::write(from.join("new.txt"), b"new").unwrap();
    std::fs::write(to.join("old.txt"), b"old").unwrap();

    let result = move_path(dir.path(), &from, &to, None).unwrap();

    assert!(!conflict(result).0);
    assert_eq!(std::fs::read(from.join("new.txt")).unwrap(), b"new");
    assert_eq!(std::fs::read(to.join("old.txt")).unwrap(), b"old");
}

#[test]
fn delete_removes_file_then_dir_recursively() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("x.txt");
    std::fs::write(&f, b"x").unwrap();
    delete_path(&*local(), &at(&f)).expect("delete file");
    assert!(!f.exists());

    let sub = dir.path().join("sub");
    std::fs::create_dir_all(sub.join("inner")).unwrap();
    std::fs::write(sub.join("inner/y.txt"), b"y").unwrap();
    delete_path(&*local(), &at(&sub)).expect("delete dir");
    assert!(!sub.exists());

    let err = delete_path(&*local(), &at(&dir.path().join("missing"))).unwrap_err();
    assert!(!err.is_empty());
}

#[test]
fn batch_delete_reports_each_success_and_failure() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("first.txt");
    let second = dir.path().join("second.txt");
    let missing = dir.path().join("missing.txt");
    std::fs::write(&first, b"first").unwrap();
    std::fs::write(&second, b"second").unwrap();
    let root = local().canonicalize(&at(dir.path())).unwrap();
    let paths = vec![s(first.clone()), s(missing), s(second.clone())];

    let result = fs_delete_batch_impl(&*local(), paths.clone(), &root);

    assert_eq!(result.deleted, vec![paths[0].clone(), paths[2].clone()]);
    assert_eq!(result.failed, 1);
    assert!(!first.exists());
    assert!(!second.exists());
}

// Deleting a symlink that points at a directory must remove only the link,
// never recurse through it and wipe the target's contents.
#[cfg(unix)]
#[test]
fn delete_does_not_follow_symlink_into_target() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::write(real.join("keep.txt"), b"keep").unwrap();

    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    delete_path(&*local(), &at(&link)).expect("delete symlink");
    assert!(!link.exists(), "symlink itself should be gone");
    assert!(real.is_dir(), "target dir must survive");
    assert_eq!(std::fs::read(real.join("keep.txt")).unwrap(), b"keep");
}

#[test]
fn save_export_creates_a_new_file_with_the_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let registry = WorkspaceRegistry::default();
    let dir_str = at(dir.path());
    registry.authorize(&dir_str).unwrap();
    let target = dir.path().join("table-1.png");
    let written = save_export(
        &*local(),
        &registry,
        &dir_str,
        &target.to_string_lossy(),
        b"\x89PNGdata",
    )
    .expect("save");
    assert_eq!(written, target.to_string_lossy());
    assert_eq!(std::fs::read(&target).unwrap(), b"\x89PNGdata");
}

#[test]
fn save_export_refuses_an_existing_file_without_changing_it() {
    let dir = tempfile::tempdir().unwrap();
    let registry = WorkspaceRegistry::default();
    let dir_str = at(dir.path());
    registry.authorize(&dir_str).unwrap();
    let target = dir.path().join("keep.png");
    std::fs::write(&target, b"keep").unwrap();
    let err = save_export(
        &*local(),
        &registry,
        &dir_str,
        &target.to_string_lossy(),
        b"new",
    )
    .unwrap_err();
    assert!(err.contains("already exists"), "got: {err}");
    assert_eq!(std::fs::read(&target).unwrap(), b"keep");
}

#[test]
fn save_export_refuses_a_path_outside_the_workspace() {
    let allowed = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let registry = WorkspaceRegistry::default();
    registry.authorize(at(allowed.path())).unwrap();
    let target = outside.path().join("escape.png");
    let err = save_export(
        &*local(),
        &registry,
        &at(allowed.path()),
        &target.to_string_lossy(),
        b"x",
    )
    .unwrap_err();
    assert!(err.contains("outside"), "got: {err}");
    assert!(!target.exists());
}

#[test]
fn save_export_refuses_over_the_size_cap() {
    let dir = tempfile::tempdir().unwrap();
    let registry = WorkspaceRegistry::default();
    let dir_str = at(dir.path());
    registry.authorize(&dir_str).unwrap();
    let target = dir.path().join("big.png");
    let err = save_export(
        &*local(),
        &registry,
        &dir_str,
        &target.to_string_lossy(),
        &vec![0u8; MAX_EXPORT_BYTES + 1],
    )
    .unwrap_err();
    assert!(err.contains("too large"), "got: {err}");
    assert!(!target.exists());
}

#[test]
fn upload_file_writes_authorized_and_rejects_traversal() {
    let dir = tempfile::tempdir().unwrap();
    let registry = WorkspaceRegistry::default();
    let ws = local();
    let dir_str = at(dir.path());
    assert!(upload_file(&*ws, &registry, &dir_str, "a.txt", b"hello").is_err());

    registry.authorize(&dir_str).unwrap();
    let written = upload_file(&*ws, &registry, &dir_str, "a.txt", b"hello").unwrap();
    assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"hello");
    assert!(written.ends_with("a.txt"));

    assert!(upload_file(&*ws, &registry, &dir_str, "../escape.txt", b"x").is_err());
    assert!(upload_file(&*ws, &registry, &dir_str, "sub/file.txt", b"x").is_err());
    assert!(upload_file(&*ws, &registry, &dir_str, "", b"x").is_err());
}
