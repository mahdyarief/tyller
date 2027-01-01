use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use specta::Type;
use tauri::{AppHandle, Manager, Webview};
use tyller_control_protocol::hook::{AgentEvent, AgentName};
use tyller_state::agents::policy::{
    display_agent, work::WorkNotice, AgentNotification, AgentSource, NotificationEffect,
    NotificationFocus, NotificationSettings, NotificationState,
};
use tyller_state::agents::reducer::{AgentState, ModelEvent, SignalKind};
use tyller_state::agents::{Update, WindowAgents};
use tyller_state::settings_store::SettingsStore;
use tyller_state::Change;

use super::{
    agent_notification::{self, Panes},
    agent_resume,
    state_stream::StateStream,
};

const ENTITIES: &str = "agents";
pub(super) const SUMMARY: &str = "agents:summary";
const AWAY_MS: u64 = 5 * 60 * 1_000;

#[derive(Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentFocus {
    window_focused: bool,
    visible_leaves: BTreeSet<u32>,
    focused_leaf: Option<u32>,
    #[serde(default)]
    #[specta(optional)]
    work: Option<WorkFocus>,
}

/// The tasks or Coordinator chat on screen in a desktop window.
#[derive(Deserialize, PartialEq, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkFocus {
    space_id: String,
    chat: bool,
    #[serde(default)]
    #[specta(optional)]
    visible_chat: Option<work::VisibleChat>,
    tasks: bool,
    #[serde(default)]
    #[specta(optional)]
    decisions: Option<Vec<work::WorkDecisionFocus>>,
}

impl AgentFocus {
    fn notification(&self, source: AgentSource, leaf: u32) -> NotificationFocus {
        NotificationFocus {
            focused: self.window_focused,
            visible: match source {
                AgentSource::Terminal => self.visible_leaves.contains(&leaf),
                AgentSource::Work => false,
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
                let owned: Vec<_> = tab
                    .panes
                    .iter()
                    .filter_map(|pane| {
                        pane.pty_id
                            .filter(|&id| owner.agents.owns_pane(id, pane.leaf_id, tab.id))
                            .map(|id| (id, pane.leaf_id))
                    })
                    .collect();
                (!owned.is_empty()).then_some((owner, owned))
            }) else {
                continue;
            };
            let ids: Vec<_> = owned.iter().map(|(id, _)| *id).collect();
            tab.agent = owner.agents.tab_activity(&ids).map(|(activity, name)| {
                let pane = owned
                    .iter()
                    .find(|(id, _)| {
                        owner
                            .agents
                            .tab_activity(&[*id])
                            .is_some_and(|single| single.0 == activity && single.1 == name)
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
                    }
                    .into(),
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
            let agent = registry
                .windows
                .values()
                .find_map(|owner| owner.agents.agent(owner.agents.pty_in(leaf, tab)?));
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

pub fn initialize(app: &AppHandle) {
    app.state::<StateStream>().publish_batch([
        (ENTITIES, Change::Entities(Default::default())),
        (
            SUMMARY,
            summary_change(&Owner::default(), &NotificationState::default()),
        ),
    ]);
    work::start(app);
}

fn summary_change(owner: &Owner, notifications: &NotificationState) -> Change {
    Change::Replace(serde_json::json!(owner.agents.summary(
        notifications,
        owner.away.returned_from,
        |_| true,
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
        work::read_spaces(app, self.notifications.as_ref().unwrap().work_spaces());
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
            .map(|row| {
                (
                    row.pane.pane_id.as_str().to_owned(),
                    (row.tab_id, row.leaf_id),
                )
            })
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
    let Some(intent) = &mut update.notification else {
        return;
    };
    app.state::<SettingsStore>().read_settings(|settings| {
        if let Some(label) = settings.custom_label(&intent.target.agent) {
            intent.title = intent
                .title
                .replacen(&display_agent(&intent.target.agent), label, 1);
        }
    });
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
        |_| true,
    )
}

mod bell;
mod leaf;
mod updates;
pub(crate) mod work;

use bell::acknowledge_bell;
pub use bell::AgentAcknowledgement;
#[cfg(test)]
use bell::{allows_pane, apply_bell_action};
pub(super) use bell::{browser_acknowledge, browser_summary, BellScope};
pub(crate) use leaf::{close_window, move_terminal, reset_focus};
#[cfg(test)]
pub(crate) use leaf::{leaf_session_action, LeafSessionAction};
pub use updates::update_window;
pub(super) use updates::{hook, pty_closed, pty_opened, signal};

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
    let saw = focus
        .work
        .as_ref()
        .filter(|_| focus.window_focused && !webview.label().starts_with("remote-"))
        .is_some_and(|view| work::saw(notifications.as_mut().unwrap(), view));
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
    if saw {
        registry.bell_changed(webview.app_handle(), None);
    }
    drop(registry);
    if expired || saw {
        save_bell(webview.app_handle());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
