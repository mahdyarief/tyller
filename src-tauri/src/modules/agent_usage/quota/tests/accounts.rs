//! Two accounts of one provider never show each other's quota.

use super::*;
use crate::modules::agent_usage::profiles;

const NOW: u64 = 1_700_000_000_000;

/// One Codex for all accounts: each folder holds its own used percentage, and
/// a file `wait` holds the answer back until it is gone.
#[cfg(unix)]
fn accounts(tag: &str, used: &[(&str, u64)]) -> (PathBuf, impl Fn(&str) -> Deps) {
    let home = temp_home(tag);
    let bin = home.join(".local/bin");
    write_script(
        &bin.join("codex"),
        "while IFS= read -r line; do case \"$line\" in\n\
         *'\"initialize\"'*) echo '{\"id\":1,\"result\":{}}' ;;\n\
         *rateLimits/read*)\n\
           used=$(cat \"$CODEX_HOME/used\"); echo x >> \"$CODEX_HOME/asked\"\n\
           while [ -e \"$CODEX_HOME/wait\" ]; do sleep 0.02; done\n\
           echo \"{\\\"id\\\":2,\\\"result\\\":{\\\"rateLimits\\\":{\\\"primary\\\":{\\\"usedPercent\\\":$used,\\\"windowDurationMins\\\":300}}}}\" ;;\n\
         esac; done",
    );
    for (name, used) in used {
        write_file(&home.join(name).join("used"), &used.to_string());
    }
    let deps = {
        let home = home.clone();
        move |name: &str| Deps {
            path_env: Some(bin.clone().into()),
            codex_timeout: Duration::from_secs(8),
            account: Some(format!("{}-{name}", home.display())),
            folder: Some(home.join(name)),
            ..config(&home, "http://127.0.0.1:1/unused")
        }
    };
    (home, deps)
}

#[cfg(unix)]
fn used(reading: &Reading) -> Option<f64> {
    reading.quotas.first()?["usedPercent"].as_f64()
}

#[cfg(unix)]
fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[test]
fn overlapping_refreshes_of_two_homes_stay_apart() {
    let (home, deps) = accounts("accounts-two", &[("a", 10), ("b", 90)]);
    let (a, b) = (deps("a"), deps("b"));
    write_file(&home.join("a/wait"), "");
    write_file(&home.join("b/wait"), "");
    assert!(reading_with(&a, "codex", false, NOW).pending);
    assert!(reading_with(&b, "codex", false, NOW).pending);
    // The one that was asked last answers first.
    fs::remove_file(home.join("b/wait")).unwrap();
    assert_eq!(used(&wait_done(&b, "codex", NOW)), Some(90.0));
    let waiting = reading_with(&a, "codex", true, NOW);
    assert!(waiting.pending && waiting.quotas.is_empty());
    fs::remove_file(home.join("a/wait")).unwrap();
    assert_eq!(used(&wait_done(&a, "codex", NOW)), Some(10.0));
    assert_eq!(used(&wait_done(&b, "codex", NOW)), Some(90.0));
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn a_late_answer_after_the_account_changed_is_dropped() {
    let (home, deps) = accounts("accounts-late", &[("a", 10), ("b", 90)]);
    let (a, b) = (deps("a"), deps("b"));
    assert_eq!(used(&wait_done(&b, "codex", NOW)), Some(90.0));
    let asked = |n| {
        let log = home.join("a/asked");
        move || fs::read_to_string(&log).unwrap_or_default().lines().count() == n
    };
    write_file(&home.join("a/wait"), "");
    assert!(reading_with(&a, "codex", false, NOW).pending);
    until("the first question", asked(1));

    // Someone signs in to the same folder while the old answer is on its way.
    forget_account(a.account.as_deref().unwrap());
    write_file(&home.join("a/used"), "55");
    let fresh = reading_with(&a, "codex", false, NOW + 1);
    assert!(fresh.pending && fresh.quotas.is_empty());
    until("the second question", asked(2));
    fs::remove_file(home.join("a/wait")).unwrap();
    assert_eq!(used(&wait_done(&a, "codex", NOW + 1)), Some(55.0));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(used(&wait_done(&a, "codex", NOW + 1)), Some(55.0));

    // Removed for good: nothing is written back, and the other one stays.
    write_file(&home.join("a/wait"), "");
    assert!(reading_with(&a, "codex", true, NOW + REUSE_MS + 2).pending);
    until("the third question", asked(3));
    forget_account(a.account.as_deref().unwrap());
    fs::remove_file(home.join("a/wait")).unwrap();
    thread::sleep(Duration::from_millis(200));
    assert!(!slots()
        .by_key
        .values()
        .any(|slot| slot.account == a.account));
    assert_eq!(used(&wait_done(&b, "codex", NOW)), Some(90.0));
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn two_claude_accounts_are_read_from_their_own_folders() {
    let home = temp_home("accounts-claude");
    let bin = home.join(".local/bin");
    write_script(&bin.join("claude"), "cat \"$CLAUDE_CONFIG_DIR/status\"");
    let window = |used: u32| json!({ "five_hour": { "utilization": used } }).to_string();
    let server = Server::start(vec![
        (200, vec![], window(5), 0),
        (200, vec![], window(100), 0),
    ]);
    // The CLI's own login is there too, and is used for neither.
    write_file(
        &home.join(".claude/.credentials.json"),
        &credential("SECRET-own", 9_000_000_000_000),
    );
    let deps = |name: &str, plan: &str| {
        let dir = home.join(name);
        let status = json!({ "loggedIn": true, "subscriptionType": plan });
        write_file(&dir.join("status"), &status.to_string());
        let login = credential(&format!("SECRET-{name}"), 9_000_000_000_000);
        write_file(&dir.join(".credentials.json"), &login);
        Deps {
            path_env: Some(bin.clone().into()),
            account: Some(format!("{}-{name}", home.display())),
            folder: Some(dir),
            ..config(&home, &server.url)
        }
    };
    let (a, b) = (deps("a", "pro"), deps("b", "max"));
    let first = wait_done(&a, "claude", NOW);
    let second = wait_done(&b, "claude", NOW);
    assert_eq!(
        (used(&first), first.plan.as_deref()),
        (Some(5.0), Some("Pro"))
    );
    assert_eq!(second.plan.as_deref(), Some("Max"));
    assert_eq!(second.state, AccountState::Exhausted);
    assert_eq!(used(&wait_done(&a, "claude", NOW)), Some(5.0));
    // A folder without a login says so; it never falls back to the CLI's own.
    fs::remove_file(home.join("b/.credentials.json")).unwrap();
    write_file(&home.join("b/status"), r#"{"loggedIn":false}"#);
    let later = NOW + REUSE_MS;
    assert!(reading_with(&b, "claude", false, later).pending);
    let out = wait_done(&b, "claude", later);
    assert_eq!(out.state, AccountState::SignedOut);
    assert_eq!(server.count(), 2);
    let _ = fs::remove_dir_all(&home);
}

#[cfg(unix)]
#[test]
fn two_agy_accounts_are_read_from_their_own_folders() {
    let home = temp_home("accounts-agy");
    let bin = home.join(".local/bin");
    // Like the real one: the option names the folder, and it writes there.
    write_script(
        &bin.join("agy"),
        "[ \"$1\" = --version ] && echo 1.6.5 && exit\n\
         case \"$1\" in --gemini_dir=*) dir=${1#*=}; shift ;; *) dir=$HOME/.gemini ;; esac\n\
         [ \"$*\" = 'usage --output-format json' ] || exit 2\n\
         [ \"$dir\" = \"$HOME/.gemini\" ] || [ \"$AGY_CLI_FORCE_FILE_TOKEN_STORAGE\" = 1 ] || exit 3\n\
         cat \"$dir/left\" 2>/dev/null || { echo 'Error: Please sign in to view SECRET' >&2; exit 1; }",
    );
    let deps = |name: &str| Deps {
        path_env: Some(bin.clone().into()),
        agy_version_timeout: Duration::from_secs(8),
        agy_timeout: Duration::from_secs(8),
        account: Some(format!("{}-{name}", home.display())),
        folder: Some(home.join(name)),
        ..config(&home, "http://127.0.0.1:1/unused")
    };
    let left = |name: &str, left: f64| {
        let bucket = json!({ "id": "gemini-5h", "name": "5 hour", "window": "5h",
            "remaining_fraction": left, "reset_time": null });
        let data = json!({ "groups": [{ "name": "Gemini", "buckets": [bucket] }] });
        let reply = json!({ "status": "SUCCESS", "command": { "name": "usage", "data": data } });
        write_file(&home.join(name).join("left"), &reply.to_string());
    };
    left("a", 0.75);
    left("b", 0.0);
    let (a, b) = (deps("a"), deps("b"));
    assert!(reading_with(&a, "agy", false, NOW).pending);
    assert_eq!(used(&wait_done(&b, "agy", NOW)), Some(100.0));
    let first = wait_done(&a, "agy", NOW);
    assert_eq!((used(&first), first.state), (Some(25.0), AccountState::Ok));
    let second = wait_done(&b, "agy", NOW);
    assert_eq!(second.state, AccountState::Exhausted);
    // The CLI's own login has no folder option, and nothing to show here.
    let own = Deps {
        account: None,
        folder: None,
        ..deps("own")
    };
    for signed_out in [own, deps("c")] {
        let reading = wait_done(&signed_out, "agy", NOW);
        assert_eq!(reading.state, AccountState::SignedOut);
        assert!(!reading.note.unwrap().contains("SECRET"));
    }
    let _ = fs::remove_dir_all(&home);
}

/// Like the real Codex: it looks for its login in its own folder, and in a
/// place without databases it first reads every conversation, which is longer
/// than a reading may take.
#[cfg(unix)]
#[test]
fn a_sign_in_to_an_added_account_leaves_the_default_row_as_it_is() {
    let home = temp_home("accounts-sign-in");
    let bin = home.join(".local/bin");
    write_script(
        &bin.join("codex"),
        "own=${CODEX_HOME:-$HOME/.codex}\n\
         [ \"$1\" = login ] && { echo \"$2 $3\" > \"$own/auth.json\"; exit; }\n\
         [ -e \"${CODEX_SQLITE_HOME:-$own}/state\" ] || exec sleep 20\n\
         read -r plan used < \"$own/auth.json\" || plan=\n\
         while IFS= read -r line; do case \"$line\" in\n\
         *'\"initialize\"'*) echo '{\"id\":1,\"result\":{}}' ;;\n\
         *account/read*) [ -n \"$plan\" ] || echo '{\"id\":3,\"result\":{\"account\":null,\"requiresOpenaiAuth\":true}}' ;;\n\
         *rateLimits/read*) [ -z \"$plan\" ] || echo \"{\\\"id\\\":2,\\\"result\\\":{\\\"rateLimits\\\":{\\\"planType\\\":\\\"$plan\\\",\\\"primary\\\":{\\\"usedPercent\\\":$used,\\\"windowDurationMins\\\":10080}}}}\" ;;\n\
         esac; done",
    );
    write_file(&home.join(".codex/auth.json"), "plus 88\n");
    write_file(&home.join(".codex/state"), "");
    let dir = home.join("data");
    fs::create_dir_all(&dir).unwrap();
    let (provider, label) = ("codex".to_owned(), "Work".to_owned());
    profiles::change(&dir, &profiles::Change::Add { provider, label }).unwrap();
    let list = profiles::Profiles::load(&dir).unwrap();
    let work = list.of("codex").next().unwrap();
    let default = Deps {
        path_env: Some(bin.clone().into()),
        codex_timeout: Duration::from_secs(4),
        ..config(&home, "http://127.0.0.1:1/unused")
    };
    let added = Deps {
        account: Some(work.reference.clone()),
        folder: Some(profiles::ready(&dir, work, Some(&home)).unwrap()),
        ..default.clone()
    };
    let shows = |deps: &Deps, now| {
        let reading = wait_done(deps, "codex", now);
        (reading.plan.clone(), used(&reading), reading.note)
    };
    let plus = (Some("Plus".to_owned()), Some(88.0), None);
    assert_eq!(shows(&default, NOW), plus);
    let signed_out = Some(CODEX_SIGNED_OUT.to_owned());
    assert_eq!(shows(&added, NOW), (None, None, signed_out));

    // What the person types in the terminal of that account.
    let login = profiles::login_in(&dir, &home, &work.reference).unwrap();
    let mut terminal = portable_pty::CommandBuilder::new(bin.join("codex"));
    login.apply(&mut terminal);
    let env = terminal.iter_full_env_as_str();
    let signed_in = std::process::Command::new(bin.join("codex"))
        .args(["login", "prolite", "0"])
        .env("HOME", &home)
        .envs(env.filter(|(name, _)| name.starts_with("CODEX_")))
        .status();
    assert!(signed_in.unwrap().success());

    let later = NOW + REUSE_MS + 1;
    let prolite = (Some("Prolite".to_owned()), Some(0.0), None);
    assert_eq!(shows(&added, later), prolite);
    assert_eq!(shows(&default, later), plus);
    let _ = fs::remove_dir_all(&home);
}
