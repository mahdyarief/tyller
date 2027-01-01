use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::modules::agent_usage::profiles::Profile;

/// Tells whether one worker's process is really gone. A stop only sends a
/// hangup, which an agent may handle slowly or ignore.
#[derive(Clone, Default)]
pub(crate) struct Ended {
    /// Set by the waiter thread after the process was reaped.
    pub(super) exited: Arc<AtomicBool>,
    pub(super) pid: u32,
    /// The added account it runs with; none for the CLI's own login.
    pub(crate) account: Option<Profile>,
}

impl Ended {
    pub(crate) fn pid(&self) -> u32 {
        self.pid
    }

    /// A process of an earlier session. Only a missing group proves its end.
    pub(crate) fn earlier(pid: u32) -> Self {
        Self {
            exited: Arc::new(AtomicBool::new(true)),
            pid,
            account: None,
        }
    }

    pub(crate) fn now(&self) -> bool {
        self.exited.load(Ordering::Acquire) && group_gone(self.pid)
    }

    /// Sleeps in short steps, so never call it with a lock held.
    pub(crate) fn wait(&self, limit: Duration) -> bool {
        let deadline = Instant::now() + limit;
        while !self.now() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn fake(exited: bool) -> Self {
        Self {
            exited: Arc::new(AtomicBool::new(exited)),
            pid: i32::MAX as u32,
            account: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_pid(exited: Arc<AtomicBool>, pid: u32) -> Self {
        Self {
            exited,
            pid,
            account: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn fake_flag() -> (Self, Arc<AtomicBool>) {
        let flag = Arc::new(AtomicBool::new(false));
        (Self::with_pid(flag.clone(), i32::MAX as u32), flag)
    }
}

/// The worker leads its own process group, so this also sees an agent that a
/// launcher script started. An unknown pid proves nothing.
#[cfg(unix)]
fn group_gone(pid: u32) -> bool {
    let Some(group) = i32::try_from(pid).ok().filter(|pid| *pid > 1) else {
        return false;
    };
    // SAFETY: signal 0 only checks for existence.
    let missing = unsafe { libc::kill(-group, 0) } == -1;
    missing && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[cfg(not(unix))]
fn group_gone(_pid: u32) -> bool {
    true
}
