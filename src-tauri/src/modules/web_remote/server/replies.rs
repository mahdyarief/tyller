//! Building a response, and the static files of the web client.

use std::io::Write;

use flate2::write::GzEncoder;
use flate2::Compression;
use hyper::header::{CONTENT_ENCODING, VARY};
use hyper::HeaderMap;

use super::*;

pub(super) fn html_page(status: StatusCode, html: String, head: bool) -> Response<Body> {
    secure(asset_response(
        status,
        "text/html; charset=utf-8",
        "no-store",
        html.into_bytes(),
        head,
    ))
}

/// Puts a page around the short text of an error a person ran into.
pub(super) async fn explain(response: Response<Body>, path: &str, head: bool) -> Response<Body> {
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

/// Readable before pairing, like the pages: it names this host and its
/// icons, nothing a device's grant guards.
pub(super) fn manifest(headers: &hyper::header::HeaderMap, head: bool) -> Response<Body> {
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

pub(super) fn redirect(location: &'static str) -> Response<Body> {
    let mut response = text(StatusCode::FOUND, "See the monitor.");
    response
        .headers_mut()
        .insert(LOCATION, HeaderValue::from_static(location));
    response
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
        "stale_revision" | "confirmation_required" | "session_superseded" => StatusCode::CONFLICT,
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

pub(super) async fn read_body(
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

pub(super) fn serve_static(
    deps: &Deps,
    headers: &HeaderMap,
    path: &str,
    head: bool,
) -> Response<Body> {
    let Some(key) = http_rules::asset_key(path) else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    let Some(bytes) = deps.assets.read(&key) else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    secure(static_response(
        headers,
        &key,
        CacheScope::Anyone,
        bytes,
        head,
    ))
}

/// Who may keep a copy: `/app/` files are behind the pairing, so no cache that
/// several people share may hold them.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum CacheScope {
    Anyone,
    Device,
}

/// A file of the build, never user data. Text goes out compressed.
// shortcut: compressed on each request, about 20 ms for the largest file; a
// browser keeps hashed files, so keep the result here only if that ever shows.
pub(crate) fn static_response(
    request: &HeaderMap,
    key: &str,
    scope: CacheScope,
    bytes: Vec<u8>,
    head: bool,
) -> Response<Body> {
    let content_type = http_rules::content_type(key);
    let cache = match http_rules::cache_control(&format!("/{key}")) {
        "no-store" => "no-store",
        _ if scope == CacheScope::Device && http_rules::is_immutable(&format!("/{key}")) => {
            "private, max-age=31536000, immutable"
        }
        _ if scope == CacheScope::Device => "private, max-age=86400",
        shared => shared,
    };
    let text = http_rules::is_compressible(content_type) && bytes.len() > 1024;
    let gzip = text && http_rules::accepts_gzip(request);
    let packed = gzip.then(|| {
        let mut out = GzEncoder::new(Vec::with_capacity(bytes.len() / 3), Compression::default());
        out.write_all(&bytes).and_then(|()| out.finish())
    });
    let (bytes, gzip) = match packed {
        Some(Ok(packed)) => (packed, true),
        _ => (bytes, false),
    };
    let mut response = asset_response(StatusCode::OK, content_type, cache, bytes, head);
    if text {
        let headers = response.headers_mut();
        headers.insert(VARY, HeaderValue::from_static("accept-encoding"));
        if gzip {
            headers.insert(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        }
    }
    response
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

use base64::Engine;

/// A base64 body, for replay snapshots and terminal output.
pub(crate) fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}
