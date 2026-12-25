//! The client side of the terminal host: where its socket goes, how to find
//! it, how to start one that outlives the caller, and the environment a
//! started host gets.
//!
//! This lives in the protocol crate because both sides need it and neither
//! may link the other: `tyller-agent` runs the host, and the app starts it
//! without carrying the agent's code in its own binary.

pub mod env;
// `find` talks to the host over a Unix socket under a `flock`; there is no
// Windows (named-pipe) version yet, so non-Unix builds compile without the
// host client and the app falls back to in-process terminals.
#[cfg(unix)]
pub mod find;
pub mod start;

use std::path::PathBuf;

/// `$XDG_RUNTIME_DIR/tyller`, or `$TMPDIR/tyller-<uid>` when unset.
/// The host creates it 0700 and owner-checks it before use.
pub fn runtime_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir).join("tyller");
        }
    }
    let tmp = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(tmp).join(format!("tyller-{}", current_uid()))
}

#[cfg(unix)]
pub fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
pub fn current_uid() -> u32 {
    0
}
