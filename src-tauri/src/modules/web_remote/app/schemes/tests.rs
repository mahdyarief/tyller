use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

use super::super::sessions::{
    InvokeRequestBody, InvokeResult, RelayHost, SessionManager, MAX_APP_TABS_HTTP,
};
use super::*;
use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
use crate::modules::web_remote::http_rules::HostPolicy;
use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
use crate::modules::web_remote::tabs::TabRegistry;

struct MockScheme {
    seen: Mutex<Vec<(String, String, String, String)>>,
}

impl SchemeHandler for MockScheme {
    fn handle<'a>(
        &'a self,
        scheme: &'a str,
        label: &'a str,
        method: &'a str,
        path_and_query: &'a str,
        _headers: Vec<(String, String)>,
        _body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = SchemeResponse> + Send + 'a>> {
        let s = scheme.to_string();
        let l = label.to_string();
        let m = method.to_string();
        let p = path_and_query.to_string();
        Box::pin(async move {
            self.seen.lock().unwrap().push((s, l, m, p));
            SchemeResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/octet-stream".into())],
                body: b"ok-bytes".to_vec(),
            }
        })
    }
}

struct DummyHost;
impl RelayHost for DummyHost {
    fn open_relay<'a>(
        &'a self,
        _label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
    fn close_relay(&self, _label: &str) {}
    fn invoke<'a>(
        &'a self,
        _label: &'a str,
        _cmd: &'a str,
        _body: InvokeRequestBody,
        _headers: Vec<(String, String)>,
        _callback_id: u32,
        _error_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
        Box::pin(async { Ok(InvokeResult::OkJson("null".into())) })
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
    fn terminal(
        &self,
        _: u32,
    ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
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
async fn scheme_routes_require_app_grant_and_forward_session_label() {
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
    let relay = Arc::new(SessionManager::new(Arc::new(DummyHost)));
    let sess = relay
        .create_or_reuse(&info.id, None, None, MAX_APP_TABS_HTTP)
        .await
        .unwrap();
    let mock = Arc::new(MockScheme {
        seen: Mutex::new(Vec::new()),
    });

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
        relay: Some(relay),
        schemes: Some(mock.clone()),
        ports: None,
        audit: None,
        rate_limit: None,
        transfers: None,
        access: Arc::new(crate::modules::web_remote::access::DenyAllAccess),
        documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let req = format!(
        "GET /scheme/asset/{}/foo.png?token=abc HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n",
        sess.id
    );
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let resp = String::from_utf8_lossy(&raw);
    assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
    assert!(
        resp.to_ascii_lowercase()
            .contains("x-content-type-options: nosniff"),
        "{resp}"
    );
    assert!(resp.ends_with("ok-bytes"), "{resp}");

    let seen = mock.seen.lock().unwrap();
    assert_eq!(
        seen.as_slice(),
        &[(
            "asset".to_string(),
            sess.label,
            "GET".to_string(),
            "/foo.png?token=abc".to_string()
        )]
    );
}

fn reply(scheme: &str, content_type: &str) -> Response<Body> {
    let resp = Response::builder()
        .header(CONTENT_TYPE, content_type)
        .body(Full::new(Bytes::new()).boxed())
        .unwrap();
    rendered_file_headers(scheme, resp)
}

#[test]
fn an_opened_file_renders_unrestricted_and_the_app_may_frame_it() {
    for (scheme, ty) in [
        ("asset", "application/pdf"),
        ("asset", "image/svg+xml"),
        ("tyller-doc", "text/html"),
    ] {
        let resp = reply(scheme, ty);
        let h = resp.headers();
        assert!(h.get("content-security-policy").is_none(), "{scheme} {ty}");
        assert_eq!(h["x-frame-options"], "SAMEORIGIN", "{scheme} {ty}");
    }
    // The terminal stream and downloads keep the full policy.
    for scheme in ["tyller-pty", "download"] {
        let resp = reply(scheme, "application/octet-stream");
        let h = resp.headers();
        assert_eq!(h["x-frame-options"], "DENY", "{scheme}");
        let csp = h["content-security-policy"].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'"), "{scheme}");
    }
}

#[test]
fn download_route_parses_and_sanitizes_attachment_filename() {
    assert_eq!(
        parse_scheme_path("/scheme/download/sess1/path/to/my%20file.txt"),
        Some(("download", "sess1", "/path/to/my%20file.txt".to_string()))
    );
    assert_eq!(
        attachment_filename("/path/to/my%20file%22.txt?token=123"),
        "my_file_.txt"
    );
}
#[test]
fn build_tauri_request_forwards_range_header() {
    let headers = vec![("Range".to_string(), "bytes=0-9".to_string())];
    let req = build_tauri_request("GET", "/x", &headers, vec![]).unwrap();
    assert_eq!(req.headers().get("Range").unwrap(), "bytes=0-9");
}
