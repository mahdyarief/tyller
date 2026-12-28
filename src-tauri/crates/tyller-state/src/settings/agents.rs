//! The one list of CLI agents: agent tabs, workers and the coordinator all
//! start from it. Built-ins live here; only the owner's changes are stored.

mod launch;
mod words;
pub use words::*;
mod valid;

use std::collections::{BTreeMap, BTreeSet};

use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use specta::Type;

use super::from_value;

use valid::{is_builtin, valid_command, valid_label, valid_options, valid_workspaces};

/// The program that picks a Freebuff account and runs Freebuff.
pub const FREEBUFF_AUTH: &str = "freebuff-auth";
pub const FREEBUFF: &str = "freebuff";

const MAX_CUSTOM: usize = 32;
const MAX_WORKSPACES: usize = 32;
const MAX_LABEL: usize = 40;

/// How an agent is given its first task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AgentBrief {
    /// The last argument.
    Argument,
    /// This flag, then the text.
    Flag { flag: String },
    /// The person pastes it; with `auto` Tyller types it in instead.
    Manual {
        #[serde(default, skip_serializing_if = "is_false")]
        #[specta(optional)]
        auto: bool,
    },
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct BuiltinAgent {
    pub id: String,
    pub command: String,
    pub brief: AgentBrief,
    pub model_flag: Option<String>,
    /// The command in a WSL or SSH workspace, when this computer has its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub elsewhere: Option<String>,
    /// What the Install button runs in a terminal tab; absent: no button.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub install: Option<String>,
}

/// The npm package of an agent, only where its source was verified.
fn npm_package(id: &str) -> Option<&'static str> {
    Some(match id {
        "claude" => "@anthropic-ai/claude-code",
        "codex" => "@openai/codex",
        "opencode" => "@opencode/cli",
        "kilo" => "@kilocode/cli",
        "openclaude" => "@rayss-dev/openclaude",
        "commandcode" => "command-code",
        "freebuff" => "freebuff",
        "pi" => "@earendil-works/pi-coding-agent",
        _ => return None,
    })
}

impl BuiltinAgent {
    /// Host-only. An npm install command alone does not prove npm owns this binary.
    pub fn update_package(&self) -> Option<&'static str> {
        npm_package(&self.id)
    }

    pub fn native_update(&self) -> Option<(&'static str, &'static str)> {
        match self.id.as_str() {
            "claude" => Some((
                "https://downloads.claude.ai/claude-code-releases/latest",
                "claude update",
            )),
            "grok" => Some(("https://x.ai/cli", "grok update")),
            "antigravity" => Some((
                "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests",
                "agy update",
            )),
            _ => None,
        }
    }
}

fn builtin(id: &str, command: &str, brief: AgentBrief, model_flag: Option<&str>) -> BuiltinAgent {
    BuiltinAgent {
        id: id.into(),
        command: command.into(),
        brief,
        model_flag: model_flag.map(Into::into),
        elsewhere: None,
        install: npm_package(id).map(|package| format!("npm install -g {package}")),
    }
}

/// Options checked against each CLI's `--help` or its documentation (`pi` and
/// `grok` use `--model` per docs.pi.dev and grok-build's cli.rs); unchecked
/// ones stay manual.
pub fn builtin_agents() -> Vec<BuiltinAgent> {
    use AgentBrief::{Argument, Flag};
    let flag = |flag: &str| Flag { flag: flag.into() };
    vec![
        builtin("claude", "claude", Argument, Some("--model")),
        builtin("codex", "codex", Argument, Some("--model")),
        builtin(
            "antigravity",
            "agy",
            flag("--prompt-interactive"),
            Some("--model"),
        ),
        builtin("pi", "pi", Argument, Some("--model")),
        builtin("opencode", "opencode", flag("--prompt"), None),
        builtin("grok", "grok", Argument, Some("--model")),
        builtin(FREEBUFF, FREEBUFF, manual(), None),
        builtin("openclaude", "openclaude", Argument, Some("--model")),
        builtin("commandcode", "commandcode", Argument, Some("--model")),
        builtin("kilo", "kilo", flag("--prompt"), Some("--model")),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AgentPermission {
    Ask,
    Auto,
    Full,
}

impl super::Settings {
    pub fn agent_preferences(&self, id: &str, worker: bool) -> (AgentPermission, &str) {
        let stored = self.cli_agents.stored.as_ref();
        let own = stored.and_then(|s| s.overrides.get(id));
        let mode = if worker {
            own.and_then(|a| a.workers)
                .or_else(|| stored.and_then(|s| s.workers))
                .unwrap_or(AgentPermission::Full)
        } else {
            own.and_then(|a| a.interactive)
                .or_else(|| stored.and_then(|s| s.interactive))
                .unwrap_or(AgentPermission::Full)
        };
        let arguments = own.map(|a| &a.arguments).or_else(|| {
            stored?
                .custom
                .iter()
                .find(|a| a.id == id)
                .map(|a| &a.arguments)
        });
        (mode, arguments.map_or("", String::as_str))
    }
}

/// What the owner changed about a built-in agent; an absent field follows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentOverride {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[specta(optional)]
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<AgentPermission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<AgentPermission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<AgentBrief>,
    /// Absent follows the built-in; null means the CLI has no model option.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    #[specta(optional, type = Option<String>)]
    pub model_flag: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_commands: BTreeMap<String, String>,
}

fn present<'de, D: Deserializer<'de>>(value: D) -> Result<Option<Option<String>>, D::Error> {
    Option::deserialize(value).map(Some)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CustomAgent {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[specta(optional)]
    pub arguments: String,
    pub id: String,
    pub label: String,
    pub command: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub integration: Option<String>,
    #[serde(default = "agent_icon")]
    pub icon: String,
    #[serde(default = "manual")]
    pub brief: AgentBrief,
    #[serde(default)]
    pub model_flag: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspace_commands: BTreeMap<String, String>,
}

fn enabled() -> bool {
    true
}
fn agent_icon() -> String {
    "agent".into()
}
fn manual() -> AgentBrief {
    AgentBrief::Manual { auto: false }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct StoredAgents {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interactive: Option<AgentPermission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<AgentPermission>,
    #[serde(
        default,
        rename = "disableDailyChecks",
        skip_serializing_if = "is_false"
    )]
    #[specta(optional)]
    pub disable_daily_checks: bool,
    #[serde(default)]
    pub overrides: BTreeMap<String, AgentOverride>,
    #[serde(default)]
    pub custom: Vec<CustomAgent>,
    /// Agent ids in the owner's order; the others follow in default order.
    #[serde(default)]
    pub order: Vec<String>,
}

/// The `cliAgents` setting. `builtins` is sent for the webviews to read and
/// ignored on the way in, so the table above stays the only source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct CliAgents {
    pub builtins: Vec<BuiltinAgent>,
    /// `None` until the owner's agents are saved on this host.
    pub stored: Option<StoredAgents>,
}

impl Default for CliAgents {
    fn default() -> Self {
        Self {
            builtins: builtin_agents(),
            stored: None,
        }
    }
}

#[derive(Serialize, Deserialize, Type)]
pub struct CliAgentsPatch {
    stored: Option<StoredAgents>,
    /// The one-time move out of a browser: refused once this host has agents.
    #[serde(default)]
    #[specta(optional)]
    migrate: bool,
}

/// What starting one agent in one workspace needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentLaunch {
    pub command: String,
    pub brief: AgentBrief,
    pub model_flag: Option<String>,
}

impl CliAgents {
    pub(super) fn patch(value: &Value, previous: &Self) -> Result<Self, String> {
        let patch = from_value::<CliAgentsPatch>(value.clone())?;
        if patch.migrate && previous.stored.is_some() {
            return Err("This computer already has its own agents".into());
        }
        let stored = patch.stored.map(StoredAgents::validate).transpose()?;
        Ok(Self {
            stored,
            builtins: previous.builtins.clone(),
        })
    }

    /// What Freebuff starts on this computer while the owner set no command.
    /// Hosts and webviews all read it from `builtins`. True when it changed.
    pub(crate) fn set_freebuff_auth(&mut self, found: bool) -> bool {
        let Some(agent) = self.builtins.iter_mut().find(|agent| agent.id == FREEBUFF) else {
            return false;
        };
        if agent.elsewhere.is_some() == found {
            return false;
        }
        agent.elsewhere = found.then(|| FREEBUFF.into());
        agent.command = if found {
            format!("{FREEBUFF_AUTH} run auto")
        } else {
            FREEBUFF.into()
        };
        true
    }

    /// Reads the file, dropping only the entries that are malformed.
    pub(super) fn load(value: &Value) -> Self {
        Self {
            stored: value
                .get("stored")
                .and_then(Value::as_object)
                .map(StoredAgents::load),
            ..Self::default()
        }
    }
}

impl StoredAgents {
    fn validate(self) -> Result<Self, String> {
        let mut clean = Self {
            interactive: self.interactive,
            workers: self.workers,
            disable_daily_checks: self.disable_daily_checks,
            ..Self::default()
        };
        for (id, agent) in self.overrides {
            clean.add_override(id, agent)?;
        }
        for agent in self.custom {
            clean.add_custom(agent)?;
        }
        clean.set_order(self.order);
        Ok(clean)
    }

    fn load(stored: &Map<String, Value>) -> Self {
        fn read<T: DeserializeOwned>(value: &Value) -> Option<T> {
            from_value(value.clone()).ok()
        }
        let mut clean = Self {
            interactive: stored.get("interactive").and_then(read),
            workers: stored.get("workers").and_then(read),
            disable_daily_checks: stored
                .get("disableDailyChecks")
                .and_then(Value::as_bool)
                .unwrap_or_default(),
            ..Self::default()
        };
        let overrides = stored.get("overrides").and_then(Value::as_object);
        for (id, value) in overrides.into_iter().flatten() {
            if let Some(agent) = read(value) {
                let _ = clean.add_override(id.clone(), agent);
            }
        }
        let custom = stored.get("custom").and_then(Value::as_array);
        for value in custom.into_iter().flatten() {
            if let Some(agent) = read(value) {
                let _ = clean.add_custom(agent);
            }
        }
        clean.set_order(stored.get("order").and_then(read).unwrap_or_default());
        clean
    }

    fn add_override(&mut self, id: String, mut agent: AgentOverride) -> Result<(), String> {
        if !is_builtin(&id) {
            return Err(format!("{id} is not a built-in agent"));
        }
        agent.label = agent.label.map(|label| valid_label(&label)).transpose()?;
        agent.command = agent.command.map(|c| valid_command(&c)).transpose()?;
        valid_options(
            agent.brief.as_ref(),
            agent.model_flag.iter().flatten().next(),
        )?;
        if !agent.arguments.is_empty() {
            agent.arguments = valid_command(&agent.arguments)?;
            argument_words(&agent.arguments, cfg!(windows))
                .ok_or("Use quoted, single-line arguments")?;
        }
        agent.workspace_commands = valid_workspaces(agent.workspace_commands)?;
        if id == FREEBUFF {
            if let Some(AgentBrief::Manual { auto }) = agent.brief.as_mut() {
                *auto = false;
            }
        }
        self.overrides.insert(id, agent);
        Ok(())
    }

    fn add_custom(&mut self, mut agent: CustomAgent) -> Result<(), String> {
        if !valid_agent_id(&agent.id)
            || is_builtin(&agent.id)
            || self.custom.iter().any(|other| other.id == agent.id)
        {
            return Err(
                "Agent ids must be unique, 1 to 64 of a-z, 0-9 and -, starting with a letter"
                    .into(),
            );
        }
        if self.custom.len() == MAX_CUSTOM {
            return Err(format!("At most {MAX_CUSTOM} agents can be added"));
        }
        // Icons and integrations are named by the webview; only their shape matters here.
        if !valid_agent_id(&agent.icon) || !agent.integration.as_deref().is_none_or(valid_agent_id)
        {
            return Err("Unknown agent icon or integration".into());
        }
        agent.label = valid_label(&agent.label)?;
        agent.command = valid_command(&agent.command)?;
        valid_options(Some(&agent.brief), agent.model_flag.as_ref())?;
        if !agent.arguments.is_empty() {
            agent.arguments = valid_command(&agent.arguments)?;
            argument_words(&agent.arguments, cfg!(windows))
                .ok_or("Use quoted, single-line arguments")?;
        }
        agent.workspace_commands = valid_workspaces(agent.workspace_commands)?;
        self.custom.push(agent);
        Ok(())
    }

    fn set_order(&mut self, order: Vec<String>) {
        let mut seen = BTreeSet::new();
        self.order = order
            .into_iter()
            .filter(|id| is_builtin(id) || self.custom.iter().any(|agent| agent.id == *id))
            .filter(|id| seen.insert(id.clone()))
            .collect();
    }
}

/// Freebuff, or a program that starts it (freebuff-auth, freebuff-switch),
/// named anywhere in `text`: behind another command, in a path or package
/// name, or with a version. A longer name that only starts the same is
/// refused too: then the person pastes, which is always safe.
pub fn names_freebuff(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || "/\\='\",;:".contains(c))
        .any(|part| {
            part.trim_start_matches(['@', '.'])
                .to_ascii_lowercase()
                .starts_with("freebuff")
        })
}

/// The person pastes the task of such an agent, whatever is stored.
pub fn starts_freebuff(id: &str, command: &str) -> bool {
    id == FREEBUFF || names_freebuff(command)
}

pub fn valid_agent_id(id: &str) -> bool {
    id.len() <= 64
        && id.starts_with(|c: char| c.is_ascii_lowercase())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
