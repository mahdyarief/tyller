use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use tauri::ipc::Invoke;
use tauri::{Manager, State, Webview};
use tyller_state::{Change, PollError, StateHub, StatePoll};

use super::stream_admission::{self, AllowedOrigins, StreamTokens};
use super::{explorer, scm};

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
    work: super::agent_state::work::WorkFeed,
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

    pub(crate) fn work_feed(&self) -> &super::agent_state::work::WorkFeed {
        &self.work
    }

    /// Wake remote scoped documents subscribed to `topic` after a native
    /// publish, so their poll loops deliver the fresh value.
    pub(crate) fn touch_remote_topic(&self, topic: &str) {
        self.work.touched(topic);
        if let Some(access) = self.remote_docs.get() {
            access.touch_topic("", topic);
        }
    }

    /// Current retained value for a topic that may be private to `label`
    /// (e.g. `agents`), falling back to the global topic value.
    pub(crate) fn topic_value_for(&self, label: &str, topic: &str) -> Option<serde_json::Value> {
        self.hub
            .value_for(label, topic)
            .or_else(|| self.hub.value(topic))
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
            && label != "main"
            && crate::space_id_from_label(label).is_none()
            && (topic == "workspace"
                || topic.starts_with("space:")
                || topic.starts_with("workers:")
                || topic.starts_with("chat:")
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

mod protocol;
pub use protocol::protocol;
use protocol::{decode_token, PollRequest};

#[cfg(test)]
#[path = "tests/remote_touch.rs"]
mod remote_touch_tests;
