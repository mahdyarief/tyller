//! The file of a task list.

use super::*;

const MAX_BYTES: usize = 256 * 1024;

pub fn tasklist_path(workspace: &Path, space: &str, root: &str) -> Result<PathBuf, String> {
    let key = super::super::worker_request::fingerprint((space, root))?;
    Ok(workspace.with_file_name(format!("tasklist-{key}.json")))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;

/// Unknown fields are accepted. A damaged file is kept as `.bad` before a
/// new one is written. An open or read error other than a missing file
/// renames nothing and answers `Err`.
pub fn load(path: &Path) -> Result<TaskList, Unreadable> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(TaskList::new()),
        Err(_) => return Err(Unreadable),
    };
    let mut bytes = Vec::new();
    if file
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Err(Unreadable);
    }
    let parsed = if bytes.len() <= MAX_BYTES {
        serde_json::from_slice::<TaskList>(&bytes).ok()
    } else {
        None
    };
    let Some(mut list) = parsed else {
        quarantine(path);
        return Ok(TaskList::new());
    };
    let highest = list.tasks.iter().map(|task| task.id).max().unwrap_or(0);
    list.next_id = list.next_id.max(highest.saturating_add(1)).max(1);
    Ok(list)
}

fn bad_path(path: &Path, number: usize) -> PathBuf {
    let mut bad = path.as_os_str().to_os_string();
    bad.push(".bad");
    if number > 0 {
        bad.push(format!(".{number}"));
    }
    PathBuf::from(bad)
}

/// Keeps at most three damaged files: `.bad`, `.bad.1`, `.bad.2`.
fn quarantine(path: &Path) {
    let mut chosen = bad_path(path, 0);
    for number in 0..=2 {
        let candidate = bad_path(path, number);
        if number == 2 || !candidate.exists() {
            chosen = candidate;
            break;
        }
    }
    if chosen.exists() {
        let _ = std::fs::remove_file(&chosen);
    }
    let _ = std::fs::rename(path, chosen);
}

pub fn encode_list(list: &TaskList) -> Result<Vec<u8>, TaskError> {
    serde_json::to_vec(list)
        .ok()
        .filter(|bytes| bytes.len() <= MAX_BYTES)
        .ok_or_else(|| TaskError::new("queue_full", "task file exceeds 256 KiB"))
}

pub(super) fn insert(list: &mut TaskList, task: Task, previous: u32) -> Result<(), TaskError> {
    list.tasks.push(task);
    if let Err(error) = encode_list(list) {
        list.tasks.pop();
        list.next_id = previous;
        return Err(error);
    }
    Ok(())
}

pub(super) fn replace(list: &mut TaskList, index: usize, task: Task) -> Result<Update, TaskError> {
    let mut candidate = list.clone();
    candidate.tasks[index] = task.clone();
    trim_closed(&mut candidate);
    encode_list(&candidate)?;
    *list = candidate;
    Ok(Update {
        task,
        changed: true,
    })
}
