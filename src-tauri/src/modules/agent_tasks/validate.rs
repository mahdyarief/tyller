use super::*;

pub(super) fn validate_request(request: &ReserveRequest, now_ms: u64) -> Result<(), RegistryError> {
    validate_text(&request.idempotency_key, MAX_ID_BYTES)?;
    validate_text(&request.fingerprint, MAX_FINGERPRINT_BYTES)?;
    if request.deadline_ms <= now_ms {
        return Err(RegistryError::InvalidParams);
    }
    if request.members.is_empty() || request.members.len() > MAX_BATCH_MEMBERS {
        return Err(RegistryError::InvalidParams);
    }
    for (index, member) in request.members.iter().enumerate() {
        validate_text(&member.tab_name, MAX_TAB_NAME_BYTES)?;
        validate_text(&member.provider, MAX_PROVIDER_BYTES)?;
        validate_text(&member.fingerprint, MAX_FINGERPRINT_BYTES)?;
        for previous in &request.members[..index] {
            if previous.tab_name == member.tab_name {
                return Err(RegistryError::AmbiguousTab);
            }
        }
    }
    Ok(())
}

pub(super) fn consider_prune(best: &mut Option<(u64, PruneKind)>, candidate: (u64, PruneKind)) {
    let replace = match best {
        None => true,
        Some((seq, _)) => candidate.0 < *seq,
    };
    if replace {
        *best = Some(candidate);
    }
}

pub(super) enum PruneKind {
    Run(String),
    Batch(String),
    #[cfg(test)]
    RunApproval(String),
}
