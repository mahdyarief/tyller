use super::*;

#[test]
fn builds_wsl_zsh_launch_spec_with_env_and_login() {
    let spec = build_wsl_launch_spec(
        Some("/home/vinicios/repo"),
        "Ubuntu",
        "/usr/bin/zsh",
        ShellKind::Zsh,
        WslShellIntegration::Zsh {
            zdotdir: "/home/vinicios/.cache/tyller/shell-integration/zsh".into(),
            user_zdotdir: None,
        },
    );
    assert_eq!(
        spec.args,
        vec![
            "-d".to_string(),
            "Ubuntu".to_string(),
            "--cd".to_string(),
            "/home/vinicios/repo".to_string(),
            "--exec".to_string(),
            "env".to_string(),
            "ZDOTDIR=/home/vinicios/.cache/tyller/shell-integration/zsh".to_string(),
            "/usr/bin/zsh".to_string(),
            "-l".to_string(),
        ]
    );
}

#[test]
fn builds_wsl_zsh_launch_spec_with_user_zdotdir_probe() {
    let spec = build_wsl_launch_spec(
        Some("/home/vinicios/repo"),
        "Ubuntu",
        "/usr/bin/zsh",
        ShellKind::Zsh,
        WslShellIntegration::Zsh {
            zdotdir: "/home/vinicios/.cache/tyller/shell-integration/zsh".into(),
            user_zdotdir: Some("/home/vinicios/.config/zsh".into()),
        },
    );
    assert_eq!(
        spec.args,
        vec![
            "-d".to_string(),
            "Ubuntu".to_string(),
            "--cd".to_string(),
            "/home/vinicios/repo".to_string(),
            "--exec".to_string(),
            "env".to_string(),
            "TYLLER_USER_ZDOTDIR=/home/vinicios/.config/zsh".to_string(),
            "ZDOTDIR=/home/vinicios/.cache/tyller/shell-integration/zsh".to_string(),
            "/usr/bin/zsh".to_string(),
            "-l".to_string(),
        ]
    );
}

#[test]
fn builds_wsl_zsh_launch_spec_without_integration_still_uses_login_shell() {
    let spec = build_wsl_launch_spec(
        Some("/home/vinicios/repo"),
        "Ubuntu",
        "/usr/bin/zsh",
        ShellKind::Zsh,
        WslShellIntegration::None,
    );
    assert_eq!(
        spec.args,
        vec![
            "-d".to_string(),
            "Ubuntu".to_string(),
            "--cd".to_string(),
            "/home/vinicios/repo".to_string(),
            "--exec".to_string(),
            "/usr/bin/zsh".to_string(),
            "-l".to_string(),
        ]
    );
}

#[test]
fn builds_wsl_bash_launch_spec_with_rcfile() {
    let spec = build_wsl_launch_spec(
        Some("/home/vinicios/repo"),
        "Ubuntu",
        "/bin/bash",
        ShellKind::Bash,
        WslShellIntegration::Bash {
            rcfile: "/home/vinicios/.cache/tyller/shell-integration/bash/bashrc".into(),
        },
    );
    assert_eq!(
        spec.args,
        vec![
            "-d".to_string(),
            "Ubuntu".to_string(),
            "--cd".to_string(),
            "/home/vinicios/repo".to_string(),
            "--exec".to_string(),
            "/bin/bash".to_string(),
            "--rcfile".to_string(),
            "/home/vinicios/.cache/tyller/shell-integration/bash/bashrc".to_string(),
            "-i".to_string(),
        ]
    );
}

#[test]
fn builds_wsl_fish_launch_spec_without_init_command() {
    let spec = build_wsl_launch_spec(
        Some("/home/vinicios/repo"),
        "Ubuntu",
        "/usr/bin/fish",
        ShellKind::Fish,
        WslShellIntegration::Fish,
    );
    assert_eq!(
        spec.args,
        vec![
            "-d".to_string(),
            "Ubuntu".to_string(),
            "--cd".to_string(),
            "/home/vinicios/repo".to_string(),
            "--exec".to_string(),
            "env".to_string(),
            "TYLLER_TERMINAL=1".to_string(),
            "fish_features=no-mark-prompt".to_string(),
            "/usr/bin/fish".to_string(),
            "-i".to_string(),
            "-C".to_string(),
            super::super::super::FISH_REINSTALL_PROMPT.to_string(),
        ]
    );
}

#[test]
fn builds_wsl_other_shell_without_integration() {
    let spec = build_wsl_launch_spec(
        None,
        "Ubuntu",
        "/usr/bin/nu",
        ShellKind::Other,
        WslShellIntegration::None,
    );
    assert_eq!(
        spec.args,
        vec![
            "-d".to_string(),
            "Ubuntu".to_string(),
            "--cd".to_string(),
            "~".to_string(),
            "--exec".to_string(),
            "/usr/bin/nu".to_string(),
        ]
    );
}
