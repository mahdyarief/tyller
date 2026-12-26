use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

use tokio::sync::watch;

use super::*;
use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
use crate::modules::web_remote::http_rules::HostPolicy;
use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
use crate::modules::web_remote::tabs::TabRegistry;

struct StaticPorts(Vec<u16>);
impl PortAllowlist for StaticPorts {
    fn is_allowed(&self, port: u16) -> bool {
        self.0.contains(&port)
    }
}
struct NoAssets;
impl Assets for NoAssets {
    fn read(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
}
struct NoPtys;
impl PtySessions for NoPtys {
    fn terminal(&self, _: u32) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
        None
    }
}
struct NoEvents;
impl TabEvents for NoEvents {
    fn open(&self, _: &str, _: &str) -> Option<u32> {
        None
    }
    fn close(&self, _: u32) -> bool {
        false
    }
}

#[tokio::test]
async fn proxy_enforces_app_grant_allowlist_and_forwards_http_and_ws() {
    // Start a tiny local upstream server that answers HTTP and 101 WebSocket.
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = upstream_listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.to_ascii_lowercase().contains("upgrade: websocket") {
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
                        )
                        .await;
                    let mut echo = [0u8; 64];
                    if let Ok(m) = sock.read(&mut echo).await {
                        let _ = sock.write_all(&echo[..m]).await;
                    }
                } else {
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\n\r\nhello",
                        )
                        .await;
                }
            });
        }
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let devices = Arc::new(DeviceStore::memory());
    let (info, token) = devices.add("browser");
    let (_stop_tx, stop_rx) = watch::channel(false);

    let deps = Deps {
        assets: Arc::new(NoAssets),
        tabs: Arc::new(TabRegistry::new()),
        hosts: HostPolicy::loopback(port),
        viewers: Arc::new(AtomicUsize::new(0)),
        devices: devices.clone(),
        pairing: Arc::new(Pairing::default()),
        sessions: Arc::new(NoPtys),
        limits: Arc::new(StreamLimits::default()),
        events: Arc::new(NoEvents),
        https: false,
        relay: None,
        schemes: None,
        ports: Some(Arc::new(StaticPorts(vec![upstream_port]))),
        audit: None,
        rate_limit: None,
        transfers: None,
        access: Arc::new(crate::modules::web_remote::access::DenyAllAccess),
        documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    // 1. No app grant -> 403
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(
        format!("GET /proxy/{upstream_port}/ HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    assert!(String::from_utf8_lossy(&raw).starts_with("HTTP/1.1 403"));

    // Grant app
    assert!(devices.update(
        &info.id,
        Grant {
            input: false,
            tabs: false,
            app: true,
        }
    ));

    // 2. Unlisted port -> 403
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let forbidden_port = upstream_port.wrapping_add(1).max(1025);
    s.write_all(
        format!("GET /proxy/{forbidden_port}/ HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    assert!(String::from_utf8_lossy(&raw).starts_with("HTTP/1.1 403"));

    // 3. Allowed HTTP -> 200 "hello"
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(
        format!("GET /proxy/{upstream_port}/index.html HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(text.ends_with("hello"), "{text}");

    // 4. WebSocket upgrade -> 101 + bidirectional echo
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(
        format!("GET /proxy/{upstream_port}/ws HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut buf = [0u8; 512];
    let n = s.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 101"));
    s.write_all(b"ping").await.unwrap();
    let m = s.read(&mut buf).await.unwrap();
    assert_eq!(&buf[..m], b"ping");
}
#[test]
fn the_old_device_cookie_never_reaches_a_proxied_server() {
    assert_eq!(
        strip_device_cookie("cookie", "terax_remote=t; a=1; tyller_remote=u").as_deref(),
        Some("a=1")
    );
    assert_eq!(
        strip_device_cookie("set-cookie", "terax_remote=evil; Path=/"),
        None
    );
}
#[tokio::test]
async fn proxy_strips_device_cookie_from_requests_and_responses() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_upstream = seen.clone();
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = upstream_listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = upstream_listener.accept().await else {
                break;
            };
            let seen = seen_upstream.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                seen.lock().unwrap().push(req.clone());
                if req.to_ascii_lowercase().contains("upgrade: websocket") {
                    let _ = sock
                        .write_all(
                            b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSet-Cookie: tyller_remote=evil; Path=/\r\nSet-Cookie: theme=dark; Path=/\r\n\r\n",
                        )
                        .await;
                } else {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nSet-Cookie: tyller_remote=evil; Path=/\r\nSet-Cookie: theme=dark; Path=/\r\nContent-Length: {}\r\n\r\n{}",
                        req.len(),
                        req
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            });
        }
    });

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let devices = Arc::new(DeviceStore::memory());
    let (info, token) = devices.add("browser");
    assert!(devices.update(
        &info.id,
        Grant {
            input: false,
            tabs: false,
            app: true,
        }
    ));
    let (_stop_tx, stop_rx) = watch::channel(false);
    let deps = Deps {
        assets: Arc::new(NoAssets),
        tabs: Arc::new(TabRegistry::new()),
        hosts: HostPolicy::loopback(port),
        viewers: Arc::new(AtomicUsize::new(0)),
        devices: devices.clone(),
        pairing: Arc::new(Pairing::default()),
        sessions: Arc::new(NoPtys),
        limits: Arc::new(StreamLimits::default()),
        events: Arc::new(NoEvents),
        https: false,
        relay: None,
        schemes: None,
        ports: Some(Arc::new(StaticPorts(vec![upstream_port]))),
        audit: None,
        rate_limit: None,
        transfers: None,
        access: Arc::new(crate::modules::web_remote::access::DenyAllAccess),
        documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    // HTTP: upstream must not see tyller_remote, but must see theme; browser must not see tyller_remote Set-Cookie.
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(
        format!("GET /proxy/{upstream_port}/echo HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}; theme=dark\r\nConnection: close\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    let lower = text.to_ascii_lowercase();
    assert!(text.starts_with("HTTP/1.1 200"), "{text}");
    assert!(!lower.contains("tyller_remote"), "{text}");
    assert!(lower.contains("cookie: theme=dark"), "{text}");
    assert!(lower.contains("set-cookie: theme=dark"), "{text}");

    // WebSocket: upstream must not see tyller_remote, but must see theme; browser must not see tyller_remote Set-Cookie.
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(
        format!("GET /proxy/{upstream_port}/ws HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}; theme=dark\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").as_bytes(),
    )
    .await
    .unwrap();
    let mut buf = [0u8; 1024];
    let n = s.read(&mut buf).await.unwrap();
    let ws_resp = String::from_utf8_lossy(&buf[..n]);
    let ws_lower = ws_resp.to_ascii_lowercase();
    assert!(ws_resp.starts_with("HTTP/1.1 101"), "{ws_resp}");
    assert!(!ws_lower.contains("tyller_remote"), "{ws_resp}");
    assert!(ws_lower.contains("set-cookie: theme=dark"), "{ws_resp}");
    let recorded = seen.lock().unwrap();
    let ws_req = recorded
        .iter()
        .find(|r| r.to_ascii_lowercase().contains("upgrade: websocket"))
        .expect("ws request recorded")
        .to_ascii_lowercase();
    assert!(!ws_req.contains("tyller_remote"), "{ws_req}");
    assert!(ws_req.contains("cookie: theme=dark"), "{ws_req}");
}

#[test]
fn port_allowed_accepts_reported_ports_and_rejects_others() {
    let reported = ReportedPorts::default();
    reported.replace([1234u16]);
    assert!(port_allowed(None, Some(&reported), 1234));
    assert!(!port_allowed(None, Some(&reported), 9999));
}
