//! What a process gets to run with one extra account.

use super::*;
use crate::modules::agent_adapters::Launch;
use portable_pty::CommandBuilder;

/// Has no `Debug`: the folder must not reach a log.
#[derive(Clone)]
pub(crate) struct Login {
    pub profile: Profile,
    vars: Vec<(&'static str, PathBuf)>,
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
        for (name, value) in &self.vars {
            command.env(name, value);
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
    let agent = agent(&profile.provider).ok_or(UNKNOWN)?;
    let own = own_folder::path(dir, &profile.reference);
    let shared = own_folder::default_of(agent, home);
    own_folder::prepare(&own, &shared, agent)?;
    let mut vars = vec![(agent.home_var, own)];
    vars.extend(agent.data_var.map(|name| (name, shared)));
    Ok(Login {
        profile,
        vars,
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
    let Some(agent) = agent(program).or_else(|| agent(provider)) else {
        return Ok(None);
    };
    let Some(profile) = Profiles::load(dir)?.next(agent.provider).cloned() else {
        return Ok(None);
    };
    let instead = "Choose the default login in Usage, or change the agent's settings.";
    if program != agent.provider {
        return Err(format!(
            "The account \"{}\" needs the program \"{}\" itself, and this agent starts \
             another one. {instead}",
            profile.label, agent.provider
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
    login_in(dir, home, &profile.reference).map(Some)
}
