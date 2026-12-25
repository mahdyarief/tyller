//! The one list of CLI agents: agent tabs, workers and the coordinator all
//! start from it. Built-ins live here; only the owner's changes are stored.

use std::collections::{BTreeMap, BTreeSet};

use serde::{de::DeserializeOwned, Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use specta::Type;

use super::{from_value, types::normalized_command, Settings};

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
        builtin("antigravity", "agy", flag("--prompt-interactive"), Some("--model")),
        builtin("pi", "pi", Argument, Some("--model")),
        builtin("opencode", "opencode", flag("--prompt"), None),
        builtin("grok", "grok", Argument, Some("--model")),
        builtin(FREEBUFF, FREEBUFF, manual(), None),
        builtin("openclaude", "openclaude", Argument, Some("--model")),
        builtin("commandcode", "commandcode", Argument, Some("--model")),
        builtin("kilo", "kilo", flag("--prompt"), Some("--model")),
    ]
}

/// What the owner changed about a built-in agent; an absent field follows it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentOverride {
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
        let mut clean = Self::default();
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
        let mut clean = Self::default();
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
        valid_options(agent.brief.as_ref(), agent.model_flag.iter().flatten().next())?;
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
            return Err("Agent ids must be unique, 1 to 64 of a-z, 0-9 and -, starting with a letter".into());
        }
        if self.custom.len() == MAX_CUSTOM {
            return Err(format!("At most {MAX_CUSTOM} agents can be added"));
        }
        // Icons and integrations are named by the webview; only their shape matters here.
        if !valid_agent_id(&agent.icon)
            || !agent.integration.as_deref().is_none_or(valid_agent_id)
        {
            return Err("Unknown agent icon or integration".into());
        }
        agent.label = valid_label(&agent.label)?;
        agent.command = valid_command(&agent.command)?;
        valid_options(Some(&agent.brief), agent.model_flag.as_ref())?;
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

impl Settings {
    /// Every agent as (id, short name), built-ins first. The id is the key
    /// everywhere inside; agents read and write the short name.
    pub fn agent_names(&self) -> Vec<(String, String)> {
        let custom = self.cli_agents.stored.iter().flat_map(|stored| &stored.custom);
        let ids: Vec<&String> = self
            .cli_agents
            .builtins
            .iter()
            .map(|agent| &agent.id)
            .chain(custom.clone().map(|agent| &agent.id))
            .collect();
        let mut names: Vec<(String, String)> = self
            .cli_agents
            .builtins
            .iter()
            .map(|agent| (agent.id.clone(), agent.id.clone()))
            .collect();
        for agent in custom {
            let slug = slug(&agent.label);
            let free = |name: &String| {
                !names.iter().any(|(_, taken)| taken == name)
                    && !ids.iter().any(|id| *id == name && **id != agent.id)
            };
            let name = std::iter::once(slug.clone())
                .chain((2..).map(|n| format!("{slug}-{n}")))
                .find(free)
                .unwrap_or_else(|| agent.id.clone());
            names.push((agent.id.clone(), name));
        }
        names
    }

    /// Every command that starts an agent, in any workspace and also while the
    /// agent is turned off, as (id, command) in the owner's order.
    pub fn agent_commands(&self) -> Vec<(String, String)> {
        let stored = self.cli_agents.stored.clone().unwrap_or_default();
        let mut agents = Vec::new();
        for base in &self.cli_agents.builtins {
            let change = stored.overrides.get(&base.id).cloned().unwrap_or_default();
            let older = self.older_command(&base.id).filter(|_| self.cli_agents.stored.is_none());
            let command = change.command.or(older).unwrap_or_else(|| base.command.clone());
            agents.push((base.id.clone(), command, change.workspace_commands));
        }
        for agent in stored.custom {
            agents.push((agent.id, agent.command, agent.workspace_commands));
        }
        let place = |id: &String| stored.order.iter().position(|known| known == id);
        agents.sort_by_key(|(id, ..)| place(id).unwrap_or(usize::MAX));
        agents
            .into_iter()
            .flat_map(|(id, command, others)| {
                std::iter::once(command)
                    .chain(others.into_values())
                    .map(move |command| (id.clone(), command))
            })
            .collect()
    }

    /// The label the owner gave a custom agent.
    pub fn custom_label(&self, id: &str) -> Option<&str> {
        let custom = &self.cli_agents.stored.as_ref()?.custom;
        Some(custom.iter().find(|agent| agent.id == id)?.label.as_str())
    }

    /// The short name of agent `id`; an agent that is gone keeps its id.
    pub fn agent_name(&self, id: &str) -> String {
        self.agent_names()
            .into_iter()
            .find_map(|(known, name)| (known == id).then_some(name))
            .unwrap_or_else(|| id.to_owned())
    }

    /// The id behind an id or a short name. No short name equals another
    /// agent's id, so the answer is never ambiguous.
    pub fn agent_id(&self, name: &str) -> Option<String> {
        self.agent_names()
            .into_iter()
            .find_map(|(id, known)| (id == name || known == name).then_some(id))
    }

    /// How to start an agent in a workspace (`local`, `wsl:<distro>`,
    /// `ssh:<host>`); `None` when it is unknown or turned off.
    pub fn agent_launch(&self, id: &str, scope: &str) -> Option<AgentLaunch> {
        let mut launch = self.stored_launch(id, scope)?;
        // Freebuff ends at once on an unknown argument and may block an account
        // for typed input, so a stored `brief` or `modelFlag` does not count.
        if starts_freebuff(id, &launch.command) {
            launch.brief = manual();
            launch.model_flag = None;
        }
        Some(launch)
    }

    fn stored_launch(&self, id: &str, scope: &str) -> Option<AgentLaunch> {
        let stored = self.cli_agents.stored.as_ref();
        if let Some(base) = self.cli_agents.builtins.iter().find(|agent| agent.id == id) {
            let mut base = base.clone();
            if let Some(command) = base.elsewhere.take().filter(|_| scope != "local") {
                base.command = command;
            }
            let Some(stored) = stored else {
                return Some(AgentLaunch {
                    command: self.older_command(id).unwrap_or(base.command),
                    brief: base.brief,
                    model_flag: base.model_flag,
                });
            };
            let change = stored.overrides.get(id).cloned().unwrap_or_default();
            return (change.enabled != Some(false)).then(|| AgentLaunch {
                command: change
                    .workspace_commands
                    .get(scope)
                    .cloned()
                    .or(change.command)
                    .unwrap_or(base.command),
                brief: change.brief.unwrap_or(base.brief),
                model_flag: change.model_flag.unwrap_or(base.model_flag),
            });
        }
        let agent = stored?.custom.iter().find(|agent| agent.id == id)?;
        agent.enabled.then(|| AgentLaunch {
            command: agent
                .workspace_commands
                .get(scope)
                .unwrap_or(&agent.command)
                .clone(),
            brief: agent.brief.clone(),
            model_flag: agent.model_flag.clone(),
        })
    }

    /// `agentLaunchCommands`, used until agents are stored. Its `gemini` is
    /// the Gemini CLI, which is no longer a built-in.
    fn older_command(&self, id: &str) -> Option<String> {
        let commands = &self.agent_launch_commands;
        Some(match id {
            "claude" => commands.claude.clone(),
            "codex" => commands.codex.clone(),
            "pi" => commands.pi.clone(),
            "opencode" => commands.opencode.clone(),
            "grok" => commands.grok.clone(),
            _ => return None,
        })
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

/// A label as an agent id: at most 46 characters, so a number still fits.
fn slug(label: &str) -> String {
    let mut slug = String::new();
    for c in label.chars().flat_map(char::to_lowercase) {
        match c {
            'a'..='z' | '0'..='9' => slug.push(c),
            'à'..='å' | 'ā' | 'ă' | 'ą' => slug.push('a'),
            'ç' | 'ć' | 'č' => slug.push('c'),
            'ď' | 'đ' => slug.push('d'),
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => slug.push('e'),
            'ğ' => slug.push('g'),
            'ì'..='ï' | 'ī' | 'ı' => slug.push('i'),
            'ł' => slug.push('l'),
            'ñ' | 'ń' | 'ň' => slug.push('n'),
            'ò'..='ö' | 'ø' | 'ō' | 'ő' => slug.push('o'),
            'ř' => slug.push('r'),
            'ś' | 'ş' | 'š' | 'ș' => slug.push('s'),
            'ß' => slug.push_str("ss"),
            'ť' | 'ț' => slug.push('t'),
            'ù'..='ü' | 'ū' | 'ů' | 'ű' => slug.push('u'),
            'ý' | 'ÿ' => slug.push('y'),
            'ź' | 'ż' | 'ž' => slug.push('z'),
            // A combining accent belongs to the letter before it.
            '\u{300}'..='\u{36f}' => {}
            _ if slug.is_empty() || slug.ends_with('-') => {}
            _ => slug.push('-'),
        }
    }
    slug.truncate(MAX_LABEL);
    let slug = slug.trim_end_matches('-');
    if !slug.contains(|c: char| c.is_ascii_lowercase()) {
        return "agent".into();
    }
    if slug.starts_with(|c: char| c.is_ascii_digit()) {
        return format!("agent-{slug}");
    }
    slug.to_owned()
}

fn is_builtin(id: &str) -> bool {
    builtin_agents().iter().any(|agent| agent.id == id)
}

fn valid_label(label: &str) -> Result<String, String> {
    let label = label.trim();
    if label.is_empty()
        || label.encode_utf16().count() > MAX_LABEL
        || label.chars().any(|c| c.is_ascii_control())
    {
        return Err(format!("An agent needs a single-line name of 1 to {MAX_LABEL} characters"));
    }
    Ok(label.to_owned())
}

fn valid_command(command: &str) -> Result<String, String> {
    normalized_command(command)
        .map(str::to_owned)
        .ok_or_else(|| "An agent needs a single-line command of 1 to 256 characters".into())
}

fn valid_options(brief: Option<&AgentBrief>, model_flag: Option<&String>) -> Result<(), String> {
    let brief_flag = match brief {
        Some(AgentBrief::Flag { flag }) => Some(flag),
        _ => None,
    };
    for flag in brief_flag.into_iter().chain(model_flag) {
        if flag.len() > 64
            || !flag.starts_with('-')
            || !flag.contains(|c: char| c.is_ascii_alphanumeric())
            || !flag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err("An option looks like --prompt or -p".into());
        }
    }
    Ok(())
}

fn valid_workspaces(
    commands: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, String> {
    if commands.len() > MAX_WORKSPACES {
        return Err(format!("At most {MAX_WORKSPACES} workspace commands per agent"));
    }
    commands
        .into_iter()
        .map(|(scope, command)| {
            let name = |prefix, max| {
                scope.strip_prefix(prefix).is_some_and(|name: &str| {
                    (1..=max).contains(&name.encode_utf16().count())
                        && !name.chars().any(|c| c.is_ascii_control())
                })
            };
            let ssh = name("ssh:", 255) && !scope.contains(char::is_whitespace);
            if scope != "local" && !name("wsl:", 128) && !ssh {
                return Err("Unknown workspace for an agent command".into());
            }
            let command = valid_command(&command)?;
            Ok((scope, command))
        })
        .collect()
}
