//! Scoped space management for a paired browser (`workspace_command`
//! `renameSpace` / `reorderSpaces` / `createSpace`). Modelled on
//! `remote_open_tab`: validate under the grant, apply, publish, autosave.

use std::collections::{BTreeSet, HashMap};

use tauri::{AppHandle, Manager as _};
use tyller_state::workspace::close::{ClosePolicy, CloseTarget};
use tyller_state::workspace::pane::PaneAction;
use tyller_state::workspace::{Stamp, Workspace, WorkspaceCommand, WorkspaceEnv, WorkspaceError};

use super::{now, view_bytes, Session, WorkspaceService};
use crate::modules::state_stream::StateStream;
use crate::modules::web_remote::access::{AccessError, AccessScope};
use crate::modules::web_remote::app::sessions::label_is_of_device;
use crate::modules::web_remote::WebRemoteState;

mod spaces;
mod tabs;

/// The gap among all of a space's tabs for a gap among the ones `/app/`
/// sees (`visible`, in order, as indexes into the full list).
pub(crate) fn full_gap(visible: &[usize], gap: usize) -> Option<usize> {
    match visible.get(gap) {
        Some(&index) => Some(index),
        None if gap == visible.len() => visible.last().map(|&last| last + 1),
        None => None,
    }
}

/// `1..=64` chars after trim, no control characters.
pub(crate) fn remote_name(name: &str) -> Result<String, AccessError> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
        return Err(AccessError::invalid_request("invalid space name"));
    }
    Ok(trimmed.to_string())
}

/// Full order from the granted subset: ungranted ids keep their slot,
/// granted slots take the next requested id. `requested` must be exactly
/// {granted ∩ live}, without duplicates.
pub(crate) fn reorder_full(
    live: &[String],
    granted: &BTreeSet<String>,
    requested: &[String],
) -> Result<Vec<String>, AccessError> {
    let granted_live: BTreeSet<&str> = live
        .iter()
        .map(String::as_str)
        .filter(|id| granted.contains(*id))
        .collect();
    let requested_set: BTreeSet<&str> = requested.iter().map(String::as_str).collect();
    if requested_set.len() != requested.len() || requested_set != granted_live {
        return Err(AccessError::invalid_request(
            "orderedIds must list exactly the granted spaces",
        ));
    }
    let mut next = requested.iter();
    Ok(live
        .iter()
        .map(|id| {
            if granted.contains(id) {
                next.next().cloned().unwrap_or_else(|| id.clone())
            } else {
                id.clone()
            }
        })
        .collect())
}

fn apply_error(error: WorkspaceError) -> AccessError {
    match error {
        WorkspaceError::UnknownSpace | WorkspaceError::UnknownTab => {
            AccessError::not_found("No such space.")
        }
        other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
    }
}

/// Why a browser may not act on the tab it named. `tab_gone` only when no Space
/// holds it: the browser drops that action without a word.
pub(super) fn missing_tab(model: &tyller_state::workspace::Workspace, tab_id: u32) -> AccessError {
    if model.space_for_tab(tab_id).is_none() {
        return AccessError::tab_gone();
    }
    AccessError::not_found("That tab is in another Space, or this device may not use it.")
}

/// Result of a browser pane action: `leaf` is the new leaf for `Split`.
#[derive(Debug)]
pub(crate) struct RemotePaneOutcome {
    pub space_id: String,
    pub blocks: bool,
    pub shell: Option<String>,
    pub cwd: Option<String>,
    pub split: bool,
    pub leaf: Option<u32>,
}

/// What the host tells a browser about a Replace target: whether the path is
/// open as an editor or markdown tab, and whether any such tab is in a Space
/// the device is not granted. Only these booleans leave the host; no titles,
/// paths or Space names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathOpenAnswer {
    pub open: bool,
    pub another_space: bool,
}

/// Answers whether `path` is open for `env`, reusing the desktop's close plan
/// query. A tab in a Space outside `granted` is reported only as another Space.
pub(crate) fn path_open_answer(
    model: &tyller_state::workspace::Workspace,
    granted: &BTreeSet<String>,
    env: &WorkspaceEnv,
    path: &str,
) -> Result<PathOpenAnswer, AccessError> {
    let policy = ClosePolicy {
        confirm_running_terminal: false,
    };
    let mut answer = PathOpenAnswer {
        open: false,
        another_space: false,
    };
    for dirty in [false, true] {
        let plan = model
            .close_plan(
                CloseTarget::DeletedPaths {
                    env: env.clone(),
                    paths: vec![path.to_string()],
                    dirty,
                },
                policy,
                |_| false,
            )
            .map_err(|error| match error {
                WorkspaceError::InvalidValue => AccessError::invalid_request("invalid path"),
                other => AccessError::new("workspace_unavailable", &format!("{other:?}")),
            })?;
        for space_id in &plan.affected_space_ids {
            answer.open = true;
            if !granted.contains(space_id) {
                answer.another_space = true;
            }
        }
    }
    Ok(answer)
}

/// A page that asks which spaces it shows.
pub(crate) struct PageLooks<'a> {
    pub label: &'a str,
    pub device_id: &'a str,
    pub headless: bool,
    /// The device's closed or sleeping tabs, the last one first.
    pub closed: &'a [String],
    /// The space the page shows now.
    pub shown: Option<&'a str>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum PageSpaces {
    Shown,
    Took(Vec<String>),
    /// Another tab of the device has the space this page showed.
    Taken(String),
    None,
}

/// A page that shows no space takes main's on a headless host, where nobody
/// sees them, else those of a closed tab of the same device. A page that finds
/// its own space in another tab of the device takes nothing: `seen` holds what
/// each page showed last.
fn page_spaces(
    model: &mut Workspace,
    page: &PageLooks<'_>,
    seen: &mut HashMap<String, String>,
    allowed: impl Fn(&str) -> bool,
) -> PageSpaces {
    let mut hosted = model
        .spaces()
        .iter()
        .filter(|s| s.meta.window() == page.label && allowed(&s.meta.id));
    if let Some(first) = hosted.next() {
        let id = std::iter::once(first)
            .chain(hosted)
            .find(|s| Some(s.meta.id.as_str()) == page.shown)
            .unwrap_or(first)
            .meta
            .id
            .clone();
        seen.retain(|_, id| model.spaces().iter().any(|s| &s.meta.id == id));
        seen.insert(page.label.to_owned(), id);
        return PageSpaces::Shown;
    }
    let elsewhere = seen.get(page.label).filter(|id| {
        allowed(id)
            && model
                .spaces()
                .iter()
                .any(|s| &s.meta.id == *id && label_is_of_device(s.meta.window(), page.device_id))
    });
    if let Some(id) = elsewhere {
        return PageSpaces::Taken(id.clone());
    }
    let from = page
        .headless
        .then_some("main")
        .into_iter()
        .chain(page.closed.iter().map(String::as_str));
    for from in from.filter(|from| *from != page.label) {
        let ids = model.host_spaces_of(from, page.label, &allowed);
        if !ids.is_empty() {
            return PageSpaces::Took(ids);
        }
    }
    PageSpaces::None
}

#[cfg(test)]
mod tests;
