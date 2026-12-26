use super::leaf::record_leaf_session;
use super::*;

pub fn update_window<T>(
    app: &AppHandle,
    label: &str,
    action: impl FnOnce(&mut WindowAgents) -> (Update, T),
) -> T {
    let service = app.state::<AgentService>();
    let mut registry = service.lock();
    let now = now_ms();
    registry.notifications.get_or_insert_with(Default::default);
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    let notifications = notifications.as_mut().unwrap();
    let owner = windows.entry(label.to_owned()).or_default();
    let (mut update, result) = action(&mut owner.agents);
    name_custom(app, &mut update);
    let effect = owner.route(notifications, &mut update, now, || {
        agent_notification::settings(app)
    });
    publish(
        &app.state::<StateStream>(),
        label,
        owner,
        notifications,
        update,
    );
    if effect.is_some() {
        registry.bell_changed(app, Some(label));
        save_bell_soon(app);
    }
    drop(registry);
    if let Some(effect) = effect {
        agent_notification::deliver(app, label, effect);
    }
    result
}

pub(in crate::modules) fn pty_opened(
    app: &AppHandle,
    id: u32,
    owner: &str,
    leaf: Option<u32>,
    tab: Option<u32>,
) {
    update_window(app, owner, |model| (model.open(id, leaf, tab), ()));
}

fn update_pty(app: &AppHandle, id: u32, apply: impl FnOnce(&mut WindowAgents, u64) -> Update) {
    let service = app.state::<AgentService>();
    let mut registry = service.lock();
    let now = now_ms();
    registry.notifications.get_or_insert_with(Default::default);
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    let notifications = notifications.as_mut().unwrap();
    let Some((label, owner)) = windows.iter_mut().find(|(_, owner)| owner.agents.owns(id)) else {
        return;
    };
    let mut update = apply(&mut owner.agents, now);
    app.state::<super::super::turns::Turns>()
        .pane(app, id, owner.agents.agent(id));
    name_custom(app, &mut update);
    let schedule_expiry = update.schedule_expiry;
    let answered = owner
        .agents
        .agent(id)
        .filter(|agent| agent.state == AgentState::Working)
        .and_then(|agent| agent.pane_id)
        .is_some_and(|leaf| notifications.answered(leaf));
    update.summary_changed |= answered;
    let effect = owner.route(notifications, &mut update, now, || {
        agent_notification::settings(app)
    });
    publish(
        &app.state::<StateStream>(),
        label,
        owner,
        notifications,
        update,
    );
    let label = label.clone();
    if answered || effect.is_some() {
        registry.bell_changed(app, Some(&label));
        save_bell_soon(app);
    }
    let start_timer = schedule_expiry && !registry.expiry_running;
    if start_timer {
        registry.expiry_running = true;
    }
    drop(registry);
    if start_timer {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { expire_finished(app).await });
    }
    if let Some(effect) = effect {
        agent_notification::deliver(app, &label, effect);
    }
}

async fn expire_finished(app: AppHandle) {
    let service = app.state::<AgentService>();
    loop {
        let delay = {
            let mut registry = service.lock();
            let now = elapsed_ms();
            let mut next: Option<u64> = None;
            let Registry {
                windows,
                notifications,
                ..
            } = &mut *registry;
            let notifications = notifications.as_ref().unwrap();
            for (label, owner) in windows {
                let update = owner.agents.expire(now);
                publish(
                    &app.state::<StateStream>(),
                    label,
                    owner,
                    notifications,
                    update,
                );
                if let Some(deadline) = owner.agents.next_expiry() {
                    next = Some(next.map_or(deadline, |at| at.min(deadline)));
                }
            }
            let Some(deadline) = next else {
                registry.expiry_running = false;
                return;
            };
            Duration::from_millis(deadline.saturating_sub(now).min(6_000))
        };
        tokio::time::sleep(delay).await;
    }
}

pub(in crate::modules) fn pty_closed(app: &AppHandle, id: u32) {
    update_pty(app, id, |model, _| model.close(id));
    // Also when its window went first and nobody owns the terminal any more.
    app.state::<super::super::turns::Turns>()
        .pane(app, id, None);
}

pub(in crate::modules) fn signal(
    app: &AppHandle,
    id: u32,
    kind: SignalKind,
    agent: Option<&str>,
    link: &super::super::pty::agent_detect::AgentLink,
) {
    update_pty(app, id, |model, at| {
        // The other thread was faster: an exit of a replaced agent, or a start
        // found in the foreground after that command ended.
        if kind == SignalKind::Exited && link.is_armed()
            || kind == SignalKind::Started && !link.is_armed()
        {
            return Update::default();
        }
        model.apply(
            id,
            ModelEvent::Signal {
                id,
                kind,
                agent,
                at,
            },
            elapsed_ms(),
        )
    });
}

pub(in crate::modules) fn hook(
    app: &AppHandle,
    event: &AgentEvent,
    link: &super::super::pty::agent_detect::AgentLink,
    run: Option<u64>,
) {
    // Bind the authenticated hook to the live pane/instance before trusting
    // its session id: a stale generation (replay, renderer rebuild, a dead
    // run) must never overwrite the leaf's resumable identity.
    let bound = run.is_some_and(|run| link.is_current_run(run));
    if bound {
        record_leaf_session(app, event, None);
    }
    update_pty(app, event.pty_id, |model, _| {
        if !bound {
            return Update::default();
        }
        model.apply(event.pty_id, ModelEvent::Hook(event), elapsed_ms())
    });
}
