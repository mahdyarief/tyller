//! The sentences shown when a quota could not be read. Each says all there is
//! to say: a provider's own error text is never shown.

pub(in crate::modules::agent_usage) const CLAUDE_EXPIRED: &str =
    "Claude's login has expired. Open Claude once to renew it.";
pub(in crate::modules::agent_usage) const CLAUDE_FORBIDDEN: &str =
    "Claude's login is not allowed to read its quota.";
pub(in crate::modules::agent_usage) const CLAUDE_SIGNED_OUT: &str =
    "Claude is not signed in with a Claude account, so there is no quota to show.";
pub(in crate::modules::agent_usage) const CLAUDE_RATE_LIMITED: &str =
    "Claude's quota is rate limited right now. Try again later.";
pub(in crate::modules::agent_usage) const CLAUDE_TIMEOUT_NOTE: &str =
    "Claude did not answer in time.";
pub(in crate::modules::agent_usage) const CLAUDE_GARBAGE: &str =
    "Claude's quota reply could not be read.";
pub(in crate::modules::agent_usage) const CLAUDE_NETWORK: &str =
    "Claude's quota could not be reached.";
pub(in crate::modules::agent_usage) const CODEX_SIGNED_OUT: &str =
    "Codex is not signed in. Run codex login once.";
pub(in crate::modules::agent_usage) const CODEX_EXPIRED: &str =
    "Codex's login has expired. Run codex login once.";
pub(in crate::modules::agent_usage) const CODEX_RATE_LIMITED: &str =
    "Codex's usage is rate limited right now. Try again later.";
pub(in crate::modules::agent_usage) const CODEX_TIMEOUT_NOTE: &str =
    "Codex did not answer in time.";
pub(in crate::modules::agent_usage) const CODEX_FAILED: &str = "Codex did not report its quota.";
pub(in crate::modules::agent_usage) const AGY_SIGNED_OUT: &str =
    "agy is not signed in. Run agy login once.";
pub(in crate::modules::agent_usage) const AGY_UPDATE: &str = "Update agy to see its quota.";
pub(in crate::modules::agent_usage) const AGY_CANNOT_START: &str = "agy could not start.";
pub(in crate::modules::agent_usage) const AGY_TIMEOUT_NOTE: &str = "agy did not answer in time.";
pub(in crate::modules::agent_usage) const AGY_FAILED: &str = "agy did not report its quota.";
pub(in crate::modules::agent_usage) const COMMANDCODE_SIGNED_OUT: &str =
    "CommandCode is not signed in. Run commandcode login once.";
pub(in crate::modules::agent_usage) const COMMANDCODE_REFUSED: &str =
    "CommandCode's login was refused. Run commandcode login once.";
pub(in crate::modules::agent_usage) const COMMANDCODE_RATE_LIMITED: &str =
    "CommandCode's usage is rate limited right now. Try again later.";
pub(in crate::modules::agent_usage) const COMMANDCODE_TIMEOUT_NOTE: &str =
    "CommandCode did not answer in time.";
pub(in crate::modules::agent_usage) const COMMANDCODE_NETWORK: &str =
    "CommandCode's usage could not be reached.";
pub(in crate::modules::agent_usage) const COMMANDCODE_UNAVAILABLE: &str =
    "CommandCode's usage is unavailable.";
