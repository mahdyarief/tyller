//! One running worker.

use super::*;

const QUIET_MS: u64 = 120_000;

#[derive(Default)]
pub(super) enum OutputActivity {
    #[default]
    Unknown,
    CheckAt(u64),
    QuietSince(u64),
}

impl Live {
    fn monitors_output(&self) -> bool {
        !self.hidden
            && run_status(self) == "running"
            && !self.wait.as_ref().is_some_and(snapshot::RunWait::pending)
    }

    /// True when the next output must wake the panel instead of a deadline.
    pub(super) fn observe_output(&mut self, last: Option<u64>, now: u64) -> bool {
        self.output = OutputActivity::Unknown;
        if !self.monitors_output() {
            return false;
        }
        // A reused terminal can still carry the previous assignment's timestamp.
        // Without output of its own, the time counts from when it got its task.
        let since = last
            .filter(|at| *at >= self.started_at)
            .unwrap_or(self.started_at.max(self.updated_at));
        let check = since.saturating_add(QUIET_MS);
        if now < check {
            self.output = OutputActivity::CheckAt(check);
            return false;
        }
        self.output = OutputActivity::QuietSince(since);
        true
    }

    pub(super) fn quiet_since(&self) -> Option<u64> {
        match self.output {
            OutputActivity::QuietSince(at) if self.monitors_output() => Some(at),
            _ => None,
        }
    }

    pub(super) fn output_wake(&self) -> Option<u64> {
        match self.output {
            OutputActivity::CheckAt(at) => Some(at),
            _ => None,
        }
    }

    pub(super) fn is_freebuff(&self) -> bool {
        self.seen_freebuff || tyller_state::settings::starts_freebuff(&self.provider, &self.ran)
    }
    /// A report proves the worker has its task, so the paste is over.
    #[cfg(test)]
    pub(super) fn set_report(&mut self, message: &str, artifact: Option<mailbox::ResultRef>) {
        self.set_report_state(message, artifact, None);
    }
    pub(super) fn set_report_state(
        &mut self,
        message: &str,
        artifact: Option<mailbox::ResultRef>,
        state: Option<&str>,
    ) {
        self.wait = None;
        self.inbox.pending = None;
        self.report = Some(message.to_owned());
        self.artifact = artifact;
        self.paste = None;
        self.handed = None;
        self.paste_state = None;
        self.report_state = state
            .filter(|s| matches!(*s, "question" | "failed" | "done"))
            .map(str::to_owned);
        self.updated_at = clock();
        self.hands.reported_at = self.updated_at;
    }
    /// Its process waits at the prompt for a new brief.
    pub(super) fn has_reported(&self) -> bool {
        matches!(self.report_state.as_deref(), Some("failed" | "done"))
    }
    /// It has done its task, still runs and waits for the next one. A worker
    /// that failed, asks something or has a person in its terminal is not free.
    pub(in super::super) fn is_free(&self) -> bool {
        (self.complete || self.report_state.as_deref() == Some("done"))
            && !matches!(self.report_state.as_deref(), Some("question" | "failed"))
            && !self.manual
            && !self.taken_over
            && !self.hidden
            && !self.hands.in_use()
    }
    /// A call from the terminal ends the wait for a person's paste. While
    /// Tyller types, its own result decides.
    pub(super) fn called(&mut self) {
        if self.paste.is_some() && self.paste_state != Some("typing") {
            self.hand_over();
        }
    }
    pub(super) fn hand_over(&mut self) {
        self.wait = None;
        if let Some(brief) = self.paste.take() {
            self.handed = Some(brief);
        }
        self.paste_state = None;
        self.updated_at = clock();
    }
    /// The person pressed Enter after the brief was offered, with enough text
    /// before it to be the brief: Freebuff's start screen takes an Enter too.
    /// Text that Tyller pasted itself needs only the Enter.
    pub(super) fn submitted(&mut self, (at, text): (u64, usize)) {
        if self.wait.as_ref().is_some_and(|wait| at > wait.observed_at) {
            self.wait = None;
            if matches!(self.paste_state, Some("question" | "not_ready")) {
                self.paste_state = None;
            }
        }
        let enough = match (&self.paste, self.paste_state) {
            (None, _) | (_, Some("typing")) => false,
            (Some(_), Some("pasted")) => true,
            (Some(brief), _) => text * 2 >= brief.len(),
        };
        if enough && at > self.updated_at {
            self.hand_over();
        }
    }
    /// An answer to a question clears the Needs you reason at once.
    pub(super) fn answered(&mut self) -> bool {
        if self.report_state.as_deref() == Some("question") {
            self.inbox.pending = None;
            self.report_state = None;
            self.updated_at = clock();
            true
        } else {
            false
        }
    }
    /// Whether the agent has reached Tyller; absent for agents that only use
    /// the CLI until their first contact.
    pub(in super::super) fn reach(
        &self,
        contacts: &HashMap<u32, u64>,
        now: u64,
    ) -> Option<&'static str> {
        reach_label(
            self.reach_tools,
            self.reach_since,
            contacts.get(&self.pty).copied(),
            None,
            now,
        )
    }
    /// When the first 45 s stop being `waiting`.
    pub(in super::super) fn reach_wake(
        &self,
        contacts: &HashMap<u32, u64>,
        now: u64,
    ) -> Option<u64> {
        if !self.reach_tools || self.manual || self.hidden {
            return None;
        }
        if contacts
            .get(&self.pty)
            .is_some_and(|at| *at >= self.reach_since)
        {
            return None;
        }
        let at = self.reach_since.saturating_add(REACH_WAIT_MS);
        (at > now).then_some(at)
    }
    /// Applies the result of typing the brief; `Stopped` leaves the text to
    /// the person and only removes the typing mark.
    pub(super) fn type_result(&mut self, result: TypeBrief) {
        match result {
            TypeBrief::Sent => {
                self.paste = None;
                self.paste_state = None;
            }
            TypeBrief::Stopped => self.paste_state = None,
            other => self.paste_state = other.paste_state(),
        }
        self.updated_at = clock();
        self.wait = snapshot::RunWait::observed(result, self.updated_at);
    }
    /// Take over when a person last typed and pressed Enter in this terminal.
    pub(super) fn look(&mut self, state: &PtyState) {
        if let Some(session) = state.session_handle(self.pty) {
            self.hands.typed_at = session.typed_at();
            self.submitted(*session.submitted().borrow());
        }
    }
    /// Follow the bound tab by id; a rename or move never rebinds the run.
    pub(super) fn follow_tab(&mut self, model: &Workspace, epoch: u64) {
        if let Some(tab) = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == self.space)
            .and_then(|s| s.tabs.iter().find(|t| t.id == self.tab))
        {
            self.name.clone_from(&tab.title);
        }
        self.hidden = terminal_leaf(model, self.tab, self.pane)
            .is_none_or(|(t, m)| t.private || m.id != self.space);
        if epoch != self.epoch || self.hidden {
            self.manual = true;
            self.wait = None;
        }
    }
}

pub(super) fn run_status(run: &Live) -> &'static str {
    if run.complete {
        "complete"
    } else if run.report_state.as_deref() == Some("question") {
        "question"
    } else if run.report_state.as_deref() == Some("failed") {
        "failed"
    } else if run.report.is_some() {
        "reported"
    } else if run.manual {
        "manual"
    } else if run.paste.is_some() {
        "waiting_paste"
    } else {
        "running"
    }
}

pub(super) fn stoppable(run: &Live, space: &str, epoch: u64, revision: u64) -> bool {
    run.space == space
        && run.epoch == epoch
        && run.revision == revision
        && !run.manual
        && !run.hidden
}
