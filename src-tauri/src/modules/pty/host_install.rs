//! Shipping the host inside the app and running it outside the install
//! (Phase 4, Task 4.5).
//!
//! Nothing runs from the install location: an AppImage is a mount that goes
//! away with the app, and a Windows `.exe` in use is locked, so an update
//! could not replace it. Before starting a host the app copies the agent it
//! already carries to `<data dir>/host/<version>/`:
//!
//! - the copy is atomic: temp file in the same directory, write, `fsync`,
//!   `chmod 0755`, `rename` over the destination;
//! - a copy whose sha256 already matches the source is reused, not rewritten;
//! - a corrupt copy is replaced by that same rename, never deleted first, so
//!   a failed write leaves the old file working;
//! - every copy a host was started from is recorded in `started` (JSON).
//!
//! Linux source: the static musl agent the installers already carry
//! (`agents/tyller-agent-<arch>-linux-musl`), so the installer gains no file.
//! macOS and Windows: a native `tyller-agent` in the bundle resources --
//! written, not built, not run on this machine.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
#[cfg(any(unix, test))]
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(unix, test))]
use serde::{Deserialize, Serialize};

use crate::modules::remote_agent;

/// Under the data directory.
const HOST_DIR: &str = "host";
/// The JSON next to a copy: which host runs from it.
#[cfg(any(unix, test))]
const STARTED: &str = "started";

/// Which host runs, from which version. Only Unix starts a host so far.
#[cfg(any(unix, test))]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedHost {
    pub pid: Option<u32>,
    /// The transient unit, when systemd started it (`start`'s `Launched`).
    pub unit: Option<String>,
    pub socket: String,
    pub started_ms: u64,
    /// The hash of the source the copy was made from.
    pub source_sha256: String,
}

/// A copy ready to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub path: PathBuf,
    pub sha256: String,
    /// False when a matching copy was already there.
    pub copied: bool,
}

/// `<data dir>/host/<version>/`.
pub fn version_dir(data_dir: &Path, version: &str) -> PathBuf {
    data_dir.join(HOST_DIR).join(version)
}

/// The host binary's file name on this platform.
pub fn binary_name() -> &'static str {
    if cfg!(windows) {
        "tyller-agent.exe"
    } else {
        "tyller-agent"
    }
}

/// The agent the app carries for this machine: the static musl agent on
/// Linux (no new installer file), the bundled native agent elsewhere.
pub fn source(resource_dir: Option<&Path>, dev_root: Option<&Path>) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let platform = format!("{}-linux-musl", std::env::consts::ARCH);
        remote_agent::find(&platform, resource_dir, dev_root).or_else(beside_exe)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dev_root;
        resource_dir
            .map(|dir| dir.join(binary_name()))
            .filter(|path| path.is_file())
    }
}

/// A `tyller-agent` installed next to the app binary (a bare `~/.local/bin`
/// install has no resource dir).
#[cfg(target_os = "linux")]
fn beside_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.join(binary_name());
    path.is_file().then_some(path)
}

fn sha256(path: &Path) -> io::Result<(u64, String)> {
    remote_agent::sha256_file(path)
}

/// Copies `source` to `<data dir>/host/<version>/tyller-agent` unless a copy
/// with the same hash is already there.
pub fn ensure(data_dir: &Path, version: &str, source: &Path) -> io::Result<Copy> {
    let (_, wanted) = sha256(source)?;
    let dir = version_dir(data_dir, version);
    fs::create_dir_all(&dir)?;
    let destination = dir.join(binary_name());
    if destination.is_file() {
        if let Ok((_, current)) = sha256(&destination) {
            if current == wanted {
                return Ok(Copy {
                    path: destination,
                    sha256: wanted,
                    copied: false,
                });
            }
        }
        // A corrupt or older copy: the rename below replaces it. Never
        // delete it first: a failed write would leave nothing to run.
    }
    let temp = dir.join(format!(".{}.tmp-{}", binary_name(), std::process::id()));
    let result = (|| -> io::Result<()> {
        let mut input = fs::File::open(source)?;
        let mut output = fs::File::create(&temp)?;
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = input.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            output.write_all(&buffer[..read])?;
        }
        output.flush()?;
        output.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temp, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&temp, &destination)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(Copy {
        path: destination,
        sha256: wanted,
        copied: true,
    })
}

#[cfg(any(unix, test))]
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Records the host this copy runs, beside it, 0600.
#[cfg(any(unix, test))]
pub fn record_started(data_dir: &Path, version: &str, started: &StartedHost) -> io::Result<()> {
    let dir = version_dir(data_dir, version);
    fs::create_dir_all(&dir)?;
    let path = dir.join(STARTED);
    let temp = dir.join(format!(".{STARTED}.tmp-{}", std::process::id()));
    let json = serde_json::to_vec_pretty(started)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    fs::write(&temp, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&temp, fs::Permissions::from_mode(0o600))?;
    }
    fs::rename(&temp, &path)
}

/// The record for a host just started.
#[cfg(any(unix, test))]
pub fn started_for(
    socket: &Path,
    sha256: &str,
    pid: Option<u32>,
    unit: Option<String>,
) -> StartedHost {
    StartedHost {
        pid,
        unit,
        socket: socket.to_string_lossy().into_owned(),
        started_ms: now_ms(),
        source_sha256: sha256.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(dir: &Path, bytes: &[u8]) -> PathBuf {
        let path = dir.join("carried-agent");
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn a_copy_is_made_once_and_reused_after_its_hash_matches() {
        let dir = tempfile::tempdir().unwrap();
        let src = source(dir.path(), b"agent bytes");
        let data = dir.path().join("data");
        let first = ensure(&data, "0.9.9", &src).unwrap();
        assert!(first.copied);
        assert_eq!(fs::read(&first.path).unwrap(), b"agent bytes");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&first.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o755, "the copy is executable");
        }
        let second = ensure(&data, "0.9.9", &src).unwrap();
        assert!(!second.copied, "the same bytes are not copied again");
        assert_eq!(second.sha256, first.sha256);
    }

    #[test]
    fn a_corrupt_copy_is_replaced_by_the_rename() {
        let dir = tempfile::tempdir().unwrap();
        let src = source(dir.path(), b"good agent");
        let data = dir.path().join("data");
        let copy = ensure(&data, "0.9.9", &src).unwrap();
        fs::write(&copy.path, b"truncated").unwrap();
        let again = ensure(&data, "0.9.9", &src).unwrap();
        assert!(again.copied);
        assert_eq!(fs::read(&again.path).unwrap(), b"good agent");
        // No temp file is left behind.
        let leftovers: Vec<_> = fs::read_dir(again.path.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn the_started_record_names_the_socket_and_the_hash() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let record = started_for(
            Path::new("/run/user/1000/tyller/host.sock"),
            "abc",
            None,
            Some("tyller-host-abc".into()),
        );
        record_started(&data, "0.9.9", &record).unwrap();
        let text = fs::read_to_string(version_dir(&data, "0.9.9").join(STARTED)).unwrap();
        assert!(text.contains("\"sourceSha256\": \"abc\""), "{text}");
        assert!(text.contains("tyller-host-abc"), "{text}");
    }
}
