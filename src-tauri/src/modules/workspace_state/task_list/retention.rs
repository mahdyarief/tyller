//! Which closed tasks are old enough to go, and taking them away. A closed task
//! counts from its last change, so an edit keeps it longer.

use super::*;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// How long a closed task stays before it is removed automatically.
pub const KEEP_MS: u64 = 90 * DAY_MS;
/// How long the person sees what the first automatic cleanup will remove.
pub const GRACE_MS: u64 = 7 * DAY_MS;

/// The automatic cleanup of one Space, kept in the file of its list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cleanup {
    pub off: bool,
    /// Nothing is removed automatically before this time, or while it is unset.
    pub from: Option<u64>,
}

impl Cleanup {
    pub(super) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

pub fn days(count: u32) -> u64 {
    u64::from(count) * DAY_MS
}

/// The closed tasks of the list and the archive last changed at `until` or
/// before, highest number first.
pub fn closed_until(
    path: &Path,
    list: &TaskList,
    until: u64,
    busy: impl Fn(&Task) -> bool,
) -> Result<Vec<Task>, Unreadable> {
    let old = |task: &Task, _| is_old(task, until) && !busy(task);
    Ok(walk(path, list, None, usize::MAX, old)?.0)
}

pub fn is_old(task: &Task, until: u64) -> bool {
    task.status.is_closed() && task.updated_at <= until
}

/// Takes `tasks` out of the archive first, then out of the list, so that no
/// older copy comes back. `known` says which runs the history still has: those
/// may not be imported as new tasks.
pub fn remove(
    path: &Path,
    list: &mut TaskList,
    tasks: &[Task],
    known: impl Fn(&str) -> bool,
) -> std::io::Result<()> {
    archive::remove_archived(path, tasks)?;
    let gone: std::collections::HashSet<u32> = tasks.iter().map(|task| task.id).collect();
    list.tasks.retain(|task| !gone.contains(&task.id));
    let runs: Vec<String> = tasks
        .iter()
        .flat_map(|task| task.runs.iter())
        .filter(|run| known(run))
        .cloned()
        .collect();
    remember_forgotten(list, &runs);
    Ok(())
}
