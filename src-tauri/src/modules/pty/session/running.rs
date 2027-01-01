//! What runs in a terminal now.
use super::super::foreground;
use super::*;

impl Session {
    /// Freebuff runs in this terminal, so Tyller writes nothing into it.
    pub(in super::super) fn runs_freebuff(&self) -> bool {
        self.link.is_freebuff() || self.shell_pid != 0 && foreground::runs_freebuff(self.shell_pid)
    }

    fn runs_as_agent(&self) -> bool {
        self.is_agent.load(Ordering::Acquire) && !self.exited.load(Ordering::Acquire)
    }

    /// Something runs that a close would end: a child of the shell, or the agent itself.
    pub(in super::super) fn has_process(&self) -> bool {
        self.runs_as_agent()
            || self.shell_pid != 0 && foreground::shell_has_children(self.shell_pid)
    }

    /// An agent runs here now. A shell at its prompt or with another program is none.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(in super::super) fn has_agent(&self) -> bool {
        if self.runs_as_agent() || self.link.is_armed() {
            return true;
        }
        #[cfg(unix)]
        {
            self.foreground_group()
                .is_some_and(|group| foreground::group_agent(group).is_some())
        }
        // No look at command lines here, so any child may be the agent.
        #[cfg(windows)]
        {
            self.has_foreground_job()
        }
    }

    #[cfg(unix)]
    fn foreground_group(&self) -> Option<libc::pid_t> {
        let master = self.master.lock().unwrap();
        let group = master.as_ref()?.process_group_leader()?;
        (group > 0).then_some(group)
    }

    /// A job owns the terminal (its foreground group is not the shell's).
    pub(crate) fn has_foreground_job(&self) -> bool {
        if self.shell_pid == 0 {
            return false;
        }
        #[cfg(unix)]
        {
            self.foreground_group()
                .is_some_and(|group| group as u32 != self.shell_pid)
        }
        #[cfg(windows)]
        {
            foreground::shell_has_children(self.shell_pid)
        }
    }
}
