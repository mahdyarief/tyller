//! Fixtures only, shaped as CLI 1.100.3 reads them. No real login or service.
use super::super::commandcode::{map_limits, map_plan};
use super::*;

const NOW: u64 = 1_700_000_000_000;
const KEY: &str = "cc-Secret-Key-123";

fn credits() -> Value {
    json!({
        "credits": { "monthlyCredits": 20.5, "purchasedCredits": 5, "freeCredits": 0.5 },
        "windowLimits": {
            "limited": true,
            "fiveHour": { "used": 1.5, "cap": 6, "resetAt": 1_700_003_600_000u64 },
            "weekly": { "used": 30, "cap": 20, "resetAt": 1_700_300_000_000u64 }
        }
    })
}

fn subscription() -> Value {
    json!({ "success": true, "data": {
        "planId": "individual-pro-v1", "status": "active",
        "currentPeriodStart": "2023-11-01T00:00:00.000Z",
        "currentPeriodEnd": "2023-12-01T00:00:00.000Z"
    }})
}

fn ok(body: Value) -> HttpReply {
    (200, vec![], body.to_string(), 0)
}

fn signed_in(tag: &str, replies: Vec<HttpReply>) -> (PathBuf, Server, Deps) {
    let home = temp_home(tag);
    let login = json!({ "apiKey": KEY, "userName": "someone" }).to_string();
    write_file(&home.join(".commandcode/auth.json"), &login);
    let server = Server::start(replies);
    let deps = config(&home, &server.url);
    (home, server, deps)
}

#[test]
fn reads_limits_and_the_credits_of_the_period() {
    let (home, server, deps) = signed_in(
        "cc-all",
        vec![
            ok(json!({ "org": { "id": "org 1&x" }, "user": {} })),
            ok(credits()),
            ok(subscription()),
            ok(json!({ "totalCost": 4, "totalCount": 12 })),
        ],
    );
    let reading = wait_done(&deps, "commandcode", NOW);
    assert_eq!(reading.note, None);
    let window = |minutes: u64, percent: f64, reset: u64| {
        json!({
            "windowMinutes": minutes, "usedPercent": percent, "resetsAt": reset, "at": NOW
        })
    };
    let mut plan = window(30 * 1440, 4.0 / 30.0 * 100.0, 1_701_388_800_000);
    plan["label"] = json!("Pro, $26.00 left");
    assert_eq!(
        reading.quotas,
        [
            window(300, 25.0, 1_700_003_600_000),
            window(10080, 100.0, 1_700_300_000_000),
            plan
        ]
    );
    let requests = server.requests();
    let lines: Vec<_> = requests.iter().filter_map(|r| r.lines().next()).collect();
    assert_eq!(
        lines,
        [
            "get /v1/whoami http/1.1",
            "get /v1/billing/credits?orgid=org+1%26x http/1.1",
            "get /v1/billing/subscriptions?orgid=org+1%26x http/1.1",
            "get /v1/usage/summary?orgid=org+1%26x&since=2023-11-01t00%3a00%3a00.000z http/1.1",
        ]
    );
    let bearer = format!("authorization: bearer {}", KEY.to_lowercase());
    assert!(requests.iter().all(|r| r.contains(&bearer)));
    assert_no_token(&reading, KEY);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_field_that_is_not_sent_is_left_out() {
    let none = |value: &Value| map_limits(value, NOW).unwrap().is_empty();
    assert!(none(&json!({ "credits": {} })));
    let mut value = credits();
    value["windowLimits"]["fiveHour"]["cap"] = json!(0);
    value["windowLimits"]["weekly"]["resetAt"] = Value::Null;
    let windows = map_limits(&value, NOW).unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].resets_at, None);
    value["windowLimits"]["limited"] = json!(false);
    assert!(none(&value));

    let spent = json!({ "totalCost": 4 });
    let plan = |credits: &Value, subscription: &Value, summary: &Value| {
        map_plan(credits, subscription, summary, NOW)
    };
    assert!(plan(&credits(), &subscription(), &json!({})).is_none());
    assert!(plan(&json!({ "credits": {} }), &subscription(), &spent).is_none());
    assert!(plan(&credits(), &json!({ "data": null }), &spent).is_none());
    let mut other = subscription();
    other["data"]["planId"] = Value::Null;
    let label = plan(&credits(), &other, &spent).unwrap().label;
    assert_eq!(label.as_deref(), Some("$26.00 left"));
    other["data"]["planId"] = json!("teams-pro");
    let label = plan(&credits(), &other, &spent).unwrap().label;
    assert_eq!(label.as_deref(), Some("Teams Pro, $26.00 left"));
    // A period that is over says nothing about now.
    other["data"]["currentPeriodEnd"] = json!("2023-11-10T00:00:00Z");
    assert!(plan(&credits(), &other, &spent).is_none());
}

#[test]
fn a_changed_or_failing_service_gives_a_note() {
    let who = || ok(json!({ "org": null }));
    for (tag, replies, note) in [
        (
            "cc-html",
            vec![(200, vec![], "<html>".to_string(), 0)],
            COMMANDCODE_UNAVAILABLE,
        ),
        (
            "cc-gone",
            vec![who(), (404, vec![], String::new(), 0)],
            COMMANDCODE_UNAVAILABLE,
        ),
        (
            "cc-shape",
            vec![who(), ok(json!({ "balance": 3 }))],
            COMMANDCODE_UNAVAILABLE,
        ),
        (
            "cc-slow",
            vec![(200, vec![], "{}".to_string(), 1500)],
            COMMANDCODE_TIMEOUT_NOTE,
        ),
        (
            "cc-many",
            vec![(429, vec![], String::new(), 0)],
            COMMANDCODE_RATE_LIMITED,
        ),
    ] {
        let (home, _server, deps) = signed_in(tag, replies);
        let reading = wait_done(&deps, "commandcode", NOW);
        assert_eq!(reading.note.as_deref(), Some(note), "{tag}");
        assert!(reading.quotas.is_empty(), "{tag}");
        assert_no_token(&reading, KEY);
        let _ = fs::remove_dir_all(&home);
    }
}

#[test]
fn a_redirect_never_carries_the_login_elsewhere() {
    let elsewhere = Server::start(vec![ok(json!({}))]);
    let to = vec![("Location".to_string(), elsewhere.url.clone())];
    let (home, _server, deps) = signed_in("cc-redirect", vec![(302, to, String::new(), 0)]);
    let reading = wait_done(&deps, "commandcode", NOW);
    assert_eq!(reading.note.as_deref(), Some(COMMANDCODE_UNAVAILABLE));
    assert_eq!(elsewhere.count(), 0);
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn a_refused_login_is_not_tried_again_until_it_changes() {
    let refused = || (401, vec![], String::new(), 0);
    let (home, server, mut deps) = signed_in("cc-refused", vec![refused(), refused()]);
    let note = |reading: Reading| reading.note.unwrap();
    assert_eq!(
        note(wait_done(&deps, "commandcode", NOW)),
        COMMANDCODE_REFUSED
    );
    let later = NOW + REUSE_MS * 2;
    assert_eq!(
        note(wait_done(&deps, "commandcode", later)),
        COMMANDCODE_REFUSED
    );
    assert_eq!(server.count(), 1);
    deps.commandcode_key = Some(" other ".into());
    wait_done(&deps, "commandcode", later);
    assert_eq!(server.count(), 2);
    assert!(server.requests()[1].contains("authorization: bearer other\r\n"));
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn signed_out_asks_nothing() {
    let home = temp_home("cc-out");
    let server = Server::start(vec![]);
    let deps = config(&home, &server.url);
    let reading = wait_done(&deps, "commandcode", NOW);
    assert_eq!(reading.note.as_deref(), Some(COMMANDCODE_SIGNED_OUT));
    assert_eq!(server.count(), 0);
    let _ = fs::remove_dir_all(&home);
}
