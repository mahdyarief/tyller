use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use specta::Type;
use tauri::{AppHandle, Manager, Webview};
use tyller_control_protocol::hook::{AgentEvent, AgentName};
use tyller_state::agents::policy::{
    display_agent, AgentNotification, AgentSource, NotificationEffect, NotificationFocus,
    NotificationSettings, NotificationState,
};
use tyller_state::agents::reducer::{AgentState, ModelEvent, SignalKind};
use tyller_state::agents::{Update, WindowAgents};
use tyller_state::settings_store::SettingsStore;
use tyller_state::Change;

use super::{agent_notification::{self, Panes}, agent_resume, state_stream::StateStream};

const ENTITIES: &str = "agents";
pub(super) const SUMMARY: &str = "agents:summary";
const AWAY_MS: u64 = 5 * 60 * 1_000;

#[derive(Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentFocus {
    window_focused: bool,
    visible_leaves: BTreeSet<u32>,
    focused_leaf: Option<u32>,
}

impl AgentFocus {
    fn notification(&self, source: AgentSource, leaf: u32) -> NotificationFocus {
        NotificationFocus {
            focused: self.window_focused,
            visible: match source {
                AgentSource::Terminal => self.visible_leaves.contains(&leaf),
            },
        }
    }
}

#[derive(Default)]
struct Owner {
    agents: WindowAgents,
    // The legacy UI owns delivery until the migrated shell starts reporting focus.
    focus: Option<AgentFocus>,
    away: Away,
}

#[derive(Default)]
struct Away {
    left_at: Option<u64>,
    returned_from: Option<u64>,
}

impl Away {
    fn focus(&mut self, focused: bool, now: u64) -> bool {
        let before = self.returned_from;
        if focused {
            if let Some(at) = self.left_at.take() {
                self.returned_from = (now.saturating_sub(at) >= AWAY_MS).then_some(at);
            }
        } else if self.left_at.is_none() {
            self.left_at = Some(now);
            self.returned_from = None;
        }
        self.returned_from != before
    }
}

#[derive(Default)]
struct Registry {
    windows: BTreeMap<String, Owner>,
    expiry_running: bool,
    notifications: Option<NotificationState>,
    bell_loaded: bool,
}

#[derive(Default)]
pub struct AgentService(Mutex<Registry>);

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

// The tab badge expires after elapsed time, independently of wall-clock corrections.
fn elapsed_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

impl AgentService {
    /// Only project status for PTYs already verified by the scoped snapshot.
    /// A Space's own window holds its agents, else "main", also while a browser shows it.
    pub(super) fn project_tabs<'a>(
        &self,
        tabs: impl Iterator<Item = &'a mut super::web_remote::tabs::RemoteTabEntry>,
    ) {
        use tyller_state::agents::Activity;
        let registry = self.lock();
        for entry in tabs {
            let tab = &mut entry.tab;
            let Some((owner, owned)) = registry.windows.values().find_map(|owner| {
                let owned: Vec<_> = tab.panes.iter().filter_map(|pane| {
                    pane.pty_id
                        .filter(|&id| owner.agents.owns_pane(id, pane.leaf_id, tab.id))
                        .map(|id| (id, pane.leaf_id))
                }).collect();
                (!owned.is_empty()).then_some((owner, owned))
            }) else {
                continue;
            };
            let ids: Vec<_> = owned.iter().map(|(id, _)| *id).collect();
            tab.agent = owner.agents.tab_activity(&ids).map(|(activity, name)| {
                let pane = owned.iter()
                    .find(|(id, _)| {
                        owner.agents.tab_activity(&[*id]).is_some_and(|single| {
                            single.0 == activity && single.1 == name
                        })
                    })
                    .map(|(_, leaf)| *leaf);
                let quiet_since = name
                    .filter(|_| activity == Activity::Idle)
                    .and_then(|name| owner.agents.quiet(&ids, name));
                super::web_remote::tabs::RemoteAgent {
                    quiet_since,
                    silent: name.is_some_and(|name| owner.agents.silent(&ids, name)),
                    kind: name.map(str::to_owned),
                    state: match activity {
                        Activity::Idle if quiet_since.is_some() => "quiet",
                        Activity::Idle => "idle",
                        Activity::Finished => "finished",
                        Activity::Working => "working",
                        Activity::Attention => "attention",
                    }.into(),
                    pane,
                }
            });
        }
    }

    /// Adds to each decision a browser gets the agent that asks, so its bell can
    /// leave a muted one out of the count.
    pub(super) fn name_deciders(&self, mut rows: serde_json::Value) -> serde_json::Value {
        let number = |value: &serde_json::Value| u32::try_from(value.as_u64()?).ok();
        let registry = self.lock();
        for row in rows.as_array_mut().into_iter().flatten() {
            let (Some(tab), Some(leaf)) = (number(&row["tabId"]), number(&row["leafId"])) else {
                continue;
            };
            let agent = registry.windows.values().find_map(|owner| {
                owner.agents.agent(owner.agents.pty_in(leaf, tab)?)
            });
            if let Some(agent) = agent {
                row["agent"] = agent.agent.as_str().into();
            }
        }
        rows
    }

    /// Adds to each listed terminal the agent in it, what is known about that
    /// agent, and when the terminal last printed. Never what it printed.
    pub(super) fn describe_terminals(
        &self,
        rows: &mut serde_json::Value,
        last_output: impl Fn(u32) -> Option<u64>,
    ) {
        let number = |value: &serde_json::Value| u32::try_from(value.as_u64()?).ok();
        let registry = self.lock();
        for row in rows.as_array_mut().into_iter().flatten() {
            let (Some(tab), Some(leaf)) = (number(&row["tabId"]), number(&row["paneId"])) else {
                continue;
            };
            let Some((agents, pty)) = registry
                .windows
                .values()
                .find_map(|owner| Some((&owner.agents, owner.agents.pty_in(leaf, tab)?)))
            else {
                continue;
            };
            if let Some((name, state)) = agents.describe(pty) {
                row["agent"] = serde_json::json!({ "name": name, "state": state });
            }
            if let Some(at) = last_output(pty) {
                row["lastOutputAt"] = at.into();
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn initialize(stream: &StateStream) {
    stream.publish_batch([
        (ENTITIES, Change::Entities(Default::default())),
        (
            SUMMARY,
            summary_change(&Owner::default(), &NotificationState::default()),
        ),
    ]);
}

fn summary_change(owner: &Owner, notifications: &NotificationState) -> Change {
    Change::Replace(serde_json::json!(owner.agents.summary(
        notifications,
        owner.away.returned_from,
        |_| true,
    )))
}

fn publish(
    stream: &StateStream,
    label: &str,
    owner: &Owner,
    notifications: &NotificationState,
    update: Update,
) {
    let changed = !update.entities.upsert.is_empty() || !update.entities.remove.is_empty();
    let entities = changed.then_some((ENTITIES, Change::Entities(update.entities)));
    let summary = (update.summary_changed && !label.starts_with("remote-"))
        .then(|| (SUMMARY, summary_change(owner, notifications)));
    if entities.is_some() || summary.is_some() {
        stream.publish_for(label, entities.into_iter().chain(summary));
        if changed {
            stream.touch_remote_topic(ENTITIES);
        }
    }
}

impl Registry {
    fn load_bell(&mut self, app: &AppHandle, panes: &Panes) {
        let Some(path) = agent_notification::path(app) else {
            return;
        };
        let mut saved = agent_notification::load(&path, now_ms(), panes).unwrap_or_else(|error| {
            log::warn!("Could not load agent notifications: {error}");
            Default::default()
        });
        if let Some(early) = self.notifications.take() {
            saved.adopt(early);
        }
        self.notifications = Some(saved);
        self.bell_loaded = true;
        self.bell_changed(app, None);
    }

    fn bell_changed(&self, app: &AppHandle, except: Option<&str>) {
        let Some(notifications) = &self.notifications else {
            return;
        };
        let stream = app.state::<StateStream>();
        for (label, owner) in &self.windows {
            if Some(label.as_str()) != except && !label.starts_with("remote-") {
                stream.publish_for(label, [(SUMMARY, summary_change(owner, notifications))]);
            }
        }
        stream.touch_remote_topic(SUMMARY);
    }
}

/// `None` until the workspace has booted. It has a lock of its own, so never
/// ask while the registry is locked.
fn durable_panes(app: &AppHandle) -> Option<Panes> {
    let (_, panes) = app
        .state::<super::workspace_state::WorkspaceService>()
        .pane_snapshot()
        .ok()?;
    Some(
        panes
            .into_iter()
            .map(|row| (row.pane.pane_id.as_str().to_owned(), (row.tab_id, row.leaf_id)))
            .collect(),
    )
}

/// The registry with the saved bell lines, once the workspace has booted.
fn lock_bell<'a>(app: &AppHandle, service: &'a AgentService) -> MutexGuard<'a, Registry> {
    let mut registry = service.lock();
    if !registry.bell_loaded {
        drop(registry);
        let panes = durable_panes(app);
        registry = service.lock();
        if let Some(panes) = panes.filter(|_| !registry.bell_loaded) {
            registry.load_bell(app, &panes);
        }
    }
    registry.notifications.get_or_insert_with(Default::default);
    registry
}

fn save_bell(app: &AppHandle) {
    let Some(panes) = durable_panes(app) else {
        return;
    };
    let service = app.state::<AgentService>();
    let mut registry = lock_bell(app, &service);
    if !registry.bell_loaded {
        return;
    }
    let Some(path) = agent_notification::path(app) else {
        return;
    };
    let bell = registry.notifications.as_mut().unwrap();
    bell.note_panes(&panes);
    if let Err(error) = agent_notification::save(&path, bell) {
        log::warn!("Could not save agent notifications: {error}");
    }
}

/// For a terminal's own thread, which may hold a lock of the terminals.
fn save_bell_soon(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || save_bell(&app));
}

impl Owner {
    fn route(
        &self,
        notifications: &mut NotificationState,
        update: &mut Update,
        now: u64,
        settings: impl FnOnce() -> NotificationSettings,
    ) -> Option<NotificationEffect> {
        let intent = update.notification.take()?;
        // The renderer can still be booting. Keep the line without alerting it.
        let focus = self.focus.as_ref().map_or(
            NotificationFocus {
                focused: true,
                visible: true,
            },
            |focus| focus.notification(intent.target.source, intent.target.leaf_id),
        );
        let effect = notifications.route(intent, focus, settings(), now);
        update.summary_changed |= effect.is_some();
        effect
    }
}

/// A notice about a custom agent carries the owner's label, not its id.
fn name_custom(app: &AppHandle, update: &mut Update) {
    let Some(intent) = &mut update.notification else { return };
    app.state::<SettingsStore>().read_settings(|settings| {
        if let Some(label) = settings.custom_label(&intent.target.agent) {
            intent.title = intent.title.replacen(&display_agent(&intent.target.agent), label, 1);
        }
    });
}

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

pub(super) fn pty_opened(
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
    app.state::<super::turns::Turns>()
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

pub(super) fn pty_closed(app: &AppHandle, id: u32) {
    update_pty(app, id, |model, _| model.close(id));
    // Also when its window went first and nobody owns the terminal any more.
    app.state::<super::turns::Turns>().pane(app, id, None);
}

pub(super) fn signal(
    app: &AppHandle,
    id: u32,
    kind: SignalKind,
    agent: Option<&str>,
    link: &super::pty::agent_detect::AgentLink,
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

pub(super) fn hook(
    app: &AppHandle,
    event: &AgentEvent,
    link: &super::pty::agent_detect::AgentLink,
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

/// Decides what a validated (current-run) hook update should do to the
/// leaf's `session:{agent,sessionId}` identity, kept separate from the
/// shell `session_id`.
///
/// Pure: the caller binds the authenticated hook to the live pane/
/// instance (current-run check in `hook`) and performs at most one write
/// through I's sole writer (`workspace_state` `set_leaf_session` —
/// requested from I; it does not exist in the Solid workspace model yet).
/// Quit retains the resumable identity; a confirmed `SessionEnd` clears
/// only a matching session. Duplicate hooks with the same id are `Noop`,
/// so a replay never rewrites. Nothing is launched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LeafSessionAction {
    Noop,
    Set { agent: String, session_id: String },
    Clear,
}

pub(crate) fn leaf_session_action(
    event: &AgentEvent,
    current: Option<&str>,
    session_ending: bool,
) -> LeafSessionAction {
    use tyller_control_protocol::hook::HookKind;
    let Some(session_id) = event.facts.session_id.as_deref() else {
        return LeafSessionAction::Noop;
    };
    if !agent_resume::valid_session_id(session_id) {
        return LeafSessionAction::Noop;
    }
    if matches!(event.facts.kind, HookKind::SessionEnd) {
        // Quit keeps the identity; a confirmed end clears only a match.
        return if !session_ending && current == Some(session_id) {
            LeafSessionAction::Clear
        } else {
            LeafSessionAction::Noop
        };
    }
    if current == Some(session_id) {
        LeafSessionAction::Noop // duplicate hook: never rewrite
    } else {
        LeafSessionAction::Set {
            agent: event.agent.as_str().to_string(),
            session_id: session_id.to_string(),
        }
    }
}

/// Records the leaf session through I's sole writer, once the hook is
/// bound to the live pane/instance. Until I lands `set_leaf_session` on
/// the workspace session, this is a no-op read of the current value:
/// resume must never fire from an unvalidated or stale id, so failing
/// closed (no write) is the correct interim behavior.
fn record_leaf_session(app: &AppHandle, event: &AgentEvent, _instance: Option<&str>) {
    let current = current_leaf_session(app, event.pty_id);
    match leaf_session_action(event, current.as_deref(), session_ending_now(app)) {
        LeafSessionAction::Noop => {}
        LeafSessionAction::Clear => {
            app.state::<super::workspace_state::WorkspaceService>()
                .set_leaf_session(app, event.pty_id, None);
        }
        LeafSessionAction::Set { agent, session_id } => {
            app.state::<super::workspace_state::WorkspaceService>().set_leaf_session(
                app,
                event.pty_id,
                Some(tyller_state::workspace::AgentSessionRef { agent, session_id }),
            );
        }
    }
}

fn current_leaf_session(app: &AppHandle, pty_id: u32) -> Option<String> {
    app.state::<super::workspace_state::WorkspaceService>()
        .current_leaf_session(pty_id)
}

/// True while the app is quitting (retain resumable identity). Wired to
/// the quit seam in lib.rs (`RunEvent::Exit`); fails safe (false) until
/// that point so a confirmed `SessionEnd` may clear a matching session.
fn session_ending_now(_app: &AppHandle) -> bool {
    super::workspace_state::session_ending()
}

pub(crate) fn reset_focus(app: &AppHandle, label: &str) {
    if let Some(owner) = app.state::<AgentService>().lock().windows.get_mut(label) {
        owner.focus = None;
    }
}

pub(crate) fn move_terminal(app: &AppHandle, id: u32, label: &str) {
    let service = app.state::<AgentService>();
    let mut registry = service.lock();
    registry.notifications.get_or_insert_with(Default::default);
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    let notifications = notifications.as_ref().unwrap();
    let Some(origin) = windows
        .iter()
        .find(|(_, w)| w.agents.owns(id))
        .map(|(l, _)| l.clone())
    else {
        return;
    };
    if origin == label {
        return;
    }
    let mut source = windows.remove(&origin).unwrap();
    let target = windows.entry(label.into()).or_default();
    let (removed, added) = source.agents.move_to(id, &mut target.agents);
    let stream = app.state::<StateStream>();
    publish(&stream, &origin, &source, notifications, removed);
    publish(&stream, label, target, notifications, added);
    windows.insert(origin, source);
}

pub(crate) fn close_window(app: &AppHandle, label: &str) {
    let service = app.state::<AgentService>();
    let mut registry = service.lock();
    registry.notifications.get_or_insert_with(Default::default);
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    if label.starts_with("space-") {
        if let Some(source) = windows.remove(label) {
            let mut agents = source.agents;
            let main = windows.entry("main".into()).or_default();
            for id in agents.terminal_ids() {
                let (_, added) = agents.move_to(id, &mut main.agents);
                publish(
                    &app.state::<StateStream>(),
                    "main",
                    main,
                    notifications.as_ref().unwrap(),
                    added,
                );
            }
        }
    } else {
        windows.remove(label);
    }
    app.state::<StateStream>().forget_private_topics(label);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tyller_control_protocol::hook::{HookFacts, HookKind};

    fn event(kind: HookKind, session_id: Option<&str>) -> AgentEvent {
        AgentEvent {
            pane_id: 1,
            pty_id: 7,
            agent: AgentName::Claude,
            facts: {
                let mut facts = HookFacts::new(kind);
                facts.session_id = session_id.map(str::to_string);
                facts
            },
            at: 0,
        }
    }

    #[test]
    fn a_tab_shown_in_a_browser_keeps_its_agent_and_says_when_it_is_silent() {
        use crate::modules::web_remote::tabs::RemoteTabEntry;
        let service = AgentService::default();
        let mut agents = WindowAgents::default();
        let _ = agents.open(7, Some(3), Some(5));
        let _ = agents.apply(
            7,
            ModelEvent::Signal { id: 7, kind: SignalKind::Started, agent: Some("codex"), at: 1 },
            1,
        );
        service.lock().windows.insert("main".into(), Owner { agents, ..Default::default() });
        let tab = serde_json::from_value(serde_json::json!({
            "id": 5, "title": "t", "kind": "terminal",
            "panes": [{ "leafId": 3, "ptyId": 7, "active": true }],
        }))
        .unwrap();
        let mut entries = [RemoteTabEntry { window: "remote-1".into(), tab }];
        service.project_tabs(entries.iter_mut());
        let agent = entries[0].tab.agent.as_ref().unwrap();
        assert_eq!((agent.kind.as_deref(), agent.state.as_str()), (Some("codex"), "idle"));
        assert!(agent.silent);
    }

    #[test]
    fn a_listed_terminal_names_its_agent_its_state_and_its_last_output() {
        use crate::modules::web_remote::tabs::RemoteTabEntry;
        let service = AgentService::default();
        let mut agents = WindowAgents::default();
        let _ = agents.open(7, Some(3), Some(5));
        let _ = agents.open(8, Some(4), Some(6));
        let mut signal = |kind, agent, at| {
            let _ = agents.apply(7, ModelEvent::Signal { id: 7, kind, agent, at }, at);
        };
        signal(SignalKind::Started, Some("freebuff"), 1);
        signal(SignalKind::Quiet(9), None, 70);
        service.lock().windows.insert("main".into(), Owner { agents, ..Default::default() });

        let mut rows = serde_json::json!([
            { "tabId": 5, "paneId": 3 }, { "tabId": 6, "paneId": 4 }, { "tabId": 5, "paneId": 4 },
        ]);
        service.describe_terminals(&mut rows, |pty| Some(u64::from(pty) * 100));
        assert_eq!(rows, serde_json::json!([
            { "tabId": 5, "paneId": 3, "agent": { "name": "freebuff", "state": "quiet" },
              "lastOutputAt": 700 },
            { "tabId": 6, "paneId": 4, "lastOutputAt": 800 },
            { "tabId": 5, "paneId": 4 },
        ]));

        let tab = serde_json::from_value(serde_json::json!({
            "id": 5, "title": "t", "kind": "terminal",
            "panes": [{ "leafId": 3, "ptyId": 7, "active": true }],
        }))
        .unwrap();
        let mut entries = [RemoteTabEntry { window: "main".into(), tab }];
        service.project_tabs(entries.iter_mut());
        let agent = entries[0].tab.agent.as_ref().unwrap();
        assert_eq!((agent.kind.as_deref(), agent.state.as_str()), (Some("freebuff"), "quiet"));
        assert_eq!(agent.quiet_since, Some(9));
        assert!(agent.silent);
    }

    #[test]
    fn a_split_tab_lists_the_leaf_the_agent_runs_in() {
        use crate::modules::web_remote::tabs::RemoteTabEntry;
        let service = AgentService::default();
        let mut agents = WindowAgents::default();
        let _ = agents.open(7, Some(3), Some(5));
        let _ = agents.open(8, Some(4), Some(5));
        let _ = agents.apply(
            7,
            ModelEvent::Signal { id: 7, kind: SignalKind::Started, agent: Some("codex"), at: 1 },
            1,
        );
        service.lock().windows.insert("main".into(), Owner { agents, ..Default::default() });
        let tab = serde_json::from_value(serde_json::json!({
            "id": 5, "title": "t", "kind": "terminal",
            "panes": [
                { "leafId": 4, "ptyId": 8, "active": true },
                { "leafId": 3, "ptyId": 7, "active": false },
            ],
        }))
        .unwrap();
        let mut entries = [RemoteTabEntry { window: "remote-1".into(), tab }];
        service.project_tabs(entries.iter_mut());
        let agent = entries[0].tab.agent.as_ref().unwrap();
        assert_eq!(agent.pane, Some(3));
    }

    #[test]
    fn a_space_window_keeps_its_agent_in_the_tab_list() {
        use crate::modules::web_remote::tabs::RemoteTabEntry;
        let service = AgentService::default();
        let mut agents = WindowAgents::default();
        let _ = agents.open(7, Some(3), Some(5));
        let _ = agents.apply(
            7,
            ModelEvent::Signal { id: 7, kind: SignalKind::Started, agent: Some("codex"), at: 1 },
            1,
        );
        service.lock().windows.insert("space-s".into(), Owner { agents, ..Default::default() });
        service.lock().windows.insert(
            "main".into(),
            Owner::default(),
        );
        let tab = serde_json::from_value(serde_json::json!({
            "id": 5, "title": "t", "kind": "terminal",
            "panes": [{ "leafId": 3, "ptyId": 7, "active": true }],
        }))
        .unwrap();
        let mut entries = [RemoteTabEntry { window: "space-s".into(), tab }];
        service.project_tabs(entries.iter_mut());
        let agent = entries[0].tab.agent.as_ref().unwrap();
        assert_eq!((agent.kind.as_deref(), agent.state.as_str()), (Some("codex"), "idle"));
    }

    #[test]
    fn away_is_shown_only_after_five_minutes_and_resets_on_the_next_departure() {
        let mut away = Away::default();
        assert!(!away.focus(false, 10));
        assert!(!away.focus(true, 10 + AWAY_MS - 1));
        assert!(!away.focus(false, 20 + AWAY_MS));
        assert!(!away.focus(false, 30 + AWAY_MS));
        assert!(away.focus(true, 20 + AWAY_MS * 2));
        assert_eq!(away.returned_from, Some(20 + AWAY_MS));
        assert!(!away.focus(true, 30 + AWAY_MS * 2));
        assert!(away.focus(false, 40 + AWAY_MS * 2));
        assert_eq!(away.returned_from, None);
    }

    #[test]
    fn scoped_bell_projects_and_changes_only_the_allowed_panes() {
        use tyller_state::agents::policy::{NotificationIntent, NotificationKind};

        let mut bell = NotificationState::default();
        let mut add = |tab, leaf| {
            bell.route(
                NotificationIntent::terminal(
                    "codex",
                    NotificationKind::Finished,
                    Some(tab),
                    leaf,
                    None,
                ),
                NotificationFocus::default(),
                NotificationSettings::default(),
                100,
            )
            .unwrap()
            .notification
            .id
        };
        let visible = add(10, 1);
        let hidden = add(20, 2);
        let allowed = [(10, 1)].into_iter().collect();
        let allows = |line: &AgentNotification| allows_pane(&allowed, line);
        let summary = WindowAgents::default().summary(&bell, None, allows);
        assert_eq!(
            summary
                .history
                .iter()
                .map(|line| line.id.as_str())
                .collect::<Vec<_>>(),
            [visible.as_str()]
        );
        assert_eq!(summary.unread_count, 1);
        assert_eq!(summary.badge, 1);
        let act = |bell: &mut NotificationState, action| {
            apply_bell_action(bell, "a", action, 110, allows)
        };
        assert!(act(&mut bell, AgentAcknowledgement::ReadHistory).unwrap().0);
        assert!(!bell.history()[0].read);
        assert!(
            !act(
                &mut bell,
                AgentAcknowledgement::Dismiss { id: hidden.clone() }
            )
            .unwrap()
            .0
        );
        assert!(
            !act(
                &mut bell,
                AgentAcknowledgement::Mute {
                    tab_id: 20,
                    leaf_id: 2,
                    muted: true
                }
            )
            .unwrap()
            .0
        );
        assert!(
            !act(
                &mut bell,
                AgentAcknowledgement::Mute {
                    tab_id: 10,
                    leaf_id: 2,
                    muted: true
                }
            )
            .unwrap()
            .0
        );
        let token = act(&mut bell, AgentAcknowledgement::Skip)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(bell.history().len(), 1);
        assert_eq!(bell.history()[0].id, hidden);
        let undo = || AgentAcknowledgement::Undo {
            token: token.clone(),
        };
        assert!(apply_bell_action(&mut bell, "b", undo(), 120, allows).is_err());
        assert!(apply_bell_action(&mut bell, "a", undo(), 120, |_| false).is_err());
        assert!(act(&mut bell, undo()).unwrap().0);
        assert_eq!(bell.history().len(), 2);
        assert!(
            act(&mut bell, AgentAcknowledgement::ClearHistory)
                .unwrap()
                .0
        );
        assert_eq!(bell.history()[0].id, hidden);
    }

    #[test]
    fn muting_an_agent_holds_for_every_space_and_names_only_known_agents() {
        let mut bell = NotificationState::default();
        let act = |bell: &mut NotificationState, agent: &str, muted| {
            let action = AgentAcknowledgement::MuteAgent { agent: agent.into(), muted };
            apply_bell_action(bell, "a", action, 1, |_| false)
        };
        assert!(act(&mut bell, "claude", true).unwrap().0);
        assert!(!act(&mut bell, "claude", true).unwrap().0);
        assert!(act(&mut bell, "not-an-agent", true).is_err());
        assert_eq!(bell.muted_agents().iter().collect::<Vec<_>>(), ["claude"]);
        assert!(act(&mut bell, "claude", false).unwrap().0);
        assert!(bell.muted_agents().is_empty());
    }

    #[test]
    fn a_browser_decision_names_the_agent_that_asks() {
        let service = AgentService::default();
        let mut agents = WindowAgents::default();
        let _ = agents.open(7, Some(3), Some(5));
        let _ = agents.apply(
            7,
            ModelEvent::Signal { id: 7, kind: SignalKind::Started, agent: Some("codex"), at: 1 },
            1,
        );
        service.lock().windows.insert("main".into(), Owner { agents, ..Default::default() });
        let rows = serde_json::json!([{ "tabId": 5, "leafId": 3 }, { "tabId": 5, "leafId": 4 }]);
        assert_eq!(
            service.name_deciders(rows),
            serde_json::json!([
                { "tabId": 5, "leafId": 3, "agent": "codex" },
                { "tabId": 5, "leafId": 4 },
            ])
        );
    }

    #[test]
    fn duplicate_hooks_never_rewrite_and_stale_ids_are_ignored() {
        let e = event(HookKind::Prompt, Some("sess-1"));
        assert_eq!(
            leaf_session_action(&e, Some("sess-1"), false),
            LeafSessionAction::Noop
        );
        assert_eq!(
            leaf_session_action(&e, None, false),
            LeafSessionAction::Set {
                agent: "claude".into(),
                session_id: "sess-1".into()
            }
        );
        let bad = event(HookKind::Prompt, Some("-x"));
        assert_eq!(
            leaf_session_action(&bad, None, false),
            LeafSessionAction::Noop
        );
        let none = event(HookKind::Prompt, None);
        assert_eq!(
            leaf_session_action(&none, Some("sess-1"), false),
            LeafSessionAction::Noop
        );
    }

    #[test]
    fn confirmed_end_clears_only_a_match_and_quit_keeps_identity() {
        let end = event(HookKind::SessionEnd, Some("sess-1"));
        assert_eq!(
            leaf_session_action(&end, Some("sess-1"), false),
            LeafSessionAction::Clear
        );
        assert_eq!(
            leaf_session_action(&end, Some("sess-1"), true),
            LeafSessionAction::Noop
        );
        assert_eq!(
            leaf_session_action(&end, Some("other"), false),
            LeafSessionAction::Noop
        );
    }
}

#[tauri::command]
#[specta::specta]
pub async fn agent_focus(webview: Webview, focus: AgentFocus) -> Result<(), String> {
    if focus.visible_leaves.len() > 256
        || focus
            .focused_leaf
            .is_some_and(|leaf| !focus.visible_leaves.contains(&leaf))
    {
        return Err("invalid visible agent leaves".into());
    }
    let service = webview.state::<AgentService>();
    let mut registry = lock_bell(webview.app_handle(), &service);
    if webview
        .app_handle()
        .get_webview_window(webview.label())
        .is_none()
    {
        return Err("agent focus window is unavailable".into());
    }
    let now = now_ms();
    let expired = registry.notifications.as_mut().unwrap().prune(now);
    if expired {
        registry.bell_changed(webview.app_handle(), None);
    }
    let Registry {
        windows,
        notifications,
        ..
    } = &mut *registry;
    let initial = !windows.contains_key(webview.label());
    let owner = windows.entry(webview.label().into()).or_default();
    let away_changed = owner.away.focus(focus.window_focused, now);
    let needs_summary = initial || owner.focus.is_none() || away_changed;
    owner.focus = Some(focus);
    if needs_summary {
        let stream = webview.state::<StateStream>();
        if webview.label().starts_with("remote-") {
            stream.touch_remote_topic(SUMMARY);
        } else {
            let change = summary_change(owner, notifications.as_ref().unwrap());
            stream.publish_for(webview.label(), [(SUMMARY, change)]);
        }
    }
    drop(registry);
    if expired {
        save_bell(webview.app_handle());
    }
    Ok(())
}

#[derive(Deserialize, Type)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AgentAcknowledgement {
    Activity {
        #[serde(rename = "ptyIds")]
        pty_ids: Vec<u32>,
    },
    ReadHistory,
    ClearHistory,
    Dismiss {
        id: String,
    },
    Mute {
        #[serde(rename = "tabId")]
        tab_id: u32,
        #[serde(rename = "leafId")]
        leaf_id: u32,
        muted: bool,
    },
    MuteAgent {
        agent: String,
        muted: bool,
    },
    Skip,
    Undo {
        token: String,
    },
}

type BellPanes = BTreeSet<(u32, u32)>;

fn allows_pane(panes: &BellPanes, line: &AgentNotification) -> bool {
    line.target
        .tab_id
        .is_some_and(|tab| panes.contains(&(tab, line.target.leaf_id)))
}

pub(super) fn browser_summary(
    app: &AppHandle,
    label: &str,
    panes: &BellPanes,
) -> serde_json::Value {
    let service = app.state::<AgentService>();
    let mut registry = lock_bell(app, &service);
    if registry.notifications.as_mut().unwrap().prune(now_ms()) {
        registry.bell_changed(app, None);
        save_bell_soon(app);
    }
    let away_since = registry
        .windows
        .get(label)
        .and_then(|owner| owner.away.returned_from);
    serde_json::json!(WindowAgents::default().summary(
        registry.notifications.as_ref().unwrap(),
        away_since,
        |line| allows_pane(panes, line),
    ))
}

pub(super) fn browser_acknowledge(
    app: &AppHandle,
    actor: &str,
    panes: &BellPanes,
    acknowledgement: AgentAcknowledgement,
) -> Result<Option<String>, String> {
    if matches!(acknowledgement, AgentAcknowledgement::Activity { .. }) {
        return Err("agent activity acknowledgement is only available on the desktop".into());
    }
    acknowledge_bell(app, actor, acknowledgement, |line| allows_pane(panes, line))
}

fn apply_bell_action(
    bell: &mut NotificationState,
    actor: &str,
    acknowledgement: AgentAcknowledgement,
    now: u64,
    allows: impl Fn(&AgentNotification) -> bool,
) -> Result<(bool, Option<String>), String> {
    let changed = match acknowledgement {
        AgentAcknowledgement::ReadHistory => bell.mark_read(allows),
        AgentAcknowledgement::ClearHistory => bell.clear(allows),
        AgentAcknowledgement::Dismiss { id } => bell.dismiss(&id, allows),
        AgentAcknowledgement::Mute {
            tab_id,
            leaf_id,
            muted,
        } => bell.mute(tab_id, leaf_id, muted, now, allows),
        // For every Space, so not limited to the lines `allows` shows.
        AgentAcknowledgement::MuteAgent { agent, muted } => {
            let agent = AgentName::parse(&agent).ok_or("unknown agent")?;
            bell.mute_agent(agent.as_str(), muted)
        }
        AgentAcknowledgement::Skip => {
            let mut random = [0u8; 16];
            getrandom::fill(&mut random).map_err(|_| "Could not create an undo token")?;
            let token = random.iter().map(|byte| format!("{byte:02x}")).collect();
            let token = bell.skip(actor, token, now, allows);
            return Ok((token.is_some(), token));
        }
        AgentAcknowledgement::Undo { token } => {
            if !bell.undo(actor, &token, now, allows) {
                return Err("Skip is no longer available to undo".into());
            }
            true
        }
        AgentAcknowledgement::Activity { .. } => return Err("invalid bell action".into()),
    };
    Ok((changed, None))
}

fn acknowledge_bell(
    app: &AppHandle,
    actor: &str,
    acknowledgement: AgentAcknowledgement,
    allows: impl Fn(&AgentNotification) -> bool,
) -> Result<Option<String>, String> {
    let service = app.state::<AgentService>();
    let now = now_ms();
    let mut registry = lock_bell(app, &service);
    let bell = registry.notifications.as_mut().unwrap();
    let expired = bell.prune(now);
    let result = apply_bell_action(bell, actor, acknowledgement, now, allows);
    let changed = expired || matches!(result, Ok((true, _)));
    if changed {
        registry.bell_changed(app, None);
    }
    drop(registry);
    if changed {
        save_bell(app);
    }
    result.map(|(_, token)| token)
}

#[tauri::command]
#[specta::specta]
pub async fn agent_acknowledge(
    webview: Webview,
    acknowledgement: AgentAcknowledgement,
) -> Result<Option<String>, String> {
    if webview.label().starts_with("remote-") {
        return Err("bell actions require a scoped browser document".into());
    }
    if let AgentAcknowledgement::Activity { pty_ids } = acknowledgement {
        if pty_ids.len() > 256 {
            return Err("too many agent acknowledgements".into());
        }
        update_window(webview.app_handle(), webview.label(), |model| {
            (model.acknowledge(&pty_ids, now_ms()), ())
        });
        return Ok(None);
    }
    acknowledge_bell(
        webview.app_handle(),
        webview.label(),
        acknowledgement,
        |_| true,
    )
}
