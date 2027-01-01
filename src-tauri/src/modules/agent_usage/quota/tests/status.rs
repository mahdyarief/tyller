use super::*;

const NOW: u64 = 1_700_000_000_000;
#[cfg(unix)]
const SECRETS: [&str; 4] = [
    "SECRET-token",
    "secret@example.test",
    "SECRET-session",
    "/SECRET/path",
];

#[cfg(unix)]
fn assert_no_secret(reading: &Reading) {
    let text = format!("{reading:?}");
    for secret in SECRETS {
        assert!(!text.contains(secret), "{secret} is in {text}");
    }
}

fn window(used: f64, resets_at: Option<u64>, label: Option<&str>) -> Value {
    json!({ "windowMinutes": 300, "usedPercent": used, "resetsAt": resets_at, "label": label })
}

#[test]
fn every_note_has_the_state_it_proves_and_nothing_more() {
    let full = [window(100.0, None, None)];
    let of = |(provider, note)| state_of(agents::get(provider).unwrap(), Some(note), &full, NOW);
    for note in [
        ("claude", CLAUDE_SIGNED_OUT),
        ("codex", CODEX_SIGNED_OUT),
        ("commandcode", COMMANDCODE_SIGNED_OUT),
    ] {
        assert_eq!(of(note), AccountState::SignedOut);
    }
    for note in [
        ("claude", CLAUDE_EXPIRED),
        ("codex", CODEX_EXPIRED),
        ("commandcode", COMMANDCODE_REFUSED),
    ] {
        assert_eq!(of(note), AccountState::Stale);
    }
    for note in [
        ("claude", CLAUDE_RATE_LIMITED),
        ("codex", CODEX_RATE_LIMITED),
        ("commandcode", COMMANDCODE_RATE_LIMITED),
    ] {
        assert_eq!(of(note), AccountState::Throttled);
    }
    // A failed reading never says that the account is used up.
    for note in [
        ("claude", CLAUDE_FORBIDDEN),
        ("claude", CLAUDE_GARBAGE),
        ("codex", CODEX_FAILED),
        ("agy", AGY_FAILED),
        ("agy", "x"),
    ] {
        assert_eq!(of(note), AccountState::Unknown);
    }
}

#[test]
fn an_account_is_used_up_only_by_a_window_that_covers_all_of_it() {
    let of =
        |provider, quotas: &[Value]| state_of(agents::get(provider).unwrap(), None, quotas, NOW);
    assert_eq!(of("codex", &[]), AccountState::Unknown);
    assert_eq!(of("codex", &[window(99.9, None, None)]), AccountState::Ok);
    let full = window(100.0, Some(NOW + 1), None);
    let room = window(10.0, None, None);
    assert_eq!(of("codex", &[room.clone(), full]), AccountState::Exhausted);
    // Its reset has passed since.
    let old = window(100.0, Some(NOW), None);
    assert_eq!(of("codex", &[old, room.clone()]), AccountState::Ok);
    // One model's window leaves the others.
    let model = window(100.0, None, Some("Some model"));
    assert_eq!(of("claude", &[room, model.clone()]), AccountState::Ok);
    assert_eq!(of("agy", &[model.clone(), model]), AccountState::Exhausted);
}

#[test]
fn plan_names_come_from_the_provider() {
    assert_eq!(plan_name("pro").as_deref(), Some("Pro"));
    assert_eq!(plan_name("individual-pro-v1").as_deref(), Some("Pro"));
    assert_eq!(plan_name("a_new_plan").as_deref(), Some("A New Plan"));
    assert_eq!(plan_name("unknown"), None);
    assert_eq!(plan_name("<é>"), None);
}

/// A Codex that answers `account/read` and the quota with the given lines.
#[cfg(unix)]
fn codex(tag: &str, account: Value, limits: Value) -> (PathBuf, Deps) {
    let home = temp_home(tag);
    let bin = home.join(".local/bin");
    let reply = |mut value: Value, id: u64| {
        value["id"] = json!(id);
        value.to_string()
    };
    write_file(&home.join("account"), &reply(account, 3));
    write_file(&home.join("limits"), &reply(limits, 2));
    write_script(
        &bin.join("codex"),
        "echo 'SECRET-token /SECRET/path' >&2\n\
         while IFS= read -r line; do case \"$line\" in\n\
         *'\"initialize\"'*) echo '{\"id\":1,\"result\":{}}' ;;\n\
         *account/read*) cat \"$HOME/account\"; echo ;;\n\
         *rateLimits/read*) cat \"$HOME/limits\"; echo ;;\n\
         esac; done",
    );
    let mut deps = config(&home, "http://127.0.0.1:1/unused");
    deps.path_env = Some(bin.into());
    deps.codex_timeout = Duration::from_secs(5);
    (home, deps)
}

#[cfg(unix)]
#[test]
fn codex_says_who_is_signed_in_and_no_reply_leaks() {
    let account = json!({ "result": { "requiresOpenaiAuth": true, "account": {
        "type": "chatgpt", "email": "secret@example.test", "planType": "plus" } } });
    let nobody = json!({ "result": { "requiresOpenaiAuth": true, "account": null } });
    let old_cli = json!({ "error": { "message": "unknown method SECRET-session" } });
    let limits = json!({ "result": { "accountId": "SECRET-session", "rateLimits": {
        "planType": "pro", "primary": { "usedPercent": 100, "windowDurationMins": 300 } } } });
    let no_plan = json!({ "result": { "rateLimits": {
        "primary": { "usedPercent": 5, "windowDurationMins": 300 } } } });
    let error = |text: &str| json!({ "error": { "message": format!("{text} SECRET-token") } });
    let cases = [
        // The plan of the usage reply is newer than the one in the login.
        (
            &account,
            limits.clone(),
            AccountState::Exhausted,
            Some("Pro"),
        ),
        (&account, no_plan.clone(), AccountState::Ok, Some("Plus")),
        (&old_cli, no_plan, AccountState::Ok, None),
        (&nobody, limits, AccountState::SignedOut, None),
        (
            &account,
            error("401 Unauthorized"),
            AccountState::Stale,
            Some("Plus"),
        ),
        (
            &old_cli,
            error("401 Unauthorized"),
            AccountState::SignedOut,
            None,
        ),
        (
            &account,
            error("429 Too Many Requests"),
            AccountState::Throttled,
            Some("Plus"),
        ),
        (&account, error("boom"), AccountState::Unknown, Some("Plus")),
        (
            &account,
            json!({ "result": [1, 2] }),
            AccountState::Unknown,
            Some("Plus"),
        ),
    ];
    for (i, (account, limits, state, plan)) in cases.into_iter().enumerate() {
        let (home, deps) = codex(&format!("codex-state-{i}"), account.clone(), limits);
        let reading = wait_done(&deps, "codex", NOW);
        assert_eq!(reading.state, state, "case {i}: {reading:?}");
        assert_eq!(reading.plan.as_deref(), plan, "case {i}");
        assert_eq!(reading.observed_at, Some(NOW));
        assert_no_secret(&reading);
        let _ = fs::remove_dir_all(&home);
    }
}

#[cfg(unix)]
#[test]
fn claude_plan_and_sign_out_come_from_its_own_status() {
    let home = temp_home("claude-status");
    let bin = home.join(".local/bin");
    write_script(&bin.join("claude"), "cat \"$HOME/status\"");
    let status = |value: Value| write_file(&home.join("status"), &value.to_string());
    write_file(
        &home.join(".claude/.credentials.json"),
        &credential("SECRET-token", 9_000_000_000_000),
    );
    let used = json!({ "five_hour": { "utilization": 5 } }).to_string();
    let server = Server::start(vec![
        (200, vec![], used, 0),
        (429, vec![], "SECRET-token".into(), 0),
    ]);
    let mut deps = config(&home, &server.url);
    deps.path_env = Some(bin.into());
    status(json!({ "loggedIn": true, "email": "secret@example.test", "subscriptionType": "max" }));
    let reading = wait_done(&deps, "claude", NOW);
    assert_eq!(reading.state, AccountState::Ok);
    assert_eq!(reading.plan.as_deref(), Some("Max"));
    assert_no_secret(&reading);

    // The last good windows stay with their own time, and are called throttled.
    let later = NOW + REUSE_MS;
    write_file(&home.join("status"), "SECRET-token {broken");
    assert!(reading_with(&deps, "claude", false, later).pending);
    let throttled = wait_done(&deps, "claude", later);
    assert_eq!(throttled.state, AccountState::Throttled);
    assert_eq!(throttled.quotas[0]["at"], json!(NOW));
    assert_eq!(throttled.plan.as_deref(), Some("Max"));
    assert_eq!(throttled.observed_at, Some(later));
    assert_no_secret(&throttled);

    // Signed out: nothing of the last login is left, and no token is used.
    let end = later + MAX_RETRY_HOLD_MS;
    status(json!({ "loggedIn": false }));
    assert!(reading_with(&deps, "claude", false, end).pending);
    let out = wait_done(&deps, "claude", end);
    assert_eq!(out.state, AccountState::SignedOut);
    assert!(out.quotas.is_empty() && out.plan.is_none());
    assert_eq!(server.count(), 2);
    let _ = fs::remove_dir_all(&home);
}
