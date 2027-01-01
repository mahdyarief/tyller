//! One terminal: its output, its input and its size.

use super::*;
use crate::modules::pty::control::Client;

fn viewer(deps: &Deps, sc: &super::super::access::AccessScope) -> Client {
    // A verified relay label survives reload. Duplicated tabs get distinct
    // labels. A monitor without a relay is scoped to its own document.
    let page = deps
        .relay
        .as_ref()
        .and_then(|relay| {
            relay
                .lookup_scoped(
                    &sc.session_id,
                    &sc.device_id,
                    &sc.document_id,
                    sc.grant_epoch,
                )
                .ok()
        })
        .unwrap_or_else(|| sc.document_id.clone());
    Client::Browser(sc.device_id.clone(), page)
}

/// Largest input a browser may take in one write. A paste larger than this
/// is split by the client.
pub(crate) const MAX_INPUT_BYTES: usize = 64 * 1024;

/// `/api/pty/<id>/<action>`.
pub(super) fn pty_route(path: &str) -> Option<(u32, &str)> {
    let rest = path.strip_prefix("/api/pty/")?;
    let (id, action) = rest.split_once('/')?;
    Some((id.parse().ok()?, action))
}

/// Percent-decode one query value (`encodeURIComponent` on the client).
pub(super) fn query_param(query: &str, key: &str) -> String {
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
pub(super) fn pty_stream_query(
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
        return secure(text(
            StatusCode::FORBIDDEN,
            "Monitor document is not bound to this device.",
        ));
    }
    // App session must be live in the relay for this doc/device/epoch.
    if !session.is_empty() {
        match &deps.relay {
            Some(relay) => {
                if relay
                    .lookup_scoped(session, &caller.id, document, caller.grant_epoch)
                    .is_err()
                {
                    return secure(text(
                        StatusCode::FORBIDDEN,
                        "Monitor document is not bound to this device.",
                    ));
                }
            }
            None => {
                return secure(text(
                    StatusCode::FORBIDDEN,
                    "Monitor document is not bound to this device.",
                ));
            }
        }
    }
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
    let sc = super::super::access::AccessScope {
        document_id: document.to_string(),
        session_id: session.to_string(),
        ..scope_from(deps, &caller, headers)
    };
    pty_stream_scoped(deps, &caller, headers, id, sc)
}

/// One terminal's output. Only a PTY some published tab lists can be
/// streamed, and only by a paired device.
pub(super) fn pty_stream(
    deps: &Deps,
    headers: &hyper::header::HeaderMap,
    id: u32,
) -> Response<Body> {
    let Some(caller) = caller(deps, headers) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    let sc = scope_from(deps, &caller, headers);
    if !sc.session_id.is_empty() {
        if let Some(relay) = &deps.relay {
            if relay
                .lookup_scoped(
                    &sc.session_id,
                    &caller.id,
                    &sc.document_id,
                    caller.grant_epoch,
                )
                .is_err()
            {
                return secure(text(
                    StatusCode::FORBIDDEN,
                    "Monitor document is not bound to this device.",
                ));
            }
        }
    }
    pty_stream_scoped(deps, &caller, headers, id, sc)
}

fn pty_stream_scoped(
    deps: &Deps,
    caller: &super::super::devices::Caller,
    headers: &hyper::header::HeaderMap,
    id: u32,
    sc: super::super::access::AccessScope,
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
    let Some(mut slot) = deps.limits.acquire(&caller.id) else {
        return secure(text(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many open terminals on this device.",
        ));
    };
    slot.viewer = Some(viewer(deps, &sc));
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
                && sessions_for_stream
                    .terminal(id)
                    .and_then(|t| t.generation())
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

/// Raw bytes typed at a browser, written through the session's ordered
/// writer queue exactly as the desktop's own keystrokes are.
pub(super) async fn pty_input(deps: &Deps, request: Request<ReqBody>, id: u32) -> Response<Body> {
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
    let takeover = request
        .headers()
        .get("x-tyller-take")
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    let bytes = match read_body(request, MAX_INPUT_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    let mut lease = match terminal.control() {
        Some(control) => Some(control.lock().await),
        None => None,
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
    if let Some(lease) = &mut lease {
        let client = viewer(deps, &sc);
        let now = std::time::Instant::now();
        // A viewer checks with an empty body before any text leaves the page.
        // A real write must pass the same test again under the same lock.
        if bytes.is_empty() {
            return match lease.challenge(&client, now) {
                Some(rev) => secure(text(
                    StatusCode::CONFLICT,
                    &format!("control-required:{rev}"),
                )),
                None => secure(json(StatusCode::OK, &serde_json::json!({"ok":true}))),
            };
        }
        match lease.input(client, takeover.as_deref(), now) {
            Err(message) => return secure(text(StatusCode::CONFLICT, &message)),
            Ok(true) => terminal.notify_desktop(),
            Ok(false) => {}
        }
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

/// Only the last writer may fit the grid. A read, wake or background
/// prefetch is never a request to take control.
pub(super) async fn pty_resize(deps: &Deps, request: Request<ReqBody>, id: u32) -> Response<Body> {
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
    // The bounds of the app's own fit (`terminalFit.ts`).
    let Ok(request) = serde_json::from_slice::<ResizeRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Expected cols and rows."));
    };
    let (cols, rows, hidden) = (request.cols, request.rows, request.hidden);
    if !(2..=512).contains(&cols) || !(1..=256).contains(&rows) {
        return secure(text(StatusCode::BAD_REQUEST, "That size is out of range."));
    }
    let _lease = match terminal.control() {
        Some(control) => {
            let lease = control.lock().await;
            if lease.status(&viewer(deps, &sc)) != "mine" {
                return secure(text(
                    StatusCode::CONFLICT,
                    "Only the controller can resize.",
                ));
            }
            Some(lease)
        }
        None => None,
    };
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
        Ok(()) => {
            terminal.notify_desktop();
            secure(json(StatusCode::OK, &serde_json::json!({ "ok": true })))
        }
        Err(error) => {
            log::debug!("remote resize of pty {id} failed: {error}");
            secure(text(
                StatusCode::CONFLICT,
                "The terminal could not be resized.",
            ))
        }
    }
}

/// Stage a device image only. The caller still has to paste through normal
/// input (including the control lease) after checking the pane is current.
pub(super) async fn pty_image(deps: &Deps, request: Request<ReqBody>, id: u32) -> Response<Body> {
    use crate::modules::pty::paste_image::{save_device_png, MAX_PNG_BYTES};
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    let scope = scope_from(deps, &caller, request.headers());
    if !caller.grant.input || !caller.grant.app || scope.session_id.is_empty() {
        return secure(text(
            StatusCode::FORBIDDEN,
            "Terminal input access required.",
        ));
    }
    if let Some(response) = check_document(deps, &caller, &scope) {
        return response;
    }
    let missing = || secure(text(StatusCode::NOT_FOUND, "Terminal unavailable."));
    if deps.access.authorize_pty(&scope, id).is_err() {
        return missing();
    }
    let generation = || deps.sessions.terminal(id)?.generation();
    let Some(pin) = generation() else {
        return missing();
    };
    if !super::super::app::audit::admits(deps.rate_limit.as_deref(), &caller.id, "pty_image") {
        return secure(text(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many image uploads.",
        ));
    }
    let bytes = match read_body(request, MAX_PNG_BYTES).await {
        Ok(bytes) => bytes,
        Err(response) => return *response,
    };
    if let Some(response) = check_document(deps, &caller, &scope) {
        return response;
    }
    let Some((env, shell)) = deps.access.image_target(&scope, id) else {
        return missing();
    };
    if deps.access.authorize_pty(&scope, id).is_err() || generation() != Some(pin) {
        return missing();
    }
    match crate::modules::fs::blocking(move || save_device_png(&env, &bytes)).await {
        Ok(path) if generation() == Some(pin) => secure(json(
            StatusCode::OK,
            &serde_json::json!({"path": path, "shell": shell}),
        )),
        Ok(_) => missing(),
        Err(error) => secure(text(StatusCode::BAD_REQUEST, &error)),
    }
}
