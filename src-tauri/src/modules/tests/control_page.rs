use super::*;
use crate::modules::web_remote::app::sessions::{
    InvokeRequestBody, InvokeResult, RelayHost, MAX_APP_TABS_HTTPS,
};
use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};
use std::future::Future;
use std::pin::Pin;

struct Host;
impl RelayHost for Host {
    fn open_relay<'a>(
        &'a self,
        _: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
    fn close_relay(&self, _: &str) {}
    fn invoke<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: InvokeRequestBody,
        _: Vec<(String, String)>,
        _: u32,
        _: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
        Box::pin(async { Ok(InvokeResult::OkJson("null".into())) })
    }
}

struct World {
    relay: SessionManager,
    devices: DeviceStore,
}

impl World {
    fn new() -> Self {
        Self {
            relay: SessionManager::new(Arc::new(Host)),
            devices: DeviceStore::memory(),
        }
    }
    fn device(&self, space: &str) -> String {
        self.devices
            .add_with_grant_and_spaces("browser", Grant::ALL, [space.to_owned()].into())
            .0
            .id
    }
    fn epoch(&self, device: &str) -> u64 {
        let all = self.devices.inventory();
        all.iter().find(|d| d.id == device).unwrap().grant_epoch
    }
    /// Loads a page in `tab` and connects it.
    async fn open(&self, device: &str, tab: &str, document: &str) -> RelayClient {
        let epoch = self.epoch(device);
        let info = self
            .relay
            .create_or_reuse_scoped(device, Some(tab), None, MAX_APP_TABS_HTTPS, document, epoch)
            .await
            .unwrap();
        self.relay.subscribe(&info.id, device, None).unwrap();
        let (client, connected) = self.relay.client_for_label(&info.label).unwrap();
        assert!(connected);
        client
    }
    fn find(&self, window: &str, space: &str) -> Result<Option<(RelayClient, bool)>, &'static str> {
        page_for_window(Some(&self.relay), &self.devices, window, space)
    }
}

const TAB: &str = "0000000a";
const TAB2: &str = "0000000b";

#[tokio::test]
async fn only_the_page_showing_the_space_is_chosen() {
    let w = World::new();
    let (a, b) = (w.device("s"), w.device("s"));
    let first = w.open(&a, TAB, "d1").await;
    let second = w.open(&a, TAB2, "d2").await;
    let other = w.open(&b, TAB, "d3").await;
    for page in [&first, &second, &other] {
        assert_eq!(w.find(&page.label, "s"), Ok(Some((page.clone(), true))));
        assert_eq!(w.find(&page.label, "elsewhere"), Err("stale_context"));
    }
    assert_eq!(w.find("main", "s"), Ok(None));
    assert_eq!(w.find("space-s", "s"), Ok(None));
}

#[tokio::test]
async fn a_missing_page_or_grant_is_an_error_and_never_the_desktop() {
    let w = World::new();
    let id = w.device("s");
    let page = w.open(&id, TAB, "d1").await;
    assert_eq!(
        w.find("remote-gone-0000000a", "s"),
        Err("frontend_unavailable")
    );
    assert_eq!(
        page_for_window(None, &w.devices, &page.label, "s"),
        Err("frontend_unavailable")
    );

    w.relay.unsubscribe(&page.session_id);
    assert_eq!(w.find(&page.label, "s"), Ok(Some((page.clone(), false))));

    let reloaded = w.open(&id, TAB, "d2").await;
    assert_eq!(reloaded.label, page.label);
    assert_ne!(reloaded, page);

    w.devices
        .set_orchestration_grant(
            &id,
            w.epoch(&id),
            "s",
            OrchestrationGrant {
                view: true,
                ..Default::default()
            },
        )
        .unwrap();
    w.devices.set_space_ids(&id, ["other".to_owned()].into());
    assert_eq!(w.find(&page.label, "s"), Err("stale_context"));

    let regranted = w.open(&id, TAB, "d3").await;
    assert_eq!(
        w.find(&regranted.label, "other"),
        Ok(Some((regranted.clone(), true)))
    );
    w.devices.revoke(&id);
    assert_eq!(w.find(&regranted.label, "other"), Err("stale_context"));
}

fn page(device: &str, tab: &str) -> RelayClient {
    RelayClient {
        label: format!("remote-{device}-{tab}"),
        session_id: format!("{device}{tab}"),
        device_id: device.into(),
        document_id: "doc".into(),
        grant_epoch: 1,
    }
}

fn yes() -> Option<FrontendResponse> {
    Some(FrontendResponse {
        ok: true,
        result: Some(json!({"tabId": 7})),
        error: None,
    })
}

/// Asks `client` while `play` acts as the pages; returns what the agent gets.
fn ask_while(
    client: &RelayClient,
    timeout: u64,
    valid: &Arc<AtomicBool>,
    play: impl FnOnce(&ControlState),
) -> ControlResponse {
    let state = ControlState::default();
    let still = valid.clone();
    let call = PageCall {
        client: client.clone(),
        payload: json!({"id": "r"}),
        claimed: false,
        still: Arc::new(move || still.load(Ordering::Acquire)),
    };
    let asked = state.clone();
    let agent = thread::spawn(move || {
        ask(
            &asked,
            "r".into(),
            call,
            Duration::from_millis(timeout),
            &|| {},
        )
    });
    while state.0.pending.lock().unwrap().is_empty() && !agent.is_finished() {
        thread::yield_now();
    }
    play(&state);
    let response = agent.join().unwrap();
    assert!(state.0.pending.lock().unwrap().is_empty());
    response
}

fn code(response: ControlResponse) -> String {
    response.error.unwrap().code
}

#[test]
fn one_page_sees_starts_and_answers_a_request_once() {
    let mine = page("a", TAB);
    let valid = Arc::new(AtomicBool::new(true));
    let response = ask_while(&mine, 10_000, &valid, |state| {
        let mut reloaded = mine.clone();
        reloaded.document_id = "later".into();
        for other in [page("b", TAB), page("a", TAB2), reloaded] {
            assert_eq!(state.page_requests(&other), json!([]));
            assert!(!state.page_turn(&other, "r", None));
        }
        assert_eq!(state.page_requests(&mine), json!([{"id": "r"}]));
        assert!(
            !state.page_turn(&mine, "r", yes()),
            "an answer needs a start"
        );
        assert!(state.page_turn(&mine, "r", None));
        assert!(!state.page_turn(&mine, "r", None));
        assert_eq!(state.page_requests(&mine), json!([]));
        assert!(!state.page_turn(&page("b", TAB), "r", yes()));
        assert!(state.page_turn(&mine, "r", yes()));
        assert!(!state.page_turn(&mine, "r", yes()));
    });
    assert_eq!(response.result, Some(json!({"tabId": 7})));
}

#[test]
fn a_change_before_the_start_or_the_answer_is_refused() {
    let mine = page("a", TAB);
    for started in [false, true] {
        let valid = Arc::new(AtomicBool::new(true));
        let response = ask_while(&mine, 200, &valid, |state| {
            if started {
                assert!(state.page_turn(&mine, "r", None));
            }
            valid.store(false, Ordering::Release);
            assert!(!state.page_turn(&mine, "r", started.then(yes).flatten()));
        });
        assert_eq!(code(response), "stale_context");
    }
}

#[test]
fn a_late_page_can_neither_start_nor_answer() {
    let mine = page("a", TAB);
    let valid = Arc::new(AtomicBool::new(true));
    let mut kept = None;
    let response = ask_while(&mine, 50, &valid, |state| {
        assert!(state.page_turn(&mine, "r", None));
        kept = Some(state.clone());
    });
    assert_eq!(code(response), "frontend_timeout");
    let state = kept.unwrap();
    assert!(!state.page_turn(&mine, "r", yes()));
    assert!(!state.page_turn(&mine, "r", None));
}
