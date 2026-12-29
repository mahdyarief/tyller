use super::*;

/// Only a refused admission ends the grant. A call that failed is one answer.
pub(super) fn settle<T>(
    identity: &VerifiedConnection,
    result: Result<Result<T, String>, String>,
) -> Result<T, String> {
    if result.is_err() {
        drop_binding(identity);
    }
    result?
}

pub(super) fn drop_binding(identity: &VerifiedConnection) {
    if let Ok(mut entries) = identity.entries.lock() {
        entries.0.retain(|_, e| !identity.matches(e));
    }
}
