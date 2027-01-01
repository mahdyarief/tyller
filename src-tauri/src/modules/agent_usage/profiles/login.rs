//! What a process gets to run with one extra account.

use super::super::quota;
use super::*;
use crate::modules::agent_adapters::Launch;
use portable_pty::CommandBuilder;
use std::ffi::{OsStr, OsString};

/// Has no `Debug`: the folder must not reach a log.
#[derive(Clone)]
pub(crate) struct Login {
    pub profile: Profile,
    accounts: &'static Accounts,
    folder: PathBuf,
    data: Option<(&'static str, PathBuf)>,
}

impl Login {
    /// What the person types to sign in.
    pub(crate) fn command(&self) -> &'static str {
        login_command(&self.profile.provider)
    }

    /// The option that names the folder, of an agent that takes it so.
    fn option(&self) -> Option<OsString> {
        let Folder::Option(name) = self.accounts.folder else {
            return None;
        };
        let mut option = OsString::from(name);
        option.push("=");
        option.push(&self.folder);
        Some(option)
    }

    /// The sign-in command with its folder. None when the terminal's own
    /// variables name it, so that the person can type the command.
    pub(crate) fn sign_in(&self) -> Result<Option<Vec<String>>, String> {
        let Some(option) = self.option() else {
            return Ok(None);
        };
        let option = option.into_string().map_err(|_| own_folder::NOT_READY)?;
        let mut words = self.command().split(' ').map(str::to_owned);
        Ok(Some(
            words
                .next()
                .into_iter()
                .chain([option])
                .chain(words)
                .collect(),
        ))
    }

    /// Goes after every other setting of the command. A login this computer
    /// has in its own environment would win over the folder, so it is left out.
    pub(crate) fn apply(&self, command: &mut CommandBuilder) {
        for name in self.accounts.logins {
            command.env_remove(name);
        }
        for (name, value) in self.accounts.fixed {
            command.env(name, value);
        }
        match self.accounts.folder {
            Folder::Variable(name) => command.env(name, &self.folder),
            // A sign-in terminal starts a shell, which has it in its script.
            Folder::Option(_) => {
                let argv = command.get_argv_mut();
                if argv
                    .first()
                    .is_some_and(|p| program(p) == self.profile.provider)
                {
                    argv.splice(1..1, self.option());
                }
            }
        }
        // A place the person chose for the databases is shared already.
        if let Some((name, folder)) = &self.data {
            if command.get_env(name).is_none_or(|set| set.is_empty()) {
                command.env(name, folder);
            }
        }
    }
}

fn program(path: &OsStr) -> &str {
    let name = Path::new(path).file_stem();
    name.and_then(OsStr::to_str).unwrap_or("")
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
        accounts: agent,
        folder: own,
        data: own_folder::data(agent, home),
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
    let login = next_login_in(dir, &home, provider, launch)?;
    if login.is_none() {
        quota::default_login_used(provider, &home);
    }
    Ok(login)
}

pub(crate) fn next_login_in(
    dir: &Path,
    home: &Path,
    provider: &str,
    launch: &Launch,
) -> Result<Option<Login>, String> {
    let program = launch.argv.first().map_or("", |p| program(p.as_ref()));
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
    let (variable, option) = match agent.folder {
        Folder::Variable(name) => (name, ""),
        Folder::Option(name) => ("", name),
    };
    let own = |name: &&str| *name == variable || agent.logins.contains(name);
    let names = launch.env.iter().map(|(name, _)| name.as_str());
    let words = launch
        .argv
        .iter()
        .map(|word| word.split('=').next().unwrap_or(""));
    let given = words.filter(|word| !option.is_empty() && *word == option);
    if let Some(name) = names.filter(own).chain(given).next() {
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
