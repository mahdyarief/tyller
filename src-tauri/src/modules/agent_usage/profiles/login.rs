//! What a process gets to run with one extra account.

use super::*;
use crate::modules::agent_adapters::Launch;
use portable_pty::CommandBuilder;

/// Has no `Debug`: the folder must not reach a log.
#[derive(Clone)]
pub(crate) struct Login {
    pub profile: Profile,
    home: (&'static str, PathBuf),
    data: Option<(&'static str, PathBuf)>,
    remove: &'static [&'static str],
}

impl Login {
    /// What the person types to sign in.
    pub(crate) fn command(&self) -> &'static str {
        login_command(&self.profile.provider)
    }

    /// Goes after every other setting of the command. A login this computer
    /// has in its own environment would win over the folder, so it is left out.
    pub(crate) fn apply(&self, command: &mut CommandBuilder) {
        for name in self.remove {
            command.env_remove(name);
        }
        let (name, folder) = &self.home;
        command.env(name, folder);
        // A place the person chose for the databases is shared already.
        if let Some((name, folder)) = &self.data {
            if command.get_env(name).is_none_or(|set| set.is_empty()) {
                command.env(name, folder);
            }
        }
    }
}

/// The login of an account in the list, with its folder made ready.
pub(crate) fn login(dir: &Path, reference: &str) -> Result<Login, String> {
    let home = dirs::home_dir().ok_or(UNKNOWN)?;
    login_in(dir, &home, reference)
}

pub(crate) fn login_in(dir: &Path, home: &Path, reference: &str) -> Result<Login, String> {
    let profiles = Profiles::load(dir)?;
    let profile = profiles.get(reference)?.clone();
    let (_, agent) = accounts(&profile.provider).ok_or(UNKNOWN)?;
    let own = own_folder::path(dir, &profile.reference);
    let shared = own_folder::default_of(agent, home);
    own_folder::prepare(&own, &shared, agent)?;
    Ok(Login {
        profile,
        home: (agent.home_var, own),
        data: agent.data_var.map(|name| (name, shared)),
        remove: agent.logins,
    })
}

/// The login of the next start of an agent: the one the person chose, or none
/// for the CLI's own. It never falls back to another login by itself, because
/// the work would then be spent on the wrong account.
pub(crate) fn next_login(
    dir: &Path,
    provider: &str,
    launch: &Launch,
) -> Result<Option<Login>, String> {
    let home = dirs::home_dir().unwrap_or_default();
    next_login_in(dir, &home, provider, launch)
}

pub(crate) fn next_login_in(
    dir: &Path,
    home: &Path,
    provider: &str,
    launch: &Launch,
) -> Result<Option<Login>, String> {
    let program = launch.argv.first().map(Path::new);
    let program = program.and_then(|p| p.file_stem()?.to_str()).unwrap_or("");
    let Some((Agent { provider, .. }, agent)) = accounts(program).or_else(|| accounts(provider))
    else {
        return Ok(None);
    };
    let Some(profile) = Profiles::load(dir)?.next(provider).cloned() else {
        return Ok(None);
    };
    let instead = "Choose the default login in Usage, or change the agent's settings.";
    if program != *provider {
        return Err(format!(
            "The account \"{}\" needs the program \"{}\" itself, and this agent starts \
             another one. {instead}",
            profile.label, provider
        ));
    }
    let own = |name: &str| name == agent.home_var || agent.logins.contains(&name);
    if let Some((name, _)) = launch.env.iter().find(|(name, _)| own(name)) {
        return Err(format!(
            "The settings of this agent set {name}, so it would not use the account \
             \"{}\". {instead}",
            profile.label
        ));
    }
    let shared = own_folder::default_of(agent, home);
    if let Some(name) = login_in_settings(agent, &shared) {
        return Err(format!(
            "The settings of {} on this computer set {name}, so it would not use the account \
             \"{}\". Choose the default login in Usage, or remove that setting.",
            provider, profile.label
        ));
    }
    login_in(dir, home, &profile.reference).map(Some)
}

/// An agent can also take a login from its settings, which accounts share.
/// Only the name of the setting is told, never its value.
fn login_in_settings(agent: &Accounts, shared: &Path) -> Option<&'static str> {
    let text = std::fs::read_to_string(shared.join(agent.hooks_file)).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
    let own = agent.login_settings.iter();
    let mut own = own.filter(|name| settings.get(**name).is_some());
    let env = settings.get("env");
    let set = |name: &&&str| env.is_some_and(|env| env.get(**name).is_some());
    own.next()
        .or_else(|| agent.logins.iter().find(set))
        .copied()
}
