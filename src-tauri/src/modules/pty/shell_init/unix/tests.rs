use super::*;

#[test]
fn classify_maps_known_shells() {
    assert!(matches!(Shell::classify("/bin/zsh"), Shell::Zsh));
    assert!(matches!(Shell::classify("/usr/bin/bash"), Shell::Bash));
    assert!(matches!(
        Shell::classify("/opt/homebrew/bin/fish"),
        Shell::Fish
    ));
    assert!(matches!(Shell::classify("/bin/sh"), Shell::Other));
    assert!(matches!(Shell::classify("/usr/bin/nu"), Shell::Other));
}

#[cfg(unix)]
#[test]
fn the_same_shell_through_a_linked_directory_is_listed_once() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("bash"), b"").unwrap();
    std::os::unix::fs::symlink(real.join("bash"), real.join("rbash")).unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let candidates = vec![
        link.join("bash").to_string_lossy().into_owned(),
        real.join("bash").to_string_lossy().into_owned(),
        real.join("rbash").to_string_lossy().into_owned(),
    ];
    let kept = dedup_candidates(candidates);
    assert_eq!(
        kept.len(),
        2,
        "bash once (first spelling), rbash separate: {kept:?}"
    );
    assert_eq!(kept[0], link.join("bash").to_string_lossy().into_owned());
    assert!(kept[1].ends_with("rbash"));
}

#[test]
fn resolve_uses_an_existing_override() {
    let exe = std::env::current_exe().unwrap();
    let path = exe.to_string_lossy().into_owned();
    let (_, resolved) = Shell::resolve(Some(path.clone()));
    assert_eq!(resolved, path);
}

#[test]
fn resolve_falls_back_when_override_missing() {
    let (_, path) = Shell::resolve(Some("/no/such/shell/xyz".into()));
    assert!(!path.is_empty());
    assert_ne!(path, "/no/such/shell/xyz");
}

#[test]
fn resolve_falls_back_on_empty_override() {
    let (_, fallback) = Shell::resolve(Some("   ".into()));
    let (_, detected) = Shell::detect();
    assert_eq!(fallback, detected);
}

#[test]
fn the_users_zdotdir_survives_a_tyller_started_from_an_integrated_zsh() {
    let integration = Path::new("/cache/tyller/shell-integration/zsh");
    assert_eq!(
        user_zdotdir_for(Some("/home/me/.config/zsh"), integration),
        UserZdotdir::Set("/home/me/.config/zsh".into())
    );
    // Launched by a command in another Tyller terminal: keep the
    // TYLLER_USER_ZDOTDIR it inherited.
    assert_eq!(
        user_zdotdir_for(Some("/cache/tyller/shell-integration/zsh"), integration),
        UserZdotdir::Keep
    );
    assert_eq!(user_zdotdir_for(None, integration), UserZdotdir::Clear);
    assert_eq!(user_zdotdir_for(Some(""), integration), UserZdotdir::Clear);
}

#[test]
fn zsh_starts_from_the_integration_dir_and_forgets_a_stale_user_zdotdir() {
    let mut cmd = CommandBuilder::new("/bin/zsh");
    cmd.env("TYLLER_USER_ZDOTDIR", "/left/over/from/a/parent/terminal");
    apply_shell_init(&mut cmd, &Shell::Zsh, "/bin/zsh");
    let zdotdir = cmd.get_env("ZDOTDIR").expect("ZDOTDIR is set");
    assert!(Path::new(zdotdir).ends_with("shell-integration/zsh"));
    assert!(cmd.get_argv().iter().any(|arg| arg == "-l"));
    match std::env::var("ZDOTDIR") {
        Ok(user) if !user.is_empty() && Path::new(&user) != Path::new(zdotdir) => {
            assert_eq!(
                cmd.get_env("TYLLER_USER_ZDOTDIR"),
                Some(std::ffi::OsStr::new(&user))
            );
        }
        _ => assert_eq!(cmd.get_env("TYLLER_USER_ZDOTDIR"), None),
    }
    for file in [".zshenv", ".zprofile", ".zshrc", ".zlogin"] {
        assert!(Path::new(zdotdir).join(file).is_file(), "{file}");
    }
}

#[test]
fn builds_unix_fish_launch_with_post_config_rewrap() {
    let mut cmd = CommandBuilder::new("/usr/bin/fish");
    apply_shell_init(&mut cmd, &Shell::Fish, "/usr/bin/fish");
    let argv: Vec<_> = cmd
        .get_argv()
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        argv,
        vec![
            "/usr/bin/fish".to_string(),
            "-i".to_string(),
            "-C".to_string(),
            super::super::FISH_REINSTALL_PROMPT.to_string(),
        ]
    );
}
