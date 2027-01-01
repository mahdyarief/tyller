use super::*;

struct Files;

impl Assets for Files {
    fn read(&self, key: &str) -> Option<Vec<u8>> {
        match key {
            "web-index.html" => Some(b"<html>web</html>".to_vec()),
            "assets/app.js" => Some(b"console.log(1)".to_vec()),
            "logo.png" => Some(b"PNG".to_vec()),
            _ => None,
        }
    }
}

struct NoSessions;

impl PtySessions for NoSessions {
    fn terminal(&self, _id: u32) -> Option<Arc<dyn stream::Terminal>> {
        None
    }
}

/// Test access: any paired device (grant checked by handlers) may act.
/// `tab_action` performs the action in-process (no `TabEvents` fallback
/// remains): `new` mints 4242 unless the space is "nope"; `close`
/// records the id and refuses 404.
#[derive(Default)]
struct OpenTestAccess {
    closed: std::sync::Arc<std::sync::Mutex<Vec<u32>>>,
    spaces: std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>,
}

impl crate::modules::web_remote::access::AccessProvider for OpenTestAccess {
    fn current(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> bool {
        true
    }
    fn all_space_ids(&self) -> std::collections::BTreeSet<String> {
        self.spaces.lock().unwrap().clone()
    }
    fn snapshot(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
    ) -> Result<
        crate::modules::web_remote::tabs::TabSnapshot,
        crate::modules::web_remote::access::AccessError,
    > {
        Ok(crate::modules::web_remote::tabs::TabSnapshot {
            version: 1,
            tabs: Vec::new(),
        })
    }
    fn authorize_pty(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
        pty_id: u32,
    ) -> Result<(), crate::modules::web_remote::access::AccessError> {
        if pty_id == 7 {
            Ok(())
        } else {
            Err(crate::modules::web_remote::access::AccessError::not_found(
                "no such terminal",
            ))
        }
    }
    fn tab_action(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
        action: &str,
        space_id: Option<&str>,
        tab_id: Option<u32>,
        _mode: &str,
        _expected_version: u64,
        _confirmed: bool,
    ) -> Result<Option<u32>, crate::modules::web_remote::access::AccessError> {
        match action {
            "new" => {
                if space_id == Some("nope") {
                    Ok(None)
                } else {
                    Ok(Some(4242))
                }
            }
            "close" => {
                let id = tab_id.unwrap_or(0);
                self.closed.lock().unwrap().push(id);
                if id == 404 {
                    Err(crate::modules::web_remote::access::AccessError::not_found(
                        "no such tab",
                    ))
                } else {
                    Ok(Some(id))
                }
            }
            _ => Ok(None),
        }
    }
}

pub(crate) fn deps(port: u16) -> Deps {
    Deps {
        assets: Arc::new(Files),
        tabs: Arc::new(TabRegistry::new()),
        hosts: HostPolicy::loopback(port),
        viewers: Arc::new(AtomicUsize::new(0)),
        devices: Arc::new(crate::modules::web_remote::devices::DeviceStore::memory()),
        pairing: Arc::new(crate::modules::web_remote::devices::Pairing::default()),
        sessions: Arc::new(NoSessions),
        limits: Arc::new(StreamLimits::default()),
        events: Arc::new(NoEvents),
        https: false,
        relay: None,
        schemes: None,
        ports: None,
        audit: None,
        rate_limit: None,
        transfers: None,
        access: Arc::new(OpenTestAccess::default()),
        documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    }
}

fn raw_get(port: u16, host: &str, path: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

/// Access yang snapshot-nya registry global: untuk test stream publish.
struct RegistryAccess {
    tabs: std::sync::Arc<super::super::tabs::TabRegistry>,
    changes_tx: std::sync::Arc<std::sync::Mutex<tokio::sync::watch::Sender<u64>>>,
}
impl RegistryAccess {
    fn new(tabs: std::sync::Arc<super::super::tabs::TabRegistry>) -> Self {
        let (tx, _rx) = tokio::sync::watch::channel(0u64);
        Self {
            tabs,
            changes_tx: std::sync::Arc::new(std::sync::Mutex::new(tx)),
        }
    }
    fn bump_changes(&self) {
        self.changes_tx.lock().unwrap().send_modify(|v| *v += 1);
    }
}
impl crate::modules::web_remote::access::AccessProvider for RegistryAccess {
    fn current(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> bool {
        true
    }
    fn snapshot(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
    ) -> Result<
        crate::modules::web_remote::tabs::TabSnapshot,
        crate::modules::web_remote::access::AccessError,
    > {
        Ok((*self.tabs.snapshot()).clone())
    }
    fn authorize_pty(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
        pty_id: u32,
    ) -> Result<(), crate::modules::web_remote::access::AccessError> {
        if pty_id == 7 {
            Ok(())
        } else {
            Err(crate::modules::web_remote::access::AccessError::not_found(
                "no such terminal",
            ))
        }
    }
    fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes_tx.lock().unwrap().clone().subscribe()
    }
}

fn serve_for_test() -> (u16, watch::Sender<bool>, Deps) {
    let (port, pair, stop) = serve_registry();
    (port, stop, pair.0)
}
fn serve_registry() -> (
    u16,
    (Deps, std::sync::Arc<RegistryAccess>),
    watch::Sender<bool>,
) {
    // Pasang RegistryAccess sebelum accept_loop di-spawn; deps yang
    // di-clone spawn tidak melihat perubahan sesudahnya.
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = watch::channel(false);
    let mut d = deps(port);
    d.sessions = Arc::new(NoSessions);
    let access = std::sync::Arc::new(RegistryAccess::new(d.tabs.clone()));
    d.access = access.clone();
    tauri::async_runtime::spawn(accept_loop(listener, d.clone(), stopped));
    (port, (d, access), stop)
}

fn serve_with(sessions: Arc<dyn PtySessions>) -> (u16, watch::Sender<bool>, Deps) {
    serve_full(sessions, Arc::new(NoEvents))
}

fn serve_full(
    sessions: Arc<dyn PtySessions>,
    events: Arc<dyn TabEvents>,
) -> (u16, watch::Sender<bool>, Deps) {
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = watch::channel(false);
    let mut deps = deps(port);
    deps.sessions = sessions;
    deps.events = events;
    tauri::async_runtime::spawn(accept_loop(listener, deps.clone(), stopped));
    (port, stop, deps)
}

pub(in crate::modules::web_remote) struct NoEvents;

impl TabEvents for NoEvents {
    fn open(&self, _space_id: &str, _mode: &str) -> Option<u32> {
        None
    }

    fn close(&self, _tab_id: u32) -> bool {
        false
    }
}

/// Stands in for the store and the PTYs: records the actions and answers
/// as if one space existed and one tab was openable.
#[derive(Default)]
struct RecordingEvents {
    sent: std::sync::Mutex<Vec<String>>,
    closed: std::sync::Mutex<Vec<u32>>,
}

#[test]
fn tab_action_recorder_distinguishes_missing_targets() {
    let events = RecordingEvents::default();
    assert_eq!(events.open("nope", "blocks"), None);
    assert!(events.sent.lock().unwrap().is_empty());
    assert_eq!(events.open("local", "blocks"), Some(4242));
    assert_eq!(*events.sent.lock().unwrap(), ["local/blocks"]);
    assert!(!events.close(404));
    assert_eq!(*events.closed.lock().unwrap(), [404]);
}

impl TabEvents for RecordingEvents {
    fn open(&self, space_id: &str, mode: &str) -> Option<u32> {
        if space_id == "nope" {
            return None;
        }
        self.sent.lock().unwrap().push(format!("{space_id}/{mode}"));
        Some(4242)
    }

    fn close(&self, tab_id: u32) -> bool {
        self.closed.lock().unwrap().push(tab_id);
        tab_id != 404
    }
}

#[derive(Default)]
struct RecordingTerminal {
    control: crate::modules::pty::control::SharedControl,
    writes: std::sync::Mutex<Vec<u8>>,
    resizes: std::sync::Mutex<Vec<(u16, u16)>>,
    /// Settable spawn generation; `None` skips pinning (existing tests).
    generation: std::sync::Mutex<Option<u64>>,
    /// Scripted generations: each call pops unless one remains.
    generation_seq: std::sync::Mutex<Vec<u64>>,
    unused: std::sync::atomic::AtomicBool,
}

impl stream::Terminal for RecordingTerminal {
    fn control(&self) -> Option<&crate::modules::pty::control::SharedControl> {
        Some(&self.control)
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        let (_tx, rx) = watch::channel(0u64);
        rx
    }

    fn snapshot(&self) -> super::stream::ReplaySnapshot {
        super::stream::ReplaySnapshot {
            events: Vec::new(),
            sequence: 0,
            cols: 80,
            rows: 24,
            truncated: false,
            sizes: Vec::new(),
        }
    }

    fn replay_after(
        &self,
        _checkpoint: u64,
    ) -> Result<Vec<super::stream::ReplayEvent>, super::stream::ReplayError> {
        Ok(Vec::new())
    }

    fn exit_code(&self) -> Option<i32> {
        None
    }

    fn theme(&self) -> Option<super::stream::TerminalColors> {
        None
    }

    fn write_remote<'a>(
        &'a self,
        bytes: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        self.writes.lock().unwrap().extend_from_slice(&bytes);
        Box::pin(async { Ok(()) })
    }

    fn resize_remote(&self, cols: u16, rows: u16) -> Result<(), String> {
        self.resizes.lock().unwrap().push((cols, rows));
        Ok(())
    }

    fn unused(&self) -> bool {
        self.unused.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn generation(&self) -> Option<u64> {
        let mut seq = self.generation_seq.lock().unwrap();
        if seq.len() > 1 {
            return seq.remove(0).into();
        }
        if let Some(only) = seq.first() {
            return Some(*only);
        }
        *self.generation.lock().unwrap()
    }
}

struct OneTerminal(Arc<RecordingTerminal>);

impl PtySessions for OneTerminal {
    fn terminal(&self, _id: u32) -> Option<Arc<dyn stream::Terminal>> {
        Some(self.0.clone())
    }
}

fn publish_pty(deps: &Deps, pty_id: u32) {
    deps.tabs.publish(
        "main",
        vec![crate::modules::web_remote::tabs::RemoteTab {
            id: 1,
            title: "shell".into(),
            kind: "terminal".into(),
            space_id: Some("default".into()),
            workspace: None,
            space_name: None,
            space_color: None,
            cwd: None,
            mode: Some("terminal".into()),
            panes: vec![crate::modules::web_remote::tabs::RemotePane {
                leaf_id: 1,
                pty_id: Some(pty_id),
                ended: false,
                active: true,
            }],
            agent: None,
        }],
    );
}

fn raw_request(port: u16, request: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

fn post(port: u16, host: &str, path: &str, extra: &[(&str, &str)], body: &str) -> String {
    let origin = format!("http://{host}");
    let mut headers = vec![
        ("Host", host.to_string()),
        ("Origin", origin),
        ("x-tyller-remote", "1".to_string()),
        ("Content-Type", "application/json".to_string()),
        ("Content-Length", body.len().to_string()),
        ("Connection", "close".to_string()),
    ];
    for (name, value) in extra {
        headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        // An empty value means "leave this header out".
        if !value.is_empty() {
            headers.push((name, value.to_string()));
        }
    }
    let headers: String = headers
        .into_iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect();
    raw_request(
        port,
        &format!("POST {path} HTTP/1.1\r\n{headers}\r\n{body}"),
    )
}

fn set_cookie(response: &str) -> Option<String> {
    response.lines().find_map(|line| {
        if !line.to_ascii_lowercase().starts_with("set-cookie:") {
            return None;
        }
        Some(line[11..].trim().split(';').next()?.to_string())
    })
}

/// A page's socket: pairs a device, then opens `/api/ws` from `origin`.
fn open_socket(
    port: u16,
    deps: &Deps,
    origin: &str,
) -> Result<
    tokio_tungstenite::tungstenite::WebSocket<std::net::TcpStream>,
    Box<tokio_tungstenite::tungstenite::Error>,
> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let host = format!("localhost:{port}");
    let code = deps.pairing.start();
    let paired = post(
        port,
        &host,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{code}\",\"deviceName\":\"phone\"}}"),
    );
    let cookie = set_cookie(&paired).expect("a device cookie");
    let mut request = format!("ws://{host}/api/ws").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("Origin", origin.parse().unwrap());
    request
        .headers_mut()
        .insert("Cookie", cookie.parse().unwrap());
    let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    tokio_tungstenite::tungstenite::client(request, stream)
        .map(|(socket, _)| socket)
        .map_err(|error| match error {
            tokio_tungstenite::tungstenite::HandshakeError::Failure(error) => Box::new(error),
            tokio_tungstenite::tungstenite::HandshakeError::Interrupted(_) => {
                panic!("blocking handshake was interrupted")
            }
        })
}

#[test]
fn a_page_socket_carries_requests_and_streams_and_refuses_other_origins() {
    use tokio_tungstenite::tungstenite::Message;
    let (port, stop, deps) = serve_for_test();
    let host = format!("localhost:{port}");

    let refused = open_socket(port, &deps, "http://evil.example").err();
    assert!(
        matches!(refused.as_deref(), Some(tokio_tungstenite::tungstenite::Error::Http(response)) if response.status() == 403),
        "{refused:?}"
    );

    let mut socket = open_socket(port, &deps, &format!("http://{host}")).expect("socket");
    socket
        .send(Message::Text(
            r#"{"t":"req","id":7,"method":"GET","path":"/api/me"}"#.into(),
        ))
        .unwrap();
    let head = socket.read().unwrap().into_text().unwrap();
    assert!(
        head.contains(r#""id":7"#) && head.contains(r#""status":200"#),
        "{head}"
    );
    let Message::Binary(chunk) = socket.read().unwrap() else {
        panic!("expected the body")
    };
    assert_eq!(&chunk[..4], &7u32.to_be_bytes());
    assert!(String::from_utf8_lossy(&chunk[4..]).contains("phone"));
    let end = socket.read().unwrap().into_text().unwrap();
    assert!(end.contains(r#""t":"end""#), "{end}");

    // A stream stays open on the socket, and a cancel ends it.
    // tabs_stream_doc binds on connect; carried request needs no pre-bind.
    let tabs_doc = crate::modules::web_remote::access::mint_document_nonce();
    socket
        .send(Message::Text(
            format!(
                r#"{{"t":"req","id":8,"method":"GET","path":"/api/tabs?document={}"}}"#,
                tabs_doc
            )
            .into(),
        ))
        .unwrap();
    let head = socket.read().unwrap().into_text().unwrap();
    assert!(head.contains(r#""status":200"#), "{head}");
    // The heartbeat may come before the first snapshot.
    let snapshot = (0..3).find_map(|_| match socket.read().unwrap() {
        Message::Binary(chunk) => {
            let text = String::from_utf8_lossy(&chunk[4..]).into_owned();
            text.contains("event: tabs").then_some(text)
        }
        _ => None,
    });
    assert!(snapshot.is_some(), "no tabs snapshot");
    socket
        .send(Message::Text(r#"{"t":"cancel","id":8}"#.into()))
        .unwrap();

    // Pairing sets a cookie, which a carried response cannot.
    socket
        .send(Message::Text(
            r#"{"t":"req","id":9,"method":"POST","path":"/api/pair","body":""}"#.into(),
        ))
        .unwrap();
    // Frames of the cancelled stream may still be in flight.
    let head = (0..5)
        .find_map(|_| match socket.read().unwrap() {
            Message::Text(text) if text.contains(r#""id":9"#) => Some(text.to_string()),
            _ => None,
        })
        .expect("a head for the pairing request");
    assert!(head.contains(r#""status":400"#), "{head}");

    // A forgotten device loses its socket.
    for device in deps.devices.list() {
        deps.devices.revoke(&device.id);
    }
    let closed = (0..10).any(|_| matches!(socket.read(), Ok(Message::Close(_)) | Err(_)));
    assert!(closed, "the socket outlived its device");
    let _ = stop.send(true);
}

#[test]
fn the_server_serves_the_page_and_assets_to_its_own_host_only() {
    let (port, stop, _deps) = serve_for_test();
    let page = raw_get(port, &format!("localhost:{port}"), "/monitor");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    let lower = page.to_ascii_lowercase();
    assert!(lower.contains("cache-control: no-store"));
    assert!(lower.contains("content-security-policy:"));
    assert!(lower.contains("x-frame-options: deny"));
    assert!(lower.contains("x-content-type-options: nosniff"));
    assert!(lower.contains("referrer-policy: no-referrer"));
    assert!(!lower.contains("access-control-allow-origin"));

    let asset = raw_get(port, &format!("localhost:{port}"), "/assets/app.js");
    assert!(asset.starts_with("HTTP/1.1 200"), "{asset}");
    assert!(asset
        .to_ascii_lowercase()
        .contains("cache-control: public, max-age=31536000, immutable"));

    let logo = raw_get(port, &format!("localhost:{port}"), "/logo.png");
    assert!(logo.starts_with("HTTP/1.1 200"), "{logo}");
    assert!(
        logo.to_ascii_lowercase()
            .contains("content-type: image/png"),
        "{logo}"
    );

    let root = raw_get(port, &format!("localhost:{port}"), "/");
    assert!(root.starts_with("HTTP/1.1 302"), "{root}");
    assert!(
        root.to_ascii_lowercase().contains("location: /monitor"),
        "{root}"
    );

    let rebound = raw_get(port, &format!("evil.example:{port}"), "/monitor");
    assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");
    for missing in [
        "/web-index.html",
        "/settings.html",
        "/assets/../web-index.html",
        "/assets/nope.js",
    ] {
        let out = raw_get(port, &format!("localhost:{port}"), missing);
        assert!(out.starts_with("HTTP/1.1 404"), "{missing}: {out}");
    }
    let _ = stop.send(true);
}

fn raw_ask(port: u16, host: &str, path: &str, extra: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Connection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

const PAGE: &str = "Accept: text/html,*/*;q=0.8\r\n";

#[test]
fn a_page_load_gets_a_page_for_a_dead_end_and_everything_else_plain_text() {
    let (port, stop, deps) = serve_for_test();
    deps.hosts.own.set("box.tail1.ts.net");
    let here = format!("localhost:{port}");

    let refused = raw_ask(port, "evil<b>.example", "/app/", PAGE);
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    let lower = refused.to_ascii_lowercase();
    assert!(lower.contains("content-type: text/html"), "{refused}");
    assert!(lower.contains("content-security-policy: default-src 'self'"));
    assert!(lower.contains("x-frame-options: deny"));
    assert!(refused.contains("evil&lt;b&gt;.example"));
    assert!(refused.contains("<a href=\"/app/\">Try again</a>"));
    assert!(!refused.contains("<script"));
    for secret in ["box", "tail1", "127.0.0.1", env!("CARGO_PKG_VERSION")] {
        assert!(!refused.contains(secret), "{secret}: {refused}");
    }
    for (path, extra) in [
        ("/api/me", "Accept: */*\r\n"),
        ("/assets/app.js", ""),
        (super::super::ws::WS_PATH, "Upgrade: websocket\r\n"),
    ] {
        let plain = raw_ask(port, "evil.example", path, extra);
        assert!(plain.starts_with("HTTP/1.1 403"), "{plain}");
        assert!(plain.ends_with("This host is not allowed."), "{plain}");
    }

    for (path, status, says) in [
        ("/nope", "404", "Nothing is at this address"),
        ("/app/nope", "403", "This device may not open this"),
        ("/proxy/3000/", "401", "This browser is not paired"),
        ("/api/app/download/x", "401", "This browser is not paired"),
    ] {
        let page = raw_ask(port, &here, path, PAGE);
        assert!(page.starts_with(&format!("HTTP/1.1 {status}")), "{page}");
        assert!(page.contains(&format!("<h1>{says}</h1>")), "{page}");
        let plain = raw_ask(port, &here, path, "");
        assert!(plain.starts_with(&format!("HTTP/1.1 {status}")), "{plain}");
        assert!(!plain.contains("<h1>"), "{plain}");
    }
    assert!(!raw_ask(port, &here, "/api/me", PAGE).contains("<h1>"));
    assert!(raw_ask(port, &here, "/monitor", PAGE).ends_with("<html>web</html>"));
    let _ = stop.send(true);
}

#[test]
fn the_own_name_opens_a_websocket_from_its_own_origin_only() {
    let (port, stop, deps) = serve_for_test();
    let name = format!("box.tail1.ts.net:{port}");
    let ask = |host: &str, origin: &str, cookie: &str| {
        raw_ask(
            port,
            host,
            super::super::ws::WS_PATH,
            &format!(
                "Origin: http://{origin}\r\nCookie: {cookie}\r\nUpgrade: websocket\r\n\
Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
            ),
        )
    };
    // Not known yet: refused by the host check.
    assert!(ask(&name, &name, "").ends_with("This host is not allowed."));
    deps.hosts.own.set("box.tail1.ts.net");
    assert!(ask(&name, "evil.example", "").ends_with("This origin is not allowed."));
    assert!(ask(&name, &name, "").starts_with("HTTP/1.1 401"));

    let code = deps.pairing.start();
    let paired = post(
        port,
        &name,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{code}\",\"deviceName\":\"phone\"}}"),
    );
    let cookie = set_cookie(&paired).expect("a device cookie");
    let me = raw_ask(port, &name, "/api/me", &format!("Cookie: {cookie}\r\n"));
    assert!(me.starts_with("HTTP/1.1 200"), "{me}");
    assert!(ask(&name, "evil.example", &cookie).starts_with("HTTP/1.1 403"));

    use std::io::{Read, Write};
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        socket,
        "GET {} HTTP/1.1\r\nHost: {name}\r\nOrigin: http://{name}\r\nCookie: {cookie}\r\n\
Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
        super::super::ws::WS_PATH
    )
    .unwrap();
    let mut status = [0u8; 12];
    socket.read_exact(&mut status).unwrap();
    assert_eq!(&status, b"HTTP/1.1 101");
    let _ = stop.send(true);
}

#[test]
fn magicdns_host_over_https_proxy_is_allowed_and_unknown_is_refused() {
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = watch::channel(false);
    let mut deps = deps(port);
    deps.hosts = HostPolicy {
        port,
        names: vec!["devbox.tail1234ab.ts.net".to_string()],
        any_ip: false,
        allow_default_port: true,
        own: Default::default(),
    };
    deps.https = true;
    tauri::async_runtime::spawn(accept_loop(listener, deps.clone(), stopped));
    for host in [
        "devbox.tail1234ab.ts.net".to_string(),
        "devbox.tail1234ab.ts.net:443".to_string(),
        format!("devbox.tail1234ab.ts.net:{port}"),
    ] {
        let out = raw_get(port, &host, "/monitor");
        assert!(out.starts_with("HTTP/1.1 200"), "{host}: {out}");
    }
    for host in [
        "evil.example",
        "evil.example:443",
        "other.tail1234ab.ts.net",
        "devbox.tail1234ab.ts.net:8443",
    ] {
        let out = raw_get(port, host, "/monitor");
        assert!(out.starts_with("HTTP/1.1 403"), "{host}: {out}");
    }
    assert!(cookie_header("tok", true).contains("; Secure"));
    let _ = stop.send(true);
}

#[test]
fn pairing_sets_a_cookie_and_revoking_the_device_ends_its_access() {
    let (port, stop, deps) = serve_for_test();
    let host = format!("localhost:{port}");
    let code = deps.pairing.start();
    let cookie = format!("{{\"code\":\"{code}\",\"deviceName\":\"phone\"}}");
    let response = post(port, &host, "/api/pair", &[], &cookie);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let device_cookie = set_cookie(&response).expect("a device cookie");
    assert!(device_cookie.starts_with("tyller_remote="));
    assert!(response.contains("HttpOnly") && response.contains("SameSite=Strict"));
    assert!(!response.contains("Secure"), "plain HTTP cannot set Secure");

    let me = raw_request(
        port,
        &format!(
            "GET /api/me HTTP/1.1\r\nHost: {host}\r\nCookie: {device_cookie}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(me.starts_with("HTTP/1.1 200"), "{me}");
    assert!(me.contains("\"phone\""));
    // A new pairing starts watch-only; a desktop admin widens grants.
    assert!(
        me.contains("\"grant\":{\"app\":false,\"input\":false,\"tabs\":false}"),
        "{me}"
    );

    // A device paired before the new name, also beside a new cookie that no longer counts.
    let old_cookie = device_cookie.replacen("tyller_remote=", "terax_remote=", 1);
    for sent in [
        old_cookie.clone(),
        format!("tyller_remote=gone; {old_cookie}"),
    ] {
        let me = raw_request(
            port,
            &format!("GET /api/me HTTP/1.1\r\nHost: {host}\r\nCookie: {sent}\r\nConnection: close\r\n\r\n"),
        );
        assert!(me.starts_with("HTTP/1.1 200"), "{sent}: {me}");
    }

    // The same code cannot pair twice.
    let again = post(port, &host, "/api/pair", &[], &cookie);
    assert!(again.starts_with("HTTP/1.1 403"), "{again}");

    for device in deps.devices.list() {
        deps.devices.revoke(&device.id);
    }
    let revoked = raw_request(
        port,
        &format!(
            "GET /api/me HTTP/1.1\r\nHost: {host}\r\nCookie: {device_cookie}\r\nConnection: close\r\n\r\n"
        ),
    );
    assert!(revoked.starts_with("HTTP/1.1 401"), "{revoked}");
    let _ = stop.send(true);
}

#[test]
fn qa_fixture_pairing_is_born_with_authorized_spaces_plain_pairing_is_not() {
    assert_eq!(parse_qa_space_ids(""), Default::default());
    assert_eq!(parse_qa_space_ids(" , ,"), Default::default());
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = format!("localhost:{port}");
    let (stop, stopped) = watch::channel(false);
    let mut deps = deps(port);
    deps.qa_pairing_code = Some("AB39XK".into());
    deps.qa_space_ids = parse_qa_space_ids("qa-fixture-space, other");
    assert!(deps.pairing.seed("AB39XK"));
    tauri::async_runtime::spawn(accept_loop(listener, deps.clone(), stopped));
    let body = "{\"code\":\"ab39xk\",\"deviceName\":\"qa-device\"}";
    let response = post(port, &host, "/api/pair", &[], body);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("\"grant\":{\"input\":true,\"tabs\":true,\"app\":true}"),
        "{response}"
    );
    let cookie = set_cookie(&response).expect("a device cookie");
    let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
    let caller = deps
        .devices
        .authenticate(token)
        .expect("paired fixture device");
    let expected: std::collections::BTreeSet<String> = ["qa-fixture-space".into(), "other".into()]
        .into_iter()
        .collect();
    assert_eq!(caller.space_ids, expected);
    let _ = stop.send(true);
}

#[test]
fn the_first_full_pairing_code_grants_all_spaces_once_and_later_codes_are_watch_only() {
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = format!("localhost:{port}");
    let (stop, stopped) = watch::channel(false);
    let mut deps = deps(port);
    let all_spaces: std::collections::BTreeSet<String> =
        ["s1".to_string(), "s2".to_string()].into_iter().collect();
    deps.access = Arc::new(OpenTestAccess {
        spaces: std::sync::Arc::new(std::sync::Mutex::new(all_spaces.clone())),
        ..Default::default()
    });
    tauri::async_runtime::spawn(accept_loop(listener, deps.clone(), stopped));

    // A desktop code stays watch-only even when no device has full access.
    let desktop = deps.pairing.start();
    let response = post(
        port,
        &host,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{desktop}\",\"deviceName\":\"desktop-paired\"}}"),
    );
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("\"grant\":{\"input\":false,\"tabs\":false,\"app\":false}"),
        "{response}"
    );
    let cookie = set_cookie(&response).expect("a device cookie");
    let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
    assert_eq!(
        deps.devices.authenticate(token).unwrap().space_ids,
        all_spaces
    );

    // The full code gives Grant::ALL and all Spaces once.
    let full_code = deps.pairing.start_full();
    let response = post(
        port,
        &host,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{full_code}\",\"deviceName\":\"first\"}}"),
    );
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("\"grant\":{\"input\":true,\"tabs\":true,\"app\":true}"),
        "{response}"
    );
    let cookie = set_cookie(&response).expect("a device cookie");
    let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
    let first = deps
        .devices
        .authenticate(token)
        .expect("paired first device");
    assert_eq!(first.grant, crate::modules::web_remote::devices::Grant::ALL);
    assert_eq!(first.space_ids, all_spaces);

    let again = post(
        port,
        &host,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{full_code}\",\"deviceName\":\"second\"}}"),
    );
    assert!(again.starts_with("HTTP/1.1 403"), "{again}");

    // A store that already has a full device gives watch-only for any code.
    let later = deps.pairing.start_full();
    let response = post(
        port,
        &host,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{later}\",\"deviceName\":\"later\"}}"),
    );
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("\"grant\":{\"input\":false,\"tabs\":false,\"app\":false}"),
        "{response}"
    );
    let cookie = set_cookie(&response).expect("a device cookie");
    let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
    let later_device = deps
        .devices
        .authenticate(token)
        .expect("paired later device");
    assert_eq!(later_device.space_ids, all_spaces);
    let _ = stop.send(true);
}

#[test]
fn a_full_first_device_code_waits_until_a_space_exists_and_a_normal_code_still_pairs() {
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = format!("localhost:{port}");
    let (stop, stopped) = watch::channel(false);
    let mut deps = deps(port);
    let spaces = std::sync::Arc::new(std::sync::Mutex::new(
        std::collections::BTreeSet::<String>::new(),
    ));
    deps.access = Arc::new(OpenTestAccess {
        spaces: spaces.clone(),
        ..Default::default()
    });
    tauri::async_runtime::spawn(accept_loop(listener, deps.clone(), stopped));

    let full_code = deps.pairing.start_full();
    let body = format!("{{\"code\":\"{full_code}\",\"deviceName\":\"first\"}}");
    for _ in 0..crate::modules::web_remote::devices::PAIRING_ATTEMPTS {
        let response = post(port, &host, "/api/pair", &[], &body);
        assert!(response.starts_with("HTTP/1.1 503"), "{response}");
        assert!(
            response.contains("Tyller is still starting. Try this code again in a moment."),
            "{response}"
        );
        assert!(
            deps.devices.list().is_empty(),
            "a device was added before the workspace loaded"
        );
    }

    let normal = deps.pairing.start();
    let response = post(
        port,
        &host,
        "/api/pair",
        &[],
        &format!("{{\"code\":\"{normal}\",\"deviceName\":\"watcher\"}}"),
    );
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("\"grant\":{\"input\":false,\"tabs\":false,\"app\":false}"),
        "{response}"
    );
    let cookie = set_cookie(&response).expect("a device cookie");
    let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
    let watcher = deps.devices.authenticate(token).expect("paired watcher");
    assert!(watcher.space_ids.is_empty());

    spaces.lock().unwrap().insert("s1".to_string());
    let response = post(port, &host, "/api/pair", &[], &body);
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(
        response.contains("\"grant\":{\"input\":true,\"tabs\":true,\"app\":true}"),
        "{response}"
    );
    let cookie = set_cookie(&response).expect("a device cookie");
    let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
    let first = deps
        .devices
        .authenticate(token)
        .expect("paired first device");
    assert_eq!(first.grant, crate::modules::web_remote::devices::Grant::ALL);
    let expected: std::collections::BTreeSet<String> = ["s1".to_string()].into_iter().collect();
    assert_eq!(first.space_ids, expected);
    let _ = stop.send(true);
}

#[test]
fn a_post_without_the_client_header_or_from_another_site_is_refused() {
    let (port, stop, _deps) = serve_for_test();
    let host = format!("localhost:{port}");
    let body = "{\"code\":\"AAAAAA\",\"deviceName\":\"phone\"}";

    let no_header = post(port, &host, "/api/pair", &[("x-tyller-remote", "")], body);
    assert!(
        no_header.starts_with("HTTP/1.1 403"),
        "missing header: {no_header}"
    );
    let cross = post(
        port,
        &host,
        "/api/pair",
        &[("Sec-Fetch-Site", "cross-site")],
        body,
    );
    assert!(cross.starts_with("HTTP/1.1 403"), "cross-site: {cross}");
    let wrong_origin = post(
        port,
        &host,
        "/api/pair",
        &[("Origin", "https://evil.example")],
        body,
    );
    assert!(
        wrong_origin.starts_with("HTTP/1.1 403"),
        "origin: {wrong_origin}"
    );
    let _ = stop.send(true);
}

fn me_request(port: u16, host: &str, token: &str) -> String {
    raw_request(
        port,
        &format!(
            "GET /api/me HTTP/1.1\r\nHost: {host}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n"
        ),
    )
}

#[test]
fn a_browser_with_the_app_grant_forgets_another_device_but_never_itself() {
    use crate::modules::web_remote::devices::Grant;
    let (port, stop, deps) = serve_for_test();
    let host = format!("localhost:{port}");
    let (me, my_token) = deps.devices.add("phone");
    let (other, other_token) = deps.devices.add("tablet");
    deps.devices.update(
        &me.id,
        Grant {
            input: true,
            tabs: true,
            app: true,
        },
    );
    let my_cookie = format!("tyller_remote={my_token}");
    let other_id = serde_json::json!({ "id": other.id }).to_string();

    // Without the web client's header nothing happens, even with the grant.
    let no_header = post(
        port,
        &host,
        "/api/devices/forget",
        &[("x-tyller-remote", ""), ("Cookie", &my_cookie)],
        &other_id,
    );
    assert!(no_header.starts_with("HTTP/1.1 403"), "{no_header}");

    // A device that may not use the full app may not manage devices.
    let (watcher, watcher_token) = deps.devices.add("watch");
    let weak = post(
        port,
        &host,
        "/api/devices/forget",
        &[("Cookie", &format!("tyller_remote={watcher_token}"))],
        &other_id,
    );
    assert!(weak.starts_with("HTTP/1.1 403"), "{weak}");

    // A device can never delete itself.
    let self_id = serde_json::json!({ "id": me.id }).to_string();
    let itself = post(
        port,
        &host,
        "/api/devices/forget",
        &[("Cookie", &my_cookie)],
        &self_id,
    );
    assert!(itself.starts_with("HTTP/1.1 403"), "{itself}");
    assert!(itself.contains("can't remove itself"), "{itself}");

    // An unknown id is a 404, not a silent success.
    let unknown = post(
        port,
        &host,
        "/api/devices/forget",
        &[("Cookie", &my_cookie)],
        "{\"id\":\"nope\"}",
    );
    assert!(unknown.starts_with("HTTP/1.1 404"), "{unknown}");

    // The other device goes, and its cookie stops working at once.
    let removed = post(
        port,
        &host,
        "/api/devices/forget",
        &[("Cookie", &my_cookie)],
        &other_id,
    );
    assert!(removed.starts_with("HTTP/1.1 200"), "{removed}");
    assert!(!deps.devices.contains(&other.id));
    let after = me_request(port, &host, &other_token);
    assert!(after.starts_with("HTTP/1.1 401"), "{after}");
    // The caller and its own cookie stay.
    assert!(me_request(port, &host, &my_token).starts_with("HTTP/1.1 200"));
    assert!(deps.devices.contains(&watcher.id));
    let _ = stop.send(true);
}

#[test]
fn a_tab_publish_reaches_a_connected_viewer() {
    let (port, (deps, access), stop) = serve_registry();
    let host = format!("localhost:{port}");
    let (_info, token) = deps.devices.add("phone");
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    {
        use std::io::Write;
        write!(
            stream,
            "GET /api/tabs?document={doc} HTTP/1.1\r\nHost: {host}\r\nCookie: tyller_remote={token}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();
    }
    let first = read_until(&mut stream, "event: tabs");
    assert!(first.starts_with("HTTP/1.1 200"), "{first}");
    assert!(first.contains("event: tabs"), "{first}");

    deps.tabs.publish(
        "main",
        vec![crate::modules::web_remote::tabs::RemoteTab {
            id: 1,
            title: "shell".into(),
            kind: "terminal".into(),
            space_id: Some("default".into()),
            workspace: None,
            space_name: None,
            space_color: None,
            cwd: None,
            mode: Some("terminal".into()),
            panes: Vec::new(),
            agent: None,
        }],
    );
    access.bump_changes();
    let second = read_until(&mut stream, "\"title\":\"shell\"");
    assert!(second.contains("\"title\":\"shell\""), "{second}");
    let _ = stop.send(true);
}

/// One terminal tab for each space of the scope, as the real list filters.
struct ScopedTabs(watch::Sender<u64>);
impl crate::modules::web_remote::access::AccessProvider for ScopedTabs {
    fn current(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> bool {
        true
    }
    fn snapshot(
        &self,
        scope: &crate::modules::web_remote::access::AccessScope,
    ) -> Result<
        crate::modules::web_remote::tabs::TabSnapshot,
        crate::modules::web_remote::access::AccessError,
    > {
        let registry = super::super::tabs::TabRegistry::new();
        let mut snapshot = (*registry.publish(
            "main",
            scope
                .space_ids
                .iter()
                .map(|space| crate::modules::web_remote::tabs::RemoteTab {
                    id: 1,
                    title: format!("tab of {space}"),
                    kind: "terminal".into(),
                    space_id: Some(space.clone()),
                    workspace: None,
                    space_name: None,
                    space_color: None,
                    cwd: None,
                    mode: Some("terminal".into()),
                    panes: Vec::new(),
                    agent: None,
                })
                .collect(),
        ))
        .clone();
        snapshot.version = scope.space_ids.len() as u64;
        Ok(snapshot)
    }
    fn authorize_pty(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
        _pty_id: u32,
    ) -> Result<(), crate::modules::web_remote::access::AccessError> {
        Err(crate::modules::web_remote::access::AccessError::not_found(
            "no such terminal",
        ))
    }
    fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.0.subscribe()
    }
}

#[test]
fn a_space_granted_while_the_page_is_open_reaches_its_tab_list() {
    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = watch::channel(false);
    let mut deps = deps(port);
    deps.access = Arc::new(ScopedTabs(watch::channel(0).0));
    tauri::async_runtime::spawn(accept_loop(listener, deps.clone(), stopped));
    let (info, token) = deps.devices.add("phone");
    let epoch = deps.devices.authenticate(&token).unwrap().grant_epoch;
    deps.devices.add_space(&info.id, "sp-old", epoch).unwrap();

    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    {
        use std::io::Write;
        write!(
            stream,
            "GET /api/tabs?document={doc} HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nAccept: text/event-stream\r\n\r\n"
        )
        .unwrap();
    }
    let first = read_until(&mut stream, "tab of sp-old");
    assert!(first.contains("tab of sp-old"), "{first}");

    // The page made a space: the grant comes after the tab was published.
    deps.devices.add_space(&info.id, "sp-new", epoch).unwrap();
    let second = read_until(&mut stream, "tab of sp-new");
    assert!(
        second.contains("tab of sp-new"),
        "the new space never came: {second}"
    );
    let _ = stop.send(true);
}

fn read_until(stream: &mut std::net::TcpStream, needle: &str) -> String {
    use std::io::Read;
    let mut seen = String::new();
    let mut buffer = [0u8; 4096];
    while !seen.contains(needle) {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => seen.push_str(&String::from_utf8_lossy(&buffer[..n])),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                break
            }
            Err(error) => panic!("stream read failed: {error}"),
        }
    }
    seen
}

#[test]
fn an_unlisted_or_missing_terminal_is_not_found() {
    let (port, stop, deps) = serve_for_test();
    let host = format!("localhost:{port}");
    let (_info, token) = deps.devices.add("phone");
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch0 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(deps.documents.bind(&doc, &_info.id, epoch0));
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    {
        use std::io::Write;
        write!(
            stream,
            "GET /api/pty/9/stream HTTP/1.1\r\nHost: {host}\r\nCookie: tyller_remote={token}\r\nX-Tyller-Document: {doc}\r\n\r\n"
        )
        .unwrap();
    }
    let response = read_until(&mut stream, "\r\n\r\n");
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    let _ = stop.send(true);
}

#[test]
fn input_needs_the_grant_and_arrives_in_order() {
    let terminal = Arc::new(RecordingTerminal::default());
    let (port, stop, deps) = serve_with(Arc::new(OneTerminal(terminal.clone())));
    let host = format!("localhost:{port}");
    publish_pty(&deps, 7);
    let (info, token) = deps.devices.add("phone");
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch0 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(deps.documents.bind(&doc, &info.id, epoch0));
    let doc_hdr = ("x-tyller-document", doc.as_str());

    let upload = post(
        port,
        &host,
        "/api/pty/7/image",
        &[
            ("Cookie", &format!("tyller_remote={token}")),
            ("x-tyller-session", "page"),
            doc_hdr,
        ],
        "image",
    );
    assert!(upload.starts_with("HTTP/1.1 403"), "{upload}");

    let refused = post(
        port,
        &host,
        "/api/pty/7/input",
        &[
            ("Cookie", &format!("tyller_remote={token}")),
            ("x-tyller-version", "1"),
            doc_hdr,
        ],
        "abc",
    );
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(terminal.writes.lock().unwrap().is_empty());

    assert!(deps.devices.update(
        &info.id,
        crate::modules::web_remote::devices::Grant {
            input: true,
            tabs: false,
            app: false,
        }
    ));
    let epoch1 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    deps.documents.expire(&doc);
    assert!(deps.documents.bind(&doc, &info.id, epoch1));
    for chunk in ["abc", "def"] {
        let response = post(
            port,
            &host,
            "/api/pty/7/input",
            &[
                ("Cookie", &format!("tyller_remote={token}")),
                ("x-tyller-version", "1"),
                doc_hdr,
            ],
            chunk,
        );
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    }
    assert_eq!(&*terminal.writes.lock().unwrap(), b"abcdef");

    let unlisted = post(
        port,
        &host,
        "/api/pty/8/input",
        &[
            ("Cookie", &format!("tyller_remote={token}")),
            ("x-tyller-version", "1"),
            doc_hdr,
        ],
        "x",
    );
    assert!(unlisted.starts_with("HTTP/1.1 404"), "{unlisted}");
    let _ = stop.send(true);
}

#[test]
fn resize_needs_the_input_grant_and_a_sane_size() {
    let terminal = Arc::new(RecordingTerminal::default());
    let (port, stop, deps) = serve_with(Arc::new(OneTerminal(terminal.clone())));
    let host = format!("localhost:{port}");
    publish_pty(&deps, 7);
    let (info, token) = deps.devices.add("phone");
    let cookie = format!("tyller_remote={token}");
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch0 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(deps.documents.bind(&doc, &info.id, epoch0));
    let size = "{\"cols\":45,\"rows\":30}";
    let resize = "/api/pty/7/resize";
    let h = [
        ("Cookie", cookie.as_str()),
        ("x-tyller-version", "1"),
        ("x-tyller-document", doc.as_str()),
    ];

    // A watch-only device is refused and the shell keeps its size.
    let refused = post(port, &host, resize, &h, size);
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    assert!(terminal.resizes.lock().unwrap().is_empty());

    assert!(deps.devices.update(
        &info.id,
        crate::modules::web_remote::devices::Grant {
            input: true,
            tabs: false,
            app: false,
        }
    ));
    let epoch1 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    deps.documents.expire(&doc);
    assert!(deps.documents.bind(&doc, &info.id, epoch1));
    assert!(post(port, &host, resize, &h, size).starts_with("HTTP/1.1 409"));
    assert!(post(port, &host, "/api/pty/7/input", &h, "a").starts_with("HTTP/1.1 200"));
    let resized = post(port, &host, resize, &h, size);
    assert!(resized.starts_with("HTTP/1.1 200"), "{resized}");
    assert_eq!(*terminal.resizes.lock().unwrap(), vec![(45, 30)]);

    // A second page under the same grant can read without taking the grid.
    let other = crate::modules::web_remote::access::mint_document_nonce();
    assert!(deps.documents.bind(&other, &info.id, epoch1));
    let mut peer = h;
    peer[2].1 = &other;
    let input = "/api/pty/7/input";
    assert!(post(port, &host, resize, &peer, size).starts_with("HTTP/1.1 409"));
    assert!(post(port, &host, input, &peer, "").contains("control-required:1"));
    assert!(post(port, &host, input, &peer, "b").contains("control-required:1"));
    assert_eq!(*terminal.writes.lock().unwrap(), b"a");
    let confirmed = [peer[0], peer[1], peer[2], ("x-tyller-take", "1")];
    assert!(post(port, &host, input, &confirmed, "b").starts_with("HTTP/1.1 200"));
    assert!(post(port, &host, resize, &h, size).starts_with("HTTP/1.1 409"));
    assert!(post(port, &host, input, &h, "c").contains("control-required:2"));
    let back = [h[0], h[1], h[2], ("x-tyller-take", "2")];
    assert!(post(port, &host, input, &back, "c").starts_with("HTTP/1.1 200"));
    assert_eq!(*terminal.writes.lock().unwrap(), b"abc");

    // A pane that is not shown leaves a shell in use alone.
    let ahead = "{\"cols\":50,\"rows\":31,\"hidden\":true}";
    let used = post(port, &host, resize, &h, ahead);
    assert!(used.starts_with("HTTP/1.1 409"), "{used}");
    assert_eq!(terminal.resizes.lock().unwrap().len(), 1);
    terminal
        .unused
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let free = post(port, &host, resize, &h, ahead);
    assert!(free.starts_with("HTTP/1.1 200"), "{free}");
    assert_eq!(terminal.resizes.lock().unwrap().pop(), Some((50, 31)));

    let zero = "{\"cols\":0,\"rows\":30}";
    let bad = post(port, &host, resize, &h, zero);
    assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");
    let unlisted = post(port, &host, "/api/pty/8/resize", &h, size);
    assert!(unlisted.starts_with("HTTP/1.1 404"), "{unlisted}");
    assert_eq!(terminal.resizes.lock().unwrap().len(), 1);

    // The old Desktop switch's body names no size: refused, nothing sent.
    let old_switch = post(port, &host, resize, &h, "{\"view\":true}");
    assert!(old_switch.starts_with("HTTP/1.1 400"), "{old_switch}");
    assert_eq!(terminal.resizes.lock().unwrap().len(), 1);
    let _ = stop.send(true);
}

#[test]
fn tab_actions_are_performed_by_the_process_not_relayed_to_a_window() {
    let events = Arc::new(RecordingEvents::default());
    let (port, stop, deps) = serve_full(Arc::new(NoSessions), events.clone());
    let host = format!("localhost:{port}");
    let (info, token) = deps.devices.add("phone");
    let cookie = format!("tyller_remote={token}");
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch0 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(deps.documents.bind(&doc, &info.id, epoch0));
    deps.documents.note_delivered(&doc, 1);
    let doc_hdr = ("x-tyller-document", doc.as_str());
    let new_tab = "{\"action\":\"new\",\"spaceId\":\"space-b\",\"mode\":\"blocks\"}";

    let denied = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        new_tab,
    );
    assert!(denied.starts_with("HTTP/1.1 403"), "{denied}");
    assert!(events.sent.lock().unwrap().is_empty());

    assert!(deps.devices.update(
        &info.id,
        crate::modules::web_remote::devices::Grant {
            input: false,
            tabs: true,
            app: false,
        }
    ));
    let epoch1 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    deps.documents.expire(&doc);
    assert!(deps.documents.bind(&doc, &info.id, epoch1));
    deps.documents.note_delivered(&doc, 1);
    let created = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        new_tab,
    );
    assert!(created.starts_with("HTTP/1.1 200"), "{created}");
    // The id the store minted comes back, so the monitor can name the tab.
    assert!(created.contains("4242"), "{created}");

    let closed = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        "{\"action\":\"close\",\"window\":\"main\",\"tabId\":1}",
    );
    assert!(closed.starts_with("HTTP/1.1 200"), "{closed}");

    // Performed by provider in-process; relay events stay empty.
    assert!(events.sent.lock().unwrap().is_empty());
    assert!(events.closed.lock().unwrap().is_empty());

    // Unknown space, unknown tab: refused, not guessed at.
    let unknown = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        "{\"action\":\"new\",\"spaceId\":\"nope\"}",
    );
    assert!(unknown.starts_with("HTTP/1.1 404"), "{unknown}");
    let missing = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        "{\"action\":\"close\",\"tabId\":404}",
    );
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");

    // Tab ids and versions start again with the host: a page from before
    // a restart must not close the tab that has its old id now.
    let restarted = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        "{\"action\":\"close\",\"tabId\":1,\"bootId\":\"before\"}",
    );
    assert!(restarted.starts_with("HTTP/1.1 404"), "{restarted}");
    assert!(restarted.contains("tab_gone"), "{restarted}");
    // The new host has not bound that page either.
    deps.documents.expire(&doc);
    let unbound = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        "{\"action\":\"close\",\"tabId\":1,\"bootId\":\"before\"}",
    );
    assert!(unbound.contains("tab_gone"), "{unbound}");
    let _ = stop.send(true);
}

#[test]
fn a_close_needs_no_window_to_name() {
    let events = Arc::new(RecordingEvents::default());
    let (port, stop, deps) = serve_full(Arc::new(NoSessions), events.clone());
    let host = format!("localhost:{port}");
    let (info, token) = deps.devices.add("phone");
    let cookie = format!("tyller_remote={token}");
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch0 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(deps.documents.bind(&doc, &info.id, epoch0));
    deps.documents.note_delivered(&doc, 1);
    let doc_hdr = ("x-tyller-document", doc.as_str());
    assert!(deps.devices.update(
        &info.id,
        crate::modules::web_remote::devices::Grant {
            input: false,
            tabs: true,
            app: false,
        }
    ));
    let epoch1 = deps
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    deps.documents.expire(&doc);
    assert!(deps.documents.bind(&doc, &info.id, epoch1));
    deps.documents.note_delivered(&doc, 1);
    // Ids are process-wide: a tab of a space no window shows closes too.
    let closed = post(
        port,
        &host,
        "/api/tabs",
        &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr],
        "{\"action\":\"close\",\"tabId\":2}",
    );
    assert!(closed.starts_with("HTTP/1.1 200"), "{closed}");
    let _ = events.closed.lock().unwrap().is_empty();
    assert!(
        events.closed.lock().unwrap().is_empty(),
        "close performed by provider, not relayed"
    );
    let _ = stop.send(true);
}

#[test]
fn only_tailscale_addresses_count_as_the_tailnet() {
    assert!(is_tailscale(Ipv4Addr::new(100, 64, 0, 1)));
    assert!(is_tailscale(Ipv4Addr::new(100, 127, 255, 254)));
    assert!(!is_tailscale(Ipv4Addr::new(100, 63, 0, 1)));
    assert!(!is_tailscale(Ipv4Addr::new(100, 128, 0, 1)));
    assert!(!is_tailscale(Ipv4Addr::new(192, 168, 1, 4)));
}

/// Fake relay host: opens instantly, invokes return `null`.
#[derive(Default)]
struct StreamTestHost;

impl super::super::app::sessions::RelayHost for StreamTestHost {
    fn open_relay<'a>(
        &'a self,
        _label: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn close_relay(&self, _label: &str) {}

    fn invoke<'a>(
        &'a self,
        _label: &'a str,
        _cmd: &'a str,
        _body: super::super::app::sessions::InvokeRequestBody,
        _headers: Vec<(String, String)>,
        _callback_id: u32,
        _error_id: u32,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<
                    Output = Result<super::super::app::sessions::InvokeResult, String>,
                > + Send
                + 'a,
        >,
    > {
        Box::pin(async move {
            Ok(super::super::app::sessions::InvokeResult::OkJson(
                "null".into(),
            ))
        })
    }
}

/// (a) Query stream with valid app session -> 200; (b) without session
/// for an app-bound doc -> 403; (c) POST input with app doc but omitted
/// `X-Tyller-Session` -> 403; (d) generation rollover rejects the write.
#[test]
fn pty_stream_query_identity_exact_binding_and_generation_pin() {
    use std::io::Write;
    let terminal = Arc::new(RecordingTerminal::default());
    *terminal.generation.lock().unwrap() = Some(1);

    let listener =
        tauri::async_runtime::block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = format!("localhost:{port}");
    let (stop, stopped) = watch::channel(false);

    // Build deps (relay set BEFORE spawn; accept_loop clones deps).
    let mut d = deps(port);
    d.sessions = Arc::new(OneTerminal(terminal.clone()));
    d.events = Arc::new(NoEvents);
    let (info, token) = d.devices.add("phone");
    assert!(d.devices.update(
        &info.id,
        crate::modules::web_remote::devices::Grant {
            input: true,
            tabs: true,
            app: true,
        }
    ));
    let epoch = d
        .devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    let app_doc = crate::modules::web_remote::access::mint_document_nonce();
    let mgr = Arc::new(super::super::app::sessions::SessionManager::new(Arc::new(
        StreamTestHost,
    )));
    let session_info = tauri::async_runtime::block_on(mgr.create_or_reuse_scoped(
        &info.id,
        Some("0000000a"),
        None,
        super::super::app::sessions::MAX_APP_TABS_HTTPS,
        &app_doc,
        epoch,
    ))
    .expect("scoped session");
    d.relay = Some(mgr);
    tauri::async_runtime::spawn(accept_loop(listener, d.clone(), stopped));
    publish_pty(&d, 7);
    // Pre-bind app doc exactly (as tabs/open would).
    assert!(d
        .documents
        .bind_for(&app_doc, &info.id, epoch, Some(session_info.id.as_str())));
    let cookie_hdr = format!("tyller_remote={token}");

    // (a) valid app session via query -> 200 SSE head.
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET /api/pty/7/stream?document={app_doc}&session={} HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie_hdr}\r\nConnection: close\r\n\r\n",
        session_info.id
    )
    .unwrap();
    let head = read_until(&mut stream, "\r\n\r\n");
    assert!(
        head.starts_with("HTTP/1.1 200"),
        "(a) valid query stream: {head}"
    );
    drop(stream);

    // (b) no session for app-bound doc -> 403.
    let denied = raw_get_with_cookie(
        port,
        &host,
        &cookie_hdr,
        &format!("/api/pty/7/stream?document={app_doc}"),
    );
    assert!(
        denied.starts_with("HTTP/1.1 403"),
        "(b) omitted session: {denied}"
    );

    // (c) POST input, app doc header, omitted X-Tyller-Session -> 403.
    let refused = post(
        port,
        &host,
        "/api/pty/7/input",
        &[
            ("Cookie", cookie_hdr.as_str()),
            ("x-tyller-version", "1"),
            ("x-tyller-document", app_doc.as_str()),
        ],
        "abc",
    );
    assert!(
        refused.starts_with("HTTP/1.1 403"),
        "(c) omitted session header: {refused}"
    );
    assert!(terminal.writes.lock().unwrap().is_empty());

    // Control: correct session header -> 200 and write lands.
    let accepted = post(
        port,
        &host,
        "/api/pty/7/input",
        &[
            ("Cookie", cookie_hdr.as_str()),
            ("x-tyller-version", "1"),
            ("x-tyller-document", app_doc.as_str()),
            ("x-tyller-session", session_info.id.as_str()),
        ],
        "abc",
    );
    assert!(
        accepted.starts_with("HTTP/1.1 200"),
        "control write: {accepted}"
    );
    assert_eq!(&*terminal.writes.lock().unwrap(), b"abc");

    // (d) Rollover: handler captures gen at lookup, live gen changed
    // before revalidate -> write rejected (404), nothing written.
    // The stream of (a) reads the generation too: wait until it ended.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while d.viewers.load(std::sync::atomic::Ordering::Relaxed) > 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "(a) stream never ended"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    {
        let mut seq = terminal.generation_seq.lock().unwrap();
        *seq = vec![1, 2];
    }
    let rejected = post(
        port,
        &host,
        "/api/pty/7/input",
        &[
            ("Cookie", cookie_hdr.as_str()),
            ("x-tyller-version", "1"),
            ("x-tyller-document", app_doc.as_str()),
            ("x-tyller-session", session_info.id.as_str()),
        ],
        "xyz",
    );
    assert!(
        rejected.starts_with("HTTP/1.1 404"),
        "(d) rollover must reject: {rejected}"
    );
    assert_eq!(&*terminal.writes.lock().unwrap(), b"abc");
    let _ = stop.send(true);
}

fn raw_get_with_cookie(port: u16, host: &str, cookie: &str, path: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut out = String::new();
    let _ = stream.read_to_string(&mut out);
    out
}

#[test]
fn plain_http_on_every_interface_needs_the_second_opt_in() {
    let runtime =
        tauri::async_runtime::block_on(bind(RemoteBind::All, 0, false, Vec::new(), false));
    assert!(runtime.is_err());
}

#[test]
fn a_page_in_place_of_a_missing_file_is_not_that_file() {
    let page = b"<!DOCTYPE html><html>";
    assert!(is_fallback_page("assets/main-old.js", page));
    assert!(!is_fallback_page("index.html", page));
    assert!(!is_fallback_page(
        "assets/main-new.js",
        b"export const a = 1;"
    ));
    assert!(!is_fallback_page("assets/empty.js", b""));
}
