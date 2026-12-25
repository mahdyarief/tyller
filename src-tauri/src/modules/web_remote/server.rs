//! The remote access HTTP server: one listener, the bundled web client, and
//! (from Task 5 on) the authenticated API.
//!
//! Deny by default. The listener binds where the user chose, every request
//! must name an allowed Host, and nothing outside the web client's own files
//! is served.

use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use base64::Engine;
use bytes::Bytes;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{
    HeaderValue, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HOST, LOCATION, SET_COOKIE,
};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use super::app::policy::CommandClass;
use super::devices::{normalize_code, Caller, DeviceStore, Grant, Pairing};
use super::http_rules::{
    self, cookie, is_cross_site, remote_header_present, same_origin, HostPolicy, DEVICE_COOKIE, OLD_DEVICE_COOKIE,
};
use super::sse;
use super::stream::{self, PtySessions, StreamLimits};
#[cfg(test)]
use super::tabs::TabRegistry;

/// Where a device reaches the server.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum RemoteBind {
    /// This computer only (127.0.0.1).
    Loopback,
    /// This machine's Tailscale address (`100.64.0.0/10`), already
    /// WireGuard-encrypted.
    Tailscale,
    /// Every interface. Plain HTTP on the local network needs its own opt-in.
    All,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessInfo {
    pub running: bool,
    pub bind: Option<RemoteBind>,
    pub port: Option<u16>,
    /// Addresses a browser on another device can open.
    pub urls: Vec<String>,
    /// Live event streams, across every paired device.
    pub viewers: usize,
    pub https: bool,
    pub allow_plain_lan: bool,
}

impl RemoteAccessInfo {
    pub fn off() -> Self {
        Self {
            running: false,
            bind: None,
            port: None,
            urls: Vec::new(),
            viewers: 0,
            https: false,
            allow_plain_lan: false,
        }
    }
}

pub(crate) struct Running {
    pub bind: RemoteBind,
    pub port: u16,
    pub urls: Vec<String>,
    pub allow_plain_lan: bool,
    pub https: bool,
    pub viewers: Arc<AtomicUsize>,
    pub stop: watch::Sender<bool>,
        /// Whether this run created the `tailscale serve` 443 mount itself.
    /// `false` when the listener had no HTTPS or adopted a pre-existing
    /// read-only proxy; stopping must never release an adopted mount.
    pub serve_claimed: bool,
    /// Back-compat alias kept for callers that still read `_serve`.
    pub _serve: Option<()>,
}

impl Running {
    pub fn info(&self) -> RemoteAccessInfo {
        RemoteAccessInfo {
            running: true,
            bind: Some(self.bind),
            port: Some(self.port),
            urls: self.urls.clone(),
            viewers: self.viewers.load(Ordering::Relaxed),
            https: self.https,
            allow_plain_lan: self.allow_plain_lan,
        }
    }
}

/// Reads the web client out of Tyller's own bundle.
pub(crate) trait Assets: Send + Sync {
    /// `key` is an `asset_resolver` key ("web-index.html", "assets/x.js").
    fn read(&self, key: &str) -> Option<Vec<u8>>;
}

pub(crate) struct BundledAssets(pub tauri::AppHandle);

impl Assets for BundledAssets {
    fn read(&self, key: &str) -> Option<Vec<u8>> {
        self.0
            .asset_resolver()
            .get(key.to_string())
            .map(|asset| asset.bytes.clone())
    }
}

/// What one request needs. Everything is a plain handle so the response path
/// can be tested without a running Tauri app.
#[derive(Clone)]
pub(crate) struct Deps {
    pub assets: Arc<dyn Assets>,
    #[cfg(test)]
    pub tabs: Arc<TabRegistry>,
    pub hosts: HostPolicy,
    pub viewers: Arc<AtomicUsize>,
    pub devices: Arc<DeviceStore>,
    pub pairing: Arc<Pairing>,
    pub sessions: Arc<dyn PtySessions>,
    pub limits: Arc<StreamLimits>,
    /// Delivers tab actions to the window that owns the tab or space.
    #[cfg(test)]
    pub events: Arc<dyn TabEvents>,
    /// Whether browsers reach us over HTTPS (through `tailscale serve`), so
    /// the device cookie can be `Secure`.
    pub https: bool,
    pub relay: Option<Arc<super::app::sessions::SessionManager>>,
    pub schemes: Option<Arc<dyn super::app::schemes::SchemeHandler>>,
    pub ports: Option<Arc<dyn super::app::proxy::PortAllowlist>>,
    pub audit: Option<Arc<super::app::audit::AuditLog>>,
    pub rate_limit: Option<Arc<super::app::audit::RateLimiter>>,
    /// File uploads (and, later, downloads) for the full app. A plain handle:
    /// the tests build `Deps` without a Tauri app.
    pub transfers: Option<Arc<super::app::transfers::Transfers>>,
    pub access: Arc<dyn super::access::AccessProvider>,
    pub documents: Arc<super::access::DocumentRegistry>,
    /// Disclosed, single-use QA fixture (Phase 4.3). `Some(normalized)` only
    /// when `TYLLER_QA_PAIRING_CODE` was present at listener start and the
    /// bind is loopback. Grant-all in `pair()` requires a loopback peer
    /// AND an exact normalized-code match; inert otherwise (production).
    pub qa_pairing_code: Option<String>,
    /// Explicit authorized `space_ids` for the QA fixture device, from
    /// `TYLLER_QA_SPACE_IDS` (comma-separated) at listener start, loopback
    /// bind only. Empty when unset: the fixture device is then born
    /// admitted nowhere and the real provider denies its stream
    /// fail-closed (the stable denied state the monitor now renders).
    pub qa_space_ids: std::collections::BTreeSet<String>,
}

pub(crate) const QA_PAIRING_CODE_ENV: &str = "TYLLER_QA_PAIRING_CODE";

/// Env name for the loopback-only QA space assignment hook. The value is
/// a comma-separated list of explicit space ids (non-empty, trimmed).
pub(crate) const QA_SPACE_IDS_ENV: &str = "TYLLER_QA_SPACE_IDS";

/// Reads the QA fixture's authorized space ids from the environment.
/// Absent, empty, or all-blank means unassigned (fail-closed denial).
pub(crate) fn qa_space_ids_from_env() -> std::collections::BTreeSet<String> {
    std::env::var(QA_SPACE_IDS_ENV)
        .map(|raw| parse_qa_space_ids(&raw))
        .unwrap_or_default()
}

/// Parses the comma-separated fixture list, dropping blank entries.
pub(crate) fn parse_qa_space_ids(raw: &str) -> std::collections::BTreeSet<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

/// Reads and validates the QA fixture code from the environment.
/// Returns `Some(normalized)` only for a code `seed` would accept.
pub(crate) fn qa_pairing_code_from_env() -> Option<String> {
    let raw = std::env::var(QA_PAIRING_CODE_ENV).ok()?;
    if !Pairing::default().seed(&raw) {
        return None;
    }
    Some(normalize_code(&raw))
}

/// Whether a pairing request earns the QA grant-all: fixture armed, peer
/// loopback, and submitted code normalizing to the seeded code exactly.
fn qa_grant_all(deps: &Deps, peer_loopback: bool, submitted: &str) -> bool {
    let Some(code) = deps.qa_pairing_code.as_deref() else {
        return false;
    };
    peer_loopback && normalize_code(submitted) == code
}

pub(crate) type Body = BoxBody<Bytes, Infallible>;
/// A request's body: a socket's, or one carried in a WebSocket frame.
pub(crate) type ReqBody = BoxBody<Bytes, std::io::Error>;

/// A body read from the socket, as every handler takes it.
pub(crate) fn socket_body(body: Incoming) -> ReqBody {
    body.map_err(std::io::Error::other).boxed()
}

/// The connection's peer, attached to every request by `accept_loop`. The
/// bridge decides "loopback" from it, never from the `Host` header.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeerAddr(pub SocketAddr);

pub(crate) async fn accept_loop(
    listener: tokio::net::TcpListener,
    deps: Deps,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        let (stream, peer) = tokio::select! {
            _ = stopped.changed() => break,
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(_) => continue,
            },
        };
        let deps = deps.clone();
        let mut stopped = stopped.clone();
        tauri::async_runtime::spawn(async move {
            let service = hyper::service::service_fn(move |request: Request<Incoming>| {
                let mut request = request.map(socket_body);
                request.extensions_mut().insert(PeerAddr(peer));
                let deps = deps.clone();
                async move { Ok::<_, Infallible>(respond(&deps, request).await) }
            });
            let connection = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades();
            tokio::select! {
                _ = connection => {}
                _ = stopped.changed() => {}
            }
        });
    }
}

pub(crate) async fn respond(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let path = request.uri().path().to_string();
    let host = request
        .headers()
        .get(HOST)
        .and_then(|value| value.to_str().ok());
    if !deps.hosts.allows(host) {
        if http_rules::wants_page(request.headers()) {
            let html = http_rules::refused_host_page(host, &path);
            let head = request.method() == Method::HEAD;
            return html_page(StatusCode::FORBIDDEN, html, head);
        }
        return secure(text(StatusCode::FORBIDDEN, "This host is not allowed."));
    }
    let opened = (matches!(*request.method(), Method::GET | Method::HEAD)
        && path != super::ws::WS_PATH
        && http_rules::wants_page(request.headers()))
    .then(|| request.method() == Method::HEAD);
    let response = route(deps, request, &path).await;
    match opened {
        Some(head) => explain(response, &path, head).await,
        None => response,
    }
}

fn html_page(status: StatusCode, html: String, head: bool) -> Response<Body> {
    secure(asset_response(
        status,
        "text/html; charset=utf-8",
        "no-store",
        html.into_bytes(),
        head,
    ))
}

/// Puts a page around the short text of an error a person ran into.
async fn explain(response: Response<Body>, path: &str, head: bool) -> Response<Body> {
    let status = response.status();
    let headers = response.headers();
    // The port proxy drops the policy of the server it asks, so only Tyller's
    // own answers carry this one: a dev server keeps its error pages.
    let ours = headers
        .get("Content-Security-Policy")
        .is_some_and(|value| value == http_rules::CSP)
        && headers
            .get(CONTENT_TYPE)
            .is_some_and(|value| value.as_bytes().starts_with(b"text/plain"));
    if !ours || !(status.is_client_error() || status.is_server_error()) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(message) = body.collect().await.map(|body| body.to_bytes());
    match http_rules::dead_end_page(path, status, &String::from_utf8_lossy(&message)) {
        Some(html) => html_page(status, html, head),
        None => Response::from_parts(parts, full(message.to_vec())),
    }
}

async fn route(deps: &Deps, request: Request<ReqBody>, path: &str) -> Response<Body> {
    if path == super::ws::WS_PATH {
        return super::ws::handle_upgrade(deps, request);
    }
    if path.starts_with("/scheme/") {
        return super::app::schemes::handle_scheme(deps, request).await;
    }
    if path == "/proxy" || path.starts_with("/proxy/") {
        return super::app::proxy::handle_proxy(deps, request).await;
    }
    if path == "/api/app/upload" || path.starts_with("/api/app/upload/") {
        return super::app::upload::handle(deps, request).await;
    }
    if path.starts_with("/api/app/download/") {
        return super::app::download::handle_get(deps, request).await;
    }
    if request.method() == Method::POST {
        return post(deps, request, path).await;
    }
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return secure(text(
            StatusCode::METHOD_NOT_ALLOWED,
            "Only GET and HEAD are served here.",
        ));
    }
    if path == "/api/me" {
        return match caller(deps, request.headers()) {
            Some(caller) => {
                let scope = scope_from(deps, &caller, request.headers());
                // Spaces still loading is no answer to "is it assigned".
                let assigned = deps
                    .access
                    .refusal(&scope)
                    .is_none_or(|error| error.code == "workspace_unavailable");
                secure(json(
                    StatusCode::OK,
                    &device_json_assigned(&caller, assigned),
                ))
            }
            None => secure(text(StatusCode::UNAUTHORIZED, "Pair this device first.")),
        };
    }
    if path == "/api/tabs" {
        let query = request.uri().query().unwrap_or("");
        let doc = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("document="))
            .unwrap_or("")
            .to_string();
        // `session=` distinguishes the full app (nonempty session id) from
        // the monitor (empty). Both are bound explicitly by tabs_stream_doc.
        let session = query
            .split('&')
            .find_map(|kv| kv.strip_prefix("session="))
            .unwrap_or("")
            .to_string();
        return tabs_stream_doc(deps, request.headers(), &doc, &session);
    }
    if path == "/api/app/callbacks" {
        return super::app::callbacks::handle_callbacks(deps, request);
    }
    if let Some((id, "stream")) = pty_route(path) {
        let query = request.uri().query().unwrap_or("");
        let doc = query_param(query, "document");
        let session = query_param(query, "session");
        // EventSource sends identity in the query; non-EventSource
        // callers still use document/session headers.
        if doc.is_empty() {
            return pty_stream(deps, request.headers(), id);
        }
        return pty_stream_query(deps, request.headers(), id, &doc, &session);
    }
    if path == "/app" || path.starts_with("/app/") {
        return super::app::serve::handle_app(
            deps,
            request.headers(),
            path,
            request.method() == Method::HEAD,
        );
    }
    if path == http_rules::MANIFEST_PATH {
        return manifest(request.headers(), request.method() == Method::HEAD);
    }
    if path == "/" {
        // Two pages: the monitor and the full app. The bare host opens the
        // monitor, which every paired device may use.
        return secure(redirect(http_rules::MONITOR_PATH));
    }
    serve_static(deps, path, request.method() == Method::HEAD)
}

/// Readable before pairing, like the pages: it names this host and its
/// icons, nothing a device's grant guards.
fn manifest(headers: &hyper::header::HeaderMap, head: bool) -> Response<Body> {
    let host = headers.get(HOST).and_then(|value| value.to_str().ok());
    let system = sysinfo::System::host_name().ok();
    let machine = http_rules::machine_name(host, system);
    let body = serde_json::to_vec(&http_rules::manifest_json(&machine)).unwrap_or_default();
    secure(asset_response(
        StatusCode::OK,
        "application/manifest+json",
        "no-cache",
        body,
        head,
    ))
}

fn redirect(location: &'static str) -> Response<Body> {
    let mut response = text(StatusCode::FOUND, "See the monitor.");
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_static(location));
    response
}

/// The whole registry, on connect and on every change. A heartbeat keeps the
/// connection open through idle proxies, and a revocation ends the stream at
/// once instead of waiting for the next request.
fn tabs_stream_doc(
    deps: &Deps,
    headers: &hyper::header::HeaderMap,
    document: &str,
    session: &str,
) -> Response<Body> {
    let Some(caller) = caller(deps, headers) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    // Strict: a stream always carries a valid document nonce. An empty
    // session means the monitor; a nonempty one binds the full-app session.
    if !crate::modules::web_remote::access::valid_document_nonce(document) {
        return secure(text(
            StatusCode::BAD_REQUEST,
            "Missing or invalid document.",
        ));
    }
    let scope = scope_from(deps, &caller, headers);
    let scope = super::access::AccessScope {
        document_id: document.to_string(),
        session_id: session.to_string(),
        ..scope
    };
    let session_opt = if session.is_empty() {
        None
    } else {
        Some(session)
    };
    if !deps
        .documents
        .bind_for(document, &caller.id, caller.grant_epoch, session_opt)
    {
        return secure(text(
            StatusCode::FORBIDDEN,
            "Monitor document is not bound to this device.",
        ));
    }
    let access = deps.access.clone();
    // DenyAll (tests/legacy without integrator) serves an empty scoped
    // snapshot; a real provider errors here and the device is unassigned.
    let initial = match access.snapshot(&scope) {
        Ok(snap) => snap,
        Err(error) => {
            if !access.current(&scope) && error.code != "unassigned" {
                return access_error_response(error, 0);
            }
            crate::modules::web_remote::tabs::TabSnapshot {
                version: 1,
                tabs: Vec::new(),
            }
        }
    };
    let _ = &initial;
    let (tx, rx) = mpsc::channel(sse::STREAM_BUFFER);
    let documents = deps.documents.clone();
    let doc_owned = document.to_string();
    let devices = deps.devices.clone();
    let device_id = caller.id.clone();
    let scope_owned = scope.clone();
    let generation = documents.open(&doc_owned);
    let guard = sse::ViewerGuard::open(&deps.viewers);
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        // Subscribe before first read so no change is lost (contract).
        let mut changes = access.subscribe_changes();
        let mut device_updates = devices.subscribe();
        let mut heartbeat = tokio::time::interval(sse::HEARTBEAT);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        heartbeat.tick().await;
        let mut last_version: Option<u64> = None;
        let send_snapshot = |tx: &mpsc::Sender<sse::Item>, last: &mut Option<u64>| {
            // Recompute per subscriber; never a shared/global snapshot.
            let mut scope = scope_owned.clone();
            // A space the page made is granted only after this stream opened.
            if let Some(spaces) = devices.granted_spaces(&device_id, scope.grant_epoch) {
                scope.space_ids = spaces;
            }
            let snap = match access.snapshot(&scope) {
                Ok(snap) => snap,
                Err(error) => {
                    let data = serde_json::json!({"code": error.code})
                        .to_string();
                    sse::send(tx, sse::event(None, "access", &data));
                    return false;
                }
            };
            if *last == Some(snap.version) {
                return true;
            }
            *last = Some(snap.version);
            let Ok(data) = serde_json::to_string(&snap) else {
                return true;
            };
            let enqueued = sse::send(tx, sse::event(None, "tabs", &data));
            if enqueued {
                documents.note_delivered(&doc_owned, snap.version);
            }
            true
        };
        if !send_snapshot(&tx, &mut last_version) {
            // scope already gone: access event sent, close now.
        } else {
            loop {
                tokio::select! {
                    _ = tx.closed() => { break },
                    _ = heartbeat.tick() => {
                        if !access.current(&scope_owned) {
                            let data = serde_json::json!({"code":"grant_changed"}).to_string();
                            sse::send(&tx, sse::event(None, "access", &data));
                            break;
                        }
                        let _ = sse::send(&tx, sse::comment("ping"));
                    },
                    changed = changes.changed() => {
                        if changed.is_err() {
                            break;
                        }
                        if !access.current(&scope_owned) {
                            let data = serde_json::json!({"code":"grant_changed"}).to_string();
                            sse::send(&tx, sse::event(None, "access", &data));
                            break;
                        }
        if !send_snapshot(&tx, &mut last_version) {
                            break;
                        }
                    }
                    _ = device_updates.changed() => {
                        if !devices.contains(&device_id) || !access.current(&scope_owned) {
                            let data = serde_json::json!({"code":"grant_changed"}).to_string();
                            sse::send(&tx, sse::event(None, "access", &data));
                            break;
                        }
                        if !send_snapshot(&tx, &mut last_version) {
                            break;
                        }
                    }
                }
            }
        }
        if let Some(gen) = generation {
            documents.close(&doc_owned, gen);
        }
    });
    secure(sse::response(rx))
}

/// Largest input a browser may take in one write. A paste larger than this
/// is split by the client.
pub(crate) const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Test observer for legacy window actions. Remote commands must use the
/// in-process provider without invoking these callbacks.
#[cfg(test)]
pub(crate) trait TabEvents: Send + Sync {
    /// Adds a terminal tab to a space. `Some(id)` when a live window shows the
    /// space and can render the tab.
    fn open(&self, space_id: &str, mode: &str) -> Option<u32>;
    /// Closes a tab and its shells wherever the tab lives.
    fn close(&self, tab_id: u32) -> bool;
}

/// `/api/pty/<id>/<action>`.
fn pty_route(path: &str) -> Option<(u32, &str)> {
    let rest = path.strip_prefix("/api/pty/")?;
    let (id, action) = rest.split_once('/')?;
    Some((id.parse().ok()?, action))
}

/// Percent-decode one query value (`encodeURIComponent` on the client).
fn query_param(query: &str, key: &str) -> String {
    let raw = query
        .split('&')
        .find_map(|kv| kv.strip_prefix(key).and_then(|r| r.strip_prefix('=')))
        .unwrap_or("");
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Query-scoped entry for `GET /api/pty/{id}/stream`: EventSource cannot
/// set headers, so identity arrives as `?document=&session=` (as sent by
/// RemoteTerminal). Header-only callers keep working via `pty_stream`.
fn pty_stream_query(
    deps: &Deps,
    headers: &hyper::header::HeaderMap,
    id: u32,
    document: &str,
    session: &str,
) -> Response<Body> {
    let Some(caller) = caller(deps, headers) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !crate::modules::web_remote::access::valid_document_nonce(document) {
        return secure(text(StatusCode::FORBIDDEN, "Monitor document is not bound to this device."));
    }
    // App session must be live in the relay for this doc/device/epoch.
    if !session.is_empty() {
        match &deps.relay {
            Some(relay) => {
                if relay
                    .lookup_scoped(session, &caller.id, document, caller.grant_epoch)
                    .is_err()
                {
                    return secure(text(StatusCode::FORBIDDEN, "Monitor document is not bound to this device."));
                }
            }
            None => {
                return secure(text(StatusCode::FORBIDDEN, "Monitor document is not bound to this device."));
            }
        }
    }
    let session_opt = if session.is_empty() { None } else { Some(session) };
    if !deps
        .documents
        .bind_for(document, &caller.id, caller.grant_epoch, session_opt)
    {
        return secure(text(StatusCode::FORBIDDEN, "Monitor document is not bound to this device."));
    }
    let sc = super::access::AccessScope {
        document_id: document.to_string(),
        session_id: session.to_string(),
        ..scope_from(deps, &caller, headers)
    };
    pty_stream_scoped(deps, &caller, headers, id, sc)
}

/// One terminal's output. Only a PTY some published tab lists can be
/// streamed, and only by a paired device.
fn pty_stream(deps: &Deps, headers: &hyper::header::HeaderMap, id: u32) -> Response<Body> {
    let Some(caller) = caller(deps, headers) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    let sc = scope_from(deps, &caller, headers);
    if !sc.session_id.is_empty() {
        if let Some(relay) = &deps.relay {
            if relay
                .lookup_scoped(&sc.session_id, &caller.id, &sc.document_id, caller.grant_epoch)
                .is_err()
            {
                return secure(text(StatusCode::FORBIDDEN, "Monitor document is not bound to this device."));
            }
        }
    }
    pty_stream_scoped(deps, &caller, headers, id, sc)
}

fn pty_stream_scoped(
    deps: &Deps,
    caller: &super::devices::Caller,
    headers: &hyper::header::HeaderMap,
    id: u32,
    sc: super::access::AccessScope,
) -> Response<Body> {
    if let Some(r) = check_document(deps, caller, &sc) {
        return r;
    }
    if deps.access.authorize_pty(&sc, id).is_err() {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    let Some(terminal) = deps.sessions.terminal(id) else {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    };
    // Pin the spawn generation: a recycled numeric id must not inherit
    // this stream's authorization.
    let pinned_generation = terminal.generation();
    let sessions_for_stream = deps.sessions.clone();
    let Some(slot) = deps.limits.acquire(&caller.id) else {
        return secure(text(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many open terminals on this device.",
        ));
    };
    let resume = sse::last_event_id(headers);
    let (tx, rx) = mpsc::channel(sse::STREAM_BUFFER);
    let devices = deps.devices.clone();
    let device_id = caller.id.clone();
    let guard = sse::ViewerGuard::open(&deps.viewers);
    let access = deps.access.clone();
    let scope_for_stream = sc.clone();
    let docs_for_stream = deps.documents.clone();
    let device_for_stream = caller.id.clone();
    let epoch_for_stream = caller.grant_epoch;
    let session_for_stream = if scope_for_stream.session_id.is_empty() {
        None
    } else {
        Some(scope_for_stream.session_id.clone())
    };
    let revalidate: std::sync::Arc<dyn Fn() -> bool + Send + Sync> =
        std::sync::Arc::new(move || {
            if !docs_for_stream.valid(
                &scope_for_stream.document_id,
                &device_for_stream,
                epoch_for_stream,
                session_for_stream.as_deref(),
            ) {
                return false;
            }
            if pinned_generation.is_some()
                && sessions_for_stream.terminal(id).and_then(|t| t.generation())
                    != pinned_generation
            {
                return false;
            }
            access.authorize_pty(&scope_for_stream, id).is_ok()
        });
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        stream::run_scoped(
            terminal,
            resume,
            tx,
            devices,
            device_id,
            slot,
            Some(revalidate),
        )
        .await;
    });
    secure(sse::response(rx))
}

/// Every state-changing request is same-origin, marked by the web client, and
/// not cross-site. Pairing is not exempt: the page that pairs was served from
/// here. Shared by POST and by the upload routes (PUT/DELETE).
pub(crate) fn same_client(headers: &hyper::header::HeaderMap) -> Option<Response<Body>> {
    if is_cross_site(headers) {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "Cross-site requests are refused.",
        )));
    }
    if !same_origin(headers) {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "This origin is not allowed.",
        )));
    }
    if !remote_header_present(headers) {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "Missing the web client's request header.",
        )));
    }
    None
}

/// Every POST is same-origin, marked by the web client, and not cross-site.
/// Pairing is not exempt: the page that pairs was served from here.
async fn post(deps: &Deps, request: Request<ReqBody>, path: &str) -> Response<Body> {
    if let Some(refusal) = same_client(request.headers()) {
        return refusal;
    }
    match path {
        "/api/pair" => pair(deps, request).await,
        "/api/tabs" => tabs_action(deps, request).await,
        "/api/devices/forget" => devices_forget(deps, request).await,
        "/api/app/session" => super::app::invoke::handle_session(deps, request).await,
        "/api/app/invoke" => super::app::invoke::handle_invoke(deps, request).await,
        _ => match pty_route(path) {
            Some((id, "input")) => pty_input(deps, request, id).await,
            Some((id, "resize")) => pty_resize(deps, request, id).await,
            _ => secure(text(StatusCode::NOT_FOUND, "Not found.")),
        },
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum TabActionRequest {
    New {
        #[serde(rename = "spaceId")]
        space_id: String,
        #[serde(default)]
        mode: String,
        #[serde(default)]
        shell: Option<String>,
    },
    /// An agent group: needs the input grant too, since it types `command`.
    Agents {
        #[serde(rename = "spaceId")]
        space_id: String,
        title: String,
        instances: u8,
        command: String,
    },
    Close {
        /// Accepted for one release: ids are process-wide now, so the window
        /// only says where the browser saw the tab.
        #[serde(default)]
        window: String,
        #[serde(rename = "tabId")]
        tab_id: u32,
        /// Bypass the dirty/busy confirmation requirement.
        #[serde(default)]
        confirmed: bool,
        /// The whole main tab that holds the tab.
        #[serde(default)]
        group: bool,
        /// The host the page saw the tab on. Absent from the monitor.
        #[serde(default, rename = "bootId")]
        boot_id: Option<String>,
    },
}

/// The process performs the action against the store and the shells. A new tab
/// gets an id minted here and is rendered by the window that shows the space;
/// a closed tab takes its shells with it, whoever was showing it.
fn scope_from(
    _deps: &Deps,
    caller: &Caller,
    headers: &hyper::header::HeaderMap,
) -> super::access::AccessScope {
    let doc = headers
        .get(crate::modules::web_remote::http_rules::DOCUMENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let session_hdr = headers.get("x-tyller-session").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    super::access::AccessScope {
        device_id: caller.id.clone(),
        tab: String::new(),
        session_id: session_hdr,
        document_id: doc,
        grant_epoch: caller.grant_epoch,
        space_ids: caller.space_ids.clone(),
    }
}
fn check_document(
    deps: &Deps,
    caller: &Caller,
    scope: &super::access::AccessScope,
) -> Option<Response<Body>> {
    // Session is validated explicitly, never as a wildcard: an empty
    // session id is the monitor, a nonempty one must match the binding.
    let session_opt = if scope.session_id.is_empty() {
        None
    } else {
        Some(scope.session_id.as_str())
    };
    if scope.document_id.is_empty()
        || !crate::modules::web_remote::access::valid_document_nonce(&scope.document_id)
        || !deps
            .documents
            .valid(&scope.document_id, &caller.id, caller.grant_epoch, session_opt)
    {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "Monitor document is not bound to this device.",
        )));
    }
    if !deps.access.current(scope) {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "This device no longer has access.",
        )));
    }
    None
}
fn scoped_current(
    deps: &Deps,
    scope: &super::access::AccessScope,
) -> Option<crate::modules::web_remote::tabs::TabSnapshot> {
    deps.access.snapshot(scope).ok()
}

fn version_value(
    headers: &hyper::header::HeaderMap,
) -> Result<Option<u64>, ()> {
    let Some(raw) = headers
        .get(crate::modules::web_remote::http_rules::VERSION_HEADER)
        .and_then(|v| v.to_str().ok())
    else {
        return Ok(None);
    };
    raw.trim().parse::<u64>().map(Some).map_err(|_| ())
}

/// Contract error mapping for scoped access failures.
pub(crate) fn access_error_response(
    error: crate::modules::web_remote::access::AccessError,
    version: u64,
) -> Response<Body> {
    let status = match error.code.as_str() {
        "invalid_request" | "invalid_topic" => StatusCode::BAD_REQUEST,
        "unauthenticated" => StatusCode::UNAUTHORIZED,
        "unassigned" | "forbidden" | "grant_changed" => StatusCode::FORBIDDEN,
        "not_found" | "tab_gone" => StatusCode::NOT_FOUND,
        "stale_revision" | "confirmation_required" | "session_superseded" => {
            StatusCode::CONFLICT
        }
        "stream_expired" => StatusCode::GONE,
        "rate_limited" => StatusCode::TOO_MANY_REQUESTS,
        "workspace_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::FORBIDDEN,
    };
    if error.code == "stale_revision" {
        return secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({
                "code": error.code,
                "message": error.message,
                "version": version,
            }),
        ));
    }
    secure(json(
        status,
        &serde_json::json!({"code": error.code, "message": error.message}),
    ))
}
async fn tabs_action(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.tabs {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not change tabs.",
        ));
    }
    let headers = request.headers().clone();
    let body = match read_body(request, 4096).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let Ok(action) = serde_json::from_slice::<TabActionRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Unknown tab action."));
    };
    // Ids and versions start again with the host, and it knows no page from
    // before: such a page may name a tab it never saw.
    if let TabActionRequest::Close { boot_id: Some(seen), .. } = &action {
        if deps.access.boot_id().as_ref() != Some(seen) {
            return access_error_response(super::access::AccessError::tab_gone(), 0);
        }
    }
    let scope = scope_from(deps, &caller, &headers);
    if let Some(r) = check_document(deps, &caller, &scope) {
        return r;
    }
    // Header must equal BOTH the document-delivered version and the
    // current scoped version (contract). Missing header -> 400.
    let presented = match version_value(&headers) {
        Ok(Some(0)) => return secure(json(StatusCode::CONFLICT, &serde_json::json!({"code":"stale_revision","message":"Tab snapshot is stale.","version":0}))),
        Ok(Some(v)) => v,
        Ok(None) => {
            return secure(text(
                StatusCode::BAD_REQUEST,
                "Missing X-Tyller-Version.",
            ))
        }
        Err(()) => {
            return secure(text(StatusCode::BAD_REQUEST, "Invalid X-Tyller-Version."));
        }
    };
    let current = match scoped_current(deps, &scope) {
        Some(snap) => snap,
        None => {
            return secure(text(
                StatusCode::FORBIDDEN,
                "This device no longer has access.",
            ))
        }
    };
    let delivered = deps.documents.delivered(&scope.document_id);
    if !matches!(delivered, Some(d) if d > 0 && d == presented && presented == current.version) {
        return secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({"code":"stale_revision","message":"Tab snapshot is stale.","version":current.version}),
        ));
    }
    let expected_version = presented;
    match action {
        TabActionRequest::New {
            space_id,
            shell: Some(shell),
            ..
        } => match deps
            .access
            .open_shell_tab(&scope, &space_id, &shell, expected_version)
        {
            Ok(tab_id) => secure(json(
                StatusCode::OK,
                &serde_json::json!({ "ok": true, "tabId": tab_id }),
            )),
            Err(error) => access_error_response(error, current.version),
        },
        TabActionRequest::New { space_id, mode, .. } => {
            let mode = match mode.as_str() {
                "blocks" => "blocks",
                "private" => "private",
                _ => "terminal",
            };
            let result = deps.access.tab_action(
                &scope,
                "new",
                Some(&space_id),
                None,
                mode,
                expected_version,
                false,
            );
            match result {
                Ok(Some(tab_id)) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "tabId": tab_id }),
                )),
                Ok(None) => secure(text(
                    StatusCode::NOT_FOUND,
                    "No window shows that workspace.",
                )),
                Err(error) => access_error_response(error, current.version),
            }
        }
        TabActionRequest::Agents {
            space_id,
            title,
            instances,
            command,
        } => {
            if !caller.grant.input {
                return secure(text(
                    StatusCode::FORBIDDEN,
                    "This device may watch but not type.",
                ));
            }
            match deps.access.launch_agents(
                &scope,
                &space_id,
                &title,
                instances,
                &command,
                expected_version,
            ) {
                Ok(tab_id) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "tabId": tab_id }),
                )),
                Err(error) => access_error_response(error, current.version),
            }
        }
        TabActionRequest::Close { window, tab_id, confirmed, group, .. } => {
            log::debug!("monitor close of tab {tab_id} (reported from {window})");
            let result = deps.access.tab_action(
                &scope,
                "close",
                None,
                Some(tab_id),
                if group { "group" } else { "" },
                expected_version,
                confirmed,
            );
            match result {
                Ok(_) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "tabId": tab_id }),
                )),
                Err(error) => access_error_response(error, current.version),
            }
        }
    }
}

/**
 * Deleting another paired device from a browser. The user decided a device
 * with the app grant may do this; it may never delete itself, and grants and
 * pairing stay desktop-only.
 */
#[derive(Deserialize)]
struct ForgetDeviceRequest {
    id: String,
}

async fn devices_forget(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.app {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not manage other devices.",
        ));
    }
    let body = match read_body(request, 4096).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let Ok(request) = serde_json::from_slice::<ForgetDeviceRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Unknown device."));
    };
    let id = request.id.trim();
    if id.is_empty() {
        return secure(text(StatusCode::BAD_REQUEST, "Unknown device."));
    }
    if id == caller.id {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device can't remove itself.",
        ));
    }
    if !deps.devices.revoke(id) {
        return secure(text(StatusCode::NOT_FOUND, "No such device."));
    }
    if let Some(relay) = &deps.relay {
        relay.close_for_device(id);
    }
    if let Some(audit) = &deps.audit {
        audit.record(
            &caller.id,
            &caller.name,
            "remote_device_forget",
            CommandClass::Control,
        );
    }
    secure(json(StatusCode::OK, &serde_json::json!({ "ok": true })))
}

/// Raw bytes typed at a browser, written through the session's ordered
/// writer queue exactly as the desktop's own keystrokes are.
async fn pty_input(deps: &Deps, request: Request<ReqBody>, id: u32) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.input {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may watch but not type.",
        ));
    }
    let sc = scope_from(deps, &caller, request.headers());
    if let Some(r) = check_document(deps, &caller, &sc) {
        return r;
    }
    if deps.access.authorize_pty(&sc, id).is_err() {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    let Some(terminal) = deps.sessions.terminal(id) else {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    };
    let pinned_generation = terminal.generation();
    let bytes = match read_body(request, MAX_INPUT_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    // Revalidate immediately before the write: scope/grant may have
    // changed while the body was in flight (removal during input).
    if deps.access.authorize_pty(&sc, id).is_err() {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    if pinned_generation.is_some()
        && deps.sessions.terminal(id).and_then(|t| t.generation()) != pinned_generation
    {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    match terminal.write_remote(bytes).await {
        Ok(()) => secure(json(StatusCode::OK, &serde_json::json!({ "ok": true }))),
        Err(error) => {
            log::debug!("remote input to pty {id} failed: {error}");
            secure(text(
                StatusCode::CONFLICT,
                "The terminal is not taking input.",
            ))
        }
    }
}

/// `{cols, rows}`: fit the shell to the device's screen.
#[derive(Deserialize)]
struct ResizeRequest {
    #[serde(default)]
    cols: u16,
    #[serde(default)]
    rows: u16,
    /// From a pane that is not shown: only when nobody uses the shell.
    #[serde(default)]
    hidden: bool,
}

/// The monitor fits a shell to its screen: a device with the input grant may
/// resize a PTY it may type into, under exactly `pty_input`'s checks. One
/// shell has one size, so the view in use wins (this page when shown or
/// touched, a desktop pane when it takes the focus).
async fn pty_resize(deps: &Deps, request: Request<ReqBody>, id: u32) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.input {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may watch but not resize.",
        ));
    }
    let sc = scope_from(deps, &caller, request.headers());
    if let Some(r) = check_document(deps, &caller, &sc) {
        return r;
    }
    if deps.access.authorize_pty(&sc, id).is_err() {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    let Some(terminal) = deps.sessions.terminal(id) else {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    };
    let pinned_generation = terminal.generation();
    let body = match read_body(request, 256).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    // The bounds of the app's own fit (`TerminalFit.ts`).
    let Ok(request) = serde_json::from_slice::<ResizeRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Expected cols and rows."));
    };
    let (cols, rows, hidden) = (request.cols, request.rows, request.hidden);
    if !(2..=512).contains(&cols) || !(1..=256).contains(&rows) {
        return secure(text(StatusCode::BAD_REQUEST, "That size is out of range."));
    }
    // Revalidate immediately before resize (removal during flight).
    if deps.access.authorize_pty(&sc, id).is_err() {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    if pinned_generation.is_some()
        && deps.sessions.terminal(id).and_then(|t| t.generation()) != pinned_generation
    {
        return secure(text(StatusCode::NOT_FOUND, "No such terminal."));
    }
    if hidden && !terminal.unused() {
        return secure(text(StatusCode::CONFLICT, "The terminal is in use."));
    }
    match terminal.resize_remote(cols, rows) {
        Ok(()) => secure(json(StatusCode::OK, &serde_json::json!({ "ok": true }))),
        Err(error) => {
            log::debug!("remote resize of pty {id} failed: {error}");
            secure(text(
                StatusCode::CONFLICT,
                "The terminal could not be resized.",
            ))
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairRequest {
    code: String,
    device_name: String,
}

async fn pair(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let peer_loopback = request
        .extensions()
        .get::<PeerAddr>()
        .is_some_and(|peer| peer.0.ip().is_loopback());
    let body = match read_body(request, 4096).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let Ok(pairing) = serde_json::from_slice::<PairRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Expected a code and a name."));
    };
    let name = pairing.device_name.trim();
    if name.is_empty() {
        return secure(text(StatusCode::BAD_REQUEST, "Give this device a name."));
    }
    let all_spaces = deps.access.all_space_ids();
    let code_full = match deps.pairing.consume(&pairing.code, !all_spaces.is_empty()) {
        Ok(full) => full,
        Err(error @ crate::modules::web_remote::devices::PairError::NotReady) => {
            return secure(text(StatusCode::SERVICE_UNAVAILABLE, error.message()));
        }
        Err(error) => return secure(text(StatusCode::FORBIDDEN, error.message())),
    };
    // Production pairings start watch-only; a desktop admin widens grants.
    // The single disclosed exception is the env-gated QA fixture above
    // (loopback bind + loopback peer + exact seeded code). A headless host's
    // first-device code gets Grant::ALL and every existing Space while, under
    // the same lock as adding the device, no stored device already has it.
    // Pairing issuance/grant admin stays native-only and is never promoted
    // here by request data.
    let grant_all = qa_grant_all(deps, peer_loopback, &pairing.code);
    let (info, token) = if grant_all {
        deps.devices.add_with_grant_and_spaces(
            name,
            Grant::ALL,
            deps.qa_space_ids.clone(),
        )
    } else if code_full {
        deps.devices.add_first_full(name, true, all_spaces)
    } else {
        deps.devices.add_with_grant_and_spaces(
            name,
            Grant::default(),
            std::collections::BTreeSet::new(),
        )
    };
    let _ = &info;
    let mut response = secure(json(StatusCode::OK, &info));
    let cookie = cookie_header(&token, deps.https);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(SET_COOKIE, value);
    }
    log::info!("remote device paired: {}", info.name);
    response
}

fn cookie_header(token: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{DEVICE_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000{secure}")
}

/// The device behind a request, from its cookie. A revoked device's cookie no
/// longer resolves, and its requests get 401.
pub(crate) fn caller(deps: &Deps, headers: &hyper::header::HeaderMap) -> Option<Caller> {
    [DEVICE_COOKIE, OLD_DEVICE_COOKIE]
        .into_iter()
        .find_map(|name| deps.devices.authenticate(&cookie(headers, name)?))
}

fn device_json_assigned(caller: &Caller, assigned: bool) -> serde_json::Value {
    serde_json::json!({
        "id": caller.id,
        "name": caller.name,
        "grant": {
            "input": caller.grant.input,
            "tabs": caller.grant.tabs,
            "app": caller.grant.app,
        },
        "assigned": assigned,
    })
}

async fn read_body(
    request: Request<ReqBody>,
    limit: usize,
) -> Result<Vec<u8>, Box<Response<Body>>> {
    let collected = Limited::new(request.into_body(), limit)
        .collect()
        .await
        .map_err(|_| {
            Box::new(secure(text(
                StatusCode::PAYLOAD_TOO_LARGE,
                "That request body is too large.",
            )))
        })?;
    Ok(collected.to_bytes().to_vec())
}

fn serve_static(deps: &Deps, path: &str, head: bool) -> Response<Body> {
    let Some(key) = http_rules::asset_key(path) else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    let Some(bytes) = deps.assets.read(&key) else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    secure(asset_response(
        StatusCode::OK,
        http_rules::content_type(&key),
        http_rules::cache_control(path),
        bytes,
        head,
    ))
}

pub(crate) fn asset_response(
    status: StatusCode,
    content_type: &'static str,
    cache: &'static str,
    bytes: Vec<u8>,
    head: bool,
) -> Response<Body> {
    let length = bytes.len();
    let mut response = Response::new(full(if head { Vec::new() } else { bytes }));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(CONTENT_LENGTH, HeaderValue::from(length));
    response
}

pub(crate) fn text(status: StatusCode, message: &str) -> Response<Body> {
    asset_response(
        status,
        "text/plain; charset=utf-8",
        "no-store",
        message.as_bytes().to_vec(),
        false,
    )
}

pub(crate) fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    asset_response(
        status,
        "application/json; charset=utf-8",
        "no-store",
        body,
        false,
    )
}

/// Every response, including errors: no framing, no sniffing, no referrer,
/// and a CSP that allows no inline script.
pub(crate) fn secure(mut response: Response<Body>) -> Response<Body> {
    let headers = response.headers_mut();
    headers.insert(
        "Content-Security-Policy",
        HeaderValue::from_static(http_rules::CSP),
    );
    headers.insert("X-Frame-Options", HeaderValue::from_static("DENY"));
    headers.insert(
        "X-Content-Type-Options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("Referrer-Policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "Cross-Origin-Resource-Policy",
        HeaderValue::from_static("same-origin"),
    );
    response
}

pub(crate) fn full(bytes: Vec<u8>) -> Body {
    Full::new(Bytes::from(bytes)).boxed()
}

/// A base64 body, for replay snapshots and terminal output.
pub(crate) fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// This machine's IPv4 on `100.64.0.0/10`, when Tailscale is up. Connecting a
/// UDP socket sends nothing.
pub fn tailscale_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("100.100.100.100:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if is_tailscale(ip) => Some(ip),
        _ => None,
    }
}

pub fn is_tailscale(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    octets[0] == 100 && (64..=127).contains(&octets[1])
}

/// The address this machine uses for the default route, when it is not
/// loopback or a Tailscale one.
fn lan_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() && !is_tailscale(ip) => {
            Some(ip)
        }
        _ => None,
    }
}

pub(crate) struct Bound {
    pub listener: tokio::net::TcpListener,
    pub port: u16,
    pub hosts: HostPolicy,
    pub urls: Vec<String>,
}

/// Opens the listener where `bind` says, and works out the Host names and
/// URLs that go with it.
pub(crate) async fn bind(
    bind: RemoteBind,
    port: u16,
    allow_plain_lan: bool,
    extra_names: Vec<String>,
    https: bool,
) -> Result<Bound, String> {
    let (address, mut names) = match bind {
        RemoteBind::Loopback => (
            IpAddr::V4(Ipv4Addr::LOCALHOST),
            vec!["localhost".to_string(), "127.0.0.1".into(), "[::1]".into()],
        ),
        RemoteBind::Tailscale => {
            let ip = tailscale_ipv4().ok_or_else(|| {
                "No Tailscale address on this machine (100.64.0.0/10). Is Tailscale running?"
                    .to_string()
            })?;
            (
                IpAddr::V4(ip),
                vec!["localhost".to_string(), ip.to_string(), "[::1]".into()],
            )
        }
        RemoteBind::All => {
            if !allow_plain_lan {
                return Err(
                    "Binding every interface over plain HTTP needs its own opt-in.".to_string(),
                );
            }
            (
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                vec!["localhost".to_string(), "127.0.0.1".into(), "[::1]".into()],
            )
        }
    };
    names.extend(extra_names.iter().cloned());
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(address, port))
        .await
        .map_err(|e| format!("Could not listen on {address}:{port}: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let scheme = if https { "https" } else { "http" };
    let mut urls = match bind {
        RemoteBind::Loopback | RemoteBind::All => {
            vec![format!("{scheme}://localhost:{port}/monitor")]
        }
        RemoteBind::Tailscale => {
            vec![format!("{scheme}://{address}:{port}/monitor")]
        }
    };
    if bind == RemoteBind::All {
        if let Some(ip) = lan_ipv4() {
            urls.push(format!("http://{ip}:{port}/monitor"));
        }
    }
    let hosts = HostPolicy {
        port,
        names,
        any_ip: bind == RemoteBind::All,
        // `tailscale serve` and a public host's proxy both answer on 443.
        allow_default_port: https || !extra_names.is_empty(),
        own: http_rules::OwnName::default(),
    };
    Ok(Bound {
        listener,
        port,
        hosts,
        urls,
    })
}

#[cfg(test)]
pub(super) mod tests {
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
        ) -> Result<crate::modules::web_remote::tabs::TabSnapshot, crate::modules::web_remote::access::AccessError> {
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
            Self { tabs, changes_tx: std::sync::Arc::new(std::sync::Mutex::new(tx)) }
        }
        fn bump_changes(&self) {
            self.changes_tx.lock().unwrap().send_modify(|v| *v += 1);
        }
    }
    impl crate::modules::web_remote::access::AccessProvider for RegistryAccess {
        fn current(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> bool { true }
        fn snapshot(&self, _scope: &crate::modules::web_remote::access::AccessScope)
            -> Result<crate::modules::web_remote::tabs::TabSnapshot, crate::modules::web_remote::access::AccessError> {
            Ok((*self.tabs.snapshot()).clone())
        }
        fn authorize_pty(&self, _scope: &crate::modules::web_remote::access::AccessScope, pty_id: u32)
            -> Result<(), crate::modules::web_remote::access::AccessError> {
            if pty_id == 7 { Ok(()) } else { Err(crate::modules::web_remote::access::AccessError::not_found("no such terminal")) }
        }
        fn subscribe_changes(&self) -> tokio::sync::watch::Receiver<u64> {
            self.changes_tx.lock().unwrap().clone().subscribe()
        }
    }

    fn serve_for_test() -> (u16, watch::Sender<bool>, Deps) {
        let (port, pair, stop) = serve_registry();
        (port, stop, pair.0)
    }
    fn serve_registry() -> (u16, (Deps, std::sync::Arc<RegistryAccess>), watch::Sender<bool>) {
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
        writes: std::sync::Mutex<Vec<u8>>,
        resizes: std::sync::Mutex<Vec<(u16, u16)>>,
        /// Settable spawn generation; `None` skips pinning (existing tests).
        generation: std::sync::Mutex<Option<u64>>,
        /// Scripted generations: each call pops unless one remains.
        generation_seq: std::sync::Mutex<Vec<u64>>,
        unused: std::sync::atomic::AtomicBool,
    }

    impl stream::Terminal for RecordingTerminal {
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
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>>
        {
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
                format!(r#"{{"t":"req","id":8,"method":"GET","path":"/api/tabs?document={}"}}"#, tabs_doc).into(),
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
        for sent in [old_cookie.clone(), format!("tyller_remote=gone; {old_cookie}")] {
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
        assert!(response.contains("\"grant\":{\"input\":true,\"tabs\":true,\"app\":true}"), "{response}");
        let cookie = set_cookie(&response).expect("a device cookie");
        let token = cookie.split('=').nth(1).unwrap().split(';').next().unwrap();
        let caller = deps.devices.authenticate(token).expect("paired fixture device");
        let expected: std::collections::BTreeSet<String> =
            ["qa-fixture-space".into(), "other".into()].into_iter().collect();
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
        assert!(deps.devices.authenticate(token).unwrap().space_ids.is_empty());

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
        let first = deps.devices.authenticate(token).expect("paired first device");
        assert_eq!(
            first.grant,
            crate::modules::web_remote::devices::Grant::ALL
        );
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
        let later_device = deps.devices.authenticate(token).expect("paired later device");
        assert!(later_device.space_ids.is_empty());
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
        let first = deps.devices.authenticate(token).expect("paired first device");
        assert_eq!(
            first.grant,
            crate::modules::web_remote::devices::Grant::ALL
        );
        let expected: std::collections::BTreeSet<String> =
            ["s1".to_string()].into_iter().collect();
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
        fn current(&self, _scope: &crate::modules::web_remote::access::AccessScope) -> bool { true }
        fn snapshot(&self, scope: &crate::modules::web_remote::access::AccessScope)
            -> Result<crate::modules::web_remote::tabs::TabSnapshot, crate::modules::web_remote::access::AccessError> {
            let registry = super::super::tabs::TabRegistry::new();
            let mut snapshot = (*registry.publish("main", scope.space_ids.iter().map(|space| {
                crate::modules::web_remote::tabs::RemoteTab {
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
                }
            }).collect())).clone();
            snapshot.version = scope.space_ids.len() as u64;
            Ok(snapshot)
        }
        fn authorize_pty(&self, _scope: &crate::modules::web_remote::access::AccessScope, _pty_id: u32)
            -> Result<(), crate::modules::web_remote::access::AccessError> {
            Err(crate::modules::web_remote::access::AccessError::not_found("no such terminal"))
        }
        fn subscribe_changes(&self) -> watch::Receiver<u64> { self.0.subscribe() }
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
        stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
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
        assert!(second.contains("tab of sp-new"), "the new space never came: {second}");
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
        let epoch0 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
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
        let epoch0 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        assert!(deps.documents.bind(&doc, &info.id, epoch0));
        let doc_hdr = ("x-tyller-document", doc.as_str());

        let refused = post(
            port,
            &host,
            "/api/pty/7/input",
            &[("Cookie", &format!("tyller_remote={token}")), ("x-tyller-version", "1"), doc_hdr],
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
        let epoch1 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        deps.documents.expire(&doc); assert!(deps.documents.bind(&doc, &info.id, epoch1));
        for chunk in ["abc", "def"] {
            let response = post(
                port,
                &host,
                "/api/pty/7/input",
                &[("Cookie", &format!("tyller_remote={token}")), ("x-tyller-version", "1"), doc_hdr],
                chunk,
            );
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        }
        assert_eq!(&*terminal.writes.lock().unwrap(), b"abcdef");

        let unlisted = post(
            port,
            &host,
            "/api/pty/8/input",
            &[("Cookie", &format!("tyller_remote={token}")), ("x-tyller-version", "1"), doc_hdr],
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
        let epoch0 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        assert!(deps.documents.bind(&doc, &info.id, epoch0));
        let size = "{\"cols\":45,\"rows\":30}";
        let resize = "/api/pty/7/resize";
        let h = [("Cookie", cookie.as_str()), ("x-tyller-version", "1"), ("x-tyller-document", doc.as_str())];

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
        let epoch1 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        deps.documents.expire(&doc); assert!(deps.documents.bind(&doc, &info.id, epoch1));
        let resized = post(port, &host, resize, &h, size);
        assert!(resized.starts_with("HTTP/1.1 200"), "{resized}");
        assert_eq!(*terminal.resizes.lock().unwrap(), vec![(45, 30)]);

        // A pane that is not shown leaves a shell in use alone.
        let ahead = "{\"cols\":50,\"rows\":31,\"hidden\":true}";
        let used = post(port, &host, resize, &h, ahead);
        assert!(used.starts_with("HTTP/1.1 409"), "{used}");
        assert_eq!(terminal.resizes.lock().unwrap().len(), 1);
        terminal.unused.store(true, std::sync::atomic::Ordering::Relaxed);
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
        let epoch0 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        assert!(deps.documents.bind(&doc, &info.id, epoch0));
        deps.documents.note_delivered(&doc, 1);
        let doc_hdr = ("x-tyller-document", doc.as_str());
        let new_tab = "{\"action\":\"new\",\"spaceId\":\"space-b\",\"mode\":\"blocks\"}";

        let denied = post(port, &host, "/api/tabs", &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr], new_tab);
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
        let epoch1 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        deps.documents.expire(&doc); assert!(deps.documents.bind(&doc, &info.id, epoch1)); deps.documents.note_delivered(&doc, 1);
        let created = post(port, &host, "/api/tabs", &[("Cookie", &cookie), ("x-tyller-version", "1"), doc_hdr], new_tab);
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
        let epoch0 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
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
        let epoch1 = deps.devices.authenticate(&token).map(|c| c.grant_epoch).unwrap_or(0);
        deps.documents.expire(&doc); assert!(deps.documents.bind(&doc, &info.id, epoch1)); deps.documents.note_delivered(&doc, 1);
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
        assert!(events.closed.lock().unwrap().is_empty(), "close performed by provider, not relayed");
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
        assert!(d.documents.bind_for(
            &app_doc,
            &info.id,
            epoch,
            Some(session_info.id.as_str())
        ));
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
        assert!(head.starts_with("HTTP/1.1 200"), "(a) valid query stream: {head}");
        drop(stream);

        // (b) no session for app-bound doc -> 403.
        let denied = raw_get_with_cookie(
            port,
            &host,
            &cookie_hdr,
            &format!("/api/pty/7/stream?document={app_doc}"),
        );
        assert!(denied.starts_with("HTTP/1.1 403"), "(b) omitted session: {denied}");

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
        assert!(accepted.starts_with("HTTP/1.1 200"), "control write: {accepted}");
        assert_eq!(&*terminal.writes.lock().unwrap(), b"abc");

        // (d) Rollover: handler captures gen at lookup, live gen changed
        // before revalidate -> write rejected (404), nothing written.
        // The stream of (a) reads the generation too: wait until it ended.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while d.viewers.load(std::sync::atomic::Ordering::Relaxed) > 0 {
            assert!(std::time::Instant::now() < deadline, "(a) stream never ended");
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
}
