//! The commits and pull requests of a task.

use super::*;
use tyller_control_protocol::public::agents::links::{hash_of, is_link, MAX_LINKS};

/// Adds links after those that are there. The oldest go when there are too
/// many. Returns whether something changed.
pub(super) fn add_links(links: &mut Vec<String>, more: &[String]) -> Result<bool, TaskError> {
    if !more.iter().all(|link| is_link(link)) {
        return Err(TaskError::new(
            "invalid_input",
            "not a commit or pull request",
        ));
    }
    let before = links.clone();
    for link in more {
        match links.iter_mut().find(|known| same(known, link)) {
            // A whole address says more than a short hash.
            Some(known) if known.len() < link.len() => known.clone_from(link),
            Some(_) => {}
            None => links.push(link.clone()),
        }
    }
    links.drain(..links.len().saturating_sub(MAX_LINKS));
    Ok(*links != before)
}

fn same(a: &str, b: &str) -> bool {
    match (hash_of(a), hash_of(b)) {
        (Some(a), Some(b)) => a.starts_with(b) || b.starts_with(a),
        _ => a == b,
    }
}

/// What the host found in the worktree of a worker. It is no change of the
/// task by anybody, so its revision and time stay.
pub fn found_commits(
    list: &mut TaskList,
    id: u32,
    branch: &str,
    commits: &[String],
    now: u64,
) -> bool {
    let Some(task) = list.tasks.iter_mut().find(|task| task.id == id) else {
        return false;
    };
    let moved = task.branch.as_deref() != Some(branch);
    task.branch = Some(branch.to_owned());
    let before = task.links.clone();
    let added = add_links(&mut task.links, commits).unwrap_or(false);
    if added {
        history::linked(task, &before, now);
    }
    added || moved
}
