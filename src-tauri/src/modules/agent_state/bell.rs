use super::updates::update_window;
use super::*;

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

pub(super) fn allows_pane(panes: &BellPanes, line: &AgentNotification) -> bool {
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

pub(super) fn apply_bell_action(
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
