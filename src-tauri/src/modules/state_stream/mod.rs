use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use tauri::http::{self, header, HeaderValue, StatusCode};
use tauri::ipc::Invoke;
use tauri::{Manager, Runtime, State, UriSchemeContext, UriSchemeResponder, Webview};
use tyller_state::{Change, PollError, StateHub, StatePoll};

use super::stream_admission::{self, Admission, AllowedOrigins, Incoming, StreamTokens};
use super::{explorer, scm};

const MAX_REQUEST_BYTES: usize = 128;
const KEEPALIVE: Duration = Duration::from_secs(25);

pub(crate) trait TopicDemand {
    fn set_demand(&self, label: &str, topic: &str, subscribed: bool) -> bool;
    fn close_window(&self, label: &str);
}

impl TopicDemand for tauri::AppHandle {
    fn set_demand(&self, label: &str, topic: &str, subscribed: bool) -> bool {
        if topic.starts_with("explorer:") {
            explorer::set_subscribed(self, topic, label, subscribed)
        } else if topic.starts_with("git:") {
            scm::set_subscribed(self, topic, label, subscribed)
        } else {
            true
        }
    }

    fn close_window(&self, label: &str) {
        explorer::close_window(self, label);
        scm::close_window(self, label);
    }
}

/// Live remote scoped documents, exposed by remote_access so shape alone is
/// never accepted as proof of ownership.
pub(crate) trait RemoteDocuments: Send + Sync {
    fn owns(&self, label: &str, token: &str) -> bool;
    fn touch(&self) {}
    fn touch_topic(&self, _label: &str, _topic: &str) {
        self.touch();
    }
}

#[derive(Default)]
pub struct StateStream {
    hub: Arc<StateHub>,
    lifecycle: Mutex<Documents>,
    tokens: StreamTokens,
    origins: OnceLock<AllowedOrigins>,
    remote_docs: OnceLock<Arc<dyn RemoteDocuments>>,
}

#[derive(Default)]
struct Documents {
    generation: u64,
    by_label: HashMap<String, DocumentState>,
}

struct DocumentState {
    generation: u64,
}

#[derive(Clone)]
pub(crate) struct Document {
    pub(crate) label: String,
    generation: u64,
}

impl specta::function::FunctionArg for Document {
    fn to_datatype(_: &mut specta::Types) -> Option<specta::datatype::DataType> {
        None
    }
}

impl StateStream {
    pub(crate) fn attach_remote_docs(&self, docs: Arc<dyn RemoteDocuments>) {
        let _ = self.remote_docs.set(docs);
    }

    pub fn publisher(&self) -> impl Fn(&'static str, Change) + Send + Sync + 'static {
        let hub = Arc::clone(&self.hub);
        move |topic, change| hub.publish(topic, change)
    }

    pub fn publish(&self, topic: &str, change: Change) {
        self.hub.publish(topic, change);
    }

    pub fn publish_batch<'a>(&self, changes: impl IntoIterator<Item = (&'a str, Change)>) {
        self.hub.publish_batch(changes);
    }

    pub fn publish_for(
        &self,
        label: &str,
        changes: impl IntoIterator<Item = (&'static str, Change)>,
    ) {
        self.hub.publish_for(label, changes);
    }

    pub fn forget_private_topics(&self, label: &str) {
        self.hub.forget_private_topics(label);
    }

    pub fn replace_topics(
        &self,
        updates: impl IntoIterator<Item = (String, Option<serde_json::Value>)>,
    ) -> bool {
        self.hub.replace_topics(updates)
    }

    pub fn remove_topic(&self, topic: &str) {
        self.hub.remove_topic(topic);
    }

    /// Current retained global topic value (scoped remote explorer frames).
    pub(crate) fn topic_value(&self, topic: &str) -> Option<serde_json::Value> {
        self.hub.value(topic)
    }

    /// Wake remote scoped documents subscribed to `topic` after a native
    /// publish, so their poll loops deliver the fresh value.
    pub(crate) fn touch_remote_topic(&self, topic: &str) {
        if let Some(access) = self.remote_docs.get() {
            access.touch_topic("", topic);
        }
    }

    /// Current retained value for a topic that may be private to `label`
    /// (e.g. `agents`), falling back to the global topic value.
    pub(crate) fn topic_value_for(&self, label: &str, topic: &str) -> Option<serde_json::Value> {
        self.hub.value_for(label, topic).or_else(|| self.hub.value(topic))
    }

    #[cfg(test)]
    pub(crate) fn test_hub(&self) -> &StateHub {
        &self.hub
    }

    fn lifecycle(&self) -> MutexGuard<'_, Documents> {
        self.lifecycle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn admit_open(&self, label: &str) -> Result<Document, &'static str> {
        let generation = self
            .lifecycle()
            .by_label
            .get(label)
            .ok_or("state stream document is no longer current")?
            .generation;
        Ok(Document {
            label: label.to_owned(),
            generation,
        })
    }

    fn open(&self, document: Document, demand: &impl TopicDemand) -> Result<String, &'static str> {
        let token = stream_admission::os_token()
            .map_err(|_| "the operating system could not issue a state stream token")?;
        let lifecycle = self.lifecycle();
        if !lifecycle
            .by_label
            .get(&document.label)
            .is_some_and(|state| state.generation == document.generation)
        {
            return Err("state stream document is no longer current");
        }
        let topics = self.hub.open_window(&document.label);
        Self::detach_demand(&document.label, topics, demand);
        self.tokens.publish(&Arc::from(document.label), token);
        Ok(format!("{token:016x}"))
    }

    pub(crate) fn page_started(&self, label: &str, demand: &impl TopicDemand) {
        let mut lifecycle = self.lifecycle();
        lifecycle.generation += 1;
        let generation = lifecycle.generation;
        lifecycle
            .by_label
            .insert(label.to_owned(), DocumentState { generation });
        self.revoke_document(label, demand);
    }

    pub(crate) fn close(&self, label: &str, demand: &impl TopicDemand) {
        let mut lifecycle = self.lifecycle();
        lifecycle.by_label.remove(label);
        self.revoke_document(label, demand);
    }

    fn revoke_document(&self, label: &str, demand: &impl TopicDemand) {
        self.tokens.revoke(label);
        Self::detach_demand(label, self.hub.close_window(label), demand);
    }

    fn detach_demand(label: &str, topics: BTreeSet<String>, demand: &impl TopicDemand) {
        for topic in topics {
            demand.set_demand(label, &topic, false);
        }
        demand.close_window(label);
    }

    fn set_subscribed(
        &self,
        label: &str,
        topic: String,
        token: &str,
        subscribed: bool,
        demand: &impl TopicDemand,
    ) -> Result<(), &'static str> {
        let token = decode_token(token).ok_or("invalid state stream token")?;
        let _lifecycle = self.lifecycle();
        if !self.tokens.authorizes(label, token) {
            return Err("state stream is closed");
        }
        if subscribed
            && label != "main" && crate::space_id_from_label(label).is_none()
            && (topic == "workspace"
                || topic.starts_with("space:")
                || topic.starts_with("workers:")
                || topic.starts_with("workspace-diff:"))
        {
            return Err("workspace topics belong to the main window");
        }
        if subscribed && !self.hub.is_subscribed(label, &topic) {
            // Reserve the authorized registration before it becomes visible to
            // an outstanding poll. Its demand also pins it against eviction.
            if !demand.set_demand(label, &topic, true) {
                return Err("unknown state topic");
            }
            if let Err(error) = self.hub.set_subscribed(label, topic.clone(), true) {
                demand.set_demand(label, &topic, false);
                return Err(error);
            }
        } else if !subscribed && self.hub.set_subscribed(label, topic.clone(), false)? {
            demand.set_demand(label, &topic, false);
        }
        Ok(())
    }

    pub(crate) fn with_open_window_or_remote<T>(
        &self,
        label: &str,
        token: &str,
        work: impl FnOnce() -> T,
    ) -> Result<T, &'static str> {
        // Remote scoped tokens are 32-hex document nonces (no native StreamTokens entry).
        // Shape alone proves nothing: accept only a token that is a live remote
        // document for this label (owner validated by remote_access).
        if token.len() == 32 && token.bytes().all(|c| c.is_ascii_hexdigit()) {
            let _lifecycle = self.lifecycle();
            if let Some(access) = self.remote_docs.get() {
                if !access.owns(label, token) {
                    return Err("state stream is closed");
                }
            }
            Ok(work())
        } else {
            self.with_open_window(label, token, work)
        }
    }

    pub(crate) fn with_open_window<T>(
        &self,
        label: &str,
        token: &str,
        work: impl FnOnce() -> T,
    ) -> Result<T, &'static str> {
        let token = decode_token(token).ok_or("invalid state stream token")?;
        let _lifecycle = self.lifecycle();
        if !self.tokens.authorizes(label, token) {
            return Err("state stream is closed");
        }
        Ok(work())
    }

    fn begin_poll(&self, label: &str, request: PollRequest) -> Result<StatePoll<'_>, PollError> {
        let _lifecycle = self.lifecycle();
        // A navigation or reopen can race the protocol callback before it
        // schedules this task. Check the token again when claiming the poll.
        if !self.tokens.authorizes(label, request.token) {
            return Err(PollError::Closed);
        }
        self.hub.begin_poll(label, request.since)
    }
}

pub(crate) fn invoke_open(invoke: Invoke<tauri::Wry>) -> bool {
    let webview = invoke.message.webview_ref();
    let state = webview.state::<StateStream>();
    // Tauri resolves async command arguments inside the spawned task.
    let document = state.admit_open(webview.label());
    let app = webview.app_handle().clone();
    invoke.resolver.respond_async(async move {
        let document = document?;
        let state = app.state::<StateStream>();
        state_stream_open(state, document, app.clone()).map_err(Into::into)
    });
    true
}

#[specta::specta]
pub(crate) fn state_stream_open(
    state: State<'_, StateStream>,
    document: Document,
    app: tauri::AppHandle,
) -> Result<String, String> {
    state.open(document, &app).map_err(str::to_owned)
}

#[tauri::command]
#[specta::specta]
pub async fn state_subscribe(
    webview: Webview,
    state: State<'_, StateStream>,
    topic: String,
    token: String,
) -> Result<(), String> {
    state
        .set_subscribed(webview.label(), topic, &token, true, webview.app_handle())
        .map_err(str::to_owned)
}

#[tauri::command]
#[specta::specta]
pub async fn state_unsubscribe(
    webview: Webview,
    state: State<'_, StateStream>,
    topic: String,
    token: String,
) -> Result<(), String> {
    state
        .set_subscribed(webview.label(), topic, &token, false, webview.app_handle())
        .map_err(str::to_owned)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WirePoll<'a> {
    token: &'a str,
    since: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PollRequest {
    token: u64,
    since: u64,
}

fn decode(body: &[u8]) -> Result<(u64, PollRequest), &'static str> {
    let malformed = "invalid state poll request";
    let request: WirePoll<'_> = serde_json::from_slice(body).map_err(|_| malformed)?;
    let token = decode_token(request.token).ok_or(malformed)?;
    Ok((
        token,
        PollRequest {
            token,
            since: request.since,
        },
    ))
}

fn decode_token(token: &str) -> Option<u64> {
    if token.len() != 16 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(token, 16).ok()
}

fn admit(
    origins: &AllowedOrigins,
    tokens: &StreamTokens,
    incoming: &Incoming<'_>,
) -> Admission<(), PollRequest> {
    stream_admission::admit(
        origins,
        tokens,
        incoming,
        |path| (path == "/poll").then_some(()),
        decode,
        MAX_REQUEST_BYTES,
        "unknown tyller-state endpoint",
    )
}

fn response(status: StatusCode, body: Vec<u8>, origin: Option<&str>) -> http::Response<Vec<u8>> {
    stream_admission::http_response(status.as_u16(), body, origin, "application/json")
}

async fn poll(state: &StateStream, label: &str, request: PollRequest) -> (StatusCode, Vec<u8>) {
    let mut poll = match state.begin_poll(label, request) {
        Ok(poll) => poll,
        Err(error) => return poll_error(error),
    };
    let response = match tokio::time::timeout(KEEPALIVE, poll.ready()).await {
        Ok(result) => result,
        Err(_) => poll.timeout(),
    };
    // Hold the poll claim during serialization, then drop it before replying.
    let result = match response {
        Ok(response) => match serde_json::to_vec(&response) {
            Ok(body) => (StatusCode::OK, body),
            Err(_) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                b"could not encode state response".to_vec(),
            ),
        },
        Err(error) => poll_error(error),
    };
    drop(poll);
    result
}

fn poll_error(error: PollError) -> (StatusCode, Vec<u8>) {
    match error {
        PollError::Closed => (StatusCode::GONE, b"state stream closed".to_vec()),
        PollError::Outstanding => (
            StatusCode::CONFLICT,
            b"state poll already outstanding".to_vec(),
        ),
    }
}

pub fn protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: http::Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle();
    let Some(state) = app.try_state::<StateStream>() else {
        responder.respond(response(
            StatusCode::SERVICE_UNAVAILABLE,
            b"state stream unavailable".to_vec(),
            None,
        ));
        return;
    };
    let origins = state.origins.get_or_init(|| {
        AllowedOrigins::for_app(
            app.config().build.dev_url.as_ref(),
            tauri::is_dev(),
            cfg!(windows),
        )
    });
    let admission = admit(
        origins,
        &state.tokens,
        &Incoming {
            label: ctx.webview_label(),
            method: request.method(),
            path: request.uri().path(),
            origin: request
                .headers()
                .get(header::ORIGIN)
                .map(HeaderValue::as_bytes),
            body: request.body(),
        },
    );
    match admission {
        Admission::Preflight { origin } => {
            responder.respond(response(StatusCode::NO_CONTENT, Vec::new(), Some(&origin)))
        }
        Admission::Reject {
            status,
            message,
            origin,
        } => {
            responder.respond(response(
                status,
                message.as_bytes().to_vec(),
                origin.as_deref(),
            ));
        }
        Admission::Forward {
            request, origin, ..
        } => {
            let app = app.clone();
            let label = ctx.webview_label().to_owned();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<StateStream>();
                let (status, body) = poll(&state, &label, request).await;
                responder.respond(response(status, body, Some(&origin)));
            });
        }
    }
}

#[cfg(test)]
#[path = "tests/protocol.rs"]
mod tests;

#[cfg(test)]
mod remote_touch_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct FakeDocs {
        topics: Mutex<Vec<String>>,
    }
    impl RemoteDocuments for FakeDocs {
        fn owns(&self, _label: &str, _token: &str) -> bool { false }
        fn touch_topic(&self, _label: &str, topic: &str) {
            self.topics.lock().unwrap().push(topic.to_string());
        }
    }

    #[derive(Default)]
    struct Demand;
    impl TopicDemand for Demand {
        fn set_demand(&self, _: &str, _: &str, _: bool) -> bool { true }
        fn close_window(&self, _: &str) {}
    }

    #[test]
    fn scm_topic_touch_wakes_subscribed_poll() {
        let stream = StateStream::default();
        let docs = Arc::new(FakeDocs::default());
        stream.attach_remote_docs(docs.clone());
        let demand = Demand;
        stream.page_started("relay-1", &demand);
        let hub = stream.test_hub();
        hub.open_window("relay-1");
        hub.set_subscribed("relay-1", "git:r1".to_owned(), true).unwrap();
        hub.set_subscribed("relay-1", "git:r1:files".to_owned(), true).unwrap();
        // simulate scm publish then touch (the fix in scm/mod.rs)
        stream.publish("git:r1", Change::Replace(serde_json::json!({"staged":1})));
        stream.touch_remote_topic("git:r1");
        stream.publish("git:r1:files", Change::Replace(serde_json::json!([])));
        stream.touch_remote_topic("git:r1:files");
        let mut poll = hub.begin_poll("relay-1", 0).unwrap();
        let resp = poll.timeout().unwrap();
        assert!(resp.frames.iter().any(|f| f.topic == "git:r1"));
        assert!(resp.frames.iter().any(|f| f.topic == "git:r1:files"));
        let got = docs.topics.lock().unwrap().clone();
        assert!(got.contains(&"git:r1".to_string()));
        assert!(got.contains(&"git:r1:files".to_string()));
    }
}
