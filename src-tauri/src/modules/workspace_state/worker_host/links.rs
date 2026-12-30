//! The commits that a worker made in its own worktree become links of its task.
//! In a shared folder nobody can tell whose commit it is, so none is taken.

use super::*;
use crate::modules::git::{
    open_worktree, os_args, remote_config, resolve_commit_opt, run_ok, stdout_text,
};
use crate::modules::workspace::WorkspaceRegistry;
use tyller_control_protocol::public::agents::links::MAX_LINKS;

struct Place {
    space: String,
    task: u32,
    path: String,
    base: String,
    branch: String,
    into: Option<String>,
}

impl Workers {
    pub(super) fn checkout_for_run(&self, space: &str, id: &str) -> Option<&placement::Summary> {
        match self.live.get(id) {
            Some(run) if run.space == space => run.talk.checkout.as_ref(),
            Some(_) => None,
            None => self
                .tasks
                .finished(space)
                .iter()
                .find(|t| t.task_id == id)?
                .checkout
                .as_ref(),
        }
    }

    /// Where runs worked that reported or ended since the last call.
    fn take_places(&mut self) -> Vec<Place> {
        std::mem::take(&mut self.tasklists.reported)
            .into_iter()
            .filter_map(|(space, task, run)| {
                let checkout = self.checkout_for_run(&space, &run)?;
                Some(Place {
                    path: checkout.path.clone(),
                    base: checkout.base.clone()?,
                    branch: checkout.branch.clone()?,
                    into: checkout.integration_ref.clone(),
                    space,
                    task,
                })
            })
            .collect()
    }
}

/// Looks after a report or an end, without a lock while Git runs.
pub(super) fn look(app: &AppHandle) {
    let state = app.state::<Mutex<Workers>>();
    let places = state.lock().map(|mut host| host.take_places());
    let places = places.unwrap_or_default();
    if places.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let registry = app.state::<WorkspaceRegistry>();
        let mut changed = false;
        for place in places {
            // A worktree that is gone keeps the links it already gave.
            let Some(commits) = commits(&registry, &place) else {
                continue;
            };
            if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
                changed |= host.tasklists.found_commits(
                    &place.space,
                    place.task,
                    &place.branch,
                    &commits,
                    clock(),
                );
            }
        }
        if changed {
            panel_topic::sync(&app, None);
        }
    });
}

/// The newest commits of the worktree that were not there at its start and did
/// not come from the branch it goes into, oldest first.
fn commits(registry: &WorkspaceRegistry, place: &Place) -> Option<Vec<String>> {
    let repo = open_worktree(registry, &place.path, &WorkspaceEnv::Local).ok()?;
    let mut args = vec![
        "log".to_owned(),
        "--first-parent".into(),
        "--no-merges".into(),
        "--format=%H".into(),
        format!("--max-count={MAX_LINKS}"),
        "HEAD".into(),
    ];
    for known in [Some(&place.base), place.into.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Some(commit) = resolve_commit_opt(&repo, known).ok()? {
            args.push(format!("^{commit}"));
        }
    }
    args.push("--".into());
    let output = run_ok(&repo, os_args(args), "could not read the commits").ok()?;
    let web = remote_config(&repo)
        .ok()
        .and_then(|config| web_address(&config));
    let mut found: Vec<String> = stdout_text(&output)
        .lines()
        .map(|hash| match &web {
            Some(web) => format!("{web}/commit/{hash}"),
            None => hash.to_owned(),
        })
        .collect();
    found.reverse();
    Some(found)
}

/// The page of `origin` on GitHub. A name or token in the address stays out.
fn web_address(config: &str) -> Option<String> {
    let url = config
        .lines()
        .find_map(|line| line.strip_prefix("remote.origin.url "))?
        .trim();
    let (place, path) = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?,
        None => url.split_once(':')?,
    };
    let host = place.rsplit('@').next()?.to_ascii_lowercase();
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (host.starts_with("github.") && path.split('/').count() == 2)
        .then(|| format!("https://{host}/{path}"))
}

#[cfg(test)]
mod tests;
