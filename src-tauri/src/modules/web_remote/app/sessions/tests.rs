use super::*;

#[derive(Default)]
struct FakeHost {
    opened: Mutex<Vec<String>>,
    closed: Mutex<Vec<String>>,
    released: Mutex<Vec<String>>,
    discarded: Mutex<Vec<String>>,
    events: Mutex<Vec<String>>,
    headless: bool,
    /// How long opening a relay takes, so requests can overlap it.
    open_delay: Duration,
    fail_open: std::sync::atomic::AtomicBool,
}

impl FakeHost {
    fn note(&self, event: String) {
        self.events.lock().unwrap().push(event);
    }
}

impl RelayHost for FakeHost {
    fn open_relay<'a>(
        &'a self,
        label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            self.opened.lock().unwrap().push(label.to_string());
            self.note(format!("open:{label}"));
            if !self.open_delay.is_zero() {
                tokio::time::sleep(self.open_delay).await;
            }
            if self.fail_open.load(Ordering::Relaxed) {
                return Err("open failed".into());
            }
            Ok(())
        })
    }

    fn release_relay(&self, label: &str) {
        self.released.lock().unwrap().push(label.to_string());
        self.note(format!("release:{label}"));
    }

    fn closes_revoked_shells(&self) -> bool {
        self.headless
    }

    fn close_device_shells(&self, device_id: &str) {
        self.discarded.lock().unwrap().push(device_id.to_string());
        self.note(format!("close-shells:{device_id}"));
    }

    fn close_relay(&self, label: &str) {
        self.closed.lock().unwrap().push(label.to_string());
        self.note(format!("close:{label}"));
    }

    fn invoke<'a>(
        &'a self,
        _label: &'a str,
        _cmd: &'a str,
        _body: InvokeRequestBody,
        _headers: Vec<(String, String)>,
        _callback_id: u32,
        _error_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
        Box::pin(async move { Ok(InvokeResult::OkJson("null".into())) })
    }
}

const T: &str = "0000000a";
const T2: &str = "0000000b";

async fn open(mgr: &SessionManager, device: &str, tab: &str) -> SessionInfo {
    mgr.create_or_reuse(device, Some(tab), None, MAX_APP_TABS_HTTP)
        .await
        .unwrap()
}

#[tokio::test]
async fn caps_at_three_sessions_and_reuses_owned_session() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());

    let s0 = open(&mgr, "dev-a", T).await;
    let s1 = open(&mgr, "dev-b", T).await;
    let s2 = open(&mgr, "dev-c", T).await;
    assert_eq!(s0.label, "remote-dev-a-0000000a");
    assert_eq!(s1.label, "remote-dev-b-0000000a");
    assert_eq!(s2.label, "remote-dev-c-0000000a");
    assert_eq!(s0.tab, T);

    // Reusing an owned session succeeds even at cap.
    let reused = mgr
        .create_or_reuse("dev-a", None, Some(&s0.id), MAX_APP_TABS_HTTP)
        .await
        .unwrap();
    assert_eq!(reused.id, s0.id);
    assert_eq!(reused.tab, T);

    // A fourth session is refused, even over HTTPS where the device may
    // run more tabs; a known tab replaces its own session.
    let _live = mgr.subscribe(&s0.id, "dev-a", None).unwrap();
    assert_eq!(
        mgr.create_or_reuse("dev-d", None, None, MAX_APP_TABS_HTTPS)
            .await
            .unwrap_err(),
        SessionError::TooManySessions
    );
    assert_eq!(
        mgr.create_or_reuse("dev-a", Some(T2), None, MAX_APP_TABS_HTTPS)
            .await
            .unwrap_err(),
        SessionError::TooManySessions
    );
    let again = open(&mgr, "dev-b", T).await;
    assert_eq!(again.label, "remote-dev-b-0000000a");
    assert_eq!(mgr.len(), 3);
}

#[tokio::test]
async fn paired_tabs_use_device_ids_even_with_the_same_display_name() {
    let devices = DeviceStore::memory();
    let (a, _) = devices.add("Phone");
    let (b, _) = devices.add("Phone");
    assert_eq!(a.name, b.name);
    let mgr = SessionManager::new(Arc::new(FakeHost::default()));
    let first = open(&mgr, &a.id, T).await;
    let other = open(&mgr, &b.id, T).await;
    let reloaded = open(&mgr, &a.id, T).await;
    assert_eq!(first.label, format!("remote-{}-{T}", a.id));
    assert_ne!(first.label, other.label);
    assert_eq!(first.label, reloaded.label);
    assert_ne!(first.id, reloaded.id);
}

#[tokio::test]
async fn a_second_session_of_one_tab_supersedes_the_first_and_keeps_its_label() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let first = open(&mgr, "dev-a", T).await;
    let other = open(&mgr, "dev-b", T).await;
    let second = open(&mgr, "dev-a", T).await;

    assert_ne!(first.id, second.id, "the session id is per session");
    assert_eq!(first.label, second.label, "the label is per tab");
    assert_ne!(first.label, other.label);
    assert!(mgr.lookup(&first.id, "dev-a").is_none());
    assert!(mgr.lookup(&second.id, "dev-a").is_some());
    assert!(mgr.was_superseded(&first.id));
    assert!(!mgr.was_superseded(&second.id));
    assert_eq!(
        host.events.lock().unwrap().as_slice(),
        &[
            "open:remote-dev-a-0000000a",
            "open:remote-dev-b-0000000a",
            "open:remote-dev-a-0000000a",
        ]
    );

    // Callbacks for the label reach the new session only.
    assert!(mgr.push_callback(&second.label, 7, serde_json::json!(1)));
    assert!(matches!(
        mgr.subscribe(&first.id, "dev-a", None),
        Err(SessionError::NotFound)
    ));
}

#[tokio::test]
async fn two_tabs_of_one_device_run_side_by_side() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let a = open(&mgr, "dev-a", T).await;
    let b = open(&mgr, "dev-a", T2).await;

    assert_ne!(a.label, b.label);
    assert!(!mgr.was_superseded(&a.id));
    assert!(mgr.lookup(&a.id, "dev-a").is_some());
    assert!(mgr.lookup(&b.id, "dev-a").is_some());

    let ReplayResult::Events { mut rx, .. } = mgr.subscribe(&a.id, "dev-a", None).unwrap() else {
        panic!("expected a live stream");
    };
    assert!(mgr.push_callback(&b.label, 7, serde_json::json!("b")));
    assert!(mgr.push_callback(&a.label, 8, serde_json::json!("a")));
    assert_eq!(
        rx.try_recv().unwrap().id,
        8,
        "only its own label's callbacks"
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_new_tab_gets_a_minted_id_and_a_bad_one_never_reaches_the_label() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    for bad in [
        None,
        Some("../x"),
        Some("A"),
        Some("0000000A"),
        Some("000000000"),
        Some("main"),
        Some(""),
    ] {
        let s = mgr
            .create_or_reuse("dev-a", bad, None, MAX_APP_TABS_HTTPS)
            .await
            .unwrap();
        assert!(valid_tab(&s.tab), "{bad:?} -> {}", s.tab);
        assert_eq!(s.label, format!("remote-dev-a-{}", s.tab));
        mgr.retire_device("dev-a").await;
    }
}

#[tokio::test]
async fn the_per_device_cap_refuses_a_third_tab_over_http() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let a = open(&mgr, "dev-a", T).await;
    let b = open(&mgr, "dev-a", T2).await;
    let _sa = mgr.subscribe(&a.id, "dev-a", None).unwrap();
    let _sb = mgr.subscribe(&b.id, "dev-a", None).unwrap();

    assert_eq!(
        mgr.create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP)
            .await
            .unwrap_err(),
        SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
    );
    // Another device is not held to this one's share, and a reload of a
    // tab at the cap still works.
    open(&mgr, "dev-b", T).await;
    let reloaded = open(&mgr, "dev-a", T).await;
    assert_eq!(reloaded.label, a.label);
    assert!(mgr.lookup(&b.id, "dev-a").is_some());
}

/// The tab had a stream and lost it `ago`.
fn closed_ago(mgr: &SessionManager, session_id: &str, ago: Duration) {
    let _ = mgr.subscribe(session_id, "dev-a", None).unwrap();
    mgr.unsubscribe(session_id);
    let mut guard = mgr.sessions.lock().unwrap();
    guard.get_mut(session_id).unwrap().last_disconnected = Instant::now().checked_sub(ago);
}

#[tokio::test]
async fn at_the_cap_a_closed_tab_inside_its_grace_makes_room() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let a = open(&mgr, "dev-a", T).await;
    let b = open(&mgr, "dev-a", T2).await;
    let _sb = mgr.subscribe(&b.id, "dev-a", None).unwrap();
    closed_ago(&mgr, &a.id, Duration::from_secs(3));

    let c = mgr
        .create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP)
        .await
        .unwrap();
    assert!(
        mgr.lookup(&a.id, "dev-a").is_none(),
        "the closed tab is retired"
    );
    assert!(mgr.lookup(&b.id, "dev-a").is_some());
    assert!(mgr.lookup(&c.id, "dev-a").is_some());
    assert_eq!(
        host.released.lock().unwrap().as_slice(),
        std::slice::from_ref(&a.label)
    );
}

#[tokio::test]
async fn a_tab_still_booting_or_just_reloading_is_never_evicted() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    // Restored together: neither has its stream yet.
    let a = open(&mgr, "dev-a", T).await;
    let b = open(&mgr, "dev-a", T2).await;
    let third = || mgr.create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP);
    assert_eq!(
        third().await.unwrap_err(),
        SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
    );
    // Lost its stream a moment ago (a reload in flight).
    closed_ago(&mgr, &a.id, Duration::from_millis(100));
    assert_eq!(
        third().await.unwrap_err(),
        SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
    );
    assert!(mgr.lookup(&a.id, "dev-a").is_some());
    assert!(mgr.lookup(&b.id, "dev-a").is_some());
    assert!(host.released.lock().unwrap().is_empty());
}

#[tokio::test]
async fn closed_tabs_are_the_device_s_own_without_connected_or_reloading_ones() {
    let mgr = SessionManager::new(Arc::new(FakeHost::default()));
    let a = open(&mgr, "dev-a", T).await;
    let b = open(&mgr, "dev-a", T2).await;
    let c = open(&mgr, "dev-b", T).await;
    closed_ago(&mgr, &a.id, Duration::from_secs(3));
    let _ = mgr.subscribe(&c.id, "dev-b", None).unwrap();
    mgr.unsubscribe(&c.id);
    let closed = || mgr.closed_tabs("dev-a", Instant::now());
    assert!(mgr
        .closed_tabs("dev-b", Instant::now() + Duration::from_secs(3))
        .contains(&c.label));
    assert_eq!(
        closed(),
        std::slice::from_ref(&a.label),
        "b has no stream yet"
    );
    closed_ago(&mgr, &b.id, Duration::from_millis(100));
    assert_eq!(
        closed(),
        std::slice::from_ref(&a.label),
        "b may be reloading"
    );
    let _back = mgr.subscribe(&a.id, "dev-a", None).unwrap();
    assert!(closed().is_empty());
}

#[tokio::test]
async fn a_closed_tab_is_not_evicted_when_that_would_not_make_room() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let mut tabs = Vec::new();
    for tab in [T, T2, "0000000c"] {
        let s = mgr
            .create_or_reuse("dev-a", Some(tab), None, MAX_APP_TABS_HTTPS)
            .await
            .unwrap();
        tabs.push(s);
    }
    let a = &tabs[0];
    closed_ago(&mgr, &a.id, Duration::from_secs(3));

    // Over HTTP the device would still hold 2 of 2 tabs after one goes.
    assert_eq!(
        mgr.create_or_reuse("dev-a", None, None, MAX_APP_TABS_HTTP)
            .await
            .unwrap_err(),
        SessionError::TooManyTabs(MAX_APP_TABS_HTTP)
    );
    assert!(mgr.lookup(&a.id, "dev-a").is_some());
    assert_eq!(mgr.len(), 3);
    assert!(host.closed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn two_requests_for_one_tab_at_once_leave_one_session_holding_the_label() {
    let host = Arc::new(FakeHost {
        open_delay: Duration::from_millis(30),
        ..Default::default()
    });
    let mgr = SessionManager::new(host.clone());
    let (first, second) = tokio::join!(open(&mgr, "dev-a", T), async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        open(&mgr, "dev-a", T).await
    });

    assert_eq!(mgr.len(), 1);
    assert!(mgr.was_superseded(&first.id));
    assert!(mgr.lookup(&second.id, "dev-a").is_some());
    // Expiring the replaced one, or retiring its label, never closes the
    // relay the live session holds.
    sweep_and_retire(&mgr, Instant::now() + Duration::from_secs(1)).await;
    mgr.retire(&first.label).await;
    assert!(host.closed.lock().unwrap().is_empty());
    assert!(mgr.push_callback(&second.label, 1, serde_json::json!(1)));
}

#[tokio::test]
async fn a_relay_that_fails_to_open_on_reload_gives_the_tab_s_spaces_to_main() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let first = open(&mgr, "dev-a", T).await;
    host.fail_open.store(true, Ordering::Relaxed);

    let err = mgr
        .create_or_reuse("dev-a", Some(T), None, MAX_APP_TABS_HTTP)
        .await
        .unwrap_err();
    assert!(matches!(err, SessionError::HostFailed(_)), "{err:?}");
    assert!(mgr.is_empty());
    assert_eq!(
        host.closed.lock().unwrap().as_slice(),
        std::slice::from_ref(&first.label)
    );
    assert_eq!(
        host.released.lock().unwrap().as_slice(),
        std::slice::from_ref(&first.label)
    );
}

#[tokio::test]
async fn a_device_revoked_while_its_relay_opens_keeps_no_session() {
    let host = Arc::new(FakeHost {
        open_delay: Duration::from_millis(30),
        ..Default::default()
    });
    let mgr = SessionManager::new(host.clone());
    let (created, ()) = tokio::join!(
        mgr.create_or_reuse("dev-a", Some(T), None, MAX_APP_TABS_HTTP),
        async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            mgr.retire_device("dev-a").await;
        }
    );

    assert_eq!(created.unwrap_err(), SessionError::NotFound);
    assert!(mgr.is_empty());
    // Closed once by the revoke and again after the relay finished
    // opening, so the window built after the revoke is gone too.
    assert_eq!(
        host.closed.lock().unwrap().as_slice(),
        &["remote-dev-a-0000000a", "remote-dev-a-0000000a"]
    );
}

#[tokio::test]
async fn callbacks_from_the_replaced_page_never_reach_a_session_still_opening() {
    let host = Arc::new(FakeHost {
        open_delay: Duration::from_millis(30),
        ..Default::default()
    });
    let mgr = SessionManager::new(host.clone());
    let (_, pushed) = tokio::join!(open(&mgr, "dev-a", T), async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        mgr.push_callback("remote-dev-a-0000000a", 1, serde_json::json!(1))
    });
    assert!(!pushed);
}

#[test]
fn a_label_belongs_to_its_device_only() {
    assert!(label_is_of_device("remote-ab12-0000000a", "ab12"));
    assert!(label_is_of_device("remote-ab12", "ab12"));
    assert!(!label_is_of_device("remote-ab12x", "ab12"));
    assert!(!label_is_of_device("remote-ab1-0000000a", "ab12"));
    assert!(!label_is_of_device("main", "ab12"));
    assert_eq!(relay_tab_label("AB12", T), "remote-ab12-0000000a");
}

#[test]
fn relay_labels_only_hold_lowercase_letters_digits_and_dashes() {
    assert_eq!(relay_label("a1b2c3d4e5f6a7b8"), "remote-a1b2c3d4e5f6a7b8");
    assert_eq!(relay_label("AB_cd/../x y"), "remote-ab-cd----x-y");
    for label in [relay_label("Zz9-"), relay_label("é:\\0")] {
        assert!(label
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'));
    }
}

#[tokio::test]
async fn callbacks_replay_and_reset_when_evicted() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host);
    let s = open(&mgr, "dev-a", T).await;

    assert!(mgr.push_callback(&s.label, 10, serde_json::json!({"a": 1})));
    assert!(mgr.push_callback(&s.label, 11, serde_json::json!({"a": 2})));

    match mgr.subscribe(&s.id, "dev-a", Some(1)).unwrap() {
        ReplayResult::Events { events, .. } => {
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].seq, 2);
            assert_eq!(events[0].id, 11);
        }
        ReplayResult::Reset { .. } => panic!("expected replay"),
    }
    mgr.unsubscribe(&s.id);

    // Overflow REPLAY_MAX_EVENTS so seq 1 is evicted.
    for i in 0..REPLAY_MAX_EVENTS {
        assert!(mgr.push_callback(&s.label, 20, serde_json::json!(i)));
    }
    match mgr.subscribe(&s.id, "dev-a", Some(1)).unwrap() {
        ReplayResult::Reset { .. } => {}
        ReplayResult::Events { .. } => panic!("expected reset after eviction"),
    }
}

async fn sweep_and_retire(mgr: &SessionManager, now: Instant) {
    for label in mgr.sweep_expired(now) {
        mgr.retire(&label).await;
    }
}

#[tokio::test]
async fn a_reload_of_one_tab_keeps_its_label_and_hands_nothing_over() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    open(&mgr, "dev-a", T).await;
    open(&mgr, "dev-a", T).await;

    // The old relay hands its shells to the label itself before the new
    // page is allowed to boot.
    assert_eq!(
        host.events.lock().unwrap().as_slice(),
        &["open:remote-dev-a-0000000a", "open:remote-dev-a-0000000a",]
    );
}

#[tokio::test]
async fn a_retired_relay_only_drops_its_views() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let s = open(&mgr, "dev-a", T).await;

    let expired = mgr.sweep_expired(Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1));
    assert_eq!(expired, vec![s.label.clone()]);
    for label in expired {
        mgr.retire(&label).await;
    }

    assert_eq!(
        host.events.lock().unwrap().as_slice(),
        &[
            "open:remote-dev-a-0000000a",
            "close:remote-dev-a-0000000a",
            "release:remote-dev-a-0000000a",
        ]
    );
}

#[tokio::test]
async fn a_headless_close_leaves_the_shells_to_main() {
    let host = Arc::new(FakeHost {
        headless: true,
        ..Default::default()
    });
    let mgr = SessionManager::new(host.clone());
    let s = open(&mgr, "dev-a", T).await;

    let expired = mgr.sweep_expired(Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1));
    assert_eq!(expired, vec![s.label.clone()]);
    for label in expired {
        mgr.retire(&label).await;
    }

    assert_eq!(
        host.events.lock().unwrap().as_slice(),
        &[
            "open:remote-dev-a-0000000a",
            "close:remote-dev-a-0000000a",
            "release:remote-dev-a-0000000a",
        ]
    );
}

#[tokio::test]
async fn a_headless_revoke_closes_the_set() {
    let host = Arc::new(FakeHost {
        headless: true,
        ..Default::default()
    });
    let mgr = SessionManager::new(host.clone());
    let a = open(&mgr, "dev-a", T).await;
    let b = open(&mgr, "dev-a", T2).await;
    open(&mgr, "dev-b", T).await;

    mgr.retire_device("dev-a").await;

    // The device's shells close once, before any of its tabs goes; then
    // every tab's relay is closed and released, and only those.
    let events = host.events.lock().unwrap().clone();
    assert_eq!(&events[3], "close-shells:dev-a", "{events:?}");
    let mut rest = events[4..].to_vec();
    rest.sort();
    let mut want = vec![
        format!("close:{}", a.label),
        format!("close:{}", b.label),
        format!("release:{}", a.label),
        format!("release:{}", b.label),
    ];
    want.sort();
    assert_eq!(rest, want);
    assert_eq!(mgr.len(), 1);
}

async fn wait_for_events(host: &FakeHost, count: usize) {
    for _ in 0..300 {
        if host.events.lock().unwrap().len() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "timed out waiting for {count} events, saw {:?}",
        host.events.lock().unwrap()
    );
}

#[tokio::test]
async fn a_headless_revoke_on_the_command_path_closes_the_set() {
    let host = Arc::new(FakeHost {
        headless: true,
        ..Default::default()
    });
    let mgr = SessionManager::new(host.clone());
    open(&mgr, "dev-a", T).await;

    // remote_device_revoke, remote_device_update (app off) and
    // devices_forget all take this sync path.
    mgr.close_for_device("dev-a");
    wait_for_events(&host, 4).await;

    assert_eq!(
        host.events.lock().unwrap().as_slice(),
        &[
            "open:remote-dev-a-0000000a",
            "close-shells:dev-a",
            "close:remote-dev-a-0000000a",
            "release:remote-dev-a-0000000a",
        ]
    );

    // With no live session left, a later revoke still closes the shells
    // the device's last page held.
    mgr.close_for_device("dev-a");
    wait_for_events(&host, 5).await;
    assert_eq!(
        host.discarded.lock().unwrap().as_slice(),
        &["dev-a", "dev-a"]
    );
}

#[tokio::test]
async fn a_revoked_device_s_spaces_go_to_main_and_its_shells_live() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    open(&mgr, "dev-a", T).await;

    mgr.retire_device("dev-a").await;

    assert_eq!(
        host.events.lock().unwrap().as_slice(),
        &[
            "open:remote-dev-a-0000000a",
            "close:remote-dev-a-0000000a",
            "release:remote-dev-a-0000000a",
        ]
    );
}

#[tokio::test]
async fn closes_after_grace_and_on_device_revoke_or_close_all() {
    let host = Arc::new(FakeHost::default());
    let mgr = SessionManager::new(host.clone());
    let s0 = open(&mgr, "dev-a", T).await;
    let s1 = open(&mgr, "dev-b", T).await;

    // Active subscriber prevents expiry.
    let _sub = mgr.subscribe(&s0.id, "dev-a", None).unwrap();
    let future = Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1);
    sweep_and_retire(&mgr, future).await;
    assert!(mgr.lookup(&s0.id, "dev-a").is_some());
    assert!(mgr.lookup(&s1.id, "dev-b").is_none());
    assert_eq!(
        host.released.lock().unwrap().as_slice(),
        &["remote-dev-b-0000000a"]
    );

    // Disconnecting and sweeping after 60s closes s0.
    mgr.unsubscribe(&s0.id);
    let future2 = Instant::now() + DISCONNECT_GRACE + Duration::from_secs(1);
    sweep_and_retire(&mgr, future2).await;
    assert!(mgr.is_empty());

    let s2 = open(&mgr, "dev-c", T).await;
    let _sub2 = mgr.subscribe(&s2.id, "dev-c", None).unwrap();
    // Idle timeout (12h) closes even with an active subscriber.
    sweep_and_retire(
        &mgr,
        Instant::now() + SESSION_IDLE_TIMEOUT + Duration::from_secs(1),
    )
    .await;
    assert!(mgr.lookup(&s2.id, "dev-c").is_none());

    let s3 = open(&mgr, "dev-d", T).await;
    mgr.retire_device("dev-d").await;
    assert!(mgr.lookup(&s3.id, "dev-d").is_none());
    assert_eq!(
        host.closed.lock().unwrap().as_slice(),
        &[
            "remote-dev-b-0000000a",
            "remote-dev-a-0000000a",
            "remote-dev-c-0000000a",
            "remote-dev-d-0000000a"
        ]
    );
    assert_eq!(
        host.released.lock().unwrap().as_slice(),
        host.closed.lock().unwrap().as_slice()
    );
}
