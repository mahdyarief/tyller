//! The commands that start the agents.

use super::super::Settings;
use super::valid::slug;
use super::{manual, starts_freebuff, AgentLaunch};

impl Settings {
    /// Every agent as (id, short name), built-ins first. The id is the key
    /// everywhere inside; agents read and write the short name.
    pub fn agent_names(&self) -> Vec<(String, String)> {
        let custom = self
            .cli_agents
            .stored
            .iter()
            .flat_map(|stored| &stored.custom);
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
            let older = self
                .older_command(&base.id)
                .filter(|_| self.cli_agents.stored.is_none());
            let command = change
                .command
                .or(older)
                .unwrap_or_else(|| base.command.clone());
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
