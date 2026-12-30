//! The file of a task list.

use super::*;

/// Above the longest list the rules allow; a test measures that.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

pub fn tasklist_path(workspace: &Path, space: &str, root: &str) -> Result<PathBuf, String> {
    let key = super::super::worker_request::fingerprint((space, root))?;
    Ok(workspace.with_file_name(format!("tasklist-{key}.json")))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Unreadable;

pub(super) fn read_bounded(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    Ok(
        read_raw(path)?.map(|bytes| match std::str::from_utf8(&bytes) {
            // Never inside a text: its quotes are escaped.
            Ok(text) if text.contains(OLD_KIND) => {
                text.replace(OLD_KIND, "\"kind\":\"note\"").into_bytes()
            }
            _ => bytes,
        }),
    )
}

/// `None` is a missing file. A file above the limit is an error.
fn read_raw(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    Ok(Some(bytes))
}

fn check_groups(list: &TaskList) -> Result<(), Unreadable> {
    if list.tasks.iter().any(|t| {
        t.decision
            .as_ref()
            .is_some_and(|d| !d.valid_group(t.revision))
    }) {
        return Err(Unreadable);
    }
    Ok(())
}

/// Reads without changing anything: a damaged file is an error too.
pub fn peek(path: &Path) -> Result<TaskList, Unreadable> {
    match read_bounded(path).map_err(|_| Unreadable)? {
        Some(bytes) => {
            let list = serde_json::from_slice(&bytes).map_err(|_| Unreadable)?;
            check_groups(&list)?;
            Ok(list)
        }
        None => Ok(TaskList::new()),
    }
}

/// Two builds saved a message to a worker as a kind of its own. An older build
/// then reads no task at all.
const OLD_KIND: &str = "\"kind\":\"message\"";

pub fn unreadable_before(path: &Path) -> bool {
    let bytes = read_raw(path).ok().flatten().unwrap_or_default();
    String::from_utf8_lossy(&bytes).contains(OLD_KIND)
}

/// Unknown fields are accepted. A damaged file is kept as `.bad` before a
/// new one is written. Any other error than a missing file, also a file above
/// the limit, renames nothing and answers `Err`. Ids are never used again.
pub fn load(path: &Path) -> Result<TaskList, Unreadable> {
    let mut list = TaskList::new();
    if let Some(bytes) = read_bounded(path).map_err(|_| Unreadable)? {
        match serde_json::from_slice(&bytes) {
            Ok(read) => list = read,
            // A newer question schema needs recovery, never a replacement list.
            Err(_) if String::from_utf8_lossy(&bytes).contains(r#""questions""#) => {
                return Err(Unreadable)
            }
            Err(_) => {
                quarantine(path).map_err(|_| Unreadable)?;
                list.next_id = damaged_next_id(&bytes).unwrap_or(1);
            }
        }
    }
    check_groups(&list)?;
    let highest = list.tasks.iter().map(|task| task.id).max().unwrap_or(0);
    list.next_id = list
        .next_id
        .max(highest.saturating_add(1))
        .max(archive::next_free(path));
    list.kinds_from.get_or_insert(list.next_id);
    list.tasks.iter_mut().for_each(flow::restore_approval);
    Ok(list)
}

/// `nextId` is the first field, so a cut file still has it.
fn damaged_next_id(bytes: &[u8]) -> Option<u32> {
    let text = String::from_utf8_lossy(bytes);
    let rest = text.strip_prefix("{\"nextId\":")?;
    rest.split_once(',')?.0.parse().ok()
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
fn quarantine(path: &Path) -> std::io::Result<()> {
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
    std::fs::rename(path, chosen)
}

pub fn encode_list(list: &TaskList) -> Result<Vec<u8>, TaskError> {
    serde_json::to_vec(list)
        .ok()
        .filter(|bytes| bytes.len() <= MAX_BYTES)
        .ok_or_else(|| TaskError::new("queue_full", "task file exceeds 16 MiB"))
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
    replace_with_images(list, index, task, 0)
}

pub(super) fn replace_with_images(
    list: &mut TaskList,
    index: usize,
    mut task: Task,
    images: usize,
) -> Result<Update, TaskError> {
    let reopens = list.tasks[index].status.is_closed() && !task.status.is_closed();
    if reopens && list.open_count() >= MAX_OPEN {
        return Err(TaskError::new("queue_full", "close tasks first"));
    }
    history::record_with_images(&list.tasks[index], &mut task, images);
    let mut candidate = list.clone();
    candidate.tasks[index] = task.clone();
    encode_list(&candidate)?;
    *list = candidate;
    Ok(Update {
        task,
        changed: true,
    })
}
