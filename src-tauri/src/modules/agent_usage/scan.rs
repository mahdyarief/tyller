use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::ledger::Gap;
use super::{
    adapters, cache_quotas, ledger, owner_of, owners, quota_key, Binding, CODEX_META_BYTES,
    MAX_BINDINGS, MODEL_LOOKBACK_BYTES, SCAN_PIECE_BYTES, SETTLE_MS,
};

/// Codex rollouts are discovered by session id alone; verify the rollout's own
/// session metadata cwd, the workspace root or a folder in it, before attributing events.
fn codex_matches_root(path: &Path, root: &Path) -> bool {
    let mut buf = Vec::new();
    let read = File::open(path).and_then(|file| file.take(CODEX_META_BYTES).read_to_end(&mut buf));
    if read.is_err() {
        return false;
    }
    let canonical = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let expected = canonical(root);
    let mut declared = false;
    for line in buf.split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if value.get("type").and_then(Value::as_str) != Some("session_meta") {
            continue;
        }
        let Some(cwd) = value.pointer("/payload/cwd").and_then(Value::as_str) else {
            continue;
        };
        if cwd.trim().is_empty() {
            return false;
        }
        if !canonical(Path::new(cwd.trim())).starts_with(&expected) {
            return false;
        }
        declared = true;
    }
    declared
}

/// One session whose logs are read to their end.
pub(super) struct Target {
    provider: String,
    session: String,
    hashed: String,
    owner: ledger::Owner,
    /// The worker's own folder, or the workspace root.
    root: PathBuf,
    /// Cursor key and path of each log still to read, the session's own last.
    files: Vec<(String, PathBuf)>,
    /// The session's own log exists.
    found: bool,
    /// More subagent logs than are read.
    more: bool,
    /// Named by the caller; otherwise found again from the ledger alone.
    given: bool,
}

/// The given sessions, and those the ledger still has to read to the end. Only
/// with every live session given can an open window without one be over.
pub(super) fn scan_targets(
    ledger: &ledger::Ledger,
    home: &Path,
    root: &Path,
    bindings: &[Binding],
    all_live: bool,
) -> Vec<Target> {
    let mut held = HashSet::new();
    let mut targets = Vec::new();
    let unread: BTreeMap<_, _> = ledger.unread().collect();
    for binding in bindings.iter().take(MAX_BINDINGS) {
        let Some((provider, hashed)) = owners(std::slice::from_ref(binding)).pop() else {
            continue;
        };
        let key = ledger::owner_key(&provider, &hashed);
        let mut owner = match unread.get(&key) {
            Some(known) if binding.pane.is_none() && binding.worker.is_none() => (*known).clone(),
            _ => owner_of(binding),
        };
        if owner.folder.is_none() {
            // After a restart the pane no longer tells its worker.
            owner.folder = unread.get(&key).and_then(|known| known.folder.clone());
        }
        if !held.insert(key) || binding.shared {
            continue;
        }
        let session = binding.session.trim().to_string();
        targets.push(target(home, root, provider, session, hashed, owner, true));
    }
    let mut lost: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for key in unread.keys() {
        if held.contains(*key) || !(all_live || ledger.closed_at(key).is_some()) {
            continue;
        }
        if let Some((provider, hashed)) = key.split_once('\u{0}') {
            lost.entry(provider).or_default().insert(hashed);
        }
    }
    for (provider, wanted) in lost {
        let folder = |hashed: &&str| {
            let owner = unread.get(&ledger::owner_key(provider, hashed))?;
            owner.folder.as_deref().map(Path::new)
        };
        let roots: BTreeSet<&Path> = wanted.iter().filter_map(folder).chain([root]).collect();
        let mut found = BTreeMap::new();
        for root in roots {
            found.extend(adapters::find_sessions(provider, home, root, &wanted));
        }
        for hashed in wanted {
            let session = found.remove(hashed).unwrap_or_default();
            let owner = unread
                .get(&ledger::owner_key(provider, hashed))
                .map(|owner| (*owner).clone())
                .unwrap_or_default();
            targets.push(target(
                home,
                root,
                provider.into(),
                session,
                hashed.into(),
                owner,
                false,
            ));
        }
    }
    targets
}

fn target(
    home: &Path,
    root: &Path,
    provider: String,
    session: String,
    hashed: String,
    owner: ledger::Owner,
    given: bool,
) -> Target {
    let mut files = Vec::new();
    let mut more = false;
    let root = owner.folder.as_ref().map_or(root.into(), PathBuf::from);
    let own = adapters::discover(&provider, home, &root, &session);
    let found = own.is_some();
    if let Some(own) = own {
        let cursor = ledger::cursor_key(&provider, &session);
        let (logs, rest) = adapters::subagent_logs(&provider, &own);
        more = rest;
        files.extend(
            logs.into_iter()
                .map(|log| (ledger::subagent_cursor_key(&cursor, &log), log)),
        );
        files.push((cursor, own));
    }
    Target {
        provider,
        session,
        hashed,
        owner,
        root,
        files,
        found,
        more,
        given,
    }
}

pub(super) struct Piece {
    pub(super) read: u64,
    pub(super) changed: bool,
}

/// Read at most `limit` bytes and take the finished logs out of `targets`.
pub(super) fn scan_piece(
    ledger: &mut ledger::Ledger,
    ledger_path: &Path,
    targets: &mut Vec<Target>,
    limit: u64,
    now: u64,
) -> Piece {
    let mut piece = Piece {
        read: 0,
        changed: false,
    };
    while let Some(target) = targets.last_mut() {
        let key = ledger::owner_key(&target.provider, &target.hashed);
        if let Some((cursor_key, file)) = target.files.last() {
            let before = (ledger.cursors.get(cursor_key).copied(), ledger.gaps.len());
            let (read, done) = scan_file(
                ledger,
                ledger_path,
                target,
                file,
                &key,
                cursor_key,
                limit - piece.read,
            );
            piece.read += read;
            piece.changed |= before != (ledger.cursors.get(cursor_key).copied(), ledger.gaps.len());
            if !done {
                break;
            }
            target.files.pop();
            continue;
        }
        piece.changed |= target.more && ledger.gaps.insert(Gap::Skipped);
        piece.changed |= ledger.checked(&key, target.found);
        if !target.given {
            match ledger.closed_at(&key) {
                Some(end) if now < end.saturating_add(SETTLE_MS) => {}
                Some(_) => {
                    ledger.all_read(&key);
                    piece.changed = true;
                }
                // Its pane is gone, so what comes later is not this space's.
                None => {
                    ledger.close_window(&target.provider, &target.hashed, now);
                    piece.changed = true;
                }
            }
        }
        targets.pop();
    }
    piece
}

/// Read one piece. Returns the bytes read and whether the log is done: read to
/// its end, or to the first sample after the session ended.
#[allow(clippy::too_many_arguments)]
fn scan_file(
    ledger: &mut ledger::Ledger,
    ledger_path: &Path,
    target: &Target,
    path: &Path,
    key: &str,
    cursor_key: &str,
    limit: u64,
) -> (u64, bool) {
    let Target {
        provider,
        session,
        hashed,
        owner,
        root,
        ..
    } = target;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return (0, true);
    };
    if !meta.file_type().is_file() {
        return (0, true);
    }
    let len = meta.len();
    let mut cursor = ledger.cursors.get(cursor_key).copied().unwrap_or(0);
    if cursor > len {
        ledger.gaps.insert(Gap::Skipped);
        cursor = 0;
    }
    if cursor == len {
        return (0, true);
    }
    if limit == 0 {
        return (0, false);
    }
    let codex = provider == "codex";
    if codex && !codex_matches_root(path, root) {
        ledger.gaps.insert(Gap::Skipped);
        return (0, true);
    }
    let remaining = len - cursor;
    let mut buf = Vec::new();
    let read = File::open(path).and_then(|mut file| {
        file.seek(SeekFrom::Start(cursor))?;
        file.take(remaining.min(limit)).read_to_end(&mut buf)
    });
    if read.is_err() {
        return (0, true);
    }
    let read = buf.len() as u64;
    let to_end = read >= remaining;
    let complete = buf
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    if complete == 0 {
        // The last line is still being written, or this piece was cut short by
        // an earlier log: both are read again. A line longer than a whole piece
        // is skipped, or the cursor would never move.
        if read >= SCAN_PIECE_BYTES {
            ledger.cursors.insert(cursor_key.to_string(), cursor + read);
            ledger.gaps.insert(Gap::Skipped);
            return (read, to_end);
        }
        return (read, to_end);
    }
    let mut model = String::new();
    if codex {
        model = match ledger.models.get(key) {
            Some(model) => model.clone(),
            None => model_before(path, session, cursor),
        };
    }
    // Samples after the close stay unread: a bind still queued may own them.
    let closed_at = ledger.closed_at(key);
    let mut offset = 0;
    let mut stop = None;
    for line in buf[..complete].split(|byte| *byte == b'\n') {
        let start = offset;
        offset += line.len() + 1;
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if codex {
            if let Some(named) = adapters::codex_context_model(session, &value) {
                model = named;
            }
        }
        let (sample, quotas) = adapters::parse(provider, session, &value);
        if !quotas.is_empty() {
            let key = quota_key(provider, owner.account.as_deref());
            cache_quotas(ledger_path, &key, quotas);
        }
        if let Some(mut sample) = sample {
            if closed_at.is_some_and(|end| sample.at > end) {
                stop = Some(start);
                break;
            }
            if sample.model.is_empty() {
                sample.model.clone_from(&model);
            }
            ledger.ingest_bound(provider, hashed, owner, sample);
        }
    }
    if codex {
        ledger.models.insert(key.to_string(), model);
    }
    let next = cursor + stop.unwrap_or(complete) as u64;
    ledger.cursors.insert(cursor_key.to_string(), next);
    (read, stop.is_some() || to_end)
}

/// The model named last before `end`, for a scan that starts inside the log.
fn model_before(path: &Path, session: &str, end: u64) -> String {
    let start = end.saturating_sub(MODEL_LOOKBACK_BYTES);
    let mut model = String::new();
    let Ok(mut file) = File::open(path) else {
        return model;
    };
    if end == 0 || file.seek(SeekFrom::Start(start)).is_err() {
        return model;
    }
    for line in BufReader::new(file.take(end - start))
        .split(b'\n')
        .map_while(Result::ok)
    {
        let named = serde_json::from_slice(&line)
            .ok()
            .and_then(|value| adapters::codex_context_model(session, &value));
        if let Some(named) = named {
            model = named;
        }
    }
    model
}
