use super::*;
use crate::confined::Confine;
use std::os::windows::process::CommandExt;

/// `mklink /J` makes a junction without the symlink privilege. Paths are
/// quoted for cmd; a fixture path must not need more than quotes.
fn junction(link: &Path, target: &Path) {
    for path in [link, target] {
        assert!(!path.to_str().unwrap().contains(['%', '"', '\r', '\n']));
    }
    let result = std::process::Command::new("cmd.exe")
        .args(["/D", "/V:OFF", "/C"])
        .raw_arg(format!(
            "mklink /J \"{}\" \"{}\"",
            link.display(),
            target.display()
        ))
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

/// A name with an unpaired surrogate spells as `repo\u{FFFD}`, the same
/// text as a real sibling; neither canonicalize nor a confined read may
/// hand that spelling out, since callers compare it to authorize.
#[test]
fn a_path_that_cannot_be_spelled_exactly_is_refused() {
    use std::os::windows::ffi::OsStringExt;
    let dir = tempfile::tempdir().unwrap();
    let ws = HostWorkspace::new(WorkspaceEnv::Local);
    let granted = dir.path().join("repo\u{FFFD}");
    let lossy = dir.path().join(std::ffi::OsString::from_wide(&[
        0x72, 0x65, 0x70, 0x6f, 0xD800,
    ]));
    fs::create_dir(&granted).unwrap();
    fs::create_dir(&lossy).unwrap();
    fs::write(lossy.join("private.txt"), b"SECRET").unwrap();
    // cmd cannot be handed this name, so not a junction.
    if let Err(error) = std::os::windows::fs::symlink_dir(&lossy, granted.join("link")) {
        eprintln!("skipped: no symlink privilege ({error})");
        return;
    }
    let root = ws.canonicalize(&granted.to_string_lossy()).unwrap();
    let through_link = format!("{root}/link/private.txt");

    let canonical = ws.canonicalize(&through_link);
    assert_eq!(
        canonical.map_err(|e| e.kind()),
        Err(io::ErrorKind::InvalidData),
        "the lossy spelling would read as inside {root}"
    );
    let request = ConfinedRead {
        roots: vec![Confine {
            path: root,
            subtree: true,
        }],
        secret_policy: false,
        offset: 0,
        limit: 1024,
    };
    assert!(matches!(
        ws.read_confined(&through_link, &request),
        Err(ConfinedError::Inexact)
    ));
}

/// A junction inside the root that leads out of it, or into a protected
/// directory, is refused by the opened file's real path.
#[test]
fn confined_reads_follow_the_opened_file_through_a_junction() {
    let dir = tempfile::tempdir().unwrap();
    let ws = HostWorkspace::new(WorkspaceEnv::Local);
    let root = ws.canonicalize(&dir.path().to_string_lossy()).unwrap();
    let inside = dir.path().join("inside");
    let outside = dir.path().join("outside");
    let protected = inside.join("keys").join(".ssh");
    fs::create_dir_all(&inside).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&protected).unwrap();
    fs::write(outside.join("b.txt"), b"nope").unwrap();
    fs::write(protected.join("config"), b"SECRET").unwrap();
    junction(&inside.join("escape"), &outside);
    junction(&inside.join("innocent"), &protected);

    let request = ConfinedRead {
        roots: vec![Confine {
            path: format!("{root}/inside"),
            subtree: true,
        }],
        secret_policy: true,
        offset: 0,
        limit: 1024,
    };
    let path = |rel: &str| format!("{root}/inside/{rel}");
    assert!(matches!(
        ws.read_confined(&path("escape/b.txt"), &request),
        Err(ConfinedError::Outside)
    ));
    assert!(matches!(
        ws.read_confined(&path("innocent/config"), &request),
        Err(ConfinedError::Refused(_))
    ));
    fs::write(inside.join("a.txt"), b"ok").unwrap();
    let read = ws.read_confined(&path("a.txt"), &request).unwrap();
    assert_eq!(
        read.real_path,
        path("a.txt"),
        "the stripped, forward-slash spelling"
    );
    assert_eq!(read.bytes, b"ok");
}
