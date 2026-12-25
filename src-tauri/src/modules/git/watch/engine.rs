use super::*;

/// Everything the engine does to the outside world, so its logic runs under
/// test without an application.
pub(super) trait Host: Send + 'static {
    fn watch(&self, dirs: Vec<PathBuf>) -> std::result::Result<(), String>;
    fn unwatch(&self, dirs: &[PathBuf]);
    fn emit(&self, payload: ChangedPayload);
}

struct AppHost(AppHandle);

impl Host for AppHost {
    fn watch(&self, dirs: Vec<PathBuf>) -> std::result::Result<(), String> {
        self.0.state::<FsWatchState>().watch_dirs(&self.0, dirs)
    }

    fn unwatch(&self, dirs: &[PathBuf]) {
        self.0.state::<FsWatchState>().unwatch_dirs(&self.0, dirs);
    }

    fn emit(&self, payload: ChangedPayload) {
        super::super::super::scm::watched(&self.0, &payload.repo, &payload.kinds);
        let _ = self.0.emit(EVENT, payload);
    }
}

pub(super) struct Engine<H: Host> {
    pub(super) host: H,
    pub(super) repos: HashMap<String, RepoWatch>,
    /// Work counters (also what the tests assert on).
    pub(super) rescans: u32,
    pub(super) resyncs: u32,
}

impl<H: Host> Engine<H> {
    pub(super) fn subscribe(&mut self, repo: String, layout: Layout) -> GitWatchInfo {
        if let Some(existing) = self.repos.get_mut(&repo) {
            existing.subscribers += 1;
            return info_of(&repo, existing);
        }
        let (worktree, truncated) =
            collect_worktree_dirs(Path::new(&layout.root), MAX_WORKTREE_DIRS);
        let ref_dirs: BTreeSet<PathBuf> =
            collect_ref_dirs(Path::new(&layout.common_dir), MAX_REF_DIRS)
                .into_iter()
                .collect();
        let mut git_dirs = vec![PathBuf::from(&layout.git_dir)];
        if layout.common_dir != layout.git_dir {
            git_dirs.push(PathBuf::from(&layout.common_dir));
        }
        let watch = RepoWatch {
            stamps: Stamps::read(&layout),
            layout,
            subscribers: 1,
            worktree_dirs: worktree.into_iter().collect(),
            ref_dirs,
            git_dirs,
            ignored: HashSet::new(),
            truncated,
        };
        let outcome = self.host.watch(watch.all_dirs());
        let mut info = info_of(&repo, &watch);
        if let Err(reason) = outcome {
            info.watching = false;
            info.reason = Some(reason);
            return info;
        }
        self.repos.insert(repo, watch);
        info
    }

    pub(super) fn unsubscribe(&mut self, repo: &str) -> usize {
        if let Some(watch) = self.repos.get_mut(repo) {
            watch.subscribers = watch.subscribers.saturating_sub(1);
            if watch.subscribers == 0 {
                if let Some(watch) = self.repos.remove(repo) {
                    self.host.unwatch(&watch.all_dirs());
                }
            }
        }
        self.repos.len()
    }

    /// Registered directories at or below `prefix`, found by ordering alone.
    fn subtree(dirs: &BTreeSet<PathBuf>, prefix: &Path) -> Vec<PathBuf> {
        dirs.range(prefix.to_path_buf()..)
            .take_while(|d| d.starts_with(prefix))
            .cloned()
            .collect()
    }

    /// Rebuilds the registered set from the tree in one walk: the answer to a
    /// burst too wide to look at directory by directory (a checkout, a
    /// `git clean`, a branch switch).
    fn resync(&mut self, repo: &str) {
        self.resyncs += 1;
        let Some(watch) = self.repos.get_mut(repo) else {
            return;
        };
        let (found, truncated) =
            collect_worktree_dirs(Path::new(&watch.layout.root), MAX_WORKTREE_DIRS);
        let now: BTreeSet<PathBuf> = found.into_iter().collect();
        let added: Vec<PathBuf> = now.difference(&watch.worktree_dirs).cloned().collect();
        let gone: Vec<PathBuf> = watch.worktree_dirs.difference(&now).cloned().collect();
        watch.worktree_dirs = now;
        watch.truncated = truncated;
        watch.ignored.clear();
        self.host.unwatch(&gone);
        if let Err(reason) = self.host.watch(added) {
            log::debug!("git watch: could not watch new directories: {reason}");
        }
    }

    /// Keeps the registered directories in step with the tree after `dir`
    /// changed: new non-ignored subdirectories are added, vanished ones
    /// dropped. Only `dir` and its registered children are looked at on disk;
    /// anything deeper is dealt with when its own parent reports, so one touch
    /// costs a number of stats bounded by the width of `dir`, not the size of
    /// the whole watched tree.
    fn rescan(&mut self, repo: &str, dir: &Path) {
        self.rescans += 1;
        let Some(watch) = self.repos.get_mut(repo) else {
            return;
        };
        let mut gone: Vec<PathBuf> = Vec::new();
        if !dir.is_dir() {
            gone = Self::subtree(&watch.worktree_dirs, dir);
        } else {
            let children: Vec<PathBuf> = Self::subtree(&watch.worktree_dirs, dir)
                .into_iter()
                .filter(|d| d.parent() == Some(dir))
                .collect();
            for child in children {
                if !child.is_dir() {
                    gone.extend(Self::subtree(&watch.worktree_dirs, &child));
                }
            }
        }
        for path in &gone {
            watch.worktree_dirs.remove(path);
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(read) = std::fs::read_dir(dir) {
            for entry in read.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|t| t.is_dir())
                    && entry.file_name() != ".git"
                    && !watch.worktree_dirs.contains(&path)
                    && !watch.ignored.contains(&path)
                {
                    candidates.push(path);
                }
            }
        }
        let mut added: Vec<PathBuf> = Vec::new();
        if !candidates.is_empty() {
            let mut shallow = walker(dir);
            shallow.max_depth(Some(1));
            let visible: HashSet<PathBuf> = shallow
                .build()
                .flatten()
                .filter(|e| e.file_type().is_some_and(|t| t.is_dir()))
                .map(|e| e.into_path())
                .collect();
            for candidate in candidates {
                if !visible.contains(&candidate) {
                    watch.ignored.insert(candidate);
                    continue;
                }
                let room = MAX_WORKTREE_DIRS.saturating_sub(watch.worktree_dirs.len());
                if room == 0 {
                    watch.truncated = true;
                    break;
                }
                let (found, cut) = collect_worktree_dirs(&candidate, room);
                watch.truncated |= cut;
                for path in found {
                    if watch.worktree_dirs.insert(path.clone()) {
                        added.push(path);
                    }
                }
            }
        }
        // A bounded ignored-set: forget it rather than grow without limit.
        if watch.ignored.len() > 4096 {
            watch.ignored.clear();
        }
        self.host.unwatch(&gone);
        if let Err(reason) = self.host.watch(added) {
            log::debug!("git watch: could not watch new directories: {reason}");
        }
    }

    fn rescan_refs(&mut self, repo: &str) {
        let Some(watch) = self.repos.get_mut(repo) else {
            return;
        };
        let now: BTreeSet<PathBuf> =
            collect_ref_dirs(Path::new(&watch.layout.common_dir), MAX_REF_DIRS)
                .into_iter()
                .collect();
        let added: Vec<PathBuf> = now.difference(&watch.ref_dirs).cloned().collect();
        let gone: Vec<PathBuf> = watch.ref_dirs.difference(&now).cloned().collect();
        watch.ref_dirs = now;
        self.host.unwatch(&gone);
        let _ = self.host.watch(added);
    }

    pub(super) fn flush(&mut self, touched: HashSet<String>) {
        let repos: Vec<String> = self.repos.keys().cloned().collect();
        for repo in repos {
            let mut kinds = Kinds::default();
            let mut check_git_files = false;
            let mut worktree_dirs: Vec<String> = Vec::new();
            let mut refs_touched = false;
            if let Some(watch) = self.repos.get(&repo) {
                for dir in &touched {
                    match classify(&watch.layout, dir) {
                        Some(DirKind::GitDir | DirKind::CommonDir) => check_git_files = true,
                        Some(DirKind::Refs) => {
                            refs_touched = true;
                            kinds.refs = true;
                        }
                        Some(DirKind::Worktree) => {
                            // The shared watcher also reports directories only
                            // the explorer watches (an ignored build tree, say):
                            // those are none of this repository's business.
                            if !watch.worktree_dirs.contains(Path::new(dir.as_str())) {
                                continue;
                            }
                            kinds.worktree = true;
                            worktree_dirs.push(dir.clone());
                        }
                        None => {}
                    }
                }
            }
            if check_git_files {
                if let Some(watch) = self.repos.get_mut(&repo) {
                    let now = Stamps::read(&watch.layout);
                    let moved = now.diff(&watch.stamps);
                    watch.stamps = now;
                    kinds.head |= moved.head;
                    kinds.index |= moved.index;
                    kinds.refs |= moved.refs;
                }
            }
            if refs_touched {
                self.rescan_refs(&repo);
            }
            if worktree_dirs.len() > MAX_RESCANS_PER_FLUSH {
                self.resync(&repo);
            } else {
                for dir in worktree_dirs {
                    self.rescan(&repo, Path::new(&dir));
                }
            }
            if !kinds.is_empty() {
                self.host.emit(ChangedPayload {
                    repo: repo.clone(),
                    kinds: kinds.names(),
                });
            }
        }
    }
}

fn info_of(repo: &str, watch: &RepoWatch) -> GitWatchInfo {
    GitWatchInfo {
        watching: true,
        repo: repo.to_string(),
        watched_dirs: watch.all_dirs().len() as u32,
        truncated: watch.truncated,
        reason: None,
    }
}

pub(super) fn run_worker(app: AppHandle, rx: mpsc::Receiver<Msg>) {
    let mut engine = Engine {
        host: AppHost(app),
        repos: HashMap::new(),
        rescans: 0,
        resyncs: 0,
    };
    let mut pending: HashSet<String> = HashSet::new();
    let mut window_start: Option<Instant> = None;
    loop {
        let timeout = match window_start {
            None => Duration::from_secs(3600),
            Some(start) => COALESCE.min(MAX_WINDOW.saturating_sub(start.elapsed())),
        };
        match rx.recv_timeout(timeout) {
            Ok(Msg::Subscribe {
                repo,
                layout,
                reply,
            }) => {
                let _ = reply.send(engine.subscribe(repo, layout));
            }
            Ok(Msg::Unsubscribe { repo }) => {
                engine.unsubscribe(&repo);
            }
            Ok(Msg::Touched(dirs)) => {
                window_start.get_or_insert_with(Instant::now);
                pending.extend(dirs);
                if window_start.is_some_and(|s| s.elapsed() >= MAX_WINDOW) {
                    engine.flush(std::mem::take(&mut pending));
                    window_start = None;
                }
            }
            Ok(Msg::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                let repos: Vec<String> = engine.repos.keys().cloned().collect();
                for repo in repos {
                    while engine.repos.contains_key(&repo) {
                        engine.unsubscribe(&repo);
                    }
                }
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                if !pending.is_empty() {
                    engine.flush(std::mem::take(&mut pending));
                }
                window_start = None;
            }
        }
    }
}
