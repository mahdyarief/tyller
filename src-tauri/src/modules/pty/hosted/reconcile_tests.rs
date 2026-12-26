use super::*;
#[test]
fn reattach_requires_instance_and_open_pane() {
    let endpoint = VerifiedEndpoint {
        profile: "p".into(),
        socket_path: "/s".into(),
        instance: "inst-1".into(),
        generation: 1,
    };
    let listing = vec![PtyInfo {
        id: 7,
        started_ms: 1,
        exit: None,
    }];
    assert_eq!(reattach_verified(&endpoint, "inst-1", 7, &listing), Some(7));
    assert_eq!(
        reattach_verified(&endpoint, "wrong", 7, &listing),
        None,
        "instance mismatch fails closed, no ghost"
    );
    assert_eq!(
        reattach_verified(&endpoint, "inst-1", 999, &listing),
        None,
        "unknown pane fails closed"
    );
}
