//! The app's side of [`tyller_pty_core::shell_init`], which builds the shell
//! command: the control settings with their hook key, the refusal of an SSH
//! workspace, and the shells offered on Windows.

use portable_pty::CommandBuilder;
use tyller_pty_core::shell_init as core_shell;
#[cfg(windows)]
pub use tyller_pty_core::shell_init::windows_shell_path;
pub use tyller_pty_core::shell_init::{detect_shell_name, launched_shell};

use crate::modules::control::{hook_key, ShellControlEnv};
use crate::modules::workspace::WorkspaceEnv;

#[cfg(windows)]
mod windows;

pub fn build_command(
    cwd: Option<String>,
    workspace: WorkspaceEnv,
    blocks: bool,
    shell: Option<String>,
    control: Option<ShellControlEnv>,
) -> Result<CommandBuilder, String> {
    // Never build a local command for an SSH workspace: a saved or
    // restored environment must not silently fall back to this host.
    #[cfg(unix)]
    if workspace.is_ssh() {
        return Err("SSH workspace cannot spawn a local shell".into());
    }
    // A shell inside WSL gets no control settings.
    #[cfg(windows)]
    let control = control.filter(|_| !workspace.is_wsl());
    let key = control.as_ref().map(|control| hook_key(&control.token));
    let control = control.map(|control| core_shell::ShellControlEnv {
        address: control.address,
        token: control.token,
        pane_id: control.pane_id,
        cli_path: control.cli_path,
        cli_bin_dir: control.cli_bin_dir,
    });
    #[cfg(unix)]
    let mut cmd = core_shell::build_command(cwd, workspace, blocks, shell, control)?;
    #[cfg(windows)]
    let mut cmd = {
        let shell = windows::sanitize_shell_override(shell);
        core_shell::build_with_checked_shell(cwd, workspace, blocks, shell, control)?
    };
    if let Some(key) = key {
        cmd.env("TYLLER_HOOK_KEY", key);
    }
    Ok(cmd)
}

// The core's struct, declared again because the core has no `specta` for the
// generated bindings.
#[derive(serde::Serialize, specta::Type)]
pub struct ShellInfo {
    pub name: String,
    pub path: String,
    /// True when Tyller injects OSC 7/133 integration for this shell (cwd
    /// tracking, command blocks, agent detection). Others spawn bare.
    pub integrated: bool,
}

pub fn list_shells() -> Vec<ShellInfo> {
    #[cfg(unix)]
    {
        core_shell::list_shells()
            .into_iter()
            .map(|shell| ShellInfo {
                name: shell.name,
                path: shell.path,
                integrated: shell.integrated,
            })
            .collect()
    }
    #[cfg(windows)]
    {
        windows::list_shells()
    }
}

#[cfg(all(test, unix))]
mod tests;
