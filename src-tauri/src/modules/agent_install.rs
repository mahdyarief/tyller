//! The Install button for a missing CLI agent: the agent's fixed command
//! (`tyller_state::settings::builtin_agents`) typed into a new terminal tab,
//! where the person sees it run. The page only names the agent.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};
use tyller_state::workspace::OpenTab;

use super::pty::PtyState;
use super::workspace::WorkspaceEnv;
use super::workspace_state::WorkspaceService;

const LOOK: Duration = Duration::from_millis(100);
/// For the tab's shell to open, and for the command to start in it.
const START_LIMIT: Duration = Duration::from_secs(20);

static RUNNING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<HashSet<String>>> {
    RUNNING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn tab() -> OpenTab {
    OpenTab::Terminal {
        cwd: None,
        blocks: false,
        private: false,
        shell: None,
    }
}

/// One running install; dropping it lets the agent be installed again.
#[derive(Debug)]
pub(crate) struct Install {
    agent: String,
    command: String,
}

impl Install {
    pub(crate) fn request(
        app: &AppHandle,
        agent: &str,
        env: &WorkspaceEnv,
        update: bool,
    ) -> Result<Self, String> {
        if !update {
            if !app
                .state::<tyller_state::settings_store::SettingsStore>()
                .read_settings(|s| s.agent_launch(agent, "local").is_some())
            {
                return Err("Enable this agent first.".into());
            }
            return Self::claim(agent, env);
        }
        let command = super::agent_updates::update_command(app, agent)
            .ok_or("Check agents again before updating.")?;
        Self::reserve(agent, env, command)
    }

    fn claim(agent: &str, env: &WorkspaceEnv) -> Result<Self, String> {
        let command = tyller_state::settings::builtin_agents()
            .into_iter()
            .find(|known| known.id == agent)
            .and_then(|known| known.install)
            .ok_or("Tyller has no install command for this agent.")?;
        Self::reserve(agent, env, command)
    }

    fn reserve(agent: &str, env: &WorkspaceEnv, command: String) -> Result<Self, String> {
        // shortcut: this computer only, extend when WSL and SSH are checked too.
        if !env.is_local() {
            return Err("Open a workspace on this computer first.".into());
        }
        if !running().get_or_insert_default().insert(agent.to_string()) {
            return Err("Already installing in a terminal tab.".into());
        }
        Ok(Self {
            agent: agent.to_string(),
            command,
        })
    }

    /// Types the command once the tab's shell is open, then waits for its end.
    pub(crate) fn run(self, app: AppHandle, space_id: String, tab_id: u32) {
        tauri::async_runtime::spawn(async move {
            let Some(pty) = shell_of(&app, &space_id, tab_id).await else {
                log::warn!("install of {}: its tab has no shell", self.agent);
                return;
            };
            let state = app.state::<PtyState>();
            let line = format!("{}\r", self.command).into_bytes();
            if let Err(error) = super::pty::write_session(&state, pty, line).await {
                log::warn!("install of {}: {error}", self.agent);
                return;
            }
            let start = Instant::now();
            let mut started = false;
            // A closed tab has no session left, which ends the wait too.
            while let Some(session) = state.session_handle(pty) {
                let busy = session.has_foreground_job();
                if started && !busy || !started && start.elapsed() > START_LIMIT {
                    return;
                }
                started |= busy;
                tokio::time::sleep(LOOK).await;
            }
        });
    }
}

impl Drop for Install {
    fn drop(&mut self) {
        super::agent_updates::invalidate(&self.agent);
        running().get_or_insert_default().remove(&self.agent);
    }
}

async fn shell_of(app: &AppHandle, space_id: &str, tab_id: u32) -> Option<u32> {
    let service = app.state::<WorkspaceService>();
    let owner = service
        .remote_space_meta(space_id)
        .ok()??
        .terminal_window()
        .to_string();
    let start = Instant::now();
    while start.elapsed() < START_LIMIT {
        let (_, panes) = service.pane_snapshot().ok()?;
        // Gone when the person closed the tab again.
        let leaf = panes.iter().find(|pane| pane.tab_id == tab_id)?.leaf_id;
        let target = app.state::<PtyState>().pane_target(leaf, None);
        if let Some(target) = target.filter(|target| target.owner.as_ref() == owner) {
            return Some(target.pty_id);
        }
        tokio::time::sleep(LOOK).await;
    }
    None
}

/// Desktop windows; `/app/` comes through `remote_access`.
#[tauri::command]
#[specta::specta]
pub async fn agent_install(
    webview: tauri::Webview,
    agent: String,
    update: Option<bool>,
) -> Result<(), String> {
    let app = webview.app_handle().clone();
    let label = webview.label().to_string();
    super::fs::blocking(move || {
        let service = app.state::<WorkspaceService>();
        let space_id = service.shown_in(&label)?;
        let env = service.space_root_env(&space_id).unwrap_or_default().1;
        let install = Install::request(&app, &agent, &env, update.unwrap_or_default())?;
        let tab_id = service.open_tab_in(&app, &space_id, tab())?;
        if let Ok(Some(meta)) = service.remote_space_meta(&space_id) {
            if let Some(window) = app.get_webview_window(meta.terminal_window()) {
                let _ = window.set_focus();
            }
        }
        install.run(app.clone(), space_id, tab_id);
        Ok(())
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub fn agent_installing(agent: String) -> bool {
    running()
        .as_ref()
        .is_some_and(|agents| agents.contains(&agent))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_verified_builtin_installs_once_at_a_time_and_only_here() {
        let here = WorkspaceEnv::Local;
        let install = Install::claim("kilo", &here).unwrap();
        assert_eq!(install.command, "npm install -g @kilocode/cli");
        assert!(agent_installing("kilo".into()));
        assert!(Install::claim("kilo", &here).is_err(), "already running");
        drop(install);
        assert!(!agent_installing("kilo".into()));
        for agent in ["grok", "antigravity", "custom-1", "", "kilo; rm"] {
            assert!(Install::claim(agent, &here).is_err(), "{agent}");
            assert!(!agent_installing(agent.into()), "{agent}");
        }
        let wsl = WorkspaceEnv::Wsl {
            distro: "Ubuntu".into(),
        };
        assert!(Install::claim("pi", &wsl).is_err());
        assert!(!agent_installing("pi".into()));
        for agent in tyller_state::settings::builtin_agents() {
            if let Some(command) = agent.install {
                assert!(command.starts_with("npm install -g ") && !command.contains("sudo"));
            }
        }
    }
}
