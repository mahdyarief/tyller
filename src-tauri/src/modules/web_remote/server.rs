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
    self, cookie, is_cross_site, remote_header_present, same_origin, HostPolicy, DEVICE_COOKIE,
    OLD_DEVICE_COOKIE,
};
use super::sse;
use super::stream::{self, PtySessions, StreamLimits};
#[cfg(test)]
use super::tabs::TabRegistry;

mod device_routes;
mod listener;
mod qa;
mod replies;
mod tab_routes;
mod terminal_routes;

use device_routes::*;
pub use listener::*;
pub(crate) use qa::*;
pub(crate) use replies::*;
use tab_routes::*;
pub(crate) use terminal_routes::*;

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
            .filter(|asset| !is_fallback_page(key, &asset.bytes))
            .map(|asset| asset.bytes)
    }
}

/// Tauri answers a file it does not have with a page. Kept under the name of a
/// script, that page would break the app until the browser drops its copy.
fn is_fallback_page(key: &str, bytes: &[u8]) -> bool {
    const PAGE: &[u8] = b"<!doctype html";
    !key.ends_with(".html")
        && bytes
            .get(..PAGE.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(PAGE))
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
    serve_static(
        deps,
        request.headers(),
        path,
        request.method() == Method::HEAD,
    )
}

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
            Some((id, "image")) => pty_image(deps, request, id).await,
            Some((id, "input")) => pty_input(deps, request, id).await,
            Some((id, "resize")) => pty_resize(deps, request, id).await,
            _ => secure(text(StatusCode::NOT_FOUND, "Not found.")),
        },
    }
}

/// The device behind a request, from its cookie. A revoked device's cookie no
/// longer resolves, and its requests get 401.
pub(crate) fn caller(deps: &Deps, headers: &hyper::header::HeaderMap) -> Option<Caller> {
    [DEVICE_COOKIE, OLD_DEVICE_COOKIE]
        .into_iter()
        .find_map(|name| deps.devices.authenticate(&cookie(headers, name)?))
}

#[cfg(test)]
pub(super) mod tests;
