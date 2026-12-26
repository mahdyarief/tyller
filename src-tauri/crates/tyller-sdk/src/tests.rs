use super::*;
use std::io::Cursor;
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;
use std::thread;

fn read_request(stream: &mut TcpStream) -> ControlRequest {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut line = String::new();
    reader.read_line(&mut line).expect("read request");
    serde_json::from_str(&line).expect("decode request")
}

fn write_response(stream: &mut TcpStream, response: &ControlResponse) {
    let mut bytes = serde_json::to_vec(response).expect("encode response");
    bytes.push(b'\n');
    stream.write_all(&bytes).expect("write response");
    stream.flush().expect("flush response");
}

fn test_timeouts(io: Duration) -> Timeouts {
    Timeouts {
        connect: Duration::from_secs(1),
        io,
    }
}

fn endpoint(
    address: Option<&str>,
    token: Option<&str>,
    pane: Option<&str>,
) -> Result<Endpoint, Error> {
    endpoint_from_parts(
        address.map(str::to_string),
        token.map(str::to_string),
        pane.map(str::to_string),
    )
}

#[test]
fn environment_is_strict_and_has_no_owner_fallback() {
    assert!(endpoint(Some("127.0.0.1:4312"), Some("secret"), Some("7")).is_ok());
    for (address, token, pane, code) in [
        (None, Some("secret"), Some("7"), "no_context"),
        (Some(""), Some("secret"), Some("7"), "no_context"),
        (Some("127.0.0.1:4312"), None, Some("7"), "no_context"),
        (Some("127.0.0.1:4312"), Some(""), Some("7"), "no_context"),
        (Some("127.0.0.1:4312"), Some("secret"), None, "no_context"),
        (
            Some("127.0.0.1:4312"),
            Some("secret"),
            Some("pane"),
            "no_context",
        ),
        (
            Some("192.0.2.1:4312"),
            Some("secret"),
            Some("7"),
            "invalid_endpoint",
        ),
    ] {
        let error = endpoint(address, token, pane)
            .err()
            .expect("reject endpoint");
        assert_eq!(error.code, code);
    }
}

#[test]
fn capabilities_filter_public_ops_and_default_to_empty() {
    assert!(public_operations(&json!({})).is_empty());
    assert!(public_operations(&json!({ "public_ops": "get_context" })).is_empty());
    let operations = public_operations(&json!({
        "public_ops": ["get_context", "unknown", "get_diagnostics", 7, "get_context"]
    }));
    assert_eq!(
        operations,
        vec!["get_context".to_string(), "get_diagnostics".to_string()]
    );
}

#[test]
fn handshake_filters_operations_and_call_sends_public_call() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let address = listener.local_addr().expect("listener address").to_string();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept handshake");
        let request = read_request(&mut stream);
        assert_eq!(request.method, METHOD_CAPABILITIES);
        assert_eq!(request.token, "secret");
        assert_eq!(request.caller.pane_id, Some(7));
        write_response(
            &mut stream,
            &ControlResponse::success(
                request.id,
                json!({ "public_ops": ["get_context", "evil", "get_diagnostics"] }),
            ),
        );

        let (mut stream, _) = listener.accept().expect("accept call");
        let request = read_request(&mut stream);
        assert_eq!(request.method, METHOD_PUBLIC_CALL);
        assert_eq!(
            request.params,
            json!({ "op": "get_context", "args": { "path": "lib.rs" } })
        );
        assert_eq!(request.token, "secret");
        assert_eq!(request.caller.pane_id, Some(7));
        write_response(
            &mut stream,
            &ControlResponse::success(request.id, json!({ "content": "ok" })),
        );

        listener.set_nonblocking(true).ok();
        assert!(
            listener.accept().is_err(),
            "rejected op opened a connection"
        );
    });

    let client = Client::from_endpoint(
        Endpoint {
            address,
            token: "secret".to_string(),
            pane_id: 7,
        },
        test_timeouts(Duration::from_secs(1)),
    )
    .expect("connect");
    assert_eq!(
        client.operations().to_vec(),
        vec!["get_context".to_string(), "get_diagnostics".to_string()]
    );
    assert_eq!(
        client
            .call("get_context", json!({ "path": "lib.rs" }))
            .expect("call"),
        json!({ "content": "ok" })
    );
    let error = client
        .call("evil", json!({}))
        .expect_err("reject unknown op");
    assert_eq!(error.code, "unsupported");
    let error = client
        .call("open_file", json!({}))
        .expect_err("reject unadvertised op");
    assert_eq!(error.code, "unsupported");
    server.join().expect("server thread");
}

#[test]
fn call_returns_server_error_code_and_message() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let address = listener.local_addr().expect("listener address").to_string();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept handshake");
        let request = read_request(&mut stream);
        write_response(
            &mut stream,
            &ControlResponse::success(request.id, json!({ "public_ops": ["open_file"] })),
        );

        let (mut stream, _) = listener.accept().expect("accept call");
        let request = read_request(&mut stream);
        write_response(
            &mut stream,
            &ControlResponse::failure(request.id, "unauthorized", "invalid credential"),
        );
    });

    let client = Client::from_endpoint(
        Endpoint {
            address,
            token: "secret".to_string(),
            pane_id: 7,
        },
        test_timeouts(Duration::from_secs(1)),
    )
    .expect("connect");
    let error = client
        .call("open_file", json!({ "path": "lib.rs" }))
        .expect_err("server failure");
    assert_eq!(error.code, "unauthorized");
    assert_eq!(error.message, "invalid credential");
    server.join().expect("server thread");
}

#[test]
fn call_timeout_after_send_is_unknown_and_not_retried() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let address = listener.local_addr().expect("listener address").to_string();
    let connections = Arc::new(AtomicUsize::new(0));
    let server_connections = Arc::clone(&connections);
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept handshake");
        server_connections.fetch_add(1, Ordering::SeqCst);
        let request = read_request(&mut stream);
        write_response(
            &mut stream,
            &ControlResponse::success(request.id, json!({ "public_ops": ["get_context"] })),
        );

        let (mut stream, _) = listener.accept().expect("accept call");
        server_connections.fetch_add(1, Ordering::SeqCst);
        let request = read_request(&mut stream);
        assert_eq!(request.method, METHOD_PUBLIC_CALL);
        thread::sleep(Duration::from_millis(250));
        drop(stream);
    });

    let client = Client::from_endpoint(
        Endpoint {
            address,
            token: "secret".to_string(),
            pane_id: 7,
        },
        test_timeouts(Duration::from_millis(100)),
    )
    .expect("connect");
    let error = client
        .call("get_context", json!({}))
        .expect_err("timed out call");
    assert_eq!(error.code, "timeout");
    assert!(error.message.contains("unknown"));
    assert_eq!(connections.load(Ordering::SeqCst), 2);
    server.join().expect("server thread");
    assert_eq!(connections.load(Ordering::SeqCst), 2);
}

#[test]
fn framing_bounds_messages_at_65536_bytes_including_newline() {
    let bytes = vec![b'x'; MAX_MESSAGE_BYTES + 1];
    let error = read_response(&mut Cursor::new(bytes), "id").expect_err("oversized");
    assert_eq!(error.code, "message_too_large");

    let response = ControlResponse::success("id", json!({ "ok": true }));
    let mut bytes = serde_json::to_vec(&response).expect("encode");
    bytes.push(b'\n');
    assert!(bytes.len() <= MAX_MESSAGE_BYTES);
    assert!(read_response(&mut Cursor::new(bytes), "id").is_ok());

    let incomplete = serde_json::to_vec(&response).expect("encode");
    let error = read_response(&mut Cursor::new(incomplete), "id").expect_err("incomplete");
    assert_eq!(error.code, "invalid_response");

    let request = ControlRequest {
        protocol: PROTOCOL_VERSION,
        id: "id".to_string(),
        token: "secret".to_string(),
        method: METHOD_PUBLIC_CALL.to_string(),
        params: json!({ "blob": "x".repeat(MAX_MESSAGE_BYTES) }),
        caller: CallerContext::default(),
    };
    let error = encode_request(&request).expect_err("oversized request");
    assert_eq!(error.code, "message_too_large");
}

#[test]
fn request_ids_are_safe_ascii() {
    let id = request_id();
    assert!(id.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'));
}
