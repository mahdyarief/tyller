//! What a reading says about the account itself, for the usage panel.

use serde::Serialize;
use serde_json::Value;

use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::modules::agent_usage) enum AccountState {
    /// Not read yet, or the reading failed: nothing is concluded from that.
    #[default]
    Unknown,
    SignedOut,
    /// There is a login, but the provider no longer takes it.
    Stale,
    /// The provider refuses more status requests. It says nothing of the quota.
    Throttled,
    Exhausted,
    Ok,
}

/// Only a reading that succeeded can say that an account is used up.
pub(super) fn state_of(
    provider: &str,
    note: Option<&str>,
    quotas: &[Value],
    now: u64,
) -> AccountState {
    match note {
        None if quotas.is_empty() => AccountState::Unknown,
        None if exhausted(provider, quotas, now) => AccountState::Exhausted,
        None => AccountState::Ok,
        Some(CLAUDE_SIGNED_OUT | CODEX_SIGNED_OUT | COMMANDCODE_SIGNED_OUT) => {
            AccountState::SignedOut
        }
        Some(CLAUDE_EXPIRED | CODEX_EXPIRED | COMMANDCODE_REFUSED) => AccountState::Stale,
        Some(CLAUDE_RATE_LIMITED | CODEX_RATE_LIMITED | COMMANDCODE_RATE_LIMITED) => {
            AccountState::Throttled
        }
        Some(_) => AccountState::Unknown,
    }
}

/// A labelled window of Claude or agy covers some models only, so the account
/// has room until every window is full.
fn exhausted(provider: &str, quotas: &[Value], now: u64) -> bool {
    let full = |quota: &&Value| {
        quota["usedPercent"]
            .as_f64()
            .is_some_and(|used| used >= 100.0)
            && quota["resetsAt"].as_u64().is_none_or(|at| at > now)
    };
    let some_models =
        |quota: &&Value| matches!(provider, "claude" | "agy") && quota["label"].is_string();
    quotas.iter().filter(|q| !some_models(q)).any(|q| full(&q)) || quotas.iter().all(|q| full(&q))
}

/// The provider's own id of a plan in words: `individual-pro-v1` is Pro.
/// None for an id that says nothing.
pub(super) fn plan_name(id: &str) -> Option<String> {
    let id: String = id.chars().take(24).collect::<String>().to_lowercase();
    let version = |word: &str| {
        word.strip_prefix('v')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let name = id
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !matches!(*word, "" | "individual" | "unknown") && !version(word))
        .map(|word| word[..1].to_uppercase() + &word[1..])
        .collect::<Vec<_>>()
        .join(" ");
    (!name.is_empty()).then_some(name)
}
