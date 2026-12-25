//! `tyller:git-changed` notifications. A subscription registers the repository's
//! non-ignored directories (plus HEAD, the index and the refs) with the shared
//! file watcher and turns the directories it reports into
//! `{ repo, kinds: [head | index | refs | worktree] }` events. With no
//! subscription there is no worker thread, no tap and no extra OS watch.
//!
//! Granularity is a directory: `worktree` means "something under a watched
//! directory changed", so a rewritten ignored file inside a watched directory
//! can still report it. Consumers re-query; they are never told what changed.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::modules::fs::to_canon;
use crate::modules::fs::watch::FsWatchState;
use crate::modules::git::errors::{GitError, Result};
use crate::modules::git::plumbing::{common_dir, git_dir, open_worktree};
use crate::modules::git::plumbing::{os_args, run};
use crate::modules::git::utils::ResolvedGitDirectory;
use crate::modules::remote::git_watch::{RemoteGitWatches, Watched};
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};
use tyller_workspace_core::env::SshHost;

pub const EVENT: &str = "tyller:git-changed";
const MAX_WORKTREE_DIRS: usize = 2048;
const MAX_REF_DIRS: usize = 512;
const SHALLOW_DEPTH: usize = 2;
/// Touched worktree directories examined one by one per flush; a wider burst
/// is answered with a single resync walk instead.
const MAX_RESCANS_PER_FLUSH: usize = 64;
/// How long a subscribe waits for the worker to register a repository.
const SUBSCRIBE_TIMEOUT: Duration = Duration::from_secs(30);
const REMOTE_DIR_BUDGET: usize = 512;
const COALESCE: Duration = Duration::from_millis(80);
const MAX_WINDOW: Duration = Duration::from_millis(600);

mod layout;
pub use layout::*;
use layout::Stamps;
use layout::walker;

struct RepoWatch {
    layout: Layout,
    subscribers: usize,
    stamps: Stamps,
    worktree_dirs: BTreeSet<PathBuf>,
    ref_dirs: BTreeSet<PathBuf>,
    git_dirs: Vec<PathBuf>,
    ignored: HashSet<PathBuf>,
    truncated: bool,
}

impl RepoWatch {
    fn all_dirs(&self) -> Vec<PathBuf> {
        self.worktree_dirs
            .iter()
            .chain(self.ref_dirs.iter())
            .chain(self.git_dirs.iter())
            .cloned()
            .collect()
    }
}

#[derive(Debug, Serialize, Clone, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GitWatchInfo {
    pub watching: bool,
    pub repo: String,
    pub watched_dirs: u32,
    /// The directory budget ran out: changes in deeper directories are missed
    /// and consumers should also refresh on focus.
    pub truncated: bool,
    pub reason: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ChangedPayload {
    repo: String,
    kinds: Vec<&'static str>,
}

pub(crate) fn matching_kinds<'a>(
    source_repo: &str,
    kinds: &'a [&'static str],
    subscribed_repo: &str,
    filter: Option<&'a [&'a str]>,
) -> impl Iterator<Item = &'static str> + 'a {
    let matches = source_repo == subscribed_repo;
    kinds
        .iter()
        .copied()
        .filter(move |kind| matches && filter.is_none_or(|allowed| allowed.contains(kind)))
}

enum Msg {
    Subscribe {
        repo: String,
        layout: Layout,
        reply: mpsc::Sender<GitWatchInfo>,
    },
    /// Fire and forget: the caller keeps the subscriber counts, so it never has
    /// to wait on (or guess from) the worker.
    Unsubscribe {
        repo: String,
    },
    Touched(Vec<String>),
    Shutdown,
}

/// The channel to the worker thread.
trait Link {
    /// `false` when the worker is gone.
    fn send(&self, msg: Msg) -> bool;
    /// Stops the worker and whatever feeds it.
    fn retire(self);
}

struct WorkerLink {
    tx: mpsc::Sender<Msg>,
    tap_id: u64,
    app: AppHandle,
}

impl Link for WorkerLink {
    fn send(&self, msg: Msg) -> bool {
        self.tx.send(msg).is_ok()
    }

    fn retire(self) {
        self.app.state::<FsWatchState>().remove_tap(self.tap_id);
        let _ = self.tx.send(Msg::Shutdown);
    }
}

/// Subscriber counts and the worker, kept together under one lock. Counting
/// and messaging happen in the same critical section, so a subscriber can never
/// be told to a worker that a concurrent release is shutting down, and a worker
/// is shut down only when the counts say nobody is left, never because it was
/// slow to answer.
struct Inner<L: Link> {
    link: Option<L>,
    counts: HashMap<String, usize>,
}

impl<L: Link> Default for Inner<L> {
    fn default() -> Self {
        Self {
            link: None,
            counts: HashMap::new(),
        }
    }
}

impl<L: Link> Inner<L> {
    /// Counts a subscriber and queues its subscription; the answer arrives on
    /// the returned channel.
    fn attach(
        &mut self,
        key: String,
        layout: Layout,
        start: impl FnOnce() -> Result<L>,
    ) -> Result<mpsc::Receiver<GitWatchInfo>> {
        if self.link.is_none() {
            self.link = Some(start()?);
        }
        let (reply, answer) = mpsc::channel();
        let sent = self.link.as_ref().is_some_and(|link| {
            link.send(Msg::Subscribe {
                repo: key.clone(),
                layout,
                reply,
            })
        });
        if !sent {
            // The worker died: forget it and every count that depended on it.
            if let Some(dead) = self.link.take() {
                dead.retire();
            }
            self.counts.clear();
            return Err(GitError::command("git watch", "the watcher stopped"));
        }
        *self.counts.entry(key).or_insert(0) += 1;
        Ok(answer)
    }

    /// Forgets a subscriber the worker refused. The worker holds nothing for
    /// it, so nothing is sent: an `Unsubscribe` could cancel a different
    /// subscription of the same key that the worker did accept.
    fn forget(&mut self, key: &str) {
        let Some(count) = self.counts.get_mut(key) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.counts.remove(key);
        }
        if self.counts.is_empty() {
            if let Some(link) = self.link.take() {
                link.retire();
            }
        }
    }

    /// Drops one subscriber of `key`. A key nobody holds is ignored.
    fn release(&mut self, key: &str) {
        let Some(count) = self.counts.get_mut(key) else {
            return;
        };
        *count -= 1;
        if *count == 0 {
            self.counts.remove(key);
        }
        if let Some(link) = &self.link {
            let _ = link.send(Msg::Unsubscribe {
                repo: key.to_string(),
            });
        }
        if self.counts.is_empty() {
            if let Some(link) = self.link.take() {
                link.retire();
            }
        }
    }
}

/// A server push classified against subscribed repositories: emits
/// `tyller:git-changed` for each affected repo. No-op without state (wiring
/// request: I registers `RemoteGitWatches`).
pub fn remote_changed(app: &AppHandle, host: &SshHost, paths: &[String]) {
    let Some(remote) = app.try_state::<RemoteGitWatches>() else {
        return;
    };
    for (repo, kinds) in remote.changed(host, paths) {
        let _ = app.emit(EVENT, ChangedPayload { repo, kinds });
    }
}

#[derive(Default)]
pub struct GitWatchState {
    inner: Mutex<Inner<WorkerLink>>,
}

mod engine;
#[cfg(test)]
use engine::Engine;
#[cfg(test)]
use engine::Host;
use engine::run_worker;

fn layout_for(repo: &crate::modules::git::utils::ResolvedGitDirectory) -> Result<Layout> {
    let git = git_dir(repo)?;
    let common = common_dir(repo)?;
    let canon = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
    Ok(Layout {
        root: to_canon(&repo.local_path),
        git_dir: to_canon(canon(git)),
        common_dir: to_canon(canon(common)),
    })
}

/// `git_watch` on a server: the repository's folders join the host's remote
/// watch (sent to the agent, and again after a reconnect).
pub(crate) fn remote_subscribe_in(
    git: &RemoteGitWatches,
    watches: &crate::modules::remote::watch::RemoteWatches,
    host: &SshHost,
    repo: &ResolvedGitDirectory,
) -> GitWatchInfo {
    let root = repo.git_path.trim_end_matches('/').to_string();
    let mut truncated = false;
    let (key, first) = git.subscribe(host, &root, || {
        let lines = |args: &[&str]| -> Vec<String> {
            run(repo, os_args(args))
                .ok()
                .filter(|output| output.exit_code == Some(0))
                .map(|output| {
                    output
                        .stdout
                        .split(|byte| *byte == 0 || *byte == b'\n')
                        .filter(|name| !name.is_empty())
                        .filter_map(|name| std::str::from_utf8(name).ok())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        let git_dir = format!("{root}/.git");
        let tracked = lines(&["ls-tree", "-r", "-d", "-z", "--name-only", "HEAD"]);
        truncated = tracked.len() > REMOTE_DIR_BUDGET;
        let mut dirs = vec![
            root.clone(),
            git_dir.clone(),
            format!("{git_dir}/refs/heads"),
        ];
        dirs.extend(
            tracked
                .into_iter()
                .take(REMOTE_DIR_BUDGET)
                .map(|name| format!("{root}/{name}")),
        );
        let mut files = vec![
            format!("{git_dir}/HEAD"),
            format!("{git_dir}/index"),
            format!("{git_dir}/packed-refs"),
        ];
        files.extend(
            lines(&[
                "for-each-ref",
                "--format=%(refname)",
                "refs/heads",
                "refs/remotes",
            ])
            .into_iter()
            .take(REMOTE_DIR_BUDGET)
            .map(|name| format!("{git_dir}/{name}")),
        );
        Watched { dirs, files }
    });
    let watched_dirs = match &first {
        Some(paths) => {
            remote_rewatch_in(watches, host, paths, true);
            paths.dirs.len() as u32
        }
        None => 0,
    };
    GitWatchInfo {
        watching: true,
        repo: key,
        watched_dirs,
        truncated,
        reason: None,
    }
}

#[allow(dead_code)]
fn remote_rewatch(app: &AppHandle, host: &SshHost, paths: &Watched, add: bool) {
    remote_rewatch_in(
        &app.state::<crate::modules::remote::watch::RemoteWatches>(),
        host,
        paths,
        add,
    );
}

pub(crate) fn remote_rewatch_in(
    watches: &crate::modules::remote::watch::RemoteWatches,
    host: &SshHost,
    paths: &Watched,
    add: bool,
) {
    use crate::modules::remote::watch::push;
    let set = if add {
        watches.add(host, &paths.dirs, &paths.files)
    } else {
        watches.remove(host, &paths.dirs, &paths.files)
    };
    let Some(set) = set else { return };
    let ws = crate::modules::remote::registry::global().and_then(|r| r.workspace(host));
    if let Err(error) = push(ws, set) {
        log::warn!("watching git on {}: {error}", host.as_str());
    }
}

impl GitWatchState {
    fn start_worker(app: &AppHandle) -> Result<WorkerLink> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let tap_tx = Mutex::new(tx.clone());
        let tap_id = app
            .state::<FsWatchState>()
            .add_tap(Arc::new(move |dirs: &[String]| {
                if let Ok(tx) = tap_tx.lock() {
                    let _ = tx.send(Msg::Touched(dirs.to_vec()));
                }
            }));
        let worker_app = app.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("tyller-git-watch".into())
            .stack_size(512 * 1024)
            .spawn(move || run_worker(worker_app, rx))
        {
            app.state::<FsWatchState>().remove_tap(tap_id);
            return Err(GitError::Io(e));
        }
        Ok(WorkerLink {
            tx,
            tap_id,
            app: app.clone(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner<WorkerLink>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn subscribe(
        &self,
        app: &AppHandle,
        registry: &WorkspaceRegistry,
        repo_root: &str,
        workspace: &WorkspaceEnv,
    ) -> Result<GitWatchInfo> {
        let repo = open_worktree(registry, repo_root, workspace)?;
        let key = repo.git_path.clone();
        if let WorkspaceEnv::Ssh { host } = workspace {
            let (Some(git), Some(watches)) = (
                app.try_state::<RemoteGitWatches>(),
                app.try_state::<crate::modules::remote::watch::RemoteWatches>(),
            ) else {
                return Ok(GitWatchInfo {
                    watching: false,
                    repo: key,
                    watched_dirs: 0,
                    truncated: false,
                    reason: Some("remote-watch-unavailable".into()),
                });
            };
            let mut info = remote_subscribe_in(&git, &watches, host, &repo);
            // shortcut: no push from a server reaches the app yet, so views also
            // refresh on focus; drop this when `remote::watch::resume` is wired.
            info.truncated = true;
            return Ok(info);
        }
        if workspace.is_wsl() {
            return Ok(GitWatchInfo {
                watching: false,
                repo: key,
                watched_dirs: 0,
                truncated: false,
                reason: Some("wsl-unsupported".into()),
            });
        }
        let layout = layout_for(&repo)?;
        let answer = self
            .lock()
            .attach(key.clone(), layout, || Self::start_worker(app))?;
        // Waited for outside the lock, so a slow registration blocks nobody.
        match answer.recv_timeout(SUBSCRIBE_TIMEOUT) {
            Ok(info) if info.watching => Ok(info),
            Ok(refused) => {
                self.lock().forget(&key);
                Ok(refused)
            }
            Err(_) => {
                // The subscription is still queued; releasing queues its undo
                // right behind it.
                self.lock().release(&key);
                Err(GitError::command("git watch", "the watcher did not answer"))
            }
        }
    }

    /// Releases one subscription by the `repo` key `subscribe` returned. It
    /// touches no repository, so it works after the worktree is gone.
    pub fn unsubscribe(&self, key: &str) {
        self.lock().release(key);
    }
}

#[cfg(test)]
#[path = "tests/watch.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/scm_watch.rs"]
mod scm_tests;
