//! What is known of a worker's conversation and of a person in its tab.

use super::*;
use crate::modules::agent_usage::profiles::Profile;

/// A person who pressed a key this recently may press another one.
const TYPES_MS: u64 = 3_000;

/// Whether a person goes on in the terminal of a worker that has reported.
/// Tyller ends that process for the next task, and text a person has not sent
/// yet, or work they asked for, would be lost.
#[derive(Clone, Copy, Default)]
pub(in super::super) struct Hands {
    pub(in super::super) typed_at: u64,
    pub(in super::super) reported_at: u64,
    /// The last prompt its hooks reported; 0 for an agent without them.
    pub(super) prompt_at: u64,
    pub(super) working: bool,
    pub(super) idle_at: u64,
    pub(in super::super) bound: bool,
    /// When a person last pressed Enter.
    pub(in super::super) sent_at: u64,
    /// When its turn ended, by its hooks; 0 while it works or without them.
    pub(super) over_at: u64,
    /// It waits for a person to allow something, by its hooks.
    pub(in super::super) asks: bool,
}

impl Hands {
    pub(in super::super) fn in_use(&self) -> bool {
        self.typed_at > self.reported_at && (self.typed_at > self.prompt_at || self.working)
    }
    pub(in super::super) fn turn_over(&self) -> bool {
        self.over_at > 0
    }
    pub(in super::super) fn over_since(&self) -> u64 {
        self.over_at
    }
    /// The last key of a person or prompt it got.
    pub(in super::super) fn last_input(&self) -> u64 {
        self.typed_at.max(self.prompt_at)
    }
    /// The message that Tyller typed began a turn.
    pub(in super::super) fn woken(&mut self) {
        self.over_at = 0;
    }
    /// A person types, or left words in the prompt.
    pub(in super::super) fn unsent(&self, now: u64) -> bool {
        self.typed_at > self.sent_at.max(self.prompt_at)
            || self.typed_at.saturating_add(TYPES_MS) > now
    }
    pub(in super::super) fn event(&mut self, kind: HookKind, now: u64) {
        self.asks = kind == HookKind::PermissionRequest;
        self.idle_at = if matches!(kind, HookKind::Stop | HookKind::StopFailure) {
            now
        } else {
            0
        };
        match kind {
            HookKind::Stop | HookKind::StopFailure | HookKind::Interrupt => self.over_at = now,
            HookKind::Prompt | HookKind::ToolStart | HookKind::PermissionRequest => {
                self.over_at = 0
            }
            _ => {}
        }
        match kind {
            HookKind::Prompt => {
                self.prompt_at = now;
                self.working = true;
            }
            HookKind::Stop | HookKind::StopFailure | HookKind::Interrupt | HookKind::SessionEnd => {
                self.working = false
            }
            _ => {}
        }
    }
}

/// The agent conversation of one run, known only from the authenticated hook
/// events of its own terminal. The id is never shown, logged or sent.
#[derive(Clone, Default)]
pub(in super::super) struct Talk {
    pub(super) id: Option<String>,
    /// Another session, a takeover or an earlier claim: never continue it.
    lost: bool,
    /// Agents find a session only from the folder it was made in.
    pub(super) root: String,
    pub(in super::super) checkout:
        Option<crate::modules::workspace_state::worker_host::placement::Summary>,
    pub(super) ended: Ended,
    /// Saved for a later review as it is now.
    pub(super) kept: bool,
    /// The name its hooks report under, when that is not the agent's id.
    reports_as: Option<String>,
    /// What its parts reported and no turn of it has read yet.
    pub(in super::super) news: delegation::parts::wake::Wake,
}

impl Talk {
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(in super::super) fn pid(&self) -> u32 {
        self.ended.pid()
    }
    pub(in super::super) fn folder(&self) -> &str {
        &self.root
    }
    pub(in super::super) fn new(root: &str, ended: Ended) -> Self {
        Self {
            root: root.into(),
            ended,
            ..Self::default()
        }
    }
    /// The added account it runs with.
    pub(in super::super) fn account(&self) -> Option<&Profile> {
        self.ended.account.as_ref()
    }
    #[cfg(test)]
    pub(in crate::modules::workspace_state) fn run_with(&mut self, account: Profile) {
        self.ended = Ended::fake(false);
        self.ended.account = Some(account);
    }
    #[cfg(test)]
    pub(in crate::modules::workspace_state) fn end(&mut self) {
        let account = self.ended.account.take();
        self.ended = Ended::fake(true);
        self.ended.account = account;
    }
    /// A custom agent's hooks carry the name of the program it runs.
    pub(in super::super) fn run_by(mut self, provider: &str, launch: &Launch) -> Self {
        let name = launch
            .argv
            .first()
            .map(|program| agent_resume::hook_name(provider, program));
        self.reports_as = name.filter(|name| *name != provider).map(str::to_owned);
        self
    }
    pub(in super::super) fn is_from(&self, provider: &str, agent: &str) -> bool {
        self.reports_as.as_deref().unwrap_or(provider) == agent
    }
    pub(in super::super) fn seen(&mut self, id: &str) {
        self.kept &= self.id.as_deref() == Some(id);
        self.lost |= !agent_resume::valid_session_id(id)
            || self.id.as_deref().is_some_and(|known| known != id);
        self.id = Some(id.to_owned());
    }
    /// Also true while no desktop view has taken the terminal's last output.
    pub(in super::super) fn ended(&self) -> bool {
        self.ended.now()
    }
    pub(in super::super) fn lose(&mut self) {
        self.lost = true;
        self.kept = false;
    }
    pub(in super::super) fn ran_in(&self, root: &str) -> bool {
        self.root == root
    }
    pub(super) fn proven(&self) -> Option<&str> {
        self.id.as_deref().filter(|_| !self.lost)
    }
    /// The session of this conversation, only from the same root and never
    /// after it was lost or replaced.
    pub(in super::super) fn session_for(&self, root: &str) -> Option<&str> {
        (self.root == root).then(|| self.proven()).flatten()
    }
    /// Its hooks have reported.
    pub(in super::super) fn heard(&self) -> bool {
        self.id.is_some()
    }
    pub(in super::super) fn has_session(&self) -> bool {
        self.proven().is_some()
    }
}
