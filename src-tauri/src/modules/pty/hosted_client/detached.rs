use super::*;

/// A shell the host holds that no window is showing.
#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DetachedActivity {
    Running,
    Unknown,
}

#[derive(Clone, Debug, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Detached {
    pub id: u64,
    pub cwd: Option<String>,
    pub title: Option<String>,
    pub agent: Option<String>,
    pub started_ms: u64,
    pub instance: String,
    /// A hosted agent hook is the only evidence available here that a
    /// foreground tool is active. Absence of a hook does not prove idleness.
    pub activity: DetachedActivity,
}

#[derive(Clone, Debug, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DetachedSelection {
    pub id: u64,
    pub started_ms: u64,
    pub instance: String,
}

fn protected_hosted_ids() -> HashSet<u64> {
    APP.get()
        .map(|app| {
            app.state::<crate::modules::workspace_state::WorkspaceService>()
                .protected_hosted_ids()
        })
        .unwrap_or_default()
}

/// Shells the host holds that no window of this app is showing.
pub fn detached(state: &PtyState) -> Vec<Detached> {
    let protected = protected_hosted_ids();
    let viewed: std::collections::HashSet<u64> = state
        .pty_ids()
        .into_iter()
        .filter_map(hosted_ids::wire_id)
        .collect();
    let Some(host_instance) = instance() else {
        return Vec::new();
    };
    existing_connection()
        .and_then(|ws| {
            if !ws.session().has(CAP_HOST_DETACHED) {
                return Err("terminal host does not support safe detached sessions".into());
            }
            ws.host_list().map_err(|e| e.to_string())
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|shell| {
            shell.exit.is_none()
                && shell.clients == 0
                && !viewed.contains(&shell.id)
                && !protected.contains(&shell.id)
        })
        .map(|shell| {
            let activity = if shell.agent.is_some() {
                DetachedActivity::Running
            } else {
                DetachedActivity::Unknown
            };
            Detached {
                id: shell.id,
                cwd: shell.cwd,
                title: shell.title,
                agent: shell.agent,
                started_ms: shell.started_ms,
                instance: host_instance.clone(),
                activity,
            }
        })
        .collect()
}

/// Stops a detached shell only after a fresh inventory confirms that it is
/// live, unobserved by every host client, and not attached in this process.
pub fn stop_detached(
    state: &PtyState,
    protected: &HashSet<u64>,
    id: u64,
    started_ms: u64,
    expected_instance: &str,
) -> Result<bool, String> {
    let ws = existing_connection()?;
    if !ws.session().has(CAP_HOST_DETACHED) {
        return Err("terminal host does not support safe detached sessions".into());
    }
    let viewed: HashSet<u64> = state
        .pty_ids()
        .into_iter()
        .filter_map(hosted_ids::wire_id)
        .collect();
    let list = ws.host_list().map_err(|e| e.to_string())?;
    let Some(shell) = list.iter().find(|shell| shell.id == id) else {
        return Ok(false);
    };
    if shell.started_ms != started_ms
        || shell.exit.is_some()
        || shell.clients != 0
        || viewed.contains(&id)
        || protected.contains(&id)
    {
        return Err("terminal is no longer detached or is in use".into());
    }
    if instance().as_deref() != Some(expected_instance) {
        return Err("terminal host identity changed".into());
    }
    ws.pty_close_detached(id, started_ms, expected_instance.to_owned())
        .map_err(|e| e.to_string())?;
    Ok(true)
}

/// The detached stop path is deliberately separate from the global host stop.
pub fn stop_all_detached(
    state: &PtyState,
    selected: Vec<DetachedSelection>,
) -> Result<usize, String> {
    let protected = protected_hosted_ids();
    let mut stopped = 0;
    for selection in selected {
        if stop_detached(
            state,
            &protected,
            selection.id,
            selection.started_ms,
            &selection.instance,
        )? {
            stopped += 1;
        }
    }
    Ok(stopped)
}
