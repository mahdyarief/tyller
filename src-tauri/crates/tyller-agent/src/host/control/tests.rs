use super::*;

#[test]
fn public_calls_need_a_live_pane_and_never_enter_hook_backlog() {
    let control = Control::new();
    let req = json!({"id":"q","token":"test","protocol":1,"method":"public.call","params":{"op":"get_context","args":{}}});
    assert_eq!(dispatch(&req, &control)["error"]["code"], "unauthorized");
    control.grant(7, "test".into());
    assert_eq!(dispatch(&req, &control)["error"]["code"], "no_context");
    let rx = control.follow();
    assert!(rx.try_recv().is_err());
    let c = control.clone();
    let join = std::thread::spawn(move || dispatch(&req, &c));
    let msg: Value =
        serde_json::from_str(&rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()).unwrap();
    assert_eq!(msg["pty"], 7);
    assert!(msg.get("token").is_none());
    let id = msg["public_id"].as_str().unwrap();
    assert!(control.resolve_decision(
        id,
        json!({"id":"internal","protocol":1,"ok":true,"result":{"spaceId":"a"}})
    ));
    let res = join.join().unwrap();
    assert_eq!(res["id"], "q");
    assert_eq!(res["result"]["spaceId"], "a");
    assert!(control.follow().try_recv().is_err());
}

#[test]
fn a_token_nobody_granted_cannot_hook() {
    let control = Control::new();
    let error = control.hook("not-a-token", &json!({})).unwrap_err();
    assert_eq!(error, "unauthorized");
    assert!(!control.has_follower());
}

#[test]
fn a_granted_token_maps_to_its_pty_and_only_that_pty() {
    let control = Control::new();
    control.grant(7, "seven".into());
    control.grant(8, "eight".into());
    assert_eq!(control.pane("seven"), Some(7));
    assert_eq!(control.pane("eight"), Some(8));
    assert_eq!(control.pane("nine"), None);
    assert_eq!(control.hook("seven", &json!({"k": 1})).unwrap(), 7);
    control.revoke(7);
    assert_eq!(control.pane("seven"), None);
}

#[test]
fn the_queue_is_bounded_and_drops_the_oldest() {
    let control = Control::new();
    control.grant(1, "one".into());
    for i in 0..(QUEUE + 10) {
        control.hook("one", &json!({ "n": i })).unwrap();
    }
    assert_eq!(control.queue.lock().unwrap().len(), QUEUE);
    let first = control.queue.lock().unwrap().front().cloned().unwrap();
    assert!(first.contains("\"n\":10"), "{first}");
}

#[test]
fn following_flushes_the_queue_before_anything_new() {
    let control = Control::new();
    control.grant(2, "two".into());
    control.hook("two", &json!({ "n": 1 })).unwrap();
    control.hook("two", &json!({ "n": 2 })).unwrap();
    let rx = control.follow();
    assert!(control.has_follower());
    assert!(
        control.queue.lock().unwrap().is_empty(),
        "the queue moves to the follower"
    );
    let a = rx.recv().unwrap();
    let b = rx.recv().unwrap();
    assert!(
        a.contains("\"n\":1") && b.contains("\"n\":2"),
        "{a} then {b}"
    );
    control.hook("two", &json!({ "n": 3 })).unwrap();
    assert!(rx.recv().unwrap().contains("\"n\":3"));
}

#[test]
fn the_token_is_hex_and_unique() {
    let a = Control::new();
    let b = Control::new();
    assert_eq!(a.token().len(), 32);
    assert!(a.token().chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(a.token(), b.token());
}
