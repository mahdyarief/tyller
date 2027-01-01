#[cfg(unix)]
use super::login::login_in;
use super::*;
#[cfg(unix)]
use portable_pty::CommandBuilder;
#[cfg(unix)]
use std::ffi::OsString;

fn add(dir: &Path, provider: &str, label: &str) -> Result<String, String> {
    let add = Change::Add {
        provider: provider.into(),
        label: label.into(),
    };
    change(dir, &add)?;
    let profiles = Profiles::load(dir)?;
    let added = profiles.accounts.last().unwrap();
    Ok(added.reference.clone())
}

fn select(dir: &Path, provider: &str, account: Option<&str>) -> Result<(), String> {
    let select = Change::Select {
        provider: provider.into(),
        account: account.map(str::to_owned),
    };
    change(dir, &select)
}

fn parse(value: serde_json::Value) -> Result<Change, serde_json::Error> {
    serde_json::from_value(value)
}

#[cfg(unix)]
#[test]
fn accounts_are_added_renamed_chosen_and_forgotten_by_reference() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let work = add(dir, "codex", "  Work ").unwrap();
    let home = add(dir, "codex", "Home").unwrap();
    assert!(is_reference(&work) && work != home);
    let load = || Profiles::load(dir).unwrap();
    assert_eq!(load().get(&work).unwrap().label, "Work");
    // Without a choice it is the CLI's own login.
    assert!(load().next("codex").is_none());
    select(dir, "codex", Some(&work)).unwrap();
    assert_eq!(load().next("codex").unwrap().reference, work);

    let rename = |label: &str| Change::Rename {
        account: work.clone(),
        label: label.into(),
    };
    assert!(change(dir, &rename("home")).is_err());
    change(dir, &rename("Office")).unwrap();
    assert_eq!(load().next("codex").unwrap().label, "Office");

    let own = folder(dir, &work);
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("auth.json"), "SECRET").unwrap();
    change(
        dir,
        &Change::Forget {
            account: work.clone(),
        },
    )
    .unwrap();
    assert!(load().get(&work).is_err() && load().next("codex").is_none());
    assert_eq!(std::fs::read(own.join("auth.json")).unwrap(), b"SECRET");
    assert!(select(dir, "codex", Some(&work)).is_err());
    assert_eq!(load().of("codex").count(), 1);
}

#[test]
fn names_references_and_agents_from_a_client_are_checked() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let long = "x".repeat(MAX_LABEL_CHARS + 1);
    for label in ["", "  ", "a\nb", "a\u{202e}b", &long] {
        assert!(add(dir, "codex", label).is_err(), "{label:?}");
    }
    for provider in ["commandcode", "../codex", ""] {
        assert!(add(dir, provider, "Work").is_err(), "{provider}");
    }
    let unknown = "0".repeat(32);
    for account in ["../../.codex", "/etc", "", unknown.as_str()] {
        assert!(select(dir, "codex", Some(account)).is_err());
        let account = account.to_owned();
        assert!(login(dir, &account).is_err());
        assert!(change(
            dir,
            &Change::SignIn {
                account: account.clone()
            }
        )
        .is_err());
        assert!(change(dir, &Change::Forget { account }).is_err());
    }
    assert!(!dir.join(FOLDERS).exists());
    // A client can name no folder, and nothing it does not know.
    for value in [
        serde_json::json!({"type":"add","provider":"codex","label":"a","path":"/tmp"}),
        serde_json::json!({"type":"forget"}),
        serde_json::json!({"type":"delete","account":"a"}),
    ] {
        assert!(parse(value).is_err());
    }
    let own = parse(serde_json::json!({"type":"select","provider":"codex","account":null}));
    assert!(matches!(own.unwrap(), Change::Select { account: None, .. }));
}

#[test]
fn a_reference_edited_in_the_file_never_becomes_a_path() {
    let temp = tempfile::tempdir().unwrap();
    let bad = r#"{"accounts":[{"reference":"../../x","provider":"codex","label":"x"}],
        "next":{"codex":"../../x"}}"#;
    std::fs::write(temp.path().join(FILE), bad).unwrap();
    let profiles = Profiles::load(temp.path()).unwrap();
    assert!(profiles.accounts.is_empty() && profiles.next("codex").is_none());
    std::fs::write(temp.path().join(FILE), "{").unwrap();
    assert_eq!(Profiles::load(temp.path()).unwrap_err(), UNREADABLE);
}

#[cfg(unix)]
#[test]
fn an_account_shares_conversations_and_settings_but_never_the_login() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    let shared = home.join(".codex");
    std::fs::create_dir_all(shared.join("sessions")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(shared.join("auth.json"), "SECRET-default").unwrap();
    std::fs::write(shared.join("config.toml"), "model = \"x\"").unwrap();
    std::fs::write(shared.join("something-new.json"), "SECRET-new").unwrap();
    let work = add(&dir, "codex", "Work").unwrap();
    let own = folder(&dir, &work);
    login_in(&dir, &home, &work).unwrap();

    let mode = own.metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    assert!(!own.join("auth.json").exists());
    // Only what is on the list is shared, so a new secret file is not.
    assert!(!own.join("something-new.json").exists());
    std::fs::write(shared.join("sessions/one.jsonl"), "talk").unwrap();
    assert_eq!(
        std::fs::read(own.join("sessions/one.jsonl")).unwrap(),
        b"talk"
    );
    assert!(own.join("config.toml").exists());
    // Hooks turned on later reach it too.
    std::fs::write(shared.join("hooks.json"), "{}").unwrap();
    assert!(own.join("hooks.json").exists());

    // The next start changes nothing of what the agent wrote.
    std::fs::write(own.join("auth.json"), "SECRET-own").unwrap();
    login_in(&dir, &home, &work).unwrap();
    assert_eq!(std::fs::read(own.join("auth.json")).unwrap(), b"SECRET-own");
    assert_eq!(
        std::fs::read(shared.join("auth.json")).unwrap(),
        b"SECRET-default"
    );

    // Someone linked the default login into it: not used under this name.
    std::fs::remove_file(own.join("auth.json")).unwrap();
    std::os::unix::fs::symlink(shared.join("auth.json"), own.join("auth.json")).unwrap();
    assert!(login_in(&dir, &home, &work).is_err());
}

#[cfg(unix)]
#[test]
fn an_account_with_conversations_of_its_own_is_not_used() {
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    std::fs::create_dir_all(&dir).unwrap();
    let work = add(&dir, "codex", "Work").unwrap();
    let sessions = folder(&dir, &work).join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("mine.jsonl"), "talk").unwrap();
    let error = login_in(&dir, &home, &work).err().unwrap();
    assert!(!error.contains('/'), "{error}");
    assert!(sessions.join("mine.jsonl").exists());
}

#[cfg(unix)]
#[test]
fn a_login_sets_its_folder_and_drops_the_login_of_this_computer() {
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    std::fs::create_dir_all(&dir).unwrap();
    let work = add(&dir, "codex", "Work").unwrap();
    let mut command = CommandBuilder::new("codex");
    command.env("OPENAI_API_KEY", "SECRET");
    command.env("CLAUDE_CONFIG_DIR", "/kept");
    command.env_remove("CODEX_SQLITE_HOME");
    let login = login_in(&dir, &home, &work).unwrap();
    let mut placed = command.clone();
    placed.env("CODEX_SQLITE_HOME", "/chosen");
    login.apply(&mut placed);
    assert_eq!(placed.get_env("CODEX_SQLITE_HOME").unwrap(), "/chosen");
    login.apply(&mut command);
    assert!(command.get_env("OPENAI_API_KEY").is_none());
    assert_eq!(command.get_env("CLAUDE_CONFIG_DIR").unwrap(), "/kept");
    assert_eq!(command.get_env("CODEX_HOME").unwrap(), folder(&dir, &work));
    assert_eq!(
        command.get_env("CODEX_SQLITE_HOME").unwrap(),
        &home.join(".codex")
    );
}

#[cfg(unix)]
fn launch(argv: &[&str], env: &[(&str, &str)]) -> crate::modules::agent_adapters::Launch {
    let pair = |(name, value): &(&str, &str)| (name.to_string(), value.to_string());
    crate::modules::agent_adapters::Launch {
        command: String::new(),
        argv: argv.iter().map(|arg| arg.to_string()).collect(),
        env: env.iter().map(pair).collect(),
        manual: true,
        auto: false,
    }
}

#[cfg(unix)]
#[test]
fn a_start_uses_the_chosen_account_or_says_why_it_cannot() {
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    std::fs::create_dir_all(&dir).unwrap();
    let next = |provider: &str, launch: &_| next_login_in(&dir, &home, provider, launch);
    let codex = launch(&["/usr/bin/codex", "brief"], &[]);
    let work = add(&dir, "codex", "Work").unwrap();
    // Nothing chosen: the environment stays as it is.
    assert!(next("codex", &codex).unwrap().is_none());
    let own_home = launch(&["codex"], &[("CODEX_HOME", "/somewhere")]);
    assert!(next("codex", &own_home).unwrap().is_none());

    select(&dir, "codex", Some(&work)).unwrap();
    let login = next("codex", &codex).unwrap().unwrap();
    assert_eq!(login.profile.reference, work);
    // A custom agent that runs the same program uses the same login.
    assert!(next("my-agent", &codex).unwrap().is_some());
    for (provider, program) in [("claude", "claude"), ("agy", "agy"), ("x", "x")] {
        assert!(next(provider, &launch(&[program], &[])).unwrap().is_none());
    }
    // It would run as someone else than the panel says.
    let other = [
        own_home,
        launch(&["codex"], &[("OPENAI_API_KEY", "SECRET")]),
        launch(&["wrapper", "codex"], &[]),
        launch(&[], &[]),
    ];
    for launch in &other {
        let error = next("codex", launch).err().unwrap();
        assert!(error.contains("Work"), "{error}");
        assert!(!error.contains("SECRET") && !error.contains("/somewhere"));
    }
    // An unreadable list must not turn into the default login.
    std::fs::write(dir.join(FILE), "{").unwrap();
    assert!(next("codex", &codex).is_err());
}

#[cfg(unix)]
#[test]
fn starts_at_the_same_time_each_get_one_whole_account() {
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    std::fs::create_dir_all(&dir).unwrap();
    let refs = ["Work", "Home"].map(|label| add(&dir, "codex", label).unwrap());
    select(&dir, "codex", Some(&refs[0])).unwrap();
    let codex = launch(&["codex"], &[]);
    std::thread::scope(|scope| {
        for turn in 0..8 {
            let (dir, home, refs, codex) = (&dir, &home, &refs, &codex);
            scope.spawn(move || select(dir, "codex", Some(&refs[turn % 2])).unwrap());
            scope.spawn(move || {
                let login = next_login_in(dir, home, "codex", codex).unwrap().unwrap();
                let mut command = CommandBuilder::new("codex");
                login.apply(&mut command);
                let own = folder(dir, &login.profile.reference);
                assert_eq!(command.get_env("CODEX_HOME").unwrap(), own);
                assert!(own.join("sessions").is_dir());
            });
        }
    });
}

#[cfg(unix)]
#[test]
fn a_claude_account_keeps_its_own_login_and_shares_the_rest() {
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    let shared = home.join(".claude");
    std::fs::create_dir_all(shared.join("projects/one")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(shared.join(".credentials.json"), "SECRET").unwrap();
    std::fs::write(home.join(".claude.json"), "SECRET").unwrap();
    std::fs::write(shared.join("projects/one/a.jsonl"), "talk").unwrap();
    std::fs::write(shared.join("settings.json"), r#"{"env":{"EDITOR":"vi"}}"#).unwrap();
    let work = add(&dir, "claude", "Work").unwrap();
    // The same name may be used for another agent.
    let codex = add(&dir, "codex", "Work").unwrap();
    assert!(select(&dir, "claude", Some(&codex)).is_err());
    select(&dir, "claude", Some(&work)).unwrap();

    let start =
        |env: &[(&str, &str)]| next_login_in(&dir, &home, "claude", &launch(&["claude"], env));
    let login = start(&[]).unwrap().unwrap();
    assert_eq!(login.command(), "claude");
    let own = folder(&dir, &work);
    for private in [".credentials.json", ".claude.json"] {
        assert!(!own.join(private).exists(), "{private}");
    }
    let talk = std::fs::read(own.join("projects/one/a.jsonl")).unwrap();
    assert_eq!(talk, b"talk");
    let mut command = CommandBuilder::new("claude");
    command.env("ANTHROPIC_API_KEY", "SECRET");
    command.env("CODEX_HOME", "/kept");
    login.apply(&mut command);
    assert_eq!(command.get_env("CLAUDE_CONFIG_DIR").unwrap(), own);
    assert!(command.get_env("ANTHROPIC_API_KEY").is_none());
    assert_eq!(command.get_env("CODEX_HOME").unwrap(), "/kept");
    // Codex has no choice, so it stays with its own login.
    let other = launch(&["codex"], &[]);
    assert!(next_login_in(&dir, &home, "codex", &other)
        .unwrap()
        .is_none());

    assert!(start(&[("ANTHROPIC_BASE_URL", "https://x.test")]).is_err());
    for settings in [
        r#"{"apiKeyHelper":"SECRET"}"#,
        r#"{"env":{"ANTHROPIC_AUTH_TOKEN":"SECRET"}}"#,
    ] {
        std::fs::write(shared.join("settings.json"), settings).unwrap();
        let error = start(&[]).err().unwrap();
        assert!(
            error.contains("Work") && !error.contains("SECRET"),
            "{error}"
        );
    }
}

/// Its login and its conversations lie in the same folder below its own.
#[cfg(unix)]
#[test]
fn an_agy_account_is_named_by_an_option_and_keeps_its_login_out_of_the_keyring() {
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    let shared = home.join(".gemini");
    let cli = shared.join("antigravity-cli");
    std::fs::create_dir_all(cli.join("conversations")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(cli.join("antigravity-oauth-token"), "SECRET").unwrap();
    std::fs::write(cli.join("conversations/one.db"), "talk").unwrap();
    std::fs::write(cli.join("settings.json"), "{}").unwrap();
    std::fs::write(cli.join("new-secret.json"), "SECRET").unwrap();
    let work = add(&dir, "agy", "Work").unwrap();
    select(&dir, "agy", Some(&work)).unwrap();
    let start =
        |argv: &[&str], env: &[(&str, &str)]| next_login_in(&dir, &home, "agy", &launch(argv, env));
    let login = start(&["agy"], &[]).unwrap().unwrap();
    let own = folder(&dir, &work);
    let own_cli = own.join("antigravity-cli");
    assert!(!own_cli.is_symlink());
    for private in ["antigravity-oauth-token", "new-secret.json"] {
        assert!(!own_cli.join(private).exists(), "{private}");
    }
    let talk = std::fs::read(own_cli.join("conversations/one.db")).unwrap();
    assert_eq!(talk, b"talk");
    assert!(own_cli.join("settings.json").exists());
    // The whole folder is shared, so nothing is put in the default one.
    assert_eq!(std::fs::read_dir(shared.join("config")).unwrap().count(), 0);
    std::fs::write(shared.join("config/hooks.json"), "{}").unwrap();
    assert!(own.join("config/hooks.json").exists());

    // The worker gets the option before its own words, and no other login.
    let option = format!("--gemini_dir={}", own.display());
    let mut command = CommandBuilder::new("/usr/bin/agy");
    command.args(["--mode", "auto"]);
    command.env("GEMINI_API_KEY", "SECRET");
    login.apply(&mut command);
    let argv = ["/usr/bin/agy", &option, "--mode", "auto"];
    assert_eq!(command.get_argv(), &argv.map(OsString::from));
    let kept = command.get_env("AGY_CLI_FORCE_FILE_TOKEN_STORAGE");
    assert_eq!(kept.unwrap(), "1");
    assert!(command.get_env("GEMINI_API_KEY").is_none());
    // A terminal's shell does not know the option.
    let mut shell = CommandBuilder::new("/bin/sh");
    login.apply(&mut shell);
    assert_eq!(shell.get_argv(), &["/bin/sh"].map(OsString::from));
    let sign_in = login.sign_in().unwrap().unwrap();
    assert_eq!(sign_in, ["agy", &option, "login"]);

    for (argv, env) in [
        (vec!["agy", "--gemini_dir=/somewhere"], vec![]),
        (vec!["agy", "--gemini_dir", "/somewhere"], vec![]),
        (vec!["agy"], vec![("AGY_LLM_GATEWAY_URL", "https://x.test")]),
        (vec!["wrapper", "agy"], vec![]),
    ] {
        let error = start(&argv, &env).err().unwrap();
        assert!(error.contains("Work") && !error.contains("/somewhere"));
    }
    // The CLI's own login gets no option.
    select(&dir, "agy", None).unwrap();
    assert!(start(&["agy"], &[]).unwrap().is_none());
}
