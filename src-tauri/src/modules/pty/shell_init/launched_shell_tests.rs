use super::*;

#[test]
fn wsl_preserves_the_resolved_shell_instead_of_the_launcher() {
    for shell in [
        "/usr/bin/pwsh",
        "/bin/bash",
        "/usr/bin/fish",
        "/usr/bin/unknown",
    ] {
        let mut cmd = CommandBuilder::new("wsl.exe");
        cmd.env("TYLLER_WSL_LOGIN_SHELL", shell);
        assert_eq!(launched_shell(&mut cmd), shell);
        assert!(cmd.get_env("TYLLER_WSL_LOGIN_SHELL").is_none());
    }
    let mut direct = CommandBuilder::new("powershell.exe");
    assert_eq!(launched_shell(&mut direct), "powershell.exe");
}
