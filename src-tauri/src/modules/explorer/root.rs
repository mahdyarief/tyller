use super::*;
use crate::modules::fs::mutate::{resolve_authorized_root, resolve_authorized_root_path};
use crate::modules::workspace::backend_for;

/// The authorized folder every path of the explorer root must stay in.
pub(super) fn canonical_root(
    display: &str,
    workspace: &WorkspaceEnv,
    registry: &WorkspaceRegistry,
) -> Result<PathBuf, String> {
    let ws = backend_for(workspace);
    let canonical = if workspace.is_ssh() {
        PathBuf::from(resolve_authorized_root(&*ws, display, registry)?)
    } else {
        resolve_authorized_root_path(display, workspace, registry)?
    };
    let meta = ws.metadata(display).map_err(|e| e.to_string())?;
    if meta.kind != tyller_workspace_core::workspace::EntryKind::Dir {
        return Err("explorer root must be a directory".into());
    }
    Ok(canonical)
}

impl Root {
    pub(super) fn new(
        id: String,
        owner: String,
        display: String,
        canonical: PathBuf,
        workspace: WorkspaceEnv,
        tree: Explorer,
    ) -> Self {
        Self {
            id,
            owner,
            display,
            canonical,
            workspace,
            demand: AtomicUsize::new(0),
            pending: Mutex::new(Pending::default()),
            session: Mutex::new(Session {
                tree,
                armed: BTreeMap::new(),
                active: false,
                repo: None,
                tried_repo: false,
            }),
        }
    }

    pub(super) fn topic(&self) -> String {
        format!("explorer:{}", self.id)
    }
    pub(super) fn meta_topic(&self) -> String {
        format!("explorer:{}:meta", self.id)
    }

    pub(super) fn queue(self: &Arc<Self>, app: &AppHandle, update: impl FnOnce(&mut Pending)) {
        let mut pending = lock(&self.pending);
        update(&mut pending);
        if pending.running {
            return;
        }
        pending.running = true;
        let root = self.clone();
        let app = app.clone();
        std::mem::drop(tauri::async_runtime::spawn_blocking(move || {
            root.drain(&app)
        }));
    }

    fn drain(&self, app: &AppHandle) {
        loop {
            let (resync, refresh_git, touched, ignore_rules, git) = {
                let mut pending = lock(&self.pending);
                if !pending.resync
                    && !pending.repo_sync
                    && pending.touched.is_empty()
                    && pending.ignore_rules.is_empty()
                    && pending.git.is_empty()
                {
                    pending.running = false;
                    return;
                }
                pending.repo_sync = false;
                (
                    std::mem::take(&mut pending.resync),
                    std::mem::take(&mut pending.refresh_git),
                    std::mem::take(&mut pending.touched),
                    std::mem::take(&mut pending.ignore_rules),
                    std::mem::take(&mut pending.git),
                )
            };
            let mut session = lock(&self.session);
            let active = self.demand.load(Acquire) > 0;
            let mut delta = Entities::default();
            let before = session.tree.meta.clone();
            if !active {
                session.active = false;
                self.sync_watches(app, &mut session);
                drop(session);
                self.sync_repo(app, false);
                continue;
            }
            if resync || !session.active {
                session.active = true;
                self.sync_watches(app, &mut session);
                let dirs = session
                    .tree
                    .loaded_dirs()
                    .chain(session.tree.watched_dirs())
                    .map(str::to_owned)
                    .collect();
                self.refresh_dirs(app, &mut session, dirs, &mut delta);
            } else {
                let mut dirs: BTreeSet<_> = session
                    .armed
                    .iter()
                    .filter(|(_, path)| touched.contains(&to_canon(path)))
                    .map(|(raw, _)| raw.clone())
                    .collect();
                if session.tree.meta.preferences.git_decorations && !ignore_rules.is_empty() {
                    dirs.extend(session.tree.loaded_dirs().filter_map(|dir| {
                        let canonical =
                            session.armed.get(dir).cloned().or_else(|| {
                                resolve_path(dir, &self.workspace).canonicalize().ok()
                            })?;
                        ignore_affects(&to_canon(canonical), &ignore_rules).then(|| dir.to_owned())
                    }));
                }
                self.refresh_dirs(app, &mut session, dirs, &mut delta);
            }
            if resync || touched.contains(&to_canon(&self.canonical)) {
                let present = self.canonical.join(".git").exists();
                if let Some(repo) = session.note_repository(present, &mut delta) {
                    super::super::scm::unsubscribe_decorations(app, &repo, &self.owner);
                }
            }
            let mut git = git;
            if let Some(status) = session.repo.as_ref().and_then(|repo| git.remove(repo)) {
                session.tree.set_git(status, &mut delta);
            }
            self.publish(app, &session, delta, session.tree.meta != before);
            drop(session);
            self.sync_repo(app, refresh_git);
        }
    }

    pub(super) fn publish(&self, app: &AppHandle, session: &Session, delta: Entities, meta: bool) {
        let state = app.state::<ExplorerState>();
        let registry = lock(&state.registry);
        // An in-flight load of an evicted root may finish after another window
        // opens the same ID. It cannot publish into that registration.
        if !registry
            .roots
            .get(&self.id)
            .is_some_and(|item| std::ptr::eq(Arc::as_ptr(&item.root), self))
        {
            return;
        }
        let stream = app.state::<StateStream>();
        let entries = (!delta.upsert.is_empty() || !delta.remove.is_empty())
            .then(|| (self.topic(), Change::Entities(delta)));
        let meta = meta.then(|| {
            (
                self.meta_topic(),
                Change::Replace(
                    serde_json::to_value(&session.tree.meta).expect("Explorer meta serializes"),
                ),
            )
        });
        send(&stream, registry, entries.into_iter().chain(meta));
    }

    fn sync_repo(&self, app: &AppHandle, refresh_git: bool) {
        let mut session = lock(&self.session);
        if !self.needs_git(&session) {
            session.tried_repo = false;
            if let Some(repo) = session.repo.take() {
                drop(session);
                super::super::scm::unsubscribe_decorations(app, &repo, &self.owner);
            }
            return;
        }
        if session.tried_repo {
            if refresh_git {
                if let Some(repo) = session.repo.clone() {
                    drop(session);
                    super::super::scm::refresh_decorations(app, &repo, &self.owner);
                    return;
                }
                session.tried_repo = false;
            } else {
                return;
            }
        }
        session.tried_repo = true;
        drop(session);
        let repo = super::super::scm::subscribe_decorations(
            app,
            &self.display,
            &self.workspace,
            &self.owner,
        )
        .unwrap_or_else(|error| {
            log::debug!("explorer git discovery failed: {error}");
            None
        });
        let mut session = lock(&self.session);
        let needed = self.needs_git(&session);
        if let Some(repo) = session.finish_repo_discovery(needed, repo) {
            drop(session);
            super::super::scm::unsubscribe_decorations(app, &repo, &self.owner);
        }
    }

    fn needs_git(&self, session: &Session) -> bool {
        self.demand.load(Acquire) > 0
            && session.active
            && session.tree.meta.preferences.git_decorations
    }

    pub(super) fn sync_watches(&self, app: &AppHandle, session: &mut Session) {
        let desired = if session.active {
            session
                .tree
                .watched_dirs()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        } else {
            BTreeSet::new()
        };
        let mut removed = Vec::new();
        session.armed.retain(|path, canonical| {
            if desired.contains(path) {
                return true;
            }
            removed.push(canonical.clone());
            false
        });
        let watcher = app.state::<FsWatchState>();
        watcher.unwatch_dirs(app, &removed);
        let registry = app.state::<WorkspaceRegistry>();
        let additions = desired
            .into_iter()
            .filter(|path| !session.armed.contains_key(path))
            .filter_map(|path| {
                let canonical =
                    prepare_dirs(&registry, &self.workspace, vec![path.clone()]).pop()?;
                canonical
                    .starts_with(&self.canonical)
                    .then_some((path, canonical))
            })
            .collect::<Vec<_>>();
        if watcher
            .watch_dirs(
                app,
                additions
                    .iter()
                    .map(|(_, canonical)| canonical.clone())
                    .collect(),
            )
            .is_ok()
        {
            session.armed.extend(additions);
        }
    }

    pub(super) fn refresh_dirs(
        &self,
        app: &AppHandle,
        session: &mut Session,
        dirs: BTreeSet<String>,
        delta: &mut Entities,
    ) {
        let preferences = session.tree.meta.preferences;
        for dir in dirs {
            if !session.tree.is_directory(&dir) {
                continue;
            }
            let listing = self
                .authorize_dir(&app.state::<WorkspaceRegistry>(), &dir)
                .and_then(|canonical| {
                    fs::tree::read_dir_unsorted(
                        &canonical,
                        preferences.show_hidden,
                        preferences.git_decorations,
                    )
                })
                .map(|entries| {
                    entries
                        .into_iter()
                        .map(|entry| model::Entry {
                            name: entry.name,
                            kind: entry.kind,
                            gitignored: entry.gitignored,
                            size: entry.size,
                            mtime: entry.mtime,
                        })
                        .collect()
                });
            session.tree.reconcile(&dir, listing, delta);
        }
        self.sync_watches(app, session);
    }

    pub(super) fn authorize_dir(
        &self,
        registry: &WorkspaceRegistry,
        dir: &str,
    ) -> Result<PathBuf, String> {
        let canonical = std::fs::canonicalize(resolve_path(dir, &self.workspace))
            .map_err(|error| error.to_string())?;
        if canonical.starts_with(&self.canonical) && registry.is_authorized(&canonical) {
            Ok(canonical)
        } else {
            Err("directory is outside the authorized explorer root".into())
        }
    }

    pub(super) fn refresh_paths(&self, app: &AppHandle, dirs: impl IntoIterator<Item = String>) {
        self.refresh_with(app, |_| dirs.into_iter().collect());
    }

    pub(super) fn refresh_with(
        &self,
        app: &AppHandle,
        targets: impl FnOnce(&Explorer) -> BTreeSet<String>,
    ) {
        let mut session = lock(&self.session);
        if !session.active {
            return;
        }
        let dirs = targets(&session.tree);
        let before = session.tree.meta.clone();
        let mut delta = Entities::default();
        self.refresh_dirs(app, &mut session, dirs, &mut delta);
        self.publish(app, &session, delta, session.tree.meta != before);
    }

    pub(super) fn set_preferences(
        self: &Arc<Self>,
        app: &AppHandle,
        preferences: model::Preferences,
    ) {
        let mut session = lock(&self.session);
        let mut delta = Entities::default();
        let refresh_git =
            preferences.git_decorations && !session.tree.meta.preferences.git_decorations;
        if !session.tree.set_preferences(preferences, &mut delta) {
            return;
        }
        if session.active {
            let dirs = session.tree.loaded_dirs().map(str::to_owned).collect();
            self.refresh_dirs(app, &mut session, dirs, &mut delta);
        }
        self.publish(app, &session, delta, true);
        self.queue(app, |pending| {
            pending.repo_sync = true;
            pending.refresh_git |= refresh_git;
        });
    }

    pub(super) fn parent(&self, path: &str) -> String {
        model::parent_dir(
            path,
            cfg!(windows) && !self.workspace.is_wsl(),
            &self.display,
        )
        .to_owned()
    }
}
