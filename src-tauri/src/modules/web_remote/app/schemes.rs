//! HTTP routes `/scheme/{tyller-pty,asset,tyller-doc}/<session>/<rest>`.
//!
//! Calls the same Rust scheme handlers with the session's relay label so
//! per-window PTY, asset and HTML-preview grants keep working unchanged.

use std::future::Future;
use std::pin::Pin;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::header::{HeaderName, HeaderValue, CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Method, Request, Response, StatusCode};
use tauri::Manager;

use super::super::http_rules::{is_cross_site, same_origin};
use super::super::server::{caller, secure, text, Body, Deps};

const MAX_SCHEME_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct SchemeResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub trait SchemeHandler: Send + Sync {
    fn handle<'a>(
        &'a self,
        scheme: &'a str,
        label: &'a str,
        method: &'a str,
        path_and_query: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = SchemeResponse> + Send + 'a>>;
}

pub struct AppSchemeHandler(pub tauri::AppHandle);

impl SchemeHandler for AppSchemeHandler {
    fn handle<'a>(
        &'a self,
        scheme: &'a str,
        label: &'a str,
        method: &'a str,
        path_and_query: &'a str,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = SchemeResponse> + Send + 'a>> {
        Box::pin(async move {
            let app = self.0.clone();
            match scheme {
                // Real hub dispatch through the same admission gate as the
                // native scheme, with the relay label as the webview label.
                "tyller-pty" => {
                    let path = path_and_query.split('?').next().unwrap_or("/").to_string();
                    let origin = headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("origin"))
                        .map(|(_, v)| v.as_bytes().to_vec());
                    match crate::modules::pty::relay_dispatch(
                        &app,
                        label,
                        method,
                        &path,
                        origin.as_deref(),
                        &body,
                    ) {
                        Some((status, bytes)) => SchemeResponse {
                            status,
                            headers: vec![
                                ("Content-Type".into(), "application/octet-stream".into()),
                                ("Cache-Control".into(), "no-store".into()),
                                ("X-Content-Type-Options".into(), "nosniff".into()),
                            ],
                            body: bytes,
                        },
                        None => plain_scheme(503, "pty transport unavailable"),
                    }
                }
                // Granted assets through the same responder the native
                // `asset` scheme uses (per-window asset grants apply). Range
                // headers are forwarded via build_tauri_request.
                "asset" => {
                    let Some(req) = build_tauri_request(method, path_and_query, &headers, body)
                    else {
                        return plain_scheme(400, "invalid request");
                    };
                    let app = self.0.clone();
                    let label = label.to_string();
                    let resp = tauri::async_runtime::spawn_blocking(move || {
                        crate::modules::fs::assets::respond(
                            &app.state::<crate::modules::fs::assets::AssetGrants>(),
                            &label,
                            &req,
                        )
                        .unwrap_or_else(|_| {
                            tauri::http::Response::builder()
                                .status(403)
                                .header("Content-Type", "text/plain")
                                .header("Cache-Control", "no-store")
                                .header("X-Content-Type-Options", "nosniff")
                                .body(Vec::new())
                                .unwrap()
                        })
                    })
                    .await
                    .unwrap_or_else(|_| {
                        tauri::http::Response::builder()
                            .status(500)
                            .body(Vec::new())
                            .unwrap()
                    });
                    from_tauri_response(resp)
                }
                "download" => plain_scheme(403, "downloads require a granted asset"),
                // HTML preview documents: served only through the same
                // asset-grant responder (granted preview html); anything
                // ungranted is refused rather than served.
                "tyller-doc" => {
                    let Some(req) = build_tauri_request(method, path_and_query, &headers, body)
                    else {
                        return plain_scheme(400, "invalid request");
                    };
                    let resp = crate::modules::fs::preview::respond_for_label(
                        &self.0.state::<crate::modules::fs::preview::HtmlPreviews>(),
                        label,
                        &req,
                    );
                    from_tauri_response(resp)
                }
                _ => plain_scheme(404, "unknown scheme"),
            }
        })
    }
}

fn plain_scheme(status: u16, msg: &str) -> SchemeResponse {
    SchemeResponse {
        status,
        headers: vec![
            ("Content-Type".into(), "text/plain; charset=utf-8".into()),
            ("Cache-Control".into(), "no-store".into()),
            ("X-Content-Type-Options".into(), "nosniff".into()),
        ],
        body: msg.as_bytes().to_vec(),
    }
}

fn build_tauri_request(
    method: &str,
    path_and_query: &str,
    headers: &[(String, String)],
    body: Vec<u8>,
) -> Option<tauri::http::Request<Vec<u8>>> {
    let mut builder = tauri::http::Request::builder()
        .method(method)
        .uri(path_and_query);
    for (k, v) in headers {
        builder = builder.header(k.as_str(), v.as_str());
    }
    builder.body(body).ok()
}

fn from_tauri_response(resp: tauri::http::Response<Vec<u8>>) -> SchemeResponse {
    let status = resp.status().as_u16();
    let headers = resp
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            let name = k.as_str();
            if name.eq_ignore_ascii_case("access-control-allow-origin")
                || name.eq_ignore_ascii_case("vary")
            {
                return None;
            }
            v.to_str()
                .ok()
                .map(|val| (name.to_string(), val.to_string()))
        })
        .collect();
    SchemeResponse {
        status,
        headers,
        body: resp.into_body(),
    }
}

#[cfg(test)]
fn attachment_filename(path_and_query: &str) -> String {
    let raw_path = path_and_query.split('?').next().unwrap_or(path_and_query);
    let decoded = percent_encoding::percent_decode_str(raw_path).decode_utf8_lossy();
    let base = decoded
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    base.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Parses `/scheme/<scheme>/<session>/<rest>` into `(scheme, session, "/<rest>")`.
pub(crate) fn parse_scheme_path(path: &str) -> Option<(&str, &str, String)> {
    let rest = path.strip_prefix("/scheme/")?;
    let (scheme, after_scheme) = rest.split_once('/')?;
    if !matches!(scheme, "tyller-pty" | "asset" | "tyller-doc" | "download") {
        return None;
    }
    let (session, tail) = match after_scheme.split_once('/') {
        Some((s, t)) => (s, format!("/{t}")),
        None => (after_scheme, "/".to_string()),
    };
    if session.is_empty() {
        return None;
    }
    Some((scheme, session, tail))
}

pub(crate) async fn handle_scheme(
    deps: &Deps,
    request: Request<crate::modules::web_remote::server::ReqBody>,
) -> Response<Body> {
    let path = request.uri().path().to_string();
    let Some((scheme, session_id, inner_path)) = parse_scheme_path(&path) else {
        return secure(text(StatusCode::NOT_FOUND, "Unknown scheme route."));
    };
    let method = request.method().clone();
    if method == Method::POST {
        if scheme != "tyller-pty" {
            return secure(text(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."));
        }
        if is_cross_site(request.headers()) || !same_origin(request.headers()) {
            return secure(text(StatusCode::FORBIDDEN, "Origin is not allowed."));
        }
    } else if method != Method::GET && method != Method::HEAD {
        return secure(text(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed."));
    }

    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.app {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not access app schemes.",
        ));
    }
    let Some(relay) = &deps.relay else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ));
    };
    let Some(label) = relay.lookup(session_id, &caller.id) else {
        return secure(text(StatusCode::NOT_FOUND, "Session not found."));
    };
    let Some(schemes) = &deps.schemes else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Scheme handler is unavailable.",
        ));
    };

    let path_and_query = match request.uri().query() {
        Some(q) => format!("{inner_path}?{q}"),
        None => inner_path,
    };
    let fwd_headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            if k.as_str().eq_ignore_ascii_case("range") {
                v.to_str()
                    .ok()
                    .map(|s| (k.as_str().to_string(), s.to_string()))
            } else {
                None
            }
        })
        .collect();
    let body = if method == Method::POST {
        match Limited::new(request.into_body(), MAX_SCHEME_BODY_BYTES)
            .collect()
            .await
        {
            Ok(c) => c.to_bytes().to_vec(),
            Err(_) => {
                return secure(text(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "That request body is too large.",
                ));
            }
        }
    } else {
        Vec::new()
    };

    let res = schemes
        .handle(
            scheme,
            &label,
            method.as_str(),
            &path_and_query,
            fwd_headers,
            body,
        )
        .await;

    let status = StatusCode::from_u16(res.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    let mut has_cache = false;
    let mut has_nosniff = false;
    for (k, v) in res.headers {
        if k.eq_ignore_ascii_case("cache-control") {
            has_cache = true;
        }
        if k.eq_ignore_ascii_case("x-content-type-options") {
            has_nosniff = true;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            builder = builder.header(name, val);
        }
    }
    if !has_cache {
        builder = builder.header(CACHE_CONTROL, "no-store");
    }
    if !has_nosniff {
        builder = builder.header("x-content-type-options", "nosniff");
    }
    if builder
        .headers_ref()
        .and_then(|h| h.get(CONTENT_TYPE))
        .is_none()
    {
        builder = builder.header(CONTENT_TYPE, "application/octet-stream");
    }
    let resp = builder
        .body(Full::new(Bytes::from(res.body)).boxed())
        .unwrap();
    rendered_file_headers(scheme, resp)
}

/// Previews (`tyller-doc`) and opened files (`asset`: a PDF, an image, a
/// video) are shown inside the app page, often in an iframe. They carry no
/// CSP, so the browser renders them as it would any file (the PDF viewer
/// included), and the app may frame them; other sites still may not. Every
/// other scheme response gets the full policy.
fn rendered_file_headers(scheme: &str, mut resp: Response<Body>) -> Response<Body> {
    if !matches!(scheme, "tyller-doc" | "asset") {
        return secure(resp);
    }
    let h = resp.headers_mut();
    h.insert("X-Frame-Options", HeaderValue::from_static("SAMEORIGIN"));
    h.insert("Referrer-Policy", HeaderValue::from_static("no-referrer"));
    h.insert(
        "Cross-Origin-Resource-Policy",
        HeaderValue::from_static("same-origin"),
    );
    resp
}

#[cfg(test)]
mod tests {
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

}
