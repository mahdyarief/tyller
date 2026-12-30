//! What a process gets to run with one extra account.

use super::*;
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
