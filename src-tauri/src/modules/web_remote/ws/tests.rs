use super::*;

#[test]
fn carries_api_and_scheme_routes_but_not_cookie_or_transfer_routes() {
    for path in [
        "/api/me",
        "/api/tabs",
        "/api/app/invoke",
        "/api/app/callbacks?session=a",
        "/api/pty/3/stream",
        "/scheme/tyller-pty/s/poll",
    ] {
        assert!(carries(path), "{path}");
    }
    for path in [
        "/api/ws",
        "/api/pair",
        "/api/pair#x",
        "/api/app/upload",
        "/api/app/upload/x",
        "/api/app/download/t",
        "/proxy/5173/",
        "/monitor",
        "/assets/x.js",
    ] {
        assert!(!carries(path), "{path}");
    }
}

#[test]
fn a_page_cannot_set_the_cookie_host_or_origin_of_a_carried_request() {
    let mut base = HeaderMap::new();
    base.insert(
        "cookie",
        HeaderValue::from_static("tyller_remote=real"),
    );
    base.insert("host", HeaderValue::from_static("localhost:1"));
    base.insert("origin", HeaderValue::from_static("http://localhost:1"));
    base.insert(REMOTE_HEADER, HeaderValue::from_static("1"));
    let carried = Carried {
        id: 1,
        method: "POST".into(),
        path: "/api/app/invoke".into(),
        headers: vec![
            ("Cookie".into(), "tyller_remote=forged".into()),
            ("Host".into(), "evil".into()),
            ("X-Tyller-Cmd".into(), "pty_write".into()),
            ("Content-Type".into(), "application/json".into()),
        ],
        body: Some(base64::engine::general_purpose::STANDARD.encode(b"{}")),
    };
    let request = carried_request(&base, None, carried).expect("carried");
    let headers = request.headers();
    assert_eq!(headers["cookie"], "tyller_remote=real");
    assert_eq!(headers["host"], "localhost:1");
    assert_eq!(headers["x-tyller-cmd"], "pty_write");
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers[REMOTE_HEADER], "1");
}

#[test]
fn ws_raw_invoke_carries_x_tyller_cmd_to_handler_403_gate() {
    // WS transport feeds the same handle_invoke: a carried request
    // with X-Tyller-Cmd (raw form) must retain the header so
    // invoke.rs rejects it 403. Prove passthrough for the exact
    // Stage-4c probes (raw sys_resource_usage / fs_read_dir).
    for cmd in ["sys_resource_usage", "fs_read_dir"] {
        let base = HeaderMap::new();
        let carried = Carried {
            id: 9,
            method: "POST".into(),
            path: "/api/app/invoke".into(),
            headers: vec![
                ("X-Tyller-Session".into(), "s1".into()),
                ("X-Tyller-Cmd".into(), cmd.into()),
            ],
            body: Some(base64::engine::general_purpose::STANDARD.encode(b"\x01\x02")),
        };
        let req = carried_request(&base, None, carried).expect("carried");
        assert_eq!(req.headers()["x-tyller-cmd"], cmd);
        assert_eq!(req.headers()["x-tyller-session"], "s1");
    }
}

#[test]
fn only_a_keystroke_passes_a_full_socket() {
    let carried = |cmd: &str| Carried {
        id: 1,
        method: "POST".into(),
        path: "/api/app/invoke".into(),
        headers: vec![("X-Tyller-Cmd".into(), cmd.into())],
        body: None,
    };
    assert!(carried("pty_write").is_keystroke());
    assert!(!carried("pty_resize").is_keystroke());
}

#[test]
fn only_get_head_and_post_are_carried() {
    let carried = |method: &str| Carried {
        id: 1,
        method: method.into(),
        path: "/api/me".into(),
        headers: Vec::new(),
        body: None,
    };
    assert!(carried_request(&HeaderMap::new(), None, carried("GET")).is_ok());
    assert!(carried_request(&HeaderMap::new(), None, carried("DELETE")).is_err());
}
