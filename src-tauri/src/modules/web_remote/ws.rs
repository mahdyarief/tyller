//! One WebSocket per browser page that carries the page's HTTP requests.
//!
//! Over plain HTTP a browser opens at most six connections to one host, for
//! all its tabs together, and every Tyller page held two or more of them open
//! (event streams, the terminal's long poll). A page whose requests queued
//! behind those missed a handoff's deadline. Here each request is a numbered
//! message on the page's one socket, answered by the same `respond` as a
//! request on its own connection: handlers and their checks do not change.
//!
//! Page to server (text): `{"t":"req","id","method","path","headers","body"}`
//! with a base64 body, `{"t":"cancel","id"}`, and `{"t":"ping"}`, answered
//! `{"t":"pong"}` so the page can tell a dead socket from a quiet one.
//! Server to page: text `{"t":"head","id","status","headers"}`, then binary
//! frames of the body, each prefixed with the id (u32, big-endian), then text
//! `{"t":"end","id"}`.

use std::collections::HashMap;

use base64::Engine;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http_body_util::{BodyExt, Full};
use hyper::header::{
    HeaderMap, HeaderName, HeaderValue, CONNECTION, SEC_WEBSOCKET_ACCEPT, SEC_WEBSOCKET_KEY,
    SEC_WEBSOCKET_VERSION, UPGRADE,
};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

use super::http_rules::{is_cross_site, same_origin, REMOTE_HEADER};
use super::server::{caller, respond, secure, text, Body, Deps, PeerAddr, ReqBody};

pub(crate) const WS_PATH: &str = "/api/ws";

/// Messages waiting for the socket. A full queue holds back the bodies that
/// fill it, which is the backpressure a slow page needs.
const OUTBOX: usize = 64;

/// Requests one socket may hold open at once. Over HTTP each needed its own
/// connection; a page uses a handful.
const MAX_IN_FLIGHT: usize = 64;

/// The largest message: an 8 MiB invoke body in base64, plus the envelope.
const MAX_MESSAGE: usize = 12 << 20;

/// Headers of the upgrade request that every carried request gets: they were
/// checked once, when the socket opened.
const UPGRADE_HEADERS: [&str; 5] = ["cookie", "host", "origin", "sec-fetch-site", "user-agent"];

/// Whether a request to `path` may be carried. Pairing sets a cookie, which
/// only a real response can; uploads, downloads and the dev-server proxy are
/// large or are opened by the browser itself.
pub(crate) fn carries(path: &str) -> bool {
    // A fragment would be dropped by the URI parser after this check.
    if path.contains('#') {
        return false;
    }
    let path = path.split('?').next().unwrap_or_default();
    (path.starts_with("/api/") || path.starts_with("/scheme/"))
        && path != WS_PATH
        && path != "/api/pair"
        && !path.starts_with("/api/app/upload")
        && !path.starts_with("/api/app/download/")
}

/// A header the page may set on a carried request.
fn page_header(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "content-type" | "accept" | "range" | "last-event-id"
    ) || name.starts_with("x-tyller-")
}

/// Opens the socket for a paired page of this origin.
pub(crate) fn handle_upgrade(deps: &Deps, mut request: Request<ReqBody>) -> Response<Body> {
    let headers = request.headers();
    // A WebSocket is not bound by CORS and carries the cookie on any site's
    // request, so the origin is what keeps another site out.
    if is_cross_site(headers) || !same_origin(headers) {
        return secure(text(StatusCode::FORBIDDEN, "This origin is not allowed."));
    }
    let Some(initial) = caller(deps, headers) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    let device = initial.id.clone();
    let epoch = initial.grant_epoch;
    let wants_websocket = headers
        .get(UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let version_13 = headers
        .get(SEC_WEBSOCKET_VERSION)
        .is_some_and(|value| value.as_bytes() == b"13");
    let Some(key) = headers
        .get(SEC_WEBSOCKET_KEY)
        .filter(|_| wants_websocket && version_13)
    else {
        return secure(text(
            StatusCode::BAD_REQUEST,
            "Expected a WebSocket upgrade.",
        ));
    };
    let accept = derive_accept_key(key.as_bytes());
    let mut base = HeaderMap::new();
    for name in UPGRADE_HEADERS {
        if let Some(value) = headers.get(name) {
            base.insert(name, value.clone());
        }
    }
    base.insert(REMOTE_HEADER, HeaderValue::from_static("1"));
    let peer = request.extensions().get::<PeerAddr>().copied();
    let deps = deps.clone();
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        if let Ok(upgraded) = upgrade.await {
            let config = WebSocketConfig::default()
                .max_message_size(Some(MAX_MESSAGE))
                .max_frame_size(Some(MAX_MESSAGE));
            let socket = WebSocketStream::from_raw_socket(
                TokioIo::new(upgraded),
                Role::Server,
                Some(config),
            )
            .await;
            serve(socket, deps, base, peer, device, epoch).await;
        }
    });
    let mut response = Response::new(super::server::full(Vec::new()));
    *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let response_headers = response.headers_mut();
    response_headers.insert(UPGRADE, HeaderValue::from_static("websocket"));
    response_headers.insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    if let Ok(value) = HeaderValue::from_str(&accept) {
        response_headers.insert(SEC_WEBSOCKET_ACCEPT, value);
    }
    response
}

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
enum PageFrame {
    Req(Carried),
    Cancel { id: u32 },
    Ping,
}

#[derive(Deserialize)]
struct Carried {
    id: u32,
    method: String,
    path: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body: Option<String>,
}

impl Carried {
    /// A keystroke is never refused for a full socket: typing must not wait
    /// behind other requests. The terminal rate budget still bounds it.
    fn is_keystroke(&self) -> bool {
        self.headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("x-tyller-cmd") && value == "pty_write")
    }
}

async fn serve<S>(
    socket: WebSocketStream<S>,
    deps: Deps,
    base: HeaderMap,
    peer: Option<PeerAddr>,
    device: String,
    epoch: u64,
) where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sink, mut stream) = socket.split();
    let (outbox, mut queued) = mpsc::channel::<Message>(OUTBOX);
    let writer = tokio::spawn(async move {
        while let Some(message) = queued.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });
    let mut running: HashMap<u32, tokio::task::AbortHandle> = HashMap::new();
    let mut reported_full = false;
    let mut device_updates = deps.devices.subscribe();
    loop {
        let message = tokio::select! {
            message = stream.next() => match message {
                Some(Ok(message)) => message,
                _ => break,
            },
            // A forgotten device loses its socket, not only each request.
            _ = device_updates.changed() => {
                if deps.devices.device_epoch_ok(&device, epoch) {
                    continue;
                }
                break;
            }
        };
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => break,
            _ => continue,
        };
        match serde_json::from_str::<PageFrame>(&text) {
            Ok(PageFrame::Req(carried)) => {
                // Per-frame scope recheck: revoked/epoch-changed device loses socket.
                if !deps.devices.device_epoch_ok(&device, epoch) { break; }
                if let Some(c) = caller(&deps, &base) {
                    if c.id != device { break; }
                    // epoch in base cookie is re-derived each frame via authenticate in caller(); mismatch with carried doc is enforced downstream per-route.
                    if c.grant_epoch != epoch { break; }
                } else if !carried.path.starts_with("/api/me") && carried.path != "/api/pair" {
                    // Unpaired carried requests still go through respond() which 401s; allow ping only.
                    // To close on invalidation, break when device was once known but now gone (handled above).
                }
                running.retain(|_, task| !task.is_finished());
                let id = carried.id;
                if running.len() >= MAX_IN_FLIGHT
                    && !running.contains_key(&id)
                    && !carried.is_keystroke()
                {
                    if !reported_full {
                        reported_full = true;
                        log::warn!(
                            "socket for {device}: {MAX_IN_FLIGHT} requests in flight, refusing {}",
                            carried.path
                        );
                    }
                    let refused = serde_json::json!({
                        "t": "head", "id": id, "status": 429, "headers": [],
                    });
                    let end = serde_json::json!({ "t": "end", "id": id });
                    let _ = outbox.send(Message::Text(refused.to_string().into())).await;
                    let _ = outbox.send(Message::Text(end.to_string().into())).await;
                    continue;
                }
                let task = tokio::spawn(carry(
                    deps.clone(),
                    base.clone(),
                    peer,
                    carried,
                    outbox.clone(),
                ));
                if let Some(previous) = running.insert(id, task.abort_handle()) {
                    previous.abort();
                }
            }
            Ok(PageFrame::Ping) => {
                let pong = serde_json::json!({ "t": "pong" });
                let _ = outbox.send(Message::Text(pong.to_string().into())).await;
            }
            Ok(PageFrame::Cancel { id }) => {
                // Dropping the response body ends its stream on the server.
                if let Some(task) = running.remove(&id) {
                    task.abort();
                }
            }
            // A page that sends something else is not ours to guess about.
            Err(_) => break,
        }
    }
    for task in running.values() {
        task.abort();
    }
    drop(outbox);
    let _ = writer.await;
}

async fn carry(
    deps: Deps,
    base: HeaderMap,
    peer: Option<PeerAddr>,
    carried: Carried,
    outbox: mpsc::Sender<Message>,
) {
    let id = carried.id;
    let response = match carried_request(&base, peer, carried) {
        Ok(request) => respond(&deps, request).await,
        Err(refused) => refused,
    };
    let (parts, mut body) = response.into_parts();
    let headers: Vec<(&str, &str)> = parts
        .headers
        .iter()
        .filter(|(name, _)| *name != hyper::header::SET_COOKIE)
        .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)))
        .collect();
    let head = serde_json::json!({
        "t": "head",
        "id": id,
        "status": parts.status.as_u16(),
        "headers": headers,
    });
    if outbox
        .send(Message::Text(head.to_string().into()))
        .await
        .is_err()
    {
        return;
    }
    while let Some(Ok(frame)) = body.frame().await {
        let Ok(data) = frame.into_data() else {
            continue;
        };
        if data.is_empty() {
            continue;
        }
        let mut chunk = Vec::with_capacity(4 + data.len());
        chunk.extend_from_slice(&id.to_be_bytes());
        chunk.extend_from_slice(&data);
        if outbox.send(Message::Binary(chunk.into())).await.is_err() {
            return;
        }
    }
    let end = serde_json::json!({ "t": "end", "id": id });
    let _ = outbox.send(Message::Text(end.to_string().into())).await;
}

#[allow(clippy::result_large_err)] // A refusal is answered at once, never stored.
fn carried_request(
    base: &HeaderMap,
    peer: Option<PeerAddr>,
    carried: Carried,
) -> Result<Request<ReqBody>, Response<Body>> {
    if !carries(&carried.path) {
        return Err(secure(text(
            StatusCode::BAD_REQUEST,
            "This route is not carried over the socket.",
        )));
    }
    let method = match carried.method.as_str() {
        "GET" => Method::GET,
        "HEAD" => Method::HEAD,
        "POST" => Method::POST,
        _ => {
            return Err(secure(text(
                StatusCode::METHOD_NOT_ALLOWED,
                "Only GET, HEAD and POST are carried.",
            )))
        }
    };
    let body = match carried.body.as_deref() {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|_| secure(text(StatusCode::BAD_REQUEST, "The body is not base64.")))?,
        None => Vec::new(),
    };
    let mut request = Request::builder()
        .method(method)
        .uri(&carried.path)
        .body(
            Full::new(Bytes::from(body))
                .map_err(|never| match never {})
                .boxed(),
        )
        .map_err(|_| secure(text(StatusCode::BAD_REQUEST, "The request is malformed.")))?;
    let headers = request.headers_mut();
    for (name, value) in &carried.headers {
        if !page_header(name) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            headers.insert(name, value);
        }
    }
    // Last, so a page cannot replace what the upgrade proved.
    for (name, value) in base {
        headers.insert(name, value.clone());
    }
    if let Some(peer) = peer {
        request.extensions_mut().insert(peer);
    }
    Ok(request)
}

#[cfg(test)]
mod tests {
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
}
