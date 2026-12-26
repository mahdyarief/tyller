//! The command a terminal runs.

use std::io;

use portable_pty::CommandBuilder;
use tyller_remote_protocol::message::PtySpec;

#[cfg(unix)]
use tyller_pty_core::integration;

/// A bare program name found on `PATH`. ConPTY's `CreateProcessW` does not
/// search it (the agent runs on Windows only in tests); on Unix the command
/// builder does.
#[cfg(windows)]
fn on_path(program: &str) -> std::ffi::OsString {
    if program.contains(['/', '\\']) {
        return program.into();
    }
    std::env::var_os("PATH")
        .and_then(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(format!("{program}.exe")))
                .find(|candidate| candidate.is_file())
        })
        .map_or_else(|| program.into(), Into::into)
}

#[cfg(not(windows))]
fn on_path(program: &str) -> std::ffi::OsString {
    program.into()
}

/// The command a terminal runs, with the environment the app gives its own
/// terminals (no control endpoint: the app is not on this machine).
pub(super) fn command(
    spec: &PtySpec,
    cwd: &str,
    home: Option<&str>,
) -> io::Result<(CommandBuilder, String)> {
    let (mut cmd, program) = match &spec.command {
        // A single program is the Terminal submenu's chosen shell: run it
        // with Tyller's integration (OSC prompt marks, cwd) instead of as a
        // bare command, matching the default login shell.
        Some(argv) if argv.len() == 1 => {
            let program = argv[0].clone();
            shell_with_integration(&program, home)
        }
        Some(argv) => {
            let program = argv.first().cloned().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "an empty terminal command")
            })?;
            let mut cmd = CommandBuilder::new(on_path(&program));
            cmd.args(&argv[1..]);
            (cmd, program)
        }
        None => login_shell(home),
    };
    cmd.cwd(cwd);
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.env("TYLLER_TERMINAL", "1");
    if spec.blocks {
        cmd.env("TYLLER_BLOCKS", "1");
    }
    let is_utf8 = |value: &str| {
        let value = value.to_ascii_uppercase();
        value.contains("UTF-8") || value.contains("UTF8")
    };
    let utf8 = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|key| std::env::var(key).is_ok_and(|v| is_utf8(&v)));
    if !utf8 {
        cmd.env("LANG", "C.UTF-8");
    }
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    Ok((cmd, program))
}

#[cfg(unix)]
fn login_shell(home: Option<&str>) -> (CommandBuilder, String) {
    let path = std::env::var("SHELL")
        .ok()
        .filter(|shell| !shell.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = CommandBuilder::new(&path);
    match home {
        Some(home) => {
            let zdotdir = std::env::var("ZDOTDIR").ok();
            let setup = integration::setup(&path, home, zdotdir.as_deref());
            match integration::write(&setup) {
                Ok(()) => setup.apply(&mut cmd),
                Err(error) => log::warn!("shell integration for {path} disabled: {error}"),
            }
        }
        None => log::warn!("shell integration for {path} disabled: no home directory"),
    }
    (cmd, path)
}

#[cfg(windows)]
fn login_shell(_home: Option<&str>) -> (CommandBuilder, String) {
    let path = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
    (CommandBuilder::new(&path), path)
}

#[cfg(unix)]
fn shell_with_integration(shell_path: &str, home: Option<&str>) -> (CommandBuilder, String) {
    let path = shell_path.to_string();
    let mut cmd = CommandBuilder::new(on_path(&path));
    match home {
        Some(home) => {
            let zdotdir = std::env::var("ZDOTDIR").ok();
            let setup = integration::setup(&path, home, zdotdir.as_deref());
            match integration::write(&setup) {
                Ok(()) => setup.apply(&mut cmd),
                Err(error) => log::warn!("shell integration for {path} disabled: {error}"),
            }
        }
        None => log::warn!("shell integration for {path} disabled: no home directory"),
    }
    (cmd, path)
}

/// The agent runs on Windows only in tests; its shell has no integration.
#[cfg(windows)]
fn shell_with_integration(shell_path: &str, _home: Option<&str>) -> (CommandBuilder, String) {
    (
        CommandBuilder::new(on_path(shell_path)),
        shell_path.to_string(),
    )
}
