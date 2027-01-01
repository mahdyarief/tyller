//! A made-up agent. It is declared here and named nowhere else, so its test
//! proves that a new agent needs only its entry.

use super::*;
use serde_json::json;

const SIGNED_OUT: &str = "Test agent is not signed in.";

pub(super) const AGENT: Agent = Agent {
    provider: "test-agent",
    name: "Test agent",
    auth: None,
    read: |deps, now| {
        let default = || deps.home.as_ref().map(|home| home.join(".test-agent"));
        let folder = deps.folder.clone().or_else(default).unwrap();
        let file = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        let (used, plan) = (file("used"), file("plan"));
        if file("renews").is_some() {
            let more = file("login").unwrap_or_default() + "+";
            std::fs::write(folder.join("login"), more).unwrap();
        }
        while file("wait").is_some() {
            std::fs::write(folder.join("waits"), "").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let window = |used: &str| json!({ "windowMinutes": 300, "usedPercent": used.parse::<f64>().unwrap(), "resetsAt": null, "at": now });
        let stored = Stored {
            quotas: used.iter().map(|used| window(used)).collect(),
            note: used.is_none().then(|| SIGNED_OUT.to_owned()),
            plan: used.map(|_| plan.unwrap_or_else(|| "Trial".to_owned())),
            at: now,
            observed_at: now,
        };
        (stored, None)
    },
    login_stamp: |_| None,
    states: &[(SIGNED_OUT, AccountState::SignedOut)],
    model_windows: false,
    accounts: Some(Accounts {
        folder: Folder::Variable("TEST_AGENT_FOLDER"),
        fixed: &[],
        default_dir: ".test-agent",
        login_file: "login",
        login_command: "test-agent sign-in",
        logins: &["TEST_AGENT_KEY"],
        login_settings: &["keyCommand"],
        conversations: &["talks"],
        settings: &["rules.md"],
        hooks_file: "hooks.json",
        data_var: None,
    }),
};

#[cfg(unix)]
#[test]
fn a_made_up_agent_gets_accounts_from_its_entry_alone() {
    use super::super::{agents, profiles, quota_cache};
    use crate::modules::agent_adapters::Launch;
    use profiles::{change, Change};
    let temp = tempfile::tempdir().unwrap();
    let (dir, home) = (temp.path().join("data"), temp.path().join("home"));
    let shared = home.join(".test-agent");
    std::fs::create_dir_all(shared.join("talks")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(shared.join("login"), "SECRET").unwrap();
    std::fs::write(shared.join("talks/one"), "talk").unwrap();
    let provider = || "test-agent".to_owned();
    for label in ["Work", "Home"] {
        let label = label.to_owned();
        change(
            &dir,
            &Change::Add {
                provider: provider(),
                label,
            },
        )
        .unwrap();
    }
    let ledger = dir.join("ledger.json");
    // Numbers from the shared conversations, of a login nobody knows.
    let logged = serde_json::from_value(json!([{
        "windowMinutes": 300, "usedPercent": 99.0, "resetsAt": null, "at": 1,
    }]));
    quota_cache::cache_quotas(&ledger, "test-agent", logged.unwrap());
    let snapshot = |force, now| loop {
        let mut clients = vec![json!({ "provider": "test-agent", "installed": true })];
        quota_cache::attach_quotas(&mut clients, &ledger, true, force, Some(&home), now);
        let accounts = clients[0]["accounts"].as_array().unwrap().clone();
        assert_ne!(clients[0]["quotas"][0]["usedPercent"], 99.0);
        if accounts.iter().all(|a| a["quotaPending"] == false) {
            return accounts;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let reference = snapshot(false, 1)[0]["account"]
        .as_str()
        .unwrap()
        .to_owned();
    let account = Some(reference.clone());
    change(
        &dir,
        &Change::Select {
            provider: provider(),
            account,
        },
    )
    .unwrap();

    // Its worker starts with the folder it declares.
    let launch = |env: &[(&str, &str)]| Launch {
        command: String::new(),
        argv: vec![provider()],
        env: env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        manual: true,
        auto: false,
    };
    let start = |env| profiles::next_login_in(&dir, &home, "test-agent", &launch(env));
    let mut command = portable_pty::CommandBuilder::new("test-agent");
    command.env("TEST_AGENT_KEY", "SECRET");
    start(&[]).unwrap().unwrap().apply(&mut command);
    let own = profiles::folder(&dir, &reference);
    assert_eq!(command.get_env("TEST_AGENT_FOLDER").unwrap(), own);
    assert!(command.get_env("TEST_AGENT_KEY").is_none());
    assert!(own.join("talks/one").exists() && !own.join("login").exists());
    assert!(start(&[("TEST_AGENT_KEY", "SECRET")]).is_err());
    std::fs::write(shared.join("hooks.json"), r#"{"keyCommand":"SECRET"}"#).unwrap();
    assert!(start(&[]).is_err());

    // Its row shows what it declares and reads.
    std::fs::write(own.join("used"), "100").unwrap();
    let rows = snapshot(true, 1_000_000);
    assert_eq!(rows[0]["loginCommand"], "test-agent sign-in");
    assert_eq!(rows[0]["plan"], "Trial");
    assert_eq!(rows[0]["accountState"], "exhausted");
    assert_eq!(rows[1]["accountState"], "signedOut");
    // Reading an account that never started makes its folder ready too.
    let other = profiles::folder(&dir, rows[1]["account"].as_str().unwrap());
    assert!(other.join("talks/one").exists());
    assert!(agents::accounts("commandcode").is_none());
}
