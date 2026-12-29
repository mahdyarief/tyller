//! Two accounts of one provider never show each other's quota.

use super::*;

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
            codex_home: Some(home.join(name)),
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
