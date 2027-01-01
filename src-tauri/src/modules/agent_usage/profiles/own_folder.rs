//! The folder of one extra account: its own login beside links to the
//! conversations and settings of the default folder.

use super::*;

pub(super) const NOT_READY: &str =
    "The folder of this account could not be prepared. Choose another account.";

/// The folder of the login; made and linked by `prepare`.
pub(in crate::modules::agent_usage) fn path(dir: &Path, reference: &str) -> PathBuf {
    dir.join(FOLDERS).join(reference)
}

/// The folder the CLI uses by itself.
pub(super) fn default_of(agent: &Accounts, home: &Path) -> PathBuf {
    let named = match agent.folder {
        Folder::Variable(name) => std::env::var_os(name),
        Folder::Option(_) => None,
    };
    named
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .unwrap_or_else(|| home.join(agent.default_dir))
}

/// The file with the CLI's own login.
pub(in crate::modules::agent_usage) fn default_login(agent: &Accounts, home: &Path) -> PathBuf {
    default_of(agent, home).join(agent.login_file)
}

/// Where an account's process finds the databases, which stay in the default
/// folder. In a new place the CLI first reads every conversation again.
pub(in crate::modules::agent_usage) fn data(
    agent: &Accounts,
    home: &Path,
) -> Option<(&'static str, PathBuf)> {
    Some((agent.data_var?, default_of(agent, home)))
}

/// Also before a reading: some CLIs make conversation folders then, and a
/// folder with conversations of its own is not used.
pub(in crate::modules::agent_usage) fn ready(
    dir: &Path,
    account: &Profile,
    home: Option<&Path>,
) -> Result<PathBuf, String> {
    let (_, agent) = accounts(&account.provider).ok_or(UNKNOWN)?;
    let own = path(dir, &account.reference);
    prepare(&own, &default_of(agent, home.ok_or(NOT_READY)?), agent)?;
    Ok(own)
}

/// Makes the folder ready for a start. Nothing that is already there is
/// replaced or removed, and nothing is copied.
pub(super) fn prepare(own: &Path, shared: &Path, agent: &Accounts) -> Result<(), String> {
    private_dir(own).map_err(|_| NOT_READY)?;
    let login = own.join(agent.login_file);
    if std::fs::symlink_metadata(&login).is_ok_and(|found| found.is_symlink()) {
        // It would be another account's login under this name.
        return Err(NOT_READY.into());
    }
    for name in agent.conversations {
        let target = shared.join(name);
        std::fs::create_dir_all(&target).map_err(|_| NOT_READY)?;
        link(&target, &own.join(name));
        let same = own.join(name).canonicalize().ok() == target.canonicalize().ok();
        if !same {
            return Err(NOT_READY.into());
        }
    }
    link(&shared.join(agent.hooks_file), &own.join(agent.hooks_file));
    for name in agent.settings {
        let target = shared.join(name);
        if target.exists() {
            link(&target, &own.join(name));
        }
    }
    Ok(())
}

fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for dir in [dir.parent(), Some(dir)].into_iter().flatten() {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Does nothing when the name is taken: a file the agent made there is its own.
fn link(target: &Path, at: &Path) {
    let (Some(around), Some(shared)) = (at.parent(), target.parent()) else {
        return;
    };
    // The folder around it stays the account's own: the login can lie there.
    let _ = std::fs::create_dir_all(around);
    // It is shared as a whole already: a link here would replace the target.
    if around.canonicalize().ok() == shared.canonicalize().ok() {
        return;
    }
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(target, at);
    #[cfg(not(unix))]
    let _ = (target, at);
}
