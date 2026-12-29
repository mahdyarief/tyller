//! Approval evidence belongs to the host. Worker messages cannot create it.
//! The worker admission path holds the workspace lock. Never take a writer
//! lock here (reconciliation calls back into the workspace).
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
pub(in super::super::super::super) fn approved(
    root: &Path,
    owner: Option<&Owner>,
    task: u32,
    run: &str,
    caller: Option<&Caller>,
    always: bool,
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
    })
    .is_err()
    {
        log::warn!("Could not record worker approval for automatic review");
    }
}
