use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, State, Webview};
use tokio::sync::Notify;
use tyller_state::scm::{
    RefreshMode, RefreshQueue, RemoteAction, RepositoryTargets, ScmModel, ScmSummary,
};
use tyller_state::{Change, Entities};

use super::git::operations;
use super::git::types::{GitRepoInfo, GitStatusSnapshot};
use super::git::utils::authorized_repo_root;
use super::git::watch::{matching_kinds, GitWatchState};
use super::state_stream::StateStream;
use super::workspace::{WorkspaceEnv, WorkspaceRegistry};

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ScmTopics {
    repo_id: String,
    repo_root: String,
    summary_topic: String,
    files_topic: String,
}

impl ScmTopics {
    pub(crate) fn repo_id(&self) -> &str {
        &self.repo_id
    }
    pub(crate) fn repo_root(&self) -> &str {
        &self.repo_root
    }
    pub(crate) fn summary_topic(&self) -> &str {
        &self.summary_topic
    }
    pub(crate) fn files_topic(&self) -> &str {
        &self.files_topic
    }
}

#[derive(Default)]
pub struct ScmState {
    active_repos: AtomicUsize,
    inner: Mutex<Registry>,
}

#[derive(Default)]
struct Registry {
    next_id: u64,
    repos: HashMap<String, Arc<Repository>>,
    ids: HashMap<(Option<String>, String), String>,
    targets: HashMap<String, RepositoryTargets>,
}

impl Registry {
    fn pinned_root(&self, window: &str, space_id: &str, workspace_key: &str) -> Option<String> {
        let id = self.targets.get(window)?.get(space_id, workspace_key)?;
        self.repos.get(id).map(|repo| repo.topics.repo_root.clone())
    }
}

struct Repository {
    topics: ScmTopics,
    workspace: WorkspaceEnv,
    opened: Instant,
    ready: Notify,
    live: Mutex<Live>,
}

#[derive(Default)]
struct Live {
    model: ScmModel,
    queue: RefreshQueue,
    generation: u64,
    touched: Option<Instant>,
    windows: HashSet<String>,
    topics: HashMap<String, usize>,
    decorations: HashMap<String, usize>,
    decorations_pending: bool,
    running: bool,
    watch_attempts: usize,
    watch_due: Duration,
    fetching: bool,
    watch_key: Option<String>,
    remote_result: Option<(Instant, Result<(), String>)>,
}

impl Live {
    fn request_decorations(&mut self, now: Duration, follow_up: bool) {
        self.decorations_pending = true;
        self.queue.request(now, RefreshMode::Local, follow_up);
    }

    fn record_remote(&mut self, completed: Instant, result: Result<(), String>) {
        if self
            .remote_result
            .as_ref()
            .is_none_or(|(previous, _)| completed >= *previous)
        {
            self.remote_result = Some((completed, result));
        }
    }

    fn retry_watch(&mut self, now: Duration) {
        if let Some(delay) = WATCH_RETRIES.get(self.watch_attempts.saturating_sub(1)) {
            self.watch_due = now + *delay;
        }
    }

    fn watch_due(&self) -> Option<Duration> {
        (self.watch_key.is_none() && self.watch_attempts <= WATCH_RETRIES.len())
            .then_some(self.watch_due)
    }

    fn can_fetch(&self, generation: u64, now: Duration, mode: RefreshMode) -> bool {
        self.generation == generation
            && !self.topics.is_empty()
            && !self.fetching
            && self.queue.should_fetch(now, mode, true)
    }

    fn claim_fetch(&mut self, generation: u64, now: Duration, mode: RefreshMode) -> bool {
        if !self.can_fetch(generation, now, mode) {
            return false;
        }
        self.fetching = true;
        true
    }

    fn active(&self) -> bool {
        !self.topics.is_empty() || !self.decorations.is_empty()
    }

    fn active_in(&self, label: &str) -> bool {
        self.topics.contains_key(label) || self.decorations.contains_key(label)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const MAX_REPOSITORIES: usize = 256;
const WATCH_RETRIES: &[Duration] = &[Duration::from_secs(1), Duration::from_secs(4)];

/// Pure helper: a repo path is allowed for a remote token only when the
/// granted-space root list is non-empty and one root confines `path`.
/// Empty list means deny (fail closed for remote tokens).
pub(crate) fn repo_allowed_by_granted_roots(
    roots: &[(String, std::path::PathBuf)],
    path: &str,
) -> bool {
    !roots.is_empty()
        && roots.iter().any(|(display, canon)| {
            super::web_remote::app::scoped::confine(display, canon.as_path(), path).is_ok()
        })
}

fn workspace_key(workspace: &WorkspaceEnv) -> Option<String> {
    match workspace {
        WorkspaceEnv::Local => None,
        WorkspaceEnv::Wsl { distro } => Some(distro.clone()),
        WorkspaceEnv::Ssh { host } => Some(format!("ssh:{host}")),
    }
}

fn repo_key(root: &str, workspace: &WorkspaceEnv) -> (Option<String>, String) {
    (workspace_key(workspace), root.to_owned())
}

fn find_topic(topic: &str) -> Option<&str> {
    let key = topic.strip_prefix("git:")?;
    Some(key.strip_suffix(":files").unwrap_or(key))
}

impl ScmState {
    pub fn pinned_root_for(
        &self,
        window: &str,
        space_id: &str,
        workspace_key: &str,
    ) -> Option<String> {
        lock(&self.inner).pinned_root(window, space_id, workspace_key)
    }

    fn get(&self, id: &str) -> Option<Arc<Repository>> {
        lock(&self.inner).repos.get(id).cloned()
    }

    fn register(
        &self,
        app: &AppHandle,
        info: GitRepoInfo,
        workspace: WorkspaceEnv,
        window: &str,
        decorations: bool,
    ) -> Result<Arc<Repository>, String> {
        let mut inner = lock(&self.inner);
        let key = repo_key(&info.repo_root, &workspace);
        if let Some(repo) = inner.ids.get(&key).and_then(|id| inner.repos.get(id)) {
            mark_registered(app, repo, window, decorations);
            return Ok(repo.clone());
        }

        let state = app.state::<StateStream>();
        if inner.repos.len() >= MAX_REPOSITORIES {
            let oldest = inner
                .repos
                .values()
                .filter_map(|repo| {
                    let live = lock(&repo.live);
                    if live.active()
                        || live.running
                        || live.fetching
                        || inner
                            .targets
                            .values()
                            .any(|targets| targets.has_pin(&repo.topics.repo_id))
                    {
                        return None;
                    }
                    Some((live.touched, repo.clone()))
                })
                .min_by_key(|(touched, _)| *touched);
            let Some((_, repo)) = oldest else {
                return Err("too many SCM repositories are in use".into());
            };
            inner
                .ids
                .remove(&repo_key(&repo.topics.repo_root, &repo.workspace));
            inner.repos.remove(&repo.topics.repo_id);
            state.remove_topic(&repo.topics.summary_topic);
            state.remove_topic(&repo.topics.files_topic);
        }

        inner.next_id += 1;
        let repo_id = format!("r{}", inner.next_id);
        let topics = ScmTopics {
            summary_topic: format!("git:{repo_id}"),
            files_topic: format!("git:{repo_id}:files"),
            repo_root: info.repo_root.clone(),
            repo_id: repo_id.clone(),
        };
        let model = ScmModel::opened(summary_from_info(info));
        publish_summary(&state, &topics, &model);
        let repo = Arc::new(Repository {
            topics,
            workspace,
            opened: Instant::now(),
            ready: Notify::new(),
            live: Mutex::new(Live {
                model,
                touched: Some(Instant::now()),
                ..Live::default()
            }),
        });
        inner.ids.insert(key, repo_id.clone());
        inner.repos.insert(repo_id, repo.clone());
        mark_registered(app, &repo, window, decorations);
        Ok(repo)
    }
}

pub(super) fn summary_from_info(info: GitRepoInfo) -> ScmSummary {
    ScmSummary {
        repo_root: info.repo_root,
        branch: info.branch,
        upstream: info.upstream,
        ahead: 0,
        behind: 0,
        is_detached: info.is_detached,
        is_loading: true,
        truncated: false,
        changed_count: 0,
        staged_count: 0,
        unstaged_count: 0,
        local_error: None,
        last_remote_error: None,
    }
}

mod subscriptions;
use subscriptions::mark_registered;
pub(super) use subscriptions::refresh_decorations;
pub use subscriptions::*;

fn request(repo: &Repository, mode: RefreshMode, watched: bool, fetched: bool) -> bool {
    let mut live = lock(&repo.live);
    let elapsed = repo.opened.elapsed();
    if fetched {
        live.queue.fetched(elapsed);
    }
    if !live.active() {
        return false;
    }
    if live.topics.is_empty() && mode > RefreshMode::Local {
        return false;
    }
    live.queue.request(elapsed, mode, watched);
    repo.ready.notify_one();
    true
}

fn request_focus(repo: &Repository, label: &str, occurred_at: Instant) -> bool {
    let mut live = lock(&repo.live);
    if !live.active_in(label) {
        return false;
    }
    live.queue
        .request_focus(occurred_at.saturating_duration_since(repo.opened), label);
    repo.ready.notify_one();
    true
}

pub fn window_focused(app: &AppHandle, label: &str) {
    if !app
        .try_state::<ScmState>()
        .is_some_and(|state| state.active_repos.load(Ordering::Relaxed) > 0)
    {
        return;
    }
    let app = app.clone();
    let label = label.to_owned();
    let now = Instant::now();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<ScmState>();
        let repos = lock(&state.inner)
            .repos
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for repo in repos {
            request_focus(&repo, &label, now);
        }
    });
}

pub fn watched(app: &AppHandle, repo_root: &str, kinds: &[&'static str]) {
    let Some(state) = app.try_state::<ScmState>() else {
        return;
    };
    let repo = {
        let key = repo_key(repo_root, &WorkspaceEnv::Local);
        let inner = lock(&state.inner);
        inner
            .ids
            .get(&key)
            .and_then(|id| inner.repos.get(id))
            .cloned()
    };
    if let Some(repo) = repo {
        request_watched(&repo, repo_root, kinds, repo.opened.elapsed());
    }
}

fn request_watched(repo: &Repository, repo_root: &str, kinds: &[&'static str], elapsed: Duration) {
    const STATUS_CHANGES: &[&str] = &["head", "index", "refs", "worktree"];
    if matching_kinds(
        repo_root,
        kinds,
        &repo.topics.repo_root,
        Some(STATUS_CHANGES),
    )
    .next()
    .is_some()
    {
        let mut live = lock(&repo.live);
        if live.active() {
            live.queue.request(elapsed, RefreshMode::Local, true);
            repo.ready.notify_one();
        }
    }
}

pub(super) fn mutated(
    app: &AppHandle,
    registry: &WorkspaceRegistry,
    repo_root: &str,
    workspace: &WorkspaceEnv,
    remote: Option<RemoteAction>,
    result: Result<(), &str>,
) {
    let completed = Instant::now();
    let state = app.state::<ScmState>();
    if lock(&state.inner).repos.is_empty() {
        return;
    }
    let Ok(resolved) = authorized_repo_root(registry, repo_root, workspace) else {
        return;
    };
    let repo = {
        let key = repo_key(&resolved.git_path, workspace);
        let inner = lock(&state.inner);
        inner
            .ids
            .get(&key)
            .and_then(|id| inner.repos.get(id))
            .cloned()
    };
    if let Some(repo) = repo {
        if remote.is_some() {
            lock(&repo.live).record_remote(completed, result.map_err(str::to_owned));
        }
        request(
            &repo,
            RefreshMode::Local,
            true,
            remote == Some(RemoteAction::Fetch) && result.is_ok(),
        );
    }
}

mod refresh;
#[cfg(test)]
use refresh::next_work;
use refresh::publish_summary;
#[cfg(test)]
pub(super) use refresh::reconcile_status;
use refresh::run;
#[cfg(test)]
use refresh::Work;

mod commands;
pub(crate) use commands::open_for_remote;
pub use commands::*;

#[cfg(test)]
#[path = "tests/refresh.rs"]
mod tests;

#[cfg(test)]
mod access_tests;
