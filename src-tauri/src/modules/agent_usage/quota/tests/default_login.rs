//! The CLI's own login is replaced outside Tyller. The made-up agent only
//! declares its login file, so this holds for every agent that declares one.

use super::*;

const NOW: u64 = 1_700_000_000_000;
const AGENT: &str = "test-agent";

struct Lab {
    folder: PathBuf,
    deps: Deps,
}

impl Lab {
    fn new(tag: &str) -> Self {
        let home = temp_home(tag);
        Self {
            folder: home.join(".test-agent"),
            deps: config(&home, "http://127.0.0.1:1/unused"),
        }
    }

    fn put(&self, name: &str, text: &str) {
        write_file(&self.folder.join(name), text);
    }

    /// What another tool does: the login file is another one now.
    fn sign_in(&self, login: &str, plan: &str, used: &str) {
        self.put("plan", plan);
        self.put("used", used);
        self.put("login", login);
    }

    fn look(&self, now: u64) -> Reading {
        reading_with(&self.deps, AGENT, false, now)
    }

    fn done(&self, now: u64) -> (Option<f64>, Option<String>, DefaultLogin) {
        let reading = wait_done(&self.deps, AGENT, now);
        let used = reading
            .quotas
            .first()
            .and_then(|q| q["usedPercent"].as_f64());
        (used, reading.plan, reading.default_login)
    }

    fn start_slow_reading(&self, now: u64) {
        self.put("wait", "");
        assert!(self.look(now).pending);
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.folder.join("waits").exists() {
            assert!(Instant::now() < deadline, "the reading did not start");
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.folder.join("wait"));
        let _ = fs::remove_dir_all(self.folder.parent().unwrap());
    }
}

fn is(used: f64, plan: &str, login: DefaultLogin) -> (Option<f64>, Option<String>, DefaultLogin) {
    (Some(used), Some(plan.to_owned()), login)
}

fn assert_unchecked(reading: &Reading) {
    assert!(reading.pending && reading.quotas.is_empty());
    assert_eq!((&reading.plan, reading.observed_at), (&None, None));
    assert_eq!(reading.default_login, DefaultLogin::Unchecked);
}

#[test]
fn a_replaced_login_never_shows_the_old_numbers() {
    let lab = Lab::new("login-replaced");
    lab.sign_in("one", "Plus", "88");
    assert_eq!(lab.done(NOW), is(88.0, "Plus", DefaultLogin::Same));
    lab.sign_in("another", "Pro", "5");
    assert_unchecked(&lab.look(NOW + 1));
    assert_eq!(lab.done(NOW + 1), is(5.0, "Pro", DefaultLogin::Changed));
    // Said until the next good reading.
    lab.look(NOW + REUSE_MS + 2);
    let later = NOW + REUSE_MS + 2;
    assert_eq!(lab.done(later), is(5.0, "Pro", DefaultLogin::Same));

    // The same plan is not called another login; its numbers are new.
    lab.sign_in("the third", "Pro", "40");
    assert_unchecked(&lab.look(later + 1));
    assert_eq!(lab.done(later + 1), is(40.0, "Pro", DefaultLogin::Same));
}

#[test]
fn a_reading_that_fails_after_the_change_brings_nothing_back() {
    let lab = Lab::new("login-fails");
    lab.sign_in("one", "Plus", "88");
    lab.done(NOW);
    lab.sign_in("another", "Pro", "5");
    fs::remove_file(lab.folder.join("used")).unwrap();
    assert_eq!(lab.done(NOW + 1), (None, None, DefaultLogin::Unchecked));
    lab.put("used", "5");
    let later = NOW + REUSE_MS + 2;
    lab.look(later);
    assert_eq!(lab.done(later), is(5.0, "Pro", DefaultLogin::Changed));
}

#[test]
fn a_late_answer_of_the_replaced_login_is_dropped() {
    let lab = Lab::new("login-late");
    // Someone looks while the old reading still runs.
    lab.sign_in("one", "Plus", "88");
    lab.start_slow_reading(NOW);
    lab.sign_in("another", "Pro", "5");
    assert_unchecked(&lab.look(NOW + 1));
    fs::remove_file(lab.folder.join("wait")).unwrap();
    assert_eq!(lab.done(NOW + 1).0, Some(5.0));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(lab.done(NOW + 1).0, Some(5.0));

    // Nobody looks before it ends.
    fs::remove_file(lab.folder.join("waits")).unwrap();
    let later = NOW + REUSE_MS + 2;
    lab.start_slow_reading(later);
    lab.sign_in("the third", "Team", "61");
    fs::remove_file(lab.folder.join("wait")).unwrap();
    assert_eq!(lab.done(later), is(61.0, "Team", DefaultLogin::Changed));
}

#[test]
fn a_start_with_the_default_login_drops_the_old_reading() {
    let lab = Lab::new("login-start");
    lab.sign_in("one", "Plus", "88");
    // Nothing was read yet, so a start reads nothing either.
    default_login_used_with(&lab.deps, AGENT, NOW);
    lab.done(NOW);
    default_login_used_with(&lab.deps, AGENT, NOW + 1);
    assert_eq!(lab.done(NOW + 1).0, Some(88.0));
    lab.sign_in("another", "Pro", "5");
    lab.put("wait", "");
    default_login_used_with(&lab.deps, AGENT, NOW + 2);
    let key = slots().key(&lab.deps, AGENT);
    let known = slots().by_key[&key].reading.is_some();
    assert!(!known && slots().by_key[&key].in_flight);
    fs::remove_file(lab.folder.join("wait")).unwrap();
    assert_eq!(lab.done(NOW + 2).0, Some(5.0));
}

#[test]
fn a_missing_or_unreadable_login_file_is_no_error() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new("login-missing");
    lab.put("used", "20");
    assert_eq!(lab.done(NOW), is(20.0, "Trial", DefaultLogin::Same));
    assert!(!lab.look(NOW + 1).pending);
    // It appears, and it goes: both are another login.
    lab.put("login", "one");
    assert_unchecked(&lab.look(NOW + 2));
    lab.done(NOW + 2);
    fs::remove_file(lab.folder.join("login")).unwrap();
    assert_unchecked(&lab.look(NOW + 3));
    lab.done(NOW + 3);
    // A file that may not be read has a time and a size all the same.
    lab.put("login", "one");
    let file = lab.folder.join("login");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    lab.done(NOW + 4);
    assert!(!lab.look(NOW + 5).pending);
}

#[test]
fn an_agent_that_renews_its_login_at_each_reading_still_gets_one() {
    let lab = Lab::new("login-renews");
    lab.sign_in("one", "Plus", "88");
    lab.put("renews", "");
    assert_eq!(lab.done(NOW), is(88.0, "Plus", DefaultLogin::Same));
    assert!(!lab.look(NOW + 1).pending);
}

#[test]
fn an_agent_without_a_login_file_and_an_added_account_are_not_checked() {
    let lab = Lab::new("login-undeclared");
    let agent = agents::get("commandcode").unwrap();
    assert!(default_login(agent, &lab.deps).is_none());
    default_login_used_with(&lab.deps, "commandcode", NOW);
    default_login_used_with(&lab.deps, "no-such-agent", NOW);
    let account = Deps {
        account: Some("ref".into()),
        ..lab.deps.clone()
    };
    assert!(default_login(agents::get(AGENT).unwrap(), &account).is_none());
}

/// Through the snapshot, where numbers of the shared logs could step in.
#[test]
fn the_logs_do_not_stand_in_for_a_replaced_login() {
    use crate::modules::agent_usage::quota_cache;
    let lab = Lab::new("login-logs");
    let home = lab.deps.home.as_deref();
    let ledger = home.unwrap().join("data/ledger.json");
    let logged = serde_json::from_value(json!([{
        "windowMinutes": 300, "usedPercent": 99.0, "resetsAt": null, "at": 1,
    }]));
    quota_cache::cache_quotas(&ledger, AGENT, logged.unwrap());
    let snapshot = |now| loop {
        let mut clients = vec![json!({ "provider": AGENT, "installed": true })];
        quota_cache::attach_quotas(&mut clients, &ledger, true, false, home, now);
        if clients[0]["quotaPending"] == false {
            return clients.remove(0);
        }
        assert_ne!(
            clients[0]["defaultLogin"] == "unchecked",
            clients[0]["quotas"] != json!([])
        );
        thread::sleep(Duration::from_millis(5));
    };
    lab.sign_in("one", "Plus", "88");
    assert_eq!(snapshot(NOW)["defaultLogin"], "same");
    lab.sign_in("another", "Pro", "5");
    fs::remove_file(lab.folder.join("used")).unwrap();
    let row = snapshot(NOW + 1);
    assert_eq!(row["defaultLogin"], "unchecked");
    assert_eq!(row["quotas"], json!([]));
}
