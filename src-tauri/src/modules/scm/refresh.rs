use super::*;

pub(super) enum Work {
    Watch(u64),
    Status(u64, RefreshMode),
    Wait(Option<Duration>),
}

pub(super) fn next_work(repo: &Repository, generation: u64, now: Duration) -> Option<Work> {
    let mut live = lock(&repo.live);
    if live.generation != generation {
        return None;
    }
    if !live.active() {
        live.running = false;
        return None;
    }
    let watch_due = if repo.workspace.is_wsl() {
        None
    } else {
        live.watch_due()
    };
    if watch_due.is_some_and(|due| due <= now) {
        live.watch_attempts += 1;
        return Some(Work::Watch(generation));
    }
    if let Some(mode) = live.queue.take_due(now) {
        return Some(Work::Status(live.generation, mode));
    }
    Some(Work::Wait(
        live.queue
            .next_due()
            .into_iter()
            .chain(watch_due)
            .min()
            .map(|due| due.saturating_sub(now)),
    ))
}

pub(super) async fn run(app: AppHandle, repo: Arc<Repository>, generation: u64) {
    while let Some(work) = next_work(&repo, generation, repo.opened.elapsed()) {
        match work {
            Work::Watch(generation) => {
                let app = app.clone();
                let repo = repo.clone();
                let _ =
                    tauri::async_runtime::spawn_blocking(move || watch(&app, &repo, generation))
                        .await;
            }
            Work::Status(generation, mode) => {
                let task_app = app.clone();
                let task_repo = repo.clone();
                if let Err(error) = tauri::async_runtime::spawn_blocking(move || {
                    refresh(&task_app, &task_repo, generation, mode)
                })
                .await
                {
                    log::debug!("SCM refresh worker failed: {error}");
                    let mut live = lock(&repo.live);
                    if live.generation == generation {
                        live.queue.completed(repo.opened.elapsed());
                    }
                }
            }
            Work::Wait(Some(delay)) => {
                let _ = tokio::time::timeout(delay, repo.ready.notified()).await;
            }
            Work::Wait(None) => repo.ready.notified().await,
        }
    }
}

fn watch(app: &AppHandle, repo: &Repository, generation: u64) {
    if lock(&repo.live).generation != generation {
        return;
    }
    let state = app.state::<GitWatchState>();
    let registry = app.state::<WorkspaceRegistry>();
    let result = state.subscribe(app, &registry, &repo.topics.repo_root, &repo.workspace);
    let mut live = lock(&repo.live);
    match result {
        Ok(info) if info.watching => {
            if live.generation == generation {
                live.watch_key = Some(info.repo);
            } else {
                drop(live);
                state.unsubscribe(&info.repo);
            }
        }
        _ if live.generation == generation => live.retry_watch(repo.opened.elapsed()),
        _ => {}
    }
}

fn refresh(app: &AppHandle, repo: &Repository, generation: u64, mode: RefreshMode) {
    if lock(&repo.live).generation != generation {
        return;
    }
    let registry = app.state::<WorkspaceRegistry>();
    let root = &repo.topics.repo_root;
    let mut status = operations::status(&registry, root, &repo.workspace);
    if let Ok(snapshot) = &status {
        let mut admitted = false;
        let eligible = snapshot.upstream.is_some()
            && lock(&repo.live).can_fetch(generation, repo.opened.elapsed(), mode);
        let result = if eligible {
            operations::fetch_if(&registry, root, &repo.workspace, || {
                admitted = lock(&repo.live).claim_fetch(generation, repo.opened.elapsed(), mode);
                admitted
            })
        } else {
            Ok(())
        };
        if admitted || result.is_err() {
            let completed = Instant::now();
            let succeeded = result.is_ok();
            let mut live = lock(&repo.live);
            if admitted {
                live.fetching = false;
            }
            if live.generation != generation {
                return;
            }
            if succeeded {
                live.queue
                    .fetched(completed.saturating_duration_since(repo.opened));
            }
            live.record_remote(completed, result.map_err(Into::into));
            drop(live);
            if succeeded {
                status = operations::status(&registry, root, &repo.workspace);
            }
        }
    }

    let mut live = lock(&repo.live);
    if live.generation != generation {
        return;
    }
    live.queue.completed(repo.opened.elapsed());
    let mut summary = live
        .model
        .summary
        .clone()
        .expect("opened SCM repository has a summary");
    summary.is_loading = false;
    if let Some((_, result)) = &live.remote_result {
        summary.last_remote_error = result.as_ref().err().cloned();
    }
    let stream = app.state::<StateStream>();
    let add_decorations =
        match status {
            Ok(snapshot) => {
                let (changed, entities) = reconcile_status(&mut live.model, summary, snapshot);
                let files_changed = !entities.upsert.is_empty() || !entities.remove.is_empty();
                stream.publish_batch(
                    changed
                        .then(|| {
                            (
                                repo.topics.summary_topic.as_str(),
                                summary_change(&live.model),
                            )
                        })
                        .into_iter()
                        .chain(files_changed.then_some((
                            repo.topics.files_topic.as_str(),
                            Change::Entities(entities),
                        ))),
                );
                if changed {
                    stream.touch_remote_topic(&repo.topics.summary_topic);
                }
                if files_changed {
                    stream.touch_remote_topic(&repo.topics.files_topic);
                }
                let decorations_pending = std::mem::take(&mut live.decorations_pending);
                !live.decorations.is_empty() && (files_changed || decorations_pending)
            }
            Err(error) => {
                summary.local_error = Some(error.into());
                if live.model.summary.as_ref() != Some(&summary) {
                    live.model.summary = Some(summary);
                    publish_summary(&stream, &repo.topics, &live.model);
                    stream.touch_remote_topic(&repo.topics.summary_topic);
                }
                false
            }
        };
    if add_decorations {
        let files = live.model.files().clone();
        drop(live);
        super::super::explorer::update_git(
            app,
            &repo.topics.repo_id,
            root,
            &repo.workspace,
            &files,
        );
    }
}

pub(super) fn publish_summary(stream: &StateStream, topics: &ScmTopics, model: &ScmModel) {
    stream.publish(&topics.summary_topic, summary_change(model));
}

fn summary_change(model: &ScmModel) -> Change {
    Change::Replace(serde_json::to_value(&model.summary).expect("SCM summary encodes to JSON"))
}

pub(in crate::modules) fn reconcile_status(
    model: &mut ScmModel,
    previous: ScmSummary,
    snapshot: GitStatusSnapshot,
) -> (bool, Entities) {
    model.reconcile(
        ScmSummary {
            repo_root: snapshot.repo_root,
            branch: snapshot.branch,
            upstream: snapshot.upstream,
            ahead: snapshot.ahead,
            behind: snapshot.behind,
            is_detached: snapshot.is_detached,
            is_loading: false,
            truncated: snapshot.truncated,
            local_error: None,
            ..previous
        },
        snapshot.changed_files,
    )
}
