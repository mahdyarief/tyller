//! Host-only version probes. A page supplies an id, never a program, URL or command.
mod version;

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;
use tyller_state::settings::{builtin_agents, BuiltinAgent, Settings};
use tyller_state::settings_store::SettingsStore;

use super::proc::{capture, hide_console};

const DAY: Duration = Duration::from_secs(86400);
const PAGE: Duration = Duration::from_secs(300);

#[derive(Clone, serde::Serialize, specta::Type)]
pub struct AgentVersion {
    installed: String,
    update: Option<String>,
    command: Option<String>,
}

struct Check {
    at: Instant,
    result: Option<AgentVersion>,
}

impl Check {
    fn fresh(&self, now: Instant, age: Duration) -> bool {
        now.duration_since(self.at) < age
    }
}

static CHECKS: LazyLock<HashMap<String, Mutex<Option<Check>>>> = LazyLock::new(|| {
    builtin_agents()
        .into_iter()
        .map(|a| (a.id, Mutex::new(None)))
        .collect()
});

fn eligible(settings: &Settings, agent: &BuiltinAgent, daily: bool) -> bool {
    if daily
        && settings
            .cli_agents
            .stored
            .as_ref()
            .is_some_and(|s| s.disable_daily_checks)
    {
        return false;
    }
    settings
        .agent_launch(&agent.id, "local")
        .and_then(|launch| super::agent_command::command_program(&launch.command))
        .is_some_and(|name| name == agent.command)
}

type Feed = (String, String);

fn source(agent: &BuiltinAgent, path: &Path) -> Option<Feed> {
    if let Some(package) = agent.update_package() {
        let dir = Path::new("node_modules").join(package);
        if path.ancestors().any(|p| p.ends_with(&dir)) {
            return Some((
                format!("https://registry.npmjs.org/{package}/latest"),
                format!("npm install -g {package}@latest"),
            ));
        }
    }
    let (base, command) = agent.native_update()?;
    let url = match agent.id.as_str() {
        "claude" if path.parent()?.ends_with("claude/versions") => base.into(),
        "grok" if path.parent()?.ends_with(".grok/downloads") => {
            let name = path.file_name()?.to_str()?;
            if name.starts_with("agent-host-") {
                format!("{base}/unified/latest")
            } else if name.starts_with("grok-") {
                format!("{base}/stable")
            } else {
                return None;
            }
        }
        "antigravity" if path.ends_with(".local/bin/agy") => {
            let os = match std::env::consts::OS {
                "linux" => "linux",
                "macos" => "darwin",
                _ => return None,
            };
            let arch = match std::env::consts::ARCH {
                "x86_64" => "amd64",
                "aarch64" => "arm64",
                _ => return None,
            };
            format!("{base}/{os}_{arch}.json")
        }
        _ => return None,
    };
    Some((url, command.into()))
}

fn probe(cmd: &mut Command, timeout: Duration) -> Option<String> {
    hide_console(cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = capture::run(
        cmd,
        timeout,
        capture::Limits {
            stdout: 4096,
            stderr: 4096,
            stop_on_stdout_cap: true,
        },
    )
    .ok()?;
    if out.exit_code != Some(0) || out.timed_out || out.stdout_truncated || out.stderr_truncated {
        return None;
    }
    let bytes = if out.stdout.is_empty() {
        out.stderr
    } else {
        out.stdout
    };
    version::installed(std::str::from_utf8(&bytes).ok()?)
}

fn local(agent: BuiltinAgent) -> Option<(String, Option<Feed>)> {
    let path = super::lsp::cached_path();
    let binary = super::lsp::resolve_binary_in(&agent.command, path)?;
    let mut cmd = Command::new(&binary);
    if let Some(path) = path {
        cmd.env("PATH", path);
    }
    cmd.arg("--version");
    let installed = probe(&mut cmd, Duration::from_secs(3))?;
    let feed = binary.canonicalize().ok().and_then(|p| source(&agent, &p));
    Some((installed, feed))
}

async fn latest(url: String) -> Option<String> {
    static CLIENT: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .ok()
    });
    let mut response = CLIENT
        .as_ref()?
        .get(url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > 256 * 1024 {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&data) {
        return Some(json["version"].as_str()?.into());
    }
    Some(std::str::from_utf8(&data).ok()?.trim().into())
}

async fn compare(
    installed: String,
    feed: Option<Feed>,
    fetch: impl std::ops::AsyncFnOnce(String) -> Option<String>,
) -> AgentVersion {
    let mut result = AgentVersion {
        installed,
        update: None,
        command: None,
    };
    if let Some((url, command)) = feed {
        if let Some(next) = fetch(url)
            .await
            .filter(|next| version::newer(&result.installed, next))
        {
            result.update = Some(next);
            result.command = Some(command);
        }
    }
    result
}

async fn check(app: &AppHandle, agent: BuiltinAgent, age: Duration) -> Option<AgentVersion> {
    let mut slot = CHECKS.get(&agent.id)?.lock().await;
    let enabled = || {
        app.state::<SettingsStore>()
            .read_settings(|s| eligible(s, &agent, age == DAY))
    };
    if !enabled() {
        return None;
    }
    if let Some(hit) = slot.as_ref().filter(|hit| hit.fresh(Instant::now(), age)) {
        return hit.result.clone();
    }
    // Avoid launching a dozen CLI runtimes together when the list opens.
    static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = PROBES.acquire().await.ok()?;
    if !enabled() {
        return None;
    }
    if super::agent_install::agent_installing(agent.id.clone()) {
        return slot.as_ref().and_then(|hit| hit.result.clone());
    }
    let local = tauri::async_runtime::spawn_blocking(move || local(agent))
        .await
        .ok()?;
    drop(permit);
    let result = match local {
        Some((installed, feed)) => Some(compare(installed, feed, latest).await),
        None => None,
    };
    *slot = Some(Check {
        at: Instant::now(),
        result: result.clone(),
    });
    result
}

#[tauri::command]
#[specta::specta]
pub async fn agent_version(app: AppHandle, agent: String, refresh: bool) -> Option<AgentVersion> {
    let builtin = builtin_agents().into_iter().find(|a| a.id == agent)?;
    check(
        &app,
        builtin,
        if refresh {
            Duration::from_secs(2)
        } else {
            PAGE
        },
    )
    .await
}

pub(super) fn update_command(app: &AppHandle, id: &str) -> Option<String> {
    let agent = builtin_agents().into_iter().find(|a| a.id == id)?;
    if !app
        .state::<SettingsStore>()
        .read_settings(|s| eligible(s, &agent, false))
    {
        return None;
    }
    CHECKS
        .get(id)?
        .try_lock()
        .ok()?
        .as_ref()?
        .result
        .as_ref()?
        .command
        .clone()
}

pub(super) fn invalidate(id: &str) {
    if let Some(mut slot) = CHECKS.get(id).and_then(|s| s.try_lock().ok()) {
        *slot = None;
    }
}

pub(crate) fn schedule(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        loop {
            for agent in builtin_agents() {
                check(&app, agent, DAY).await;
            }
            tokio::time::sleep(DAY).await;
        }
    });
}

#[cfg(test)]
mod tests;
