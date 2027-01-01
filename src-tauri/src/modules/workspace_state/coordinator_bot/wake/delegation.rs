//! Approval evidence belongs to the host. Worker messages cannot create it.
//! The worker admission path holds the workspace lock. Never take a writer
//! lock here (reconciliation calls back into the workspace).
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]
use super::*;
use std::path::Path;

pub(in super::super::super::super) use super::super::chat_state::{chat_state, Activity};
#[cfg(test)]
pub(in super::super::super::super) use super::super::chat_state::{show_chat_state, ChatState};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Book {
    always: Option<Principal>,
    pub(super) runs: HashMap<String, (u32, Option<Principal>)>,
    pub(super) stopped: std::collections::HashSet<u32>,
    /// When each worker last read new inbox text, in Unix milliseconds.
    #[serde(default)]
    pub(super) read: HashMap<String, u64>,
    /// The workers a later review can go on with, also after a restart.
    #[serde(default)]
    kept: HashMap<String, Kept>,
    /// Follow-ups that began, by the worker they follow.
    #[serde(default)]
    claims: HashMap<String, Claim>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    requests: HashMap<String, String>,
}

const MAX_KEPT: usize = 64;

/// References only. The report itself stays in the history of the Space.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(in super::super::super::super) struct Kept {
    pub task: u32,
    pub name: String,
    pub provider: String,
    pub model: Option<String>,
    pub role: Option<String>,
    pub owner_session: String,
    /// Tab, pane and terminal.
    pub place: (u32, u32, u32),
    pub pid: u32,
    pub root: String,
    pub checkout: Option<serde_json::Value>,
    pub session: Option<String>,
    pub taken_over: bool,
    /// Written when it left. Otherwise it was still running.
    pub left: bool,
    pub at: u64,
}

#[derive(Clone, Serialize, Deserialize)]
pub(in super::super::super::super) struct Claim {
    pub task: u32,
    /// None while the start is not proven.
    pub successor: Option<String>,
}

fn path(root: &Path, space: &SpaceKey, epoch: u64) -> Result<PathBuf, String> {
    Ok(journal::directory(root, space)?.join(format!("delegated-{epoch}.json")))
}
pub(super) fn load(root: &Path, space: &SpaceKey, epoch: u64) -> Result<Book, String> {
    match std::fs::read(path(root, space, epoch)?) {
        Ok(data) => serde_json::from_slice(&data).map_err(|_| BLOCKED.into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(_) => Err(BLOCKED.into()),
    }
}
fn edit(
    root: &Path,
    space: &SpaceKey,
    epoch: u64,
    update: impl FnOnce(&mut Book),
) -> Result<(), String> {
    // Worker admissions already serialize writes under WorkspaceService.
    let mut book = load(root, space, epoch)?;
    update(&mut book);
    let file = path(root, space, epoch)?;
    std::fs::create_dir_all(file.parent().ok_or(BLOCKED)?).map_err(|_| BLOCKED)?;
    fs::file::write_atomic(&file, &serde_json::to_vec(&book).map_err(|_| BLOCKED)?)
        .map_err(|_| BLOCKED.into())
}
pub(in super::super::super::super) fn setting(
    root: &Path,
    space: SpaceKey,
    epoch: u64,
    caller: Option<&Caller>,
) -> Result<(), String> {
    edit(root, &space, epoch, |b| {
        b.always = caller.map(Principal::caller)
    })
}
fn owned(root: &Path, owner: Option<&Owner>, what: &str, update: impl FnOnce(&mut Book)) {
    if let Some(Owner::Bot(space, epoch)) = owner {
        if edit(root, space, *epoch, update).is_err() {
            log::warn!("Could not record {what} for a later review");
        }
    }
}
pub(in super::super::super::super) fn keep(
    root: &Path,
    owner: Option<&Owner>,
    run: &str,
    kept: Kept,
) {
    owned(root, owner, "a worker", |b| {
        b.kept.insert(run.into(), kept);
        while b.kept.len() > MAX_KEPT {
            let oldest = b.kept.iter().min_by_key(|(_, k)| k.at);
            let Some(run) = oldest.map(|(run, _)| run.clone()) else {
                break;
            };
            b.kept.remove(&run);
            b.claims.remove(&run);
        }
    })
}
/// None takes the claim back.
pub(in super::super::super::super) fn claim(
    root: &Path,
    owner: Option<&Owner>,
    origin: &str,
    claim: Option<Claim>,
) {
    owned(root, owner, "a follow-up", |b| {
        match claim {
            Some(claim) => b.claims.insert(origin.into(), claim),
            None => b.claims.remove(origin),
        };
    })
}
pub(in super::super::super::super) fn recall(
    root: &Path,
    space: &SpaceKey,
    epoch: u64,
    run: &str,
) -> (Option<Kept>, Option<Claim>) {
    let mut book = load(root, space, epoch).unwrap_or_default();
    (book.kept.remove(run), book.claims.remove(run))
}

/// Whether a report of this worker can start a review of its task.
pub(in super::super::super::super) fn reviews(
    root: &Path,
    space: &SpaceKey,
    epoch: u64,
    run: &str,
    task: u32,
) -> bool {
    load(root, space, epoch).is_ok_and(|book| {
        !book.stopped.contains(&task) && book.runs.get(run).is_some_and(|(id, _)| *id == task)
    })
}

/// The worker itself opened its inbox. Only the host calls this.
pub(in super::super::super::super) fn read(
    root: &Path,
    space: &SpaceKey,
    epoch: u64,
    run: &str,
    at: u64,
) {
    let known = load(root, space, epoch).is_ok_and(|book| book.runs.contains_key(run));
    if known
        && edit(root, space, epoch, |b| {
            b.read.insert(run.into(), at);
        })
        .is_err()
    {
        log::warn!("Could not record that a worker read its inbox");
    }
}
pub(in super::super::super::super) fn stopped(
    root: &Path,
    space: SpaceKey,
    epoch: u64,
    run: &str,
) -> Result<(), String> {
    if !path(root, &space, epoch)?.exists() {
        return Ok(());
    }
    edit(root, &space, epoch, |b| {
        if let Some((id, _)) = b.runs.get(run) {
            b.stopped.insert(*id);
        }
    })
}
#[cfg(test)]
pub(in super::super::super::super) fn approved(
    root: &Path,
    owner: Option<&Owner>,
    task: u32,
    run: &str,
    caller: Option<&Caller>,
    always: bool,
) {
    approved_request(root, owner, task, run, caller, always, None);
}

pub(in super::super::super::super) fn approved_request(
    root: &Path,
    owner: Option<&Owner>,
    task: u32,
    run: &str,
    caller: Option<&Caller>,
    always: bool,
    request: Option<&str>,
) {
    let Some(Owner::Bot(space, epoch)) = owner else {
        return;
    };
    if edit(root, space, *epoch, |b| {
        let by = if always {
            b.always.clone()
        } else {
            caller.map(Principal::caller)
        };
        b.runs.insert(run.into(), (task, by));
        if let Some(request) = request {
            b.requests.insert(request.into(), run.into());
        }
    })
    .is_err()
    {
        log::warn!("Could not record worker approval for automatic review");
    }
}

#[cfg(any(unix, test))]
pub(in super::super::super::super) fn issued(
    root: &Path,
    space: &SpaceKey,
    epoch: u64,
    request: &str,
) -> Result<Option<(u32, String)>, String> {
    let book = load(root, space, epoch)?;
    let Some(run) = book.requests.get(request) else {
        return Ok(None);
    };
    Ok(book.runs.get(run).map(|(task, _)| (*task, run.clone())))
}
