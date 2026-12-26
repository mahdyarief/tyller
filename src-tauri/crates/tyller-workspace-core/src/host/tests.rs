use super::*;
use std::os::unix::fs::PermissionsExt;

fn setup() -> (tempfile::TempDir, HostWorkspace, String) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap().to_owned();
    (dir, HostWorkspace::new(WorkspaceEnv::Local), root)
}

#[test]
fn a_rewrite_keeps_the_file_mode() {
    let (_dir, ws, root) = setup();
    let path = format!("{root}/script.sh");
    ws.write_atomic(&path, b"#!/bin/sh").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o750)).unwrap();
    ws.write_atomic(&path, b"#!/bin/sh\necho hi").unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o750
    );
}

#[test]
fn symlinks_report_themselves_or_their_target() {
    let (_dir, ws, root) = setup();
    let target = format!("{root}/target.txt");
    let link = format!("{root}/link.txt");
    ws.write_atomic(&target, b"x").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert_eq!(ws.symlink_metadata(&link).unwrap().kind, EntryKind::Symlink);
    assert_eq!(ws.metadata(&link).unwrap().kind, EntryKind::File);
    assert_eq!(ws.read_link(&link).unwrap(), target);
    std::os::unix::fs::symlink("missing", format!("{root}/dangling")).unwrap();
    assert_eq!(
        ws.read_link(&format!("{root}/dangling")).unwrap(),
        "missing"
    );
    let listed = ws.read_dir(&root).unwrap();
    assert!(listed.contains(&DirEntry {
        name: "link.txt".into(),
        kind: EntryKind::Symlink
    }));
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "APFS refuses a name that is not valid UTF-8"
)]
fn a_canonical_path_that_is_not_unicode_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let (_dir, ws, root) = setup();
    let odd = std::path::Path::new(&root).join(std::ffi::OsStr::from_bytes(b"repo\xff"));
    fs::create_dir(&odd).unwrap();
    std::os::unix::fs::symlink(&odd, format!("{root}/plain")).unwrap();
    let err = ws.canonicalize(&format!("{root}/plain")).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
}

fn confined_to(root: &str) -> ConfinedRead {
    ConfinedRead {
        roots: vec![crate::confined::Confine {
            path: root.to_string(),
            subtree: true,
        }],
        secret_policy: true,
        offset: 0,
        limit: 1024,
    }
}

/// The decision follows the opened file, not the path it was opened by:
/// a link inside the root to a file outside it, or to a secret, is refused.
#[test]
fn confined_reads_follow_the_opened_file() {
    let (dir, ws, _) = setup();
    let root = ws.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let inside = format!("{root}/inside");
    fs::create_dir_all(&inside).unwrap();
    fs::create_dir_all(format!("{root}/outside")).unwrap();
    fs::write(format!("{root}/outside/b.txt"), b"nope").unwrap();
    fs::write(format!("{inside}/.env"), b"SECRET").unwrap();
    fs::write(format!("{inside}/a.txt"), b"ok").unwrap();
    std::os::unix::fs::symlink(format!("{root}/outside/b.txt"), format!("{inside}/escape"))
        .unwrap();
    std::os::unix::fs::symlink(format!("{inside}/.env"), format!("{inside}/innocent.txt")).unwrap();
    std::os::unix::fs::symlink(format!("{inside}/a.txt"), format!("{inside}/alias.txt")).unwrap();

    let request = confined_to(&inside);
    assert!(matches!(
        ws.read_confined(&format!("{inside}/escape"), &request),
        Err(ConfinedError::Outside)
    ));
    assert!(matches!(
        ws.read_confined(&format!("{inside}/innocent.txt"), &request),
        Err(ConfinedError::Refused(_))
    ));
    let read = ws
        .read_confined(&format!("{inside}/alias.txt"), &request)
        .unwrap();
    assert_eq!(read.real_path, format!("{inside}/a.txt"));
    assert_eq!(read.bytes, b"ok");
}

#[cfg(target_os = "linux")]
#[test]
fn reopening_a_pinned_regular_file_does_not_follow_a_replaced_path() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.txt");
    fs::write(&path, "original").unwrap();
    let pinned = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH)
        .open(&path)
        .unwrap();
    fs::remove_file(&path).unwrap();
    let replacement = dir.path().join("replacement.txt");
    fs::write(&replacement, "replacement").unwrap();
    std::os::unix::fs::symlink(&replacement, &path).unwrap();
    let mut actual = String::new();
    reopen_regular(&pinned)
        .expect("the pinned inode is a regular file")
        .read_to_string(&mut actual)
        .unwrap();
    assert_eq!(actual, "original");
}

#[test]
fn confined_reads_never_open_a_fifo_or_a_device() {
    let (dir, ws, _) = setup();
    let root = ws.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let fifo = format!("{root}/pipe");
    let c = std::ffi::CString::new(fifo.clone()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let mut request = confined_to(&root);
    assert!(matches!(
        ws.read_confined(&fifo, &request),
        Err(ConfinedError::NotAFile)
    ));
    request.roots.push(crate::confined::Confine {
        path: "/dev".into(),
        subtree: true,
    });
    assert!(matches!(
        ws.read_confined("/dev/zero", &request),
        Err(ConfinedError::NotAFile)
    ));
}

#[test]
fn a_fifo_is_refused_without_blocking() {
    let (_dir, ws, root) = setup();
    let fifo = format!("{root}/pipe");
    let c = std::ffi::CString::new(fifo.clone()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let err = ws
        .read(
            &fifo,
            ReadRequest {
                offset: 0,
                limit: 10,
            },
        )
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(ws.metadata(&fifo).unwrap().kind, EntryKind::Other);
}

#[test]
fn does_not_follow_legacy_staging_symlink() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("outside.txt");
    std::fs::write(&outside, b"untouched").unwrap();

    let target = dir.path().join("note.txt");
    // Pre-stage a symlink at the legacy deterministic staging path.
    let legacy = dir.path().join(".note.txt.terax.tmp");
    symlink(&outside, &legacy).unwrap();

    HostWorkspace::new(WorkspaceEnv::Local)
        .write_atomic(target.to_str().unwrap(), b"payload")
        .unwrap();

    assert_eq!(std::fs::read(&target).unwrap(), b"payload");
    // The pre-staged symlink target must not have been written through.
    assert_eq!(std::fs::read(&outside).unwrap(), b"untouched");
}
