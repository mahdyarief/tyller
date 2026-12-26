use super::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct FakeDocs {
    topics: Mutex<Vec<String>>,
}
impl RemoteDocuments for FakeDocs {
    fn owns(&self, _label: &str, _token: &str) -> bool {
        false
    }
    fn touch_topic(&self, _label: &str, topic: &str) {
        self.topics.lock().unwrap().push(topic.to_string());
    }
}

#[derive(Default)]
struct Demand;
impl TopicDemand for Demand {
    fn set_demand(&self, _: &str, _: &str, _: bool) -> bool {
        true
    }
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
    hub.set_subscribed("relay-1", "git:r1".to_owned(), true)
        .unwrap();
    hub.set_subscribed("relay-1", "git:r1:files".to_owned(), true)
        .unwrap();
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
