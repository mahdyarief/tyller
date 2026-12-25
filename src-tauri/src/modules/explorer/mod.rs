mod commands;
pub(crate) mod extract;

pub use commands::*;
pub use extract::explorer_extract_zip;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::AcqRel, Ordering::Acquire};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tauri::{AppHandle, Manager};
use tyller_state::explorer::{self as model, Explorer, GitCode};
use tyller_state::{Change, Entities};

use super::fs::watch::{prepare_dirs, FsWatchState};
use super::fs::{self, to_canon};
use super::state_stream::StateStream;
use super::workspace::{resolve_path, WorkspaceEnv, WorkspaceRegistry};

const CACHE_LIMIT: usize = 8;

#[derive(Default)]
pub struct ExplorerState {
    registry: Mutex<Registry>,
}

#[derive(Default)]
struct Registry {
    roots: HashMap<String, Registration>,
    next_root_id: u64,
    active_roots: usize,
    recent: VecDeque<String>,
    clipboard: HashMap<String, Arc<Clipboard>>,
}

struct Clipboard {
    root: PathBuf,
    entries: Vec<PathBuf>,
}

struct Registration {
    root: Arc<Root>,
    space_id: String,
}

struct Root {
    id: String,
    owner: String,
    display: String,
    canonical: PathBuf,
    workspace: WorkspaceEnv,
    demand: AtomicUsize,
    pending: Mutex<Pending>,
    session: Mutex<Session>,
}

struct Session {
    tree: Explorer,
    armed: BTreeMap<String, PathBuf>,
    active: bool,
    repo: Option<String>,
    tried_repo: bool,
}

impl Session {
    /// The root's `.git` came or went: discovery starts over. Returns the
    /// repository whose decorations are no longer wanted.
    fn note_repository(&mut self, present: bool, delta: &mut Entities) -> Option<String> {
        if present == self.tree.meta.repository {
            return None;
        }
        self.tree.meta.repository = present;
        self.tried_repo = false;
        self.tree.set_git(BTreeMap::new(), delta);
        self.repo.take()
    }

    fn finish_repo_discovery(&mut self, needed: bool, repo: Option<String>) -> Option<String> {
        if needed {
            self.repo = repo;
            None
        } else {
            self.tried_repo = false;
            repo
        }
    }
}

#[derive(Default)]
struct Pending {
    running: bool,
    resync: bool,
    repo_sync: bool,
    refresh_git: bool,
    ignore_rules: BTreeSet<String>,
    touched: BTreeSet<String>,
    git: BTreeMap<String, BTreeMap<String, GitCode>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn topic_root(topic: &str) -> Option<&str> {
    let id = topic.strip_prefix("explorer:")?;
    let id = id.strip_suffix(":meta").unwrap_or(id);
    (!id.is_empty() && !id.contains(':')).then_some(id)
}

impl ExplorerState {
    fn get(&self, id: &str, owner: &str) -> Result<Arc<Root>, String> {
        let mut registry = lock(&self.registry);
        let root = registry
            .roots
            .get(id)
            .filter(|registration| registration.root.owner == owner)
            .map(|registration| registration.root.clone())
            .ok_or_else(|| "unknown explorer root".to_owned())?;
        registry.touch(id);
        Ok(root)
    }
}

fn ignore_affects(dir: &str, rules: &BTreeSet<String>) -> bool {
    rules
        .iter()
        .any(|root| model::relative_to(dir, root).is_some())
}

fn watch_changed(app: &AppHandle, paths: &[String], ignore_rules: &[String]) {
    let state = app.state::<ExplorerState>();
    let roots = lock(&state.registry)
        .roots
        .values()
        .filter(|entry| entry.root.demand.load(Acquire) > 0)
        .map(|entry| entry.root.clone())
        .collect::<Vec<_>>();
    for root in roots {
        let base = to_canon(&root.canonical);
        let touched = paths
            .iter()
            .filter(|path| model::relative_to(path, &base).is_some())
            .cloned()
            .collect::<Vec<_>>();
        let ignores = ignore_rules
            .iter()
            .filter(|path| {
                model::relative_to(path, &base).is_some()
                    || model::relative_to(&base, path).is_some()
            })
            .cloned()
            .collect::<Vec<_>>();
        if !touched.is_empty() || !ignores.is_empty() {
            root.queue(app, |pending| {
                pending.touched.extend(touched);
                pending.ignore_rules.extend(ignores);
            });
        }
    }
}

impl Registry {
    fn find(
        &self,
        owner: &str,
        space_id: &str,
        display: &str,
        canonical: &Path,
        workspace: &WorkspaceEnv,
    ) -> Option<String> {
        self.roots
            .values()
            .find(|item| {
                item.root.owner == owner
                    && item.space_id == space_id
                    && item.root.display == display
                    && item.root.canonical == canonical
                    && same_workspace(&item.root.workspace, workspace)
            })
            .map(|item| item.root.id.clone())
    }

    fn touch(&mut self, id: &str) {
        self.recent.retain(|previous| previous != id);
        self.recent.push_back(id.to_owned());
    }

    fn expired(&self, owner: &str) -> Vec<String> {
        let mut inactive = 0;
        self.recent
            .iter()
            .rev()
            .filter(|id| {
                self.roots.get(*id).is_some_and(|item| {
                    if item.root.owner != owner || item.root.demand.load(Acquire) > 0 {
                        return false;
                    }
                    inactive += 1;
                    inactive > CACHE_LIMIT
                })
            })
            .cloned()
            .collect()
    }

    fn evict(&mut self, app: &AppHandle, owner: &str) {
        for id in self.expired(owner) {
            self.remove(app, &id);
        }
    }

    fn active_edge(&mut self, active: bool) -> Option<bool> {
        if active {
            self.active_roots += 1;
            (self.active_roots == 1).then_some(true)
        } else {
            self.active_roots = self.active_roots.saturating_sub(1);
            (self.active_roots == 0).then_some(false)
        }
    }

    fn sync_tap(&mut self, app: &AppHandle, active: bool) {
        if let Some(install) = self.active_edge(active) {
            app.state::<FsWatchState>()
                .set_listing_tap(install.then_some(watch_changed));
        }
    }

    fn remove(&mut self, app: &AppHandle, id: &str) {
        let Some(item) = self.roots.remove(id) else {
            return;
        };
        self.recent.retain(|entry| entry != id);
        let stream = app.state::<StateStream>();
        stream.remove_topic(&item.root.topic());
        stream.remove_topic(&item.root.meta_topic());
        if item.root.demand.swap(0, AcqRel) > 0 {
            self.sync_tap(app, false);
            item.root.queue(app, |pending| pending.resync = true);
        }
    }
}

pub fn set_subscribed(app: &AppHandle, topic: &str, owner: &str, subscribed: bool) -> bool {
    let Some(id) = topic_root(topic) else {
        return false;
    };
    let state = app.state::<ExplorerState>();
    let mut registry = lock(&state.registry);
    let Some(item) = registry.roots.get(id) else {
        return !subscribed;
    };
    if subscribed && item.root.owner != owner {
        return false;
    }
    let root = item.root.clone();
    let edge = if subscribed {
        root.demand.fetch_add(1, AcqRel) == 0
    } else {
        root.demand
            .try_update(AcqRel, Acquire, |n| n.checked_sub(1))
            .ok()
            == Some(1)
    };
    if edge {
        registry.sync_tap(app, subscribed);
        root.queue(app, |pending| pending.resync = true);
    }
    registry.touch(id);
    registry.evict(app, owner);
    true
}

pub fn close_window(app: &AppHandle, owner: &str) {
    let state = app.state::<ExplorerState>();
    let mut registry = lock(&state.registry);
    registry.clipboard.remove(owner);
    let empty = registry
        .roots
        .iter()
        .filter(|(_, item)| item.root.owner == owner)
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    for id in empty {
        registry.remove(app, &id);
    }
}

fn same_workspace(a: &WorkspaceEnv, b: &WorkspaceEnv) -> bool {
    match (a, b) {
        (WorkspaceEnv::Local, WorkspaceEnv::Local) => true,
        (WorkspaceEnv::Wsl { distro: a }, WorkspaceEnv::Wsl { distro: b }) => a == b,
        (WorkspaceEnv::Ssh { host: hx }, WorkspaceEnv::Ssh { host: hy }) => hx == hy,
        _ => false,
    }
}

pub(crate) fn update_git(
    app: &AppHandle,
    repo_id: &str,
    repo_root: &str,
    workspace: &WorkspaceEnv,
    files: &BTreeMap<String, tyller_state::scm::ScmFile>,
) {
    let state = app.state::<ExplorerState>();
    let roots = lock(&state.registry)
        .roots
        .values()
        .filter(|item| {
            item.root.demand.load(Acquire) > 0 && same_workspace(&item.root.workspace, workspace)
        })
        .map(|item| item.root.clone())
        .collect::<Vec<_>>();
    let repo = resolve_path(repo_root, workspace);
    let canonical = std::fs::canonicalize(&repo).unwrap_or(repo);
    let statuses = model::build_status_map(files.iter().map(|(path, file)| {
        (
            path.as_str(),
            model::status_code(
                &file.index_status,
                &file.worktree_status,
                file.unstaged,
                file.untracked,
            ),
        )
    }));
    for root in roots {
        if !root.canonical.starts_with(&canonical) && !canonical.starts_with(&root.canonical) {
            continue;
        }
        let statuses = statuses
            .iter()
            .filter_map(|(path, status)| {
                let absolute = canonical.join(path);
                let relative = absolute.strip_prefix(&root.canonical).ok()?;
                let relative = to_canon(relative);
                let display = if relative.is_empty() {
                    root.display.clone()
                } else {
                    model::join_path(&root.display, &relative)
                };
                Some((display, *status))
            })
            .collect();
        root.queue(app, |pending| {
            drop(pending.git.insert(repo_id.to_owned(), statuses))
        });
    }
}

/// Publishes, then wakes the browsers that show these topics. The registry is
/// released first: a subscribing browser holds its documents and waits for it.
fn send(
    stream: &StateStream,
    registry: MutexGuard<'_, Registry>,
    changes: impl IntoIterator<Item = (String, Change)>,
) {
    let (topics, changes): (Vec<_>, Vec<_>) = changes.into_iter().unzip();
    stream.publish_batch(topics.iter().map(String::as_str).zip(changes));
    drop(registry);
    for topic in &topics {
        stream.touch_remote_topic(topic);
    }
}

mod root;

#[cfg(test)]
#[path = "tests/lifecycle.rs"]
mod tests;
