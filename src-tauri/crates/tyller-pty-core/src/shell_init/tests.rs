use std::ffi::OsStr;

use portable_pty::CommandBuilder;

use super::{apply_common, cmd_prompt, sanitize_shell_override, ShellControlEnv};

#[test]
fn cmd_prompt_reports_the_cwd_before_the_users_own_prompt() {
    assert_eq!(
        cmd_prompt("BOX-1", None),
        "$E]7;file://BOX-1/$P$E\\$P$G".to_string()
    );
    assert_eq!(
        cmd_prompt("BOX-1", Some("  [$P] $G ")),
        "$E]7;file://BOX-1/$P$E\\[$P] $G".to_string()
    );
    assert_eq!(cmd_prompt("", Some("")), "$E]7;file:///$P$E\\$P$G");
}

#[test]
fn cmd_prompt_is_not_stacked_and_keeps_the_host_inert() {
    let once = cmd_prompt("BOX", None);
    assert_eq!(cmd_prompt("BOX", Some(&once)), once);
    // The host is spliced into an escape sequence: nothing but a name survives.
    assert_eq!(
        cmd_prompt("a$E]52;c;x$E\\b", None),
        "$E]7;file://aE52cxEb/$P$E\\$P$G"
    );
}

#[test]
fn rejects_non_enumerated_override() {
    let exe = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(sanitize_shell_override(Some(exe)), None);
}

#[test]
fn empty_or_missing_override_is_none() {
    assert_eq!(sanitize_shell_override(Some("   ".into())), None);
    assert_eq!(sanitize_shell_override(None), None);
}

#[test]
fn common_env_sets_terminal_basics_without_control_context() {
    let mut command = CommandBuilder::new("shell");
    command.env_clear();
    apply_common(&mut command, None, false, None);

    assert_eq!(command.get_env("TERM"), Some(OsStr::new("xterm-256color")));
    assert_eq!(command.get_env("COLORTERM"), Some(OsStr::new("truecolor")));
    assert_eq!(command.get_env("TYLLER_TERMINAL"), Some(OsStr::new("1")));
    assert_eq!(command.get_env("TYLLER_BLOCKS"), None);
    assert_eq!(command.get_env("TYLLER_CONTROL_ADDR"), None);
    assert_eq!(command.get_env("TYLLER_CONTROL_TOKEN"), None);
    assert_eq!(command.get_env("TYLLER_PANE_ID"), None);
}

#[test]
fn block_mode_follows_the_pane_even_if_the_parent_enabled_it() {
    let mut command = CommandBuilder::new("shell");
    command.env("TYLLER_BLOCKS", "1");
    apply_common(&mut command, None, false, None);
    assert_eq!(command.get_env("TYLLER_BLOCKS"), None);

    apply_common(&mut command, None, true, None);
    assert_eq!(command.get_env("TYLLER_BLOCKS"), Some(OsStr::new("1")));
}

#[test]
fn common_env_includes_authenticated_caller_context() {
    let mut command = CommandBuilder::new("shell");
    let control = ShellControlEnv {
        address: "127.0.0.1:1234".into(),
        token: "secret".into(),
        pane_id: 42,
        cli_path: Some("/app/tyller-cli".into()),
        cli_bin_dir: Some(std::path::PathBuf::from("/app/bin")),
    };
    apply_common(&mut command, None, false, Some(&control));

    assert_eq!(
        command.get_env("TYLLER_CONTROL_ADDR"),
        Some(OsStr::new("127.0.0.1:1234"))
    );
    assert_eq!(
        command.get_env("TYLLER_CONTROL_TOKEN"),
        Some(OsStr::new("secret"))
    );
    assert_eq!(command.get_env("TYLLER_PANE_ID"), Some(OsStr::new("42")));
    assert_eq!(
        command.get_env("TYLLER_CLI"),
        Some(OsStr::new("/app/tyller-cli"))
    );
    assert_eq!(
        command
            .get_env("PATH")
            .and_then(|path| std::env::split_paths(path).next()),
        Some(std::path::PathBuf::from("/app/bin"))
    );
}

#[test]
fn powershell_profile_guard_is_strictmode_safe() {
    const PROFILE: &str = include_str!("../scripts/profile.ps1");
    assert!(
        PROFILE.contains("Test-Path Variable:global:__TYLLER_HOOKS_LOADED"),
        "must probe the variable drive; reading an unset $global: throws under StrictMode (#930)"
    );
    assert!(
        !PROFILE.contains("if ($global:__TYLLER_HOOKS_LOADED)"),
        "bare $global:__TYLLER_HOOKS_LOADED boolean test is the #930 crash"
    );
    assert!(
        PROFILE.contains("$global:__TYLLER_HOOKS_LOADED) { return }"),
        "re-entry guard must still require a truthy marker value"
    );
    assert!(
        PROFILE.contains("Test-Path Variable:LASTEXITCODE"),
        "prompt must not read an unset $LASTEXITCODE under StrictMode"
    );
    assert!(
        PROFILE.contains("$promptStatus = $?"),
        "prompt must capture $? before probing LASTEXITCODE / installing readline"
    );
    assert!(
        PROFILE.contains("if ($promptStatus) { 0 } else { 1 }"),
        "fallback exit code must use the captured $? value"
    );
}

#[cfg(unix)]
#[test]
fn an_empty_prompt_command_array_keeps_the_bash_hook() {
    use std::path::Path;
    use std::process::{Command, Stdio};

    if !Path::new("/bin/bash").exists() {
        return;
    }
    let Ok(version) = Command::new("/bin/bash")
        .args(["-c", "echo $((BASH_VERSINFO[0]*100+BASH_VERSINFO[1]))"])
        .output()
    else {
        return;
    };
    if String::from_utf8_lossy(&version.stdout)
        .trim()
        .parse::<u32>()
        .unwrap_or(0)
        < 501
    {
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(".bashrc"), "PROMPT_COMMAND=()\n").unwrap();
    let rc = dir.path().join("rc");
    std::fs::write(&rc, include_str!("../scripts/bashrc.bash")).unwrap();

    let output = Command::new("/bin/bash")
        .args([
            "--rcfile",
            rc.to_str().unwrap(),
            "-i",
            "-c",
            "type -t _tyller_command",
        ])
        .env("HOME", dir.path())
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout).ends_with("function\n"),
        "stdout: {:?}",
        String::from_utf8_lossy(&output.stdout)
    );
}
