//! Keep the verified npm snapshot alive until coordinator shutdown.
//! The source tree is group-writable and is never mounted in the sandbox.
use super::*;
use std::sync::Mutex;

struct Verified {
    dir: TempDir,
    digest: String,
    source: [u8; 32],
    copy: [u8; 32],
}

static PACKAGE: Mutex<Option<Verified>> = Mutex::new(None);

pub(super) fn clear() {
    if let Ok(mut slot) = PACKAGE.lock() {
        *slot = None;
    }
}

// Include nested files, not just the top-level package directory. ctime
// catches edits that preserve size and mtime, including permission changes.
fn stamp(node: &Path, package: &Path) -> io::Result<[u8; 32]> {
    fn walk(path: &Path, h: &mut Sha256) -> io::Result<()> {
        let m = path.symlink_metadata()?;
        if !m.is_dir() && !m.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        h.update(path.as_os_str().as_encoded_bytes());
        h.update([0]);
        h.update(m.dev().to_le_bytes());
        h.update(m.ino().to_le_bytes());
        h.update(m.ctime().to_le_bytes());
        h.update(m.ctime_nsec().to_le_bytes());
        h.update(m.len().to_le_bytes());
        if m.is_dir() {
            let mut paths = fs::read_dir(path)?
                .map(|entry| entry.map(|e| e.path()))
                .collect::<io::Result<Vec<_>>>()?;
            paths.sort();
            for child in paths {
                walk(&child, h)?;
            }
        }
        Ok(())
    }
    let mut hash = Sha256::new();
    walk(node, &mut hash)?;
    walk(package, &mut hash)?;
    Ok(hash.finalize().into())
}

fn verified(
    slot: &mut Option<Verified>,
    node: &Path,
    package: &Path,
    digest: &str,
) -> io::Result<PathBuf> {
    let source = stamp(node, package)?;
    if let Some(hit) = slot {
        let copy = hit.dir.path().join("pkg");
        if hit.digest == digest && hit.source == source && stamp(node, &copy)? == hit.copy {
            return Ok(copy);
        }
    }
    let dir = tempfile::Builder::new()
        .prefix("tyller-openclaude-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = dir.path().join("pkg");
    snapshot(package, &path)?;
    if fingerprint(node, &path)? != digest || stamp(node, package)? != source {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let copy = stamp(node, &path)?;
    *slot = Some(Verified {
        dir,
        digest: digest.into(),
        source,
        copy,
    });
    Ok(path)
}

pub(super) fn get(profile: &Profile, package: &Path) -> io::Result<PathBuf> {
    let mut slot = PACKAGE.lock().map_err(|_| io::ErrorKind::Other)?;
    verified(&mut slot, &profile.binary, package, &profile.digest)
}

#[test]
fn reuse_until_a_nested_file_changes() {
    let root = tempfile::tempdir().unwrap();
    let node = root.path().join("node");
    fs::write(&node, "node").unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
    let pkg = root.path().join("package");
    fs::create_dir_all(pkg.join("dist")).unwrap();
    let entry = pkg.join("dist/cli.mjs");
    fs::write(&entry, "good").unwrap();
    let digest = fingerprint(&node, &pkg).unwrap();
    let mut slot = None;
    let copy = verified(&mut slot, &node, &pkg, &digest).unwrap();
    assert_eq!(copy, verified(&mut slot, &node, &pkg, &digest).unwrap());
    assert_eq!(
        copy.parent().unwrap().metadata().unwrap().mode() & 0o777,
        0o700
    );
    // Another size: two writes in one clock tick share a ctime.
    fs::write(&entry, "tampered").unwrap();
    assert!(verified(&mut slot, &node, &pkg, &digest).is_err());
    assert_eq!(fs::read(copy.join("dist/cli.mjs")).unwrap(), b"good");
    drop(slot);
    assert!(!copy.exists());
}
