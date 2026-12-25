//! The app's shell integration scripts, set up on a server the way the app
//! sets them up locally: the same files, under the server user's home.
//!
//! Shared by `tyller-agent` (a server's terminals) and the app's own spawn path,
//! so there is one copy of the scripts and one copy of the rules.

    use std::io;
    use std::path::Path;

    use portable_pty::CommandBuilder;

    const ZSHENV: &str = include_str!("scripts/zshenv.zsh");
    const ZPROFILE: &str = include_str!("scripts/zprofile.zsh");
    const ZLOGIN: &str = include_str!("scripts/zlogin.zsh");
    const ZSHRC: &str = include_str!("scripts/zshrc.zsh");
    const BASHRC: &str = include_str!("scripts/bashrc.bash");
    const FISH_INIT: &str = include_str!("scripts/init.fish");
    const FISH_REINSTALL_PROMPT: &str =
        "functions -q __tyller_install_prompt; and __tyller_install_prompt";

    /// What a shell is started with, and the files it reads.
    #[derive(Debug, Default, PartialEq, Eq)]
    pub struct Setup {
        pub args: Vec<String>,
        pub env: Vec<(String, String)>,
        pub env_remove: Vec<String>,
        pub files: Vec<(String, &'static str)>,
    }

    impl Setup {
        pub fn apply(&self, cmd: &mut CommandBuilder) {
            cmd.args(&self.args);
            for (key, value) in &self.env {
                cmd.env(key, value);
            }
            for key in &self.env_remove {
                cmd.env_remove(key);
            }
        }
    }

    /// The setup for the shell at `shell_path`, with files under `home`.
    /// `zdotdir` is the agent's own `ZDOTDIR` (the user's, on a server).
    pub fn setup(shell_path: &str, home: &str, zdotdir: Option<&str>) -> Setup {
        let home = home.trim_end_matches('/');
        let root = format!("{home}/.cache/tyller/shell-integration");
        let mut setup = Setup::default();
        match shell_path.rsplit('/').next().unwrap_or("") {
            "zsh" => {
                let dir = format!("{root}/zsh");
                setup.files = vec![
                    (format!("{dir}/.zshenv"), ZSHENV),
                    (format!("{dir}/.zprofile"), ZPROFILE),
                    (format!("{dir}/.zlogin"), ZLOGIN),
                    (format!("{dir}/.zshrc"), ZSHRC),
                ];
                match zdotdir.filter(|user| !user.is_empty() && *user != dir) {
                    Some(user) => setup
                        .env
                        .push(("TYLLER_USER_ZDOTDIR".into(), user.to_string())),
                    None => setup.env_remove.push("TYLLER_USER_ZDOTDIR".into()),
                }
                setup.env.push(("ZDOTDIR".into(), dir));
                setup.args.push("-l".into());
            }
            "bash" => {
                let rc = format!("{root}/bash/bashrc");
                setup.files = vec![(rc.clone(), BASHRC)];
                // bash ignores --rcfile under -l; the rcfile sources the
                // login files itself.
                setup.args = vec!["--rcfile".into(), rc, "-i".into()];
            }
            "fish" => {
                setup.files = vec![(format!("{home}/.config/fish/conf.d/tyller.fish"), FISH_INIT)];
                // fish 4 writes its own prompt marks; ours would double them.
                setup
                    .env
                    .push(("fish_features".into(), "no-mark-prompt".into()));
                setup.args = vec!["-i".into(), "-C".into(), FISH_REINSTALL_PROMPT.into()];
            }
            _ => {}
        }
        setup
    }

    /// Writes the setup's files, each replaced atomically (a shell starting
    /// at the same time must never read half of one). Line ends are made
    /// Unix ones: an agent built from a Windows checkout carries the scripts
    /// with CRLF, which bash on the server refuses.
    pub fn write(setup: &Setup) -> io::Result<()> {
        for (path, content) in &setup.files {
            let content = content.replace("\r\n", "\n");
            let path = Path::new(path);
            if std::fs::read_to_string(path).is_ok_and(|existing| existing == content) {
                continue;
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension("__tyller_tmp__");
            std::fs::write(&tmp, &content)?;
            if let Err(error) = std::fs::rename(&tmp, path) {
                let _ = std::fs::remove_file(&tmp);
                return Err(error);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn each_shell_gets_the_apps_integration_under_the_servers_home() {
            let zsh = setup("/usr/bin/zsh", "/home/me/", None);
            let dir = "/home/me/.cache/tyller/shell-integration/zsh";
            assert_eq!(zsh.args, ["-l"]);
            assert_eq!(zsh.env, [("ZDOTDIR".to_string(), dir.to_string())]);
            assert_eq!(zsh.env_remove, ["TYLLER_USER_ZDOTDIR"]);
            assert_eq!(zsh.files.len(), 4);
            assert!(zsh.files.iter().all(|(path, _)| path.starts_with(dir)));

            let own = setup("/bin/zsh", "/home/me", Some("/home/me/.zsh"));
            assert!(own
                .env
                .contains(&("TYLLER_USER_ZDOTDIR".into(), "/home/me/.zsh".into())));
            // A zsh inside a Tyller terminal: ZDOTDIR is ours, not the user's.
            let nested = setup("/bin/zsh", "/home/me", Some(dir));
            assert_eq!(nested.env_remove, ["TYLLER_USER_ZDOTDIR"]);

            let bash = setup("/bin/bash", "/home/me", None);
            assert_eq!(
                bash.args,
                [
                    "--rcfile",
                    "/home/me/.cache/tyller/shell-integration/bash/bashrc",
                    "-i"
                ]
            );
            assert_eq!(bash.files[0].1, BASHRC);

            let fish = setup("/usr/local/bin/fish", "/home/me", None);
            assert_eq!(fish.files[0].0, "/home/me/.config/fish/conf.d/tyller.fish");
            assert_eq!(fish.args[..2], ["-i", "-C"]);

            assert_eq!(setup("/bin/sh", "/home/me", None), Setup::default());
        }

        #[test]
        fn files_are_written_once_and_left_when_unchanged() {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().to_string_lossy().replace('\\', "/");
            let bash = setup("/bin/bash", &home, None);
            write(&bash).unwrap();
            let rc = &bash.files[0].0;
            let written = std::fs::read_to_string(rc).unwrap();
            assert_eq!(written, BASHRC.replace("\r\n", "\n"));
            assert!(
                !written.contains('\r'),
                "Unix line ends whatever the checkout"
            );
            let stamp = std::fs::metadata(rc).unwrap().modified().unwrap();
            write(&bash).unwrap();
            assert_eq!(std::fs::metadata(rc).unwrap().modified().unwrap(), stamp);
        }
    }
