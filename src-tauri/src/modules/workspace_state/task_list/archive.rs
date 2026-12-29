//! Closed tasks past the newest `MAX_CLOSED`, in small files beside the list.
//! A page holds the tasks of 100 ids, so its name says where a task is. A page
//! is written before a task leaves the list, so after an interruption a task
//! can be in both. The list counts then.

use super::*;
use std::collections::BTreeMap;
use std::io;

const PER_PAGE: u32 = 100;
/// How many older tasks one read looks for.
const READ: usize = 50;

#[derive(Default, Serialize, Deserialize)]
struct Page {
    tasks: Vec<Task>,
}

/// One page to write. Its tasks may leave the list once it is on disk.
pub struct Move {
    pub page: PathBuf,
    pub bytes: Vec<u8>,
    tasks: Vec<(u32, u64)>,
}

fn dir(list: &Path) -> PathBuf {
    list.with_extension("closed")
}

fn page_path(list: &Path, page: u32) -> PathBuf {
    dir(list).join(format!("{page}.json"))
}

/// The pages on disk, newest ids first.
fn pages(list: &Path) -> io::Result<Vec<u32>> {
    let entries = match std::fs::read_dir(dir(list)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut found = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        let number = name.to_str().and_then(|name| name.strip_suffix(".json"));
        found.extend(number.and_then(|number| number.parse::<u32>().ok()));
    }
    found.sort_unstable_by(|a, b| b.cmp(a));
    Ok(found)
}

/// A damaged page is an error and stays as it is, never an empty page.
fn read_page(list: &Path, page: u32) -> io::Result<Vec<Task>> {
    let Some(bytes) = store::read_bounded(&page_path(list, page))? else {
        return Ok(Vec::new());
    };
    let page: Page = serde_json::from_slice(&bytes)?;
    Ok(page.tasks)
}

pub fn has_archive(list: &Path) -> bool {
    // Unknown counts as yes, so that reading it says what is wrong.
    pages(list).map_or(true, |pages| !pages.is_empty())
}

/// The first id above every archived one.
pub(super) fn next_free(list: &Path) -> u32 {
    let Some(&newest) = pages(list).unwrap_or_default().first() else {
        return 1;
    };
    let end = newest.saturating_add(1).saturating_mul(PER_PAGE);
    read_page(list, newest)
        .ok()
        .and_then(|tasks| tasks.iter().map(|task| task.id).max())
        .map_or(end, |id| id.saturating_add(1))
}

/// The pages that take the oldest closed tasks past `MAX_CLOSED`. A page that
/// cannot be read or encoded is left out, and its tasks stay in the list.
pub fn plan_moves(path: &Path, list: &TaskList, busy: impl Fn(&Task) -> bool) -> Vec<Move> {
    let excess = list.closed_count().saturating_sub(MAX_CLOSED);
    if excess == 0 {
        return Vec::new();
    }
    let mut closed: Vec<&Task> = list
        .tasks
        .iter()
        .filter(|task| task.status.is_closed() && !busy(task))
        .collect();
    closed.sort_unstable_by_key(|task| (task.updated_at, task.id));
    let mut by_page: BTreeMap<u32, Vec<&Task>> = BTreeMap::new();
    for task in closed.into_iter().take(excess) {
        by_page.entry(task.id / PER_PAGE).or_default().push(task);
    }
    // A failure here shows when the page is written.
    let _ = std::fs::create_dir_all(dir(path));
    by_page
        .into_iter()
        .filter_map(|(page, tasks)| {
            let mut kept = read_page(path, page).ok()?;
            let mut moved = Vec::new();
            for task in tasks {
                match kept.iter_mut().find(|old| old.id == task.id) {
                    // Another task with this number, from a list that an older
                    // version started anew. Neither may be lost.
                    Some(old) if old.created_at != task.created_at => continue,
                    Some(old) => *old = task.clone(),
                    None => kept.push(task.clone()),
                }
                moved.push((task.id, task.revision));
            }
            let bytes = serde_json::to_vec(&Page { tasks: kept }).ok()?;
            (!moved.is_empty() && bytes.len() <= MAX_BYTES).then(|| Move {
                page: page_path(path, page),
                bytes,
                tasks: moved,
            })
        })
        .collect()
}

/// Drops the tasks of a written page, except those that changed meanwhile.
pub fn moved(list: &mut TaskList, page: &Move) {
    let mut runs = Vec::new();
    list.tasks.retain(|task| {
        let gone = page.tasks.contains(&(task.id, task.revision));
        if gone {
            runs.extend(task.runs.iter().cloned());
        }
        !gone
    });
    remember_forgotten(list, &runs);
}

/// An archived task by its number.
pub fn archived(path: &Path, id: u32) -> Result<Option<Task>, Unreadable> {
    let tasks = read_page(path, id / PER_PAGE).map_err(|_| Unreadable)?;
    Ok(tasks.into_iter().find(|task| task.id == id))
}

/// Tasks below the number `before`, highest first, and where to go on. The list
/// counts for a task that is in both places. `keep` also gets whether the task
/// is in the list. One read ends after the page with which it has `enough`.
pub fn walk(
    path: &Path,
    list: &TaskList,
    before: Option<u32>,
    enough: usize,
    keep: impl Fn(&Task, bool) -> bool,
) -> Result<(Vec<Task>, Option<u32>), Unreadable> {
    let before = before.unwrap_or(u32::MAX);
    let mut listed: BTreeMap<u32, Vec<&Task>> = BTreeMap::new();
    for task in list.tasks.iter().filter(|task| keep(task, true)) {
        listed.entry(task.id / PER_PAGE).or_default().push(task);
    }
    let mut numbers = pages(path).map_err(|_| Unreadable)?;
    numbers.extend(listed.keys());
    numbers.sort_unstable_by(|a, b| b.cmp(a));
    numbers.dedup();
    let mut found = Vec::new();
    let mut from = None;
    for page in numbers {
        let start = page.saturating_mul(PER_PAGE);
        if start >= before {
            continue;
        }
        if found.len() >= enough {
            return Ok((found, from));
        }
        let mut tasks = read_page(path, page).map_err(|_| Unreadable)?;
        tasks.retain(|task| list.task(task.id).is_none() && keep(task, false));
        tasks.extend(listed.remove(&page).into_iter().flatten().cloned());
        tasks.retain(|task| task.id < before);
        tasks.sort_unstable_by_key(|task| std::cmp::Reverse(task.id));
        found.extend(tasks);
        from = Some(start);
    }
    Ok((found, None))
}

/// The archived tasks alone.
pub fn older(
    path: &Path,
    list: &TaskList,
    before: Option<u32>,
) -> Result<(Vec<Task>, Option<u32>), Unreadable> {
    walk(path, list, before, READ, |_, listed| !listed)
}

/// Removes these tasks from their pages. Another task that has the same number,
/// from a list that an older version started anew, stays.
pub(super) fn remove_archived(path: &Path, tasks: &[Task]) -> io::Result<()> {
    let mut by_page: BTreeMap<u32, Vec<&Task>> = BTreeMap::new();
    for task in tasks {
        by_page.entry(task.id / PER_PAGE).or_default().push(task);
    }
    for (page, gone) in by_page {
        let mut kept = read_page(path, page)?;
        let before = kept.len();
        kept.retain(|task| {
            !gone
                .iter()
                .any(|gone| gone.id == task.id && gone.created_at == task.created_at)
        });
        let file = page_path(path, page);
        if kept.is_empty() && before > 0 {
            std::fs::remove_file(file)?;
        } else if kept.len() < before {
            let bytes = serde_json::to_vec(&Page { tasks: kept })?;
            crate::modules::fs::file::write_atomic(&file, &bytes)?;
        }
    }
    Ok(())
}

pub fn remove_archive(list: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(dir(list)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
