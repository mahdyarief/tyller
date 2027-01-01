//! Replies of the chat Coordinator. It runs in no terminal, so the scan of
//! session logs never sees them. The chat itself has their tokens.

use super::{ledger, opaque, path_lock};
use std::path::Path;

/// One reply. It can hold several requests to the model.
#[derive(Clone, Debug)]
pub(crate) struct Reply {
    pub at: u64,
    pub key: String,
    pub provider: String,
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

/// Give all replies each time: one that is recorded already counts once.
pub(crate) fn record_replies(path: &Path, replies: &[Reply], now: u64) -> Result<(), String> {
    let Some(first) = replies.iter().map(|r| r.at).min() else {
        return Ok(());
    };
    let lock = path_lock(path);
    let _guard = lock.lock().map_err(|_| "Usage store is unavailable")?;
    let existed = path.exists();
    let mut ledger = ledger::Ledger::load(path)?;
    if !existed {
        // No saved choice means recording is on by default.
        ledger.enabled_since = Some(first.min(now));
    }
    let mut changed = false;
    for reply in replies {
        changed |= ledger.ingest_reply(opaque(&reply.key), reply, now);
    }
    if changed {
        ledger.save(path, now)?;
    }
    Ok(())
}
