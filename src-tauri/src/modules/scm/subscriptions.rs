use super::*;

pub(super) fn mark_registered(
    app: &AppHandle,
    repo: &Arc<Repository>,
    window: &str,
    decorations: bool,
) {
    if decorations {
        change_interest(app, repo.clone(), window, true, true);
    } else {
        let mut live = lock(&repo.live);
        live.touched = Some(Instant::now());
        live.windows.insert(window.into());
    }
}

pub fn set_subscribed(app: &AppHandle, topic: &str, label: &str, subscribed: bool) -> bool {
    let state = app.state::<ScmState>();
    let inner = lock(&state.inner);
    let Some(repo) = find_topic(topic).and_then(|id| inner.repos.get(id)) else {
        return false;
    };
    if !lock(&repo.live).windows.contains(label) {
        return false;
    }
    change_interest(app, repo.clone(), label, false, subscribed);
    true
}

pub fn close_window(app: &AppHandle, label: &str) {
    let state = app.state::<ScmState>();
    let mut inner = lock(&state.inner);
    inner.targets.remove(label);
    for repo in inner.repos.values() {
        let mut live = lock(&repo.live);
        live.windows.remove(label);
        live.queue.cancel_focus(label);
    }
}

pub fn subscribe_decorations(
    app: &AppHandle,
    cwd: &str,
    workspace: &WorkspaceEnv,
    owner: &str,
) -> Result<Option<String>, String> {
    let registry = app.state::<WorkspaceRegistry>();
    let Some(info) = operations::resolve_repo(&registry, cwd, workspace).map_err(String::from)?
    else {
        return Ok(None);
    };
    let repo = app
        .state::<ScmState>()
        .register(app, info, workspace.clone(), owner, true)?;
    Ok(Some(repo.topics.repo_id.clone()))
}

pub(in crate::modules) fn refresh_decorations(app: &AppHandle, repo_id: &str, owner: &str) {
    if let Some(repo) = app.state::<ScmState>().get(repo_id) {
        let mut live = lock(&repo.live);
        if live.decorations.contains_key(owner) {
            live.request_decorations(repo.opened.elapsed(), true);
            repo.ready.notify_one();
        }
    }
}

pub fn unsubscribe_decorations(app: &AppHandle, repo_id: &str, owner: &str) {
    let state = app.state::<ScmState>();
    let inner = lock(&state.inner);
    if let Some(repo) = inner.repos.get(repo_id) {
        change_interest(app, repo.clone(), owner, true, false);
    }
}

fn change_interest(
    app: &AppHandle,
    repo: Arc<Repository>,
    label: &str,
    decorations: bool,
    subscribe: bool,
) {
    let mut live = lock(&repo.live);
    live.touched = Some(Instant::now());
    let was_active = live.active();
    let windows = if decorations {
        &mut live.decorations
    } else {
        &mut live.topics
    };
    if subscribe {
        *windows.entry(label.into()).or_default() += 1;
    } else if let Some(count) = windows.get_mut(label) {
        *count -= 1;
        if *count == 0 {
            windows.remove(label);
        }
    }
    if !live.active_in(label) {
        live.queue.cancel_focus(label);
    }
    let active = live.active();
    if was_active != active {
        live.generation += 1;
    }
    if was_active && !active {
        app.state::<ScmState>()
            .active_repos
            .fetch_sub(1, Ordering::Relaxed);
        live.queue.cancel_pending();
        let mut summary = live
            .model
            .summary
            .take()
            .expect("opened SCM repository has a summary");
        summary.is_loading = true;
        summary.changed_count = 0;
        summary.staged_count = 0;
        summary.unstaged_count = 0;
        live.model = ScmModel::opened(summary);
        let stream = app.state::<StateStream>();
        publish_summary(&stream, &repo.topics, &live.model);
        stream.remove_topic(&repo.topics.files_topic);
        live.running = false;
        live.watch_attempts = 0;
        live.watch_due = Duration::ZERO;
        if let Some(key) = live.watch_key.take() {
            app.state::<GitWatchState>().unsubscribe(&key);
        }
    }
    if active && !was_active {
        app.state::<ScmState>()
            .active_repos
            .fetch_add(1, Ordering::Relaxed);
        app.state::<StateStream>().publish(
            &repo.topics.files_topic,
            Change::Entities(Default::default()),
        );
    }
    if decorations && subscribe {
        live.request_decorations(repo.opened.elapsed(), false);
    } else if active && !was_active {
        live.queue
            .request(repo.opened.elapsed(), RefreshMode::Local, false);
    }
    let start = active && !live.running;
    live.running |= start;
    let generation = live.generation;
    drop(live);
    if start {
        tauri::async_runtime::spawn(run(app.clone(), repo, generation));
    } else {
        repo.ready.notify_one();
    }
}
