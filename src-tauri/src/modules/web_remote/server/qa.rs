//! The pairing code and spaces a test run sets in the environment.

use super::*;

pub(crate) const QA_PAIRING_CODE_ENV: &str = "TYLLER_QA_PAIRING_CODE";

/// Env name for the loopback-only QA space assignment hook. The value is
/// a comma-separated list of explicit space ids (non-empty, trimmed).
pub(crate) const QA_SPACE_IDS_ENV: &str = "TYLLER_QA_SPACE_IDS";

/// Reads the QA fixture's authorized space ids from the environment.
/// Absent, empty, or all-blank means unassigned (fail-closed denial).
pub(crate) fn qa_space_ids_from_env() -> std::collections::BTreeSet<String> {
    std::env::var(QA_SPACE_IDS_ENV)
        .map(|raw| parse_qa_space_ids(&raw))
        .unwrap_or_default()
}

/// Parses the comma-separated fixture list, dropping blank entries.
pub(crate) fn parse_qa_space_ids(raw: &str) -> std::collections::BTreeSet<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

/// Reads and validates the QA fixture code from the environment.
/// Returns `Some(normalized)` only for a code `seed` would accept.
pub(crate) fn qa_pairing_code_from_env() -> Option<String> {
    let raw = std::env::var(QA_PAIRING_CODE_ENV).ok()?;
    if !Pairing::default().seed(&raw) {
        return None;
    }
    Some(normalize_code(&raw))
}

/// Whether a pairing request earns the QA grant-all: fixture armed, peer
/// loopback, and submitted code normalizing to the seeded code exactly.
pub(super) fn qa_grant_all(deps: &Deps, peer_loopback: bool, submitted: &str) -> bool {
    let Some(code) = deps.qa_pairing_code.as_deref() else {
        return false;
    };
    peer_loopback && normalize_code(submitted) == code
}
